// SPDX-License-Identifier: GPL-3.0-or-later
//! A player leaves a running session and the others play on (MP-01-34, ours; the engine's network
//! game takes the leaver off the map at 0x006284B0 and goes on).
//!
//! A lockstep tick needs every player's commands, so the peers must agree on the leaver's last
//! tick. The host asks ([`Session::close`]): every peer still here stops listening to the leaver
//! (its stream is **sealed**) and says how far it holds that stream, handing the host what the host
//! lacks. The longest stream any of them holds is the whole of it; the host names its last message
//! and the tick the stream ends with, and fills whoever holds less. Every peer runs the ticks up to
//! that one with the leaver's commands, and the first tick after it without the leaver. No peer can
//! have run that tick before: nobody held commands for it.

use std::collections::BTreeMap;

use super::{Session, INPUT_DELAY};
use crate::link::{Link, PeerId};
use crate::proto::{self, Message};

/// Pump rounds between two repeats of a question or an answer that is not confirmed yet.
const REPEAT_STEPS: u64 = 4;

/// One leaver's stream being closed.
#[derive(Default)]
pub(super) struct Closing {
    /// The number of the stream's last message and the last tick that has the leaver in it.
    end: Option<(u16, u64)>,
    /// The host's side only.
    asking: Option<Asking>,
}

/// What the host knows of the peers while it closes a stream.
#[derive(Default)]
struct Asking {
    /// Per peer: the number of the last message it holds without a gap, and whether it knows the
    /// stream's end.
    have: BTreeMap<u16, (u16, bool)>,
    last_step: Option<u64>,
}

/// Whether message number `a` comes after `b` (16-bit serial numbers).
fn after(a: u16, b: u16) -> bool {
    a.wrapping_sub(b) as i16 > 0
}

impl Session {
    /// The host: `player` has left on purpose; its stream ends and the session goes on without it.
    /// Nothing happens for this session's own player, a stranger, or a stream already closing.
    pub fn close(&mut self, player: PeerId) {
        if self.seal(player) {
            if let Some(closing) = self.closing.get_mut(&player.0) {
                closing.asking = Some(Asking::default());
            }
        }
    }

    /// The players that are leaving and still in the ticks being run.
    pub fn leaving(&self) -> Vec<PeerId> {
        self.players
            .iter()
            .copied()
            .filter(|p| self.closing.contains_key(&p.0))
            .collect()
    }

    /// The players the tick just started is the first one without, ascending: the caller takes
    /// them off its world before the tick's commands, on every peer alike.
    pub fn take_departed(&mut self) -> Vec<PeerId> {
        std::mem::take(&mut self.departed)
    }

    /// Stop listening to a leaving player. `false` when there is nothing to seal.
    fn seal(&mut self, player: PeerId) -> bool {
        if player == self.me
            || !self.players.contains(&player)
            || self.closing.contains_key(&player.0)
        {
            return false;
        }
        self.closing.insert(player.0, Closing::default());
        self.recv.entry(player.0).or_default().drop_ahead();
        self.applied.remove(&player.0);
        self.send.forget(player);
        true
    }

    /// Whether a datagram from `from` is one of a sealed player, which counts no more. Its goodbye
    /// still does (a peer may be asked before it hears it).
    pub(super) fn is_sealed(&self, from: PeerId, message: &Message) -> bool {
        self.closing.contains_key(&from.0) && !matches!(message, Message::Leave)
    }

    /// Whether `player`'s stream lets `tick` run: it has passed it, or it ended before it and this
    /// peer holds all of it.
    pub(super) fn stream_ready(&self, player: u16, tick: u64) -> bool {
        let Some(log) = self.recv.get(&player) else {
            return true;
        };
        log.passed(tick)
            || self
                .closing
                .get(&player)
                .and_then(|c| c.end)
                .is_some_and(|(seq, last)| tick > last && log.have() == seq)
    }

    /// The start of `tick`: whoever's stream ended before it is out of the session.
    pub(super) fn part_at(&mut self, tick: u64) {
        let gone: Vec<PeerId> = self
            .closing
            .iter()
            .filter(|(_, c)| c.end.is_some_and(|(_, last)| tick > last))
            .map(|(p, _)| PeerId(*p))
            .filter(|p| self.players.contains(p))
            .collect();
        self.players.retain(|p| !gone.contains(p));
        self.departed.extend(gone);
    }

    /// The host's rounds: ask until everyone has answered, then tell the end until everyone knows
    /// it and holds the stream.
    pub(super) fn drive_closing(&mut self, link: &mut dyn Link, step: u64) {
        let peers = self.others();
        let mut out: Vec<(PeerId, Message)> = Vec::new();
        for (player, closing) in &mut self.closing {
            let Some(asking) = closing.asking.as_mut() else {
                continue;
            };
            let Some(log) = self.recv.get(player) else {
                continue;
            };
            let own = log.have();
            let byte = u8::try_from(*player).unwrap_or(0);
            if closing.end.is_none()
                && peers.iter().all(|p| {
                    asking
                        .have
                        .get(&p.0)
                        .is_some_and(|(seq, _)| !after(*seq, own))
                })
            {
                // The first ticks of a session run without any commands (`INPUT_DELAY`).
                let last = log.top_tick().max(self.start_tick + INPUT_DELAY);
                closing.end = Some((own, last));
                asking.last_step = None;
            }
            if asking
                .last_step
                .is_some_and(|at| step < at.saturating_add(REPEAT_STEPS))
            {
                continue;
            }
            asking.last_step = Some(step);
            for peer in &peers {
                let known = asking.have.get(&peer.0).copied();
                let Some((seq, tick)) = closing.end else {
                    out.push((
                        *peer,
                        Message::PartAsk {
                            epoch: self.epoch,
                            player: byte,
                            seq: own,
                        },
                    ));
                    continue;
                };
                if known == Some((seq, true)) {
                    continue;
                }
                out.push((
                    *peer,
                    Message::Part {
                        epoch: self.epoch,
                        player: byte,
                        seq,
                        tick,
                    },
                ));
                let held = known.map_or(seq, |(held, _)| held);
                for (seq, tick, commands) in log.since(held) {
                    out.push((
                        *peer,
                        Message::Cmd {
                            epoch: self.epoch,
                            tick,
                            player: byte,
                            seq,
                            commands,
                        },
                    ));
                }
            }
        }
        for (peer, message) in out {
            self.send_message(peer, &message, link);
        }
    }

    /// A leaving player's command that another peer hands on: into the stream, with no ack (the
    /// exchange repeats itself until both sides agree).
    pub(super) fn take_handed_on(
        &mut self,
        player: u16,
        seq: u16,
        tick: u64,
        commands: Vec<sf_game::Command>,
    ) {
        self.recv
            .entry(player)
            .or_default()
            .offer(seq, tick, commands);
    }

    /// The three messages of the exchange.
    pub(super) fn on_part(&mut self, from: PeerId, message: &Message, link: &mut dyn Link) {
        match *message {
            // The host asks how far this peer holds a leaver's stream.
            Message::PartAsk { player, seq, .. } => {
                let leaver = PeerId(u16::from(player));
                self.seal(leaver);
                if !self.closing.contains_key(&leaver.0) {
                    return;
                }
                let lacking = self
                    .recv
                    .get(&leaver.0)
                    .map(|log| log.since(seq))
                    .unwrap_or_default();
                for (seq, tick, commands) in lacking {
                    let message = Message::Cmd {
                        epoch: self.epoch,
                        tick,
                        player,
                        seq,
                        commands,
                    };
                    self.send_message(from, &message, link);
                }
                self.say_have(from, player, link);
            }
            // The host names the stream's end.
            Message::Part {
                player, seq, tick, ..
            } => {
                let leaver = PeerId(u16::from(player));
                self.seal(leaver);
                let Some(closing) = self.closing.get_mut(&leaver.0) else {
                    return;
                };
                if closing.asking.is_none() {
                    closing.end.get_or_insert((seq, tick));
                }
                self.say_have(from, player, link);
            }
            Message::PartHave {
                player,
                seq,
                closed,
                ..
            } => {
                if let Some(asking) = self
                    .closing
                    .get_mut(&u16::from(player))
                    .and_then(|c| c.asking.as_mut())
                {
                    asking.have.insert(from.0, (seq, closed));
                }
            }
            _ => {}
        }
    }

    fn say_have(&mut self, to: PeerId, player: u8, link: &mut dyn Link) {
        let leaver = u16::from(player);
        let message = Message::PartHave {
            epoch: self.epoch,
            player,
            seq: self.recv.get(&leaver).map_or(0, |log| log.have()),
            closed: self.closing.get(&leaver).is_some_and(|c| c.end.is_some()),
        };
        self.send_message(to, &message, link);
    }

    fn send_message(&mut self, to: PeerId, message: &Message, link: &mut dyn Link) {
        match proto::encode_message(message) {
            Ok(frame) => {
                link.send(to, &frame);
                self.sent += 1;
            }
            Err(_) => self.refused += 1,
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The command reliability window (assessment C.3): one player's command stream, sent in
//! order and resent until every peer acks it; a receiver keeps the stream's contiguity and
//! hands each tick's commands out in `(player, seq)` order. Only `Cmd` traffic is reliable
//! here: everything else in the protocol is idempotent (a repeated `Lobby` version is
//! ignored) or disposable (`Ping`).
//!
//! The rules are MP-01-13's: dedupe by `(player, seq)`, contiguity per player, stamps
//! monotone per player, `take_for` drains one tick's commands in stream order.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use sf_game::Command;

use crate::link::PeerId;

/// The sender's half: the player's own broadcast log. Every message keeps its seq and is
/// resent, each step, to every peer that has not acked it; acked by all, it is retired.
pub struct SendLog {
    /// The receiver's `have` starts at 0 as the stream boundary (nothing received yet), and
    /// accepts `have + 1` next (MP-01-14's loopback). The first message must therefore be seq 1:
    /// a seq-0 first message is read as an already-seen duplicate and lost, including on the
    /// sender's own loopback - the first command a player gives before any tick marker.
    ///
    /// The count is kept unwrapped (`u64`) and only the wire number is the low 16 bits: the
    /// wire seq wraps after 65535 messages and the receiver reads it as a serial number.
    next_seq: u64,
    unacked: BTreeMap<u64, (u64, Vec<Command>, BTreeSet<PeerId>)>,
}

impl Default for SendLog {
    fn default() -> Self {
        Self {
            next_seq: 1,
            unacked: BTreeMap::new(),
        }
    }
}

impl SendLog {
    /// Record one broadcast (possibly no commands: the marker a tick is complete with) and
    /// return its `(seq, tick, commands)`.
    pub fn push(
        &mut self,
        tick: u64,
        commands: Vec<Command>,
        peers: &[PeerId],
    ) -> (u16, u64, Vec<Command>) {
        let count = self.next_seq;
        self.next_seq += 1;
        self.unacked.insert(
            count,
            (tick, commands.clone(), peers.iter().copied().collect()),
        );
        (wire_seq(count), tick, commands)
    }

    /// Record a peer's ack; a message everyone acked leaves the log. `false` when the ack
    /// names a message **outside the sent window**: a number ahead of the last one sent (read
    /// as a serial number, 1..=32767 ahead - an ack names one the peer saw, never one not sent
    /// yet) or before the first. Such an ack is a garbled or forged datagram and changes
    /// nothing - it must not clear the wait entry of another message that happens to share
    /// the 16-bit number. A late duplicate ack of a message already retired is in the window
    /// (every resend is acked) and is fine.
    pub fn ack(&mut self, from: PeerId, seq: u16) -> bool {
        let newest = self.next_seq - 1;
        // Serial distance behind the newest message: 0..=32767 names a message already sent.
        let behind = wire_seq(newest).wrapping_sub(seq);
        if newest == 0 || behind > 0x7FFF {
            return false;
        }
        let Some(count) = newest.checked_sub(u64::from(behind)).filter(|c| *c >= 1) else {
            return false;
        };
        // A message of the window that was retired already is a late duplicate ack (every resend
        // is acked): fine, nothing to clear.
        if let Some((_, _, waiting)) = self.unacked.get_mut(&count) {
            waiting.remove(&from);
        }
        let retired: Vec<u64> = self
            .unacked
            .iter()
            .filter(|(_, (_, _, waiting))| waiting.is_empty())
            .map(|(count, _)| *count)
            .collect();
        for count in retired {
            self.unacked.remove(&count);
        }
        true
    }

    /// The resends this step owes: one per unacked message per peer still waiting for it.
    pub fn resends(&self) -> Vec<(u16, u64, Vec<Command>, PeerId)> {
        let mut out = Vec::new();
        for (count, (tick, commands, waiting)) in &self.unacked {
            for peer in waiting {
                out.push((wire_seq(*count), *tick, commands.clone(), *peer));
            }
        }
        out
    }

    /// A peer left the session: nothing waits for its ack any more.
    pub fn forget(&mut self, peer: PeerId) {
        self.unacked.retain(|_, (_, _, waiting)| {
            waiting.remove(&peer);
            !waiting.is_empty()
        });
    }

    /// How many messages still wait for at least one ack (the "waiting for" line's load).
    pub fn pending(&self) -> usize {
        self.unacked.len()
    }
}

/// The wire number of the `count`-th message: its low 16 bits.
fn wire_seq(count: u64) -> u16 {
    (count & 0xFFFF) as u16
}

/// How many of a stream's last messages a receiver keeps after they were applied, to hand them to a
/// peer that lacks them when the stream's player leaves (MP-01-34). No peer can be further behind:
/// a player sends one message a tick and runs at most `WINDOW` ticks ahead of the slowest peer.
const KEPT: usize = 64;

/// The receiver's half of one player's stream: dedupe by seq, contiguity, stamps monotone.
///
/// The wire seq is a 16-bit serial number (RFC 1982 style): a message `1..=32767` ahead of
/// the contiguous prefix is new, one `0..=32768` behind it is a duplicate, whatever the wrap.
/// Internally the stream is counted unwrapped so the maps stay in stream order across it.
#[derive(Default)]
pub struct RecvLog {
    /// Highest message count whose whole prefix (from stream start) has been received.
    have: u64,
    /// Highest stamp seen in that contiguous prefix.
    top_tick: u64,
    /// Highest seq applied.
    applied: u16,
    /// Received in order, not yet applied (contiguous from applied+1 to have).
    held: BTreeMap<u64, (u64, Vec<Command>)>,
    /// Received beyond a gap: they wait for the missing predecessors.
    ahead: BTreeMap<u64, (u64, Vec<Command>)>,
    /// The last [`KEPT`] messages of the contiguous prefix, applied or not.
    recent: VecDeque<(u64, u64, Vec<Command>)>,
}

impl RecvLog {
    /// Offer one message; `false` when it is a duplicate (nothing new to record).
    pub fn offer(&mut self, seq: u16, tick: u64, commands: Vec<Command>) -> bool {
        // Serial distance from the prefix: positive is ahead, zero or negative is seen.
        let distance = seq.wrapping_sub(wire_seq(self.have)) as i16;
        if distance <= 0 {
            return false;
        }
        let seq = self.have + u64::from(distance.unsigned_abs());
        if seq == self.have + 1 {
            // In order: into the held map, then promote whatever the gaps held back.
            self.keep(seq, tick, &commands);
            self.held.insert(seq, (tick, commands));
            if tick > self.top_tick {
                self.top_tick = tick;
            }
            self.have = seq;
            let mut next = seq;
            while let Some((stamp, _)) = self.ahead.get(&(next + 1)) {
                let stamp = *stamp;
                next += 1;
                if let Some(item) = self.ahead.remove(&next) {
                    self.keep(next, item.0, &item.1);
                    self.held.insert(next, item);
                }
                if stamp > self.top_tick {
                    self.top_tick = stamp;
                }
                self.have = next;
            }
        } else {
            // Beyond the gap: hold back until the predecessors arrive.
            self.ahead.insert(seq, (tick, commands));
        }
        true
    }

    fn keep(&mut self, seq: u64, tick: u64, commands: &[Command]) {
        self.recent.push_back((seq, tick, commands.to_vec()));
        if self.recent.len() > KEPT {
            self.recent.pop_front();
        }
    }

    /// The number of the last message received without a gap before it (0: none yet).
    pub fn have(&self) -> u16 {
        wire_seq(self.have)
    }

    /// The messages after number `seq` that this log still has, in stream order: what a peer that
    /// holds the stream up to `seq` lacks.
    pub fn since(&self, seq: u16) -> Vec<(u16, u64, Vec<Command>)> {
        self.recent
            .iter()
            .filter(|(at, _, _)| wire_seq(*at).wrapping_sub(seq) as i16 > 0)
            .map(|(at, tick, commands)| (wire_seq(*at), *tick, commands.clone()))
            .collect()
    }

    /// Forget what waits beyond a gap.
    pub fn drop_ahead(&mut self) {
        self.ahead.clear();
    }

    /// Whether the stream has passed `tick` (its contiguous prefix saw a stamp `>= tick`).
    pub fn passed(&self, tick: u64) -> bool {
        self.top_tick >= tick
    }

    /// The highest stamp the contiguous prefix saw.
    pub fn top_tick(&self) -> u64 {
        self.top_tick
    }

    /// Drain the commands of `tick` (and anything older that slipped through) in seq order,
    /// removing them from the held map.
    pub fn take_for(&mut self, tick: u64) -> Vec<Command> {
        let mut out = Vec::new();
        let seqs: Vec<u64> = self
            .held
            .iter()
            .filter(|(_, (t, _))| *t <= tick)
            .map(|(s, _)| *s)
            .collect();
        for seq in seqs {
            if let Some((_, commands)) = self.held.remove(&seq) {
                out.extend(commands);
            }
            self.applied = wire_seq(seq);
        }
        out
    }

    /// The highest seq applied so far.
    pub fn applied(&self) -> u16 {
        self.applied
    }

    /// How many commands wait unapplied (the "waiting for" line's own view).
    pub fn held(&self) -> usize {
        self.held.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peers() -> Vec<PeerId> {
        vec![PeerId(2), PeerId(3)]
    }

    /// An ack that names a message not sent yet (or before the first) is refused and clears
    /// nothing; a real one clears its sender's wait entry only (P9, MP-01-22).
    #[test]
    fn an_ack_outside_the_sent_window_changes_nothing() {
        let mut log = SendLog::default();
        for tick in 3..8 {
            log.push(tick, Vec::new(), &peers());
        }
        let waiting_before = log.resends().len();
        assert_eq!(waiting_before, 10, "five messages, two peers");
        assert!(!log.ack(PeerId(2), 9), "ahead of the last message sent");
        assert!(!log.ack(PeerId(2), 6), "one past the last sent");
        assert!(!log.ack(PeerId(2), 0), "before the first");
        assert!(
            !log.ack(PeerId(2), 40_000),
            "far ahead: serial distance over 32767"
        );
        assert_eq!(log.resends().len(), waiting_before, "nothing was cleared");
        assert!(log.ack(PeerId(2), 3), "a real ack");
        assert_eq!(log.resends().len(), waiting_before - 1);
        assert!(
            log.resends()
                .iter()
                .all(|(seq, _, _, to)| !(*seq == 3 && *to == PeerId(2))),
            "only peer 2's wait for message 3 went"
        );
        // Everyone acks message 4: it leaves the log; a late duplicate ack of it is in the
        // window and harmless.
        assert!(log.ack(PeerId(2), 4) && log.ack(PeerId(3), 4));
        assert!(log.ack(PeerId(3), 4), "a late duplicate");
        assert_eq!(log.pending(), 4);
    }

    /// The same past the 16-bit wrap: after 70,000 messages a number a few ahead of the newest
    /// is refused (it used to alias an old message), the newest itself is acked.
    #[test]
    fn the_window_holds_across_the_sequence_wrap() {
        let mut log = SendLog::default();
        for tick in 0..70_000u64 {
            let (seq, _, _) = log.push(tick, Vec::new(), &peers());
            assert!(log.ack(PeerId(2), seq) && log.ack(PeerId(3), seq));
        }
        assert_eq!(log.pending(), 0);
        let (seq, _, _) = log.push(70_000, Vec::new(), &peers());
        assert_eq!(
            seq,
            ((70_001u64) & 0xFFFF) as u16,
            "the wire number wrapped"
        );
        assert!(!log.ack(PeerId(2), seq.wrapping_add(1)), "one ahead");
        assert!(!log.ack(PeerId(2), seq.wrapping_add(9_000)), "far ahead");
        assert_eq!(log.pending(), 1);
        assert!(log.ack(PeerId(2), seq) && log.ack(PeerId(3), seq));
        assert_eq!(log.pending(), 0);
    }
}

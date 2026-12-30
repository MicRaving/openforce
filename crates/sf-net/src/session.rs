// SPDX-License-Identifier: GPL-3.0-or-later
//! The lockstep session (assessment C.3): one peer's game-time state machine over a
//! [`Link`]. It owns the command reliability window (`log.rs`), the tick window and input
//! delay, and the periodic world hash; the caller owns the world and asks the session what it
//! may run. The session encodes and decodes the datagrams itself, so the fake link of the
//! in-memory proofs and the UDP socket of phase P3 are the same code path.
//!
//! Rules (MP-01-13, MP-01-14):
//! * a command planned at tick T is stamped `T + INPUT_DELAY` and applied at the start of T;
//! * the first `INPUT_DELAY` ticks after the start run without receipts (no peer could have
//!   planned a command before the session began);
//! * a peer runs tick T when every player's stream has passed T and every peer's *applied*
//!   tick has reached `T - WINDOW` (the "slowest peer" bound, learned from the peers' acks);
//! * a peer's hash is broadcast every `HASH_EVERY` ticks; a mismatch with any peer's is a
//!   desync, reported with the tick and the two values, and sent to the other peer as a
//!   `Desync` datagram.

use std::collections::{BTreeMap, BTreeSet};

use sf_game::Command;

use crate::link::{Link, PeerId};
use crate::log::{RecvLog, SendLog};
use crate::proto::{self, DecodeError, Message};

mod part;

/// The input delay: a command planned at tick T is applied at tick T + 2 (assessment C.3).
pub const INPUT_DELAY: u64 = 2;
/// The tick window: a peer runs at most this far ahead of the slowest peer's applied tick.
pub const WINDOW: u64 = 4;
/// The hash cadence: one world hash every 16 ticks (`Net.SyncCheckSteps`, MP-01-14).
pub const HASH_EVERY: u64 = 16;

/// A desync this session saw: its own hash against a peer's (or the reverse).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Desync {
    pub tick: u64,
    pub expected: u64,
    pub actual: u64,
    /// The peer whose value differed (the desync datagram goes to it).
    pub from: PeerId,
}

/// One peer's lockstep session.
pub struct Session {
    me: PeerId,
    players: Vec<PeerId>,
    send: SendLog,
    /// One receive log per player (the session's own included: its broadcast reaches it
    /// through the link, looped back).
    recv: BTreeMap<u16, RecvLog>,
    /// The tick the session starts at (0 for a fresh game).
    start_tick: u64,
    /// The applied tick the session has run to (`next - 1`).
    next: u64,
    /// Each peer's highest applied tick, as its acks told us (ours is `next - 1`).
    applied: BTreeMap<u16, u64>,
    /// This session's hashes, per hashed tick: `(world, beside)`.
    own_hashes: BTreeMap<u64, (u64, u64)>,
    /// Hashes recorded but not yet broadcast (the next pump sends each once; a lost hash
    /// costs that tick's comparison, the next hash tick catches up - the hash is disposable,
    /// the commands are not).
    pending_hashes: Vec<(u64, u64, u64)>,
    /// The peer hashes that arrived before ours did, per tick: peer -> `(world, beside)`.
    peer_hashes: BTreeMap<u64, BTreeMap<u16, (u64, u64)>>,
    /// The first desync seen, if any.
    divergence: Option<Desync>,
    /// Non-game messages received (chat, lobby setup, start, the checkpoint transfer), with the
    /// peer they came from: the caller takes them.
    extras: Vec<(PeerId, Message)>,
    /// The session's epoch: 0 for the game's first session, one more for each resume from a
    /// checkpoint (MP-01-21). A game-time datagram of another epoch is stale and ignored.
    epoch: u8,
    /// The caller's clock in milliseconds (`set_clock`); liveness and the heartbeat need it.
    clock_ms: u64,
    clocked: bool,
    next_ping_ms: u64,
    /// When each peer was last heard from (any datagram), by the caller's clock.
    last_heard: BTreeMap<u16, u64>,
    /// The peers whose game-time datagrams of this epoch arrived (a resumed peer proves itself).
    heard_epoch: BTreeSet<u16>,
    /// The last round trip a `Pong` measured, per peer, in milliseconds.
    rtt: BTreeMap<u16, u64>,
    /// The streams of players that leave on purpose, by player (`part.rs`, MP-01-34).
    closing: BTreeMap<u16, part::Closing>,
    /// The players the tick just started is the first one without, until the caller takes them.
    departed: Vec<PeerId>,
    /// Datagrams of another epoch that were ignored.
    stale: u64,
    /// Datagrams out, waiting for the caller's next pump (the session writes into the link
    /// directly; this counts them).
    sent: u64,
    received: u64,
    refused: u64,
}

/// The most non-game datagrams one session keeps between two takes.
const MAX_EXTRAS: usize = 4096;

/// How often the heartbeat pings every peer (the liveness the stalled game needs: a lockstep
/// peer that waits sends nothing else).
pub const PING_EVERY_MS: u64 = 1000;

impl Session {
    /// A session for `me` among `players` (all of them, this one included), starting at
    /// `start_tick` (0 for a fresh game).
    pub fn new(me: PeerId, players: Vec<PeerId>, start_tick: u64) -> Self {
        Self::resume(me, players, start_tick, 0)
    }

    /// A session that starts at `start_tick` in `epoch`: the game's first (epoch 0), or the
    /// resume from a checkpoint every peer loaded (MP-01-21). Fresh streams, applied ticks and
    /// hashes; the datagrams of the epoch before are ignored.
    pub fn resume(me: PeerId, players: Vec<PeerId>, start_tick: u64, epoch: u8) -> Self {
        let mut recv = BTreeMap::new();
        for player in &players {
            recv.insert(player.0, RecvLog::default());
        }
        Session {
            me,
            players,
            send: SendLog::default(),
            recv,
            start_tick,
            next: start_tick + 1,
            applied: BTreeMap::new(),
            own_hashes: BTreeMap::new(),
            pending_hashes: Vec::new(),
            peer_hashes: BTreeMap::new(),
            divergence: None,
            extras: Vec::new(),
            epoch,
            clock_ms: 0,
            clocked: false,
            next_ping_ms: 0,
            last_heard: BTreeMap::new(),
            heard_epoch: BTreeSet::new(),
            rtt: BTreeMap::new(),
            closing: BTreeMap::new(),
            departed: Vec::new(),
            stale: 0,
            sent: 0,
            received: 0,
            refused: 0,
        }
    }

    /// The session's epoch.
    pub fn epoch(&self) -> u8 {
        self.epoch
    }

    /// The tick the session started at.
    pub fn start_tick(&self) -> u64 {
        self.start_tick
    }

    /// Set the caller's clock (milliseconds, monotonic): from the first call on the session
    /// pings its peers every [`PING_EVERY_MS`] and tracks when each was last heard.
    pub fn set_clock(&mut self, now_ms: u64) {
        self.clock_ms = now_ms;
        if !self.clocked {
            self.clocked = true;
            for peer in self.others() {
                self.last_heard.entry(peer.0).or_insert(now_ms);
            }
        }
    }

    /// Milliseconds since `peer` was last heard from (0 for a peer never heard before the
    /// clock started; `None` for a peer that is not in this session).
    pub fn silence(&self, peer: PeerId) -> Option<u64> {
        self.last_heard
            .get(&peer.0)
            .map(|at| self.clock_ms.saturating_sub(*at))
    }

    /// The peers silent for at least `threshold_ms`, with how long.
    pub fn silent_peers(&self, threshold_ms: u64) -> Vec<(PeerId, u64)> {
        self.others()
            .into_iter()
            .filter_map(|p| Some((p, self.silence(p)?)))
            .filter(|(_, ms)| *ms >= threshold_ms)
            .collect()
    }

    /// The players this session is waiting for to run `tick`: those whose stream has not
    /// passed it, or whose applied tick is more than [`WINDOW`] behind.
    pub fn blockers(&self, tick: u64) -> Vec<PeerId> {
        if tick <= self.start_tick + INPUT_DELAY {
            return Vec::new();
        }
        let mut out = Vec::new();
        for player in &self.players {
            let behind = !self.stream_ready(player.0, tick);
            let slow = *player != self.me
                && !self.closing.contains_key(&player.0)
                && self
                    .applied
                    .get(&player.0)
                    .copied()
                    .unwrap_or(self.start_tick)
                    + WINDOW
                    < tick;
            if behind || slow {
                out.push(*player);
            }
        }
        out
    }

    /// Whether a game-time datagram of this epoch has arrived from `peer`.
    pub fn heard_in_epoch(&self, peer: PeerId) -> bool {
        self.heard_epoch.contains(&peer.0)
    }

    /// The last measured round trip to `peer`, in milliseconds.
    pub fn rtt_ms(&self, peer: PeerId) -> Option<u64> {
        self.rtt.get(&peer.0).copied()
    }

    /// Datagrams of another epoch that were ignored.
    pub fn stale(&self) -> u64 {
        self.stale
    }

    /// The players of this session.
    pub fn players(&self) -> &[PeerId] {
        &self.players
    }

    /// The session's own player number.
    pub fn me(&self) -> PeerId {
        self.me
    }

    /// The tick this session wants to run next.
    pub fn next_tick(&self) -> u64 {
        self.next
    }

    /// The highest applied tick.
    pub fn applied_tick(&self) -> u64 {
        self.next.saturating_sub(1)
    }

    /// Whether the session may run `tick`: the first `INPUT_DELAY` ticks after the start run
    /// without receipts; after that, every player's stream must have passed the tick and
    /// every peer's applied tick must have reached `tick - WINDOW`.
    pub fn can_run(&self, tick: u64) -> bool {
        if tick <= self.start_tick + INPUT_DELAY {
            return true;
        }
        if !self.complete(tick) {
            return false;
        }
        let floor = self
            .applied
            .values()
            .copied()
            .chain(std::iter::once(self.applied_tick()))
            .min()
            .unwrap_or(self.start_tick);
        tick <= floor + WINDOW
    }

    /// Whether the session has every player's stream through `tick` (the harness's
    /// "ready" probe, without the window's peer bound).
    pub fn complete(&self, tick: u64) -> bool {
        tick <= self.start_tick + INPUT_DELAY
            || self.recv.keys().all(|p| self.stream_ready(*p, tick))
    }

    /// Record this player's commands for `tick` (the caller's plan, read from the world
    /// before the tick): stamped `tick + INPUT_DELAY`, queued for the other peers, and
    /// offered to the session's own receive log at once - the engine's loopback
    /// (`CNetRTSClientLoopback`, A.3): a peer's own stream is complete the moment it queues.
    pub fn queue_local(&mut self, tick: u64, commands: Vec<Command>) {
        let stamp = tick + INPUT_DELAY;
        let (seq, stamp, commands) = self.send.push(stamp, commands, &self.others());
        if let Some(log) = self.recv.get_mut(&self.me.0) {
            log.offer(seq, stamp, commands);
        }
    }

    /// The players this session talks to: all but its own and those that are leaving.
    fn others(&self) -> Vec<PeerId> {
        self.players
            .iter()
            .copied()
            .filter(|p| *p != self.me && !self.closing.contains_key(&p.0))
            .collect()
    }

    /// Run one tick of the session: take its commands (the tick's start) and advance. `None`
    /// when the tick is not this session's next one, or the session may not run it yet.
    pub fn run(&mut self, tick: u64) -> Option<Vec<Command>> {
        if tick != self.next || !self.can_run(tick) {
            return None;
        }
        self.part_at(tick);
        let commands = self.take_for(tick);
        self.next = tick + 1;
        Some(commands)
    }

    /// Pump the link: broadcast and resend this session's stream, send the pending hashes,
    /// receive and process what arrived. `step` is the pump's round number (the fake link's
    /// due time; a real socket ignores it).
    pub fn pump(&mut self, link: &mut dyn Link, step: u64) {
        // Out: every unacked message goes to every peer still waiting (the resend window).
        // The heartbeat (when the caller keeps a clock): a waiting peer sends nothing else, and
        // silence is how a dropped peer is told from a slow one.
        if self.clocked && self.clock_ms >= self.next_ping_ms {
            self.next_ping_ms = self.clock_ms + PING_EVERY_MS;
            if let Ok(frame) = proto::encode_message(&Message::Ping {
                nonce: self.clock_ms,
            }) {
                for peer in self.others() {
                    link.send(peer, &frame);
                    self.sent += 1;
                }
            }
        }
        for (seq, tick, commands, peer) in self.send.resends() {
            let message = Message::Cmd {
                epoch: self.epoch,
                tick,
                player: u8::try_from(self.me.0).unwrap_or(0),
                seq,
                commands,
            };
            match proto::encode_message(&message) {
                Ok(frame) => {
                    link.send(peer, &frame);
                    self.sent += 1;
                }
                Err(_) => self.refused += 1,
            }
        }
        // Out: this session's hashes, each once (disposable; a lost one costs that tick's
        // comparison and the next hash tick catches up).
        let hashes = std::mem::take(&mut self.pending_hashes);
        for (tick, world, beside) in hashes {
            let message = Message::Hash {
                epoch: self.epoch,
                tick,
                world,
                beside,
            };
            match proto::encode_message(&message) {
                Ok(frame) => {
                    for peer in self.others() {
                        link.send(peer, &frame);
                        self.sent += 1;
                    }
                }
                Err(_) => self.refused += 1,
            }
        }
        // In: whole datagrams, decoded, processed in arrival order.
        let mut inbox: Vec<(PeerId, Message)> = Vec::new();
        while let Some((from, bytes)) = link.recv() {
            self.received += 1;
            match proto::decode(&bytes) {
                Ok(message) => inbox.push((from, message)),
                Err(_) => self.refused += 1,
            }
        }
        for (from, message) in inbox {
            self.handle(from, message, link, step);
        }
        self.drive_closing(link, step);
    }

    fn handle(&mut self, from: PeerId, message: Message, link: &mut dyn Link, step: u64) {
        // Any datagram from a peer shows it alive (the liveness clock).
        if self.clocked {
            self.last_heard.insert(from.0, self.clock_ms);
        }
        // A game-time datagram of another epoch is a straggler of the session before (or after)
        // a resume: ignored, never mixed into this epoch's streams (MP-01-21).
        let game_epoch = match &message {
            Message::Cmd { epoch, .. }
            | Message::Ack { epoch, .. }
            | Message::Hash { epoch, .. }
            | Message::Desync { epoch, .. }
            | Message::PartAsk { epoch, .. }
            | Message::PartHave { epoch, .. }
            | Message::Part { epoch, .. } => Some(*epoch),
            _ => None,
        };
        // What still arrives from a player that left is not played (MP-01-34).
        if self.is_sealed(from, &message) {
            return;
        }
        if game_epoch.is_some_and(|e| e != self.epoch) {
            self.stale += 1;
            return;
        }
        if game_epoch.is_some() {
            self.heard_epoch.insert(from.0);
        }
        // The exchange over a leaving player's stream (MP-01-34).
        if matches!(
            &message,
            Message::PartAsk { .. } | Message::PartHave { .. } | Message::Part { .. }
        ) {
            self.on_part(from, &message, link);
            return;
        }
        match message {
            Message::Cmd {
                epoch: _,
                tick,
                player,
                seq,
                commands,
            } => {
                if self.closing.contains_key(&u16::from(player)) {
                    self.take_handed_on(u16::from(player), seq, tick, commands);
                    return;
                }
                let new = self
                    .recv
                    .entry(u16::from(player))
                    .or_default()
                    .offer(seq, tick, commands);
                let _ = new;
                // Always ack, duplicates included: the ack is what retires the resend.
                let ack = Message::Ack {
                    epoch: self.epoch,
                    player,
                    seq,
                    applied: self.applied_tick(),
                };
                if let Ok(frame) = proto::encode_message(&ack) {
                    link.send(PeerId(u16::from(player)), &frame);
                    self.sent += 1;
                }
            }
            Message::Ack {
                epoch: _,
                player,
                seq,
                applied,
            } => {
                if u16::from(player) == self.me.0 && !self.send.ack(from, seq) {
                    // An ack for a message this stream never sent (or already retired): a
                    // garbled or forged datagram, counted, never acted on.
                    self.refused += 1;
                }
                let known = self.applied.entry(from.0).or_insert(self.start_tick);
                if applied > *known {
                    *known = applied;
                }
            }
            Message::Hash {
                epoch: _,
                tick,
                world,
                beside,
            } => self.observe_peer(from, tick, world, beside, link, step),
            Message::Ping { nonce } => {
                if let Ok(frame) = proto::encode_message(&Message::Pong { nonce }) {
                    link.send(from, &frame);
                    self.sent += 1;
                }
            }
            Message::Pong { nonce } => {
                if self.clocked && nonce <= self.clock_ms {
                    self.rtt.insert(from.0, self.clock_ms - nonce);
                }
            }
            Message::Desync {
                epoch: _,
                tick,
                subsystem: _,
                expected,
                actual,
            } => {
                // Another peer found a desync; it is ours too (same session, same world).
                if self.divergence.is_none() {
                    self.divergence = Some(Desync {
                        tick,
                        expected,
                        actual,
                        from,
                    });
                }
            }
            Message::Chat { .. }
            | Message::Lobby { .. }
            | Message::Start { .. }
            | Message::Welcome { .. }
            | Message::Refused { .. }
            | Message::SaveOffer { .. }
            | Message::SaveChunk { .. }
            | Message::SaveAck { .. }
            | Message::Leave
            | Message::Resume { .. } => {
                // Bounded: a flood of non-game datagrams never grows the buffer without end.
                if self.extras.len() < MAX_EXTRAS {
                    self.extras.push((from, message));
                }
            }
            Message::Discover { .. }
            | Message::Announce { .. }
            | Message::Hello { .. }
            | Message::Relay { .. }
            | Message::Ready { .. }
            | Message::Team { .. }
            | Message::Race { .. }
            | Message::StartPoint { .. }
            | Message::Hero { .. }
            | Message::ModList { .. }
            | Message::ModListChunk { .. }
            | Message::ModListRequest
            // Handled before the match (MP-01-34).
            | Message::PartAsk { .. }
            | Message::PartHave { .. }
            | Message::Part { .. } => {}
        }
    }

    /// Take the commands of `tick`, in `(player, seq)` order: every player's stream, in
    /// player order, seq order within it. This is the tick's start.
    pub fn take_for(&mut self, tick: u64) -> Vec<Command> {
        let mut out = Vec::new();
        for player in &self.players {
            if let Some(log) = self.recv.get_mut(&player.0) {
                out.extend(log.take_for(tick));
            }
        }
        out
    }

    /// Record this session's world hash for `tick` (the caller computes it every
    /// `HASH_EVERY` ticks), compare it against the peer hashes already received, and let the
    /// next pump broadcast it.
    pub fn observe(&mut self, tick: u64, world: u64, beside: u64) {
        self.own_hashes.insert(tick, (world, beside));
        self.pending_hashes.push((tick, world, beside));
        if let Some(peers) = self.peer_hashes.get(&tick) {
            for (peer, (their_world, their_beside)) in peers {
                if *their_world != world || *their_beside != beside {
                    if self.divergence.is_none() {
                        self.divergence = Some(Desync {
                            tick,
                            expected: world,
                            actual: *their_world,
                            from: PeerId(*peer),
                        });
                    }
                    break;
                }
            }
        }
    }

    /// A peer's hash: compared against ours when we have one, kept for when ours arrives.
    fn observe_peer(
        &mut self,
        from: PeerId,
        tick: u64,
        world: u64,
        beside: u64,
        link: &mut dyn Link,
        _step: u64,
    ) {
        if let Some((my_world, my_beside)) = self.own_hashes.get(&tick) {
            if *my_world != world || *my_beside != beside {
                if self.divergence.is_none() {
                    self.divergence = Some(Desync {
                        tick,
                        expected: *my_world,
                        actual: world,
                        from,
                    });
                }
                let desync = Message::Desync {
                    epoch: self.epoch,
                    tick,
                    subsystem: 255,
                    expected: *my_world,
                    actual: world,
                };
                if let Ok(frame) = proto::encode_message(&desync) {
                    link.send(from, &frame);
                    self.sent += 1;
                }
                return;
            }
        }
        self.peer_hashes
            .entry(tick)
            .or_default()
            .insert(from.0, (world, beside));
    }

    /// The first desync this session saw, if any.
    pub fn desync(&self) -> Option<Desync> {
        self.divergence
    }

    /// The non-game messages received since the last call (chat, lobby setup, start).
    pub fn take_extras(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.extras)
            .into_iter()
            .map(|(_, message)| message)
            .collect()
    }

    /// The same messages with the peer each came from (the checkpoint transfer needs it).
    pub fn take_peer_extras(&mut self) -> Vec<(PeerId, Message)> {
        std::mem::take(&mut self.extras)
    }

    /// The session's counters: `(sent, received, refused, pending resends)`.
    pub fn stats(&self) -> (u64, u64, u64, usize) {
        (self.sent, self.received, self.refused, self.send.pending())
    }

    /// The decode errors of one datagram, for the caller that wants the reason (a refused
    /// input names itself, MP-01-13).
    pub fn decode_reason(bytes: &[u8]) -> Result<Message, DecodeError> {
        proto::decode(bytes)
    }
}

/// Whether `tick` is one the session hashes (`HASH_EVERY` cadence).
pub fn is_hash_tick(start_tick: u64, tick: u64) -> bool {
    tick.saturating_sub(start_tick).is_multiple_of(HASH_EVERY)
}

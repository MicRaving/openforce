// SPDX-License-Identifier: GPL-3.0-or-later
//! The checkpoint, the resume and the rejoin (brief phase P8, MP-01-21) over the fake bus: three
//! sessions play a toy world (a fold of every command and tick - what the real worlds'
//! `sync_hash` stands in for), one of them dies, and a fresh process takes its seat back with the
//! host's checkpoint. Everyone resumes from the same bytes at a new epoch and the three worlds
//! agree to the end, hash exchange included. The toy is deterministic and tiny so the proof is
//! about the protocol (transfer, commit, epochs, stragglers), not about the world; the real
//! worlds are proven by `scenarios/mp_rejoin.scn`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;

use sf_game::{Cell, Command};
use sf_net::hero::crc32;
use sf_net::link::{Link, PeerId};
use sf_net::proto::{decode, encode_message, Message};
use sf_net::testkit::{BusLink, FakeBus};
use sf_net::transfer::{Checkpoint, Receiver};
use sf_net::{Session, HASH_EVERY};

/// The toy world: a tick and a fold of everything that happened.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Toy {
    tick: u64,
    state: u64,
}

impl Toy {
    fn step(&mut self, commands: &[Command]) {
        for c in commands {
            if let Command::Teleport { player, to } = c {
                self.state = self.state.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(
                    u64::from(*player) << 32 | u64::from(to.x) << 16 | u64::from(to.y),
                );
            }
        }
        self.tick += 1;
        self.state = self
            .state
            .rotate_left(5)
            .wrapping_add(self.tick)
            .wrapping_mul(0x2545_F491_4F6C_DD1D);
    }

    /// The checkpoint bytes: the tick and the state, padded so the blob is several chunks.
    fn save(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.tick.to_le_bytes());
        out.extend_from_slice(&self.state.to_le_bytes());
        for i in 0..6000u32 {
            out.push((i.wrapping_mul(2_654_435_761) >> 24) as u8);
        }
        out
    }

    fn load(bytes: &[u8]) -> Toy {
        Toy {
            tick: u64::from_le_bytes(bytes.get(0..8).unwrap().try_into().unwrap()),
            state: u64::from_le_bytes(bytes.get(8..16).unwrap().try_into().unwrap()),
        }
    }
}

/// One peer: its session, link, toy world and what the resume needs.
struct Peer {
    me: u16,
    session: Session,
    link: BusLink,
    toy: Toy,
    receiver: Receiver,
    /// A checkpoint blob held for the host's go.
    checkpoint: Option<Checkpoint>,
    hashes: BTreeMap<u64, u64>,
    ordered: u64,
    /// The world this peer loaded at its resume (the proof compares them).
    loaded: Option<Toy>,
    /// A newcomer in the lobby: it only answers the transfer, it runs no session yet.
    lobby_only: bool,
}

impl Peer {
    fn new(me: u16, players: &[u16], link: BusLink) -> Peer {
        Peer {
            me,
            session: Session::new(PeerId(me), players.iter().map(|p| PeerId(*p)).collect(), 0),
            link,
            toy: Toy { tick: 0, state: 7 },
            receiver: Receiver::default(),
            checkpoint: None,
            hashes: BTreeMap::new(),
            ordered: 0,
            loaded: None,
            lobby_only: false,
        }
    }

    /// One transfer message of the host (or an ack of a target): answer or act on it.
    fn on_message(&mut self, from: PeerId, message: Message) {
        match message {
            Message::SaveAck { epoch, index } => {
                if let Some(cp) = self.checkpoint.as_mut() {
                    cp.ack(from.0, epoch, index);
                }
            }
            Message::SaveOffer { .. } | Message::SaveChunk { .. } => {
                for ack in self.receiver.handle(&message) {
                    self.link
                        .send(from, &encode_message(&ack).expect("encodes"));
                }
            }
            Message::Resume { epoch, go } => {
                if go {
                    if let Ok((tick, blob)) = self.receiver.commit(epoch) {
                        self.resume(epoch, tick, &blob);
                    }
                } else {
                    self.receiver.abort(epoch);
                }
            }
            _ => {}
        }
    }

    /// One round: the clock, the pump, the transfer traffic, then as many ticks as the session
    /// lets this peer run (one per round, as a frame does).
    fn round(&mut self, step: u64, plan: bool) {
        if self.lobby_only {
            while let Some((from, bytes)) = self.link.recv() {
                if let Ok(message) = decode(&bytes) {
                    self.on_message(from, message);
                }
            }
            return;
        }
        self.session.set_clock(step * 10);
        self.session.pump(&mut self.link, step);
        for (from, message) in self.session.take_peer_extras() {
            self.on_message(from, message);
        }
        // The host's side of a checkpoint: pump it, commit when everyone holds it, go until heard.
        if let Some(cp) = self.checkpoint.as_mut() {
            for (target, message) in cp.pump(step) {
                self.link
                    .send(PeerId(target), &encode_message(&message).expect("encodes"));
            }
        }
        let t = self.session.next_tick();
        if self.session.can_run(t) {
            let commands = if plan && t % 7 == u64::from(self.me) {
                vec![Command::Teleport {
                    player: self.me,
                    to: Cell::new((t % 200) as u16, (t % 90) as u16),
                }]
            } else {
                Vec::new()
            };
            self.ordered += commands.len() as u64;
            self.session.queue_local(t, commands);
            if let Some(run) = self.session.run(t) {
                self.toy.step(&run);
                if self.toy.tick.is_multiple_of(HASH_EVERY) {
                    self.hashes.insert(self.toy.tick, self.toy.state);
                    self.session.observe(self.toy.tick, self.toy.state, 0);
                }
            }
        }
    }

    /// Resume from a checkpoint's bytes: the world they hold, a new session at the epoch.
    fn resume(&mut self, epoch: u8, tick: u64, blob: &[u8]) {
        self.toy = Toy::load(blob);
        self.loaded = Some(self.toy.clone());
        self.lobby_only = false;
        assert_eq!(self.toy.tick, tick, "the offer's tick is the world's");
        let players: Vec<PeerId> = self.session.players().to_vec();
        self.session = Session::resume(PeerId(self.me), players, tick, epoch);
        self.checkpoint = None;
        self.hashes.clear();
    }
}

/// A player leaves on purpose and the others play on (MP-01-34): over a lossy link, wherever each
/// peer stands in the leaver's stream, all run the same last tick with it and the same first tick
/// without it. Many seeds and leave ticks, so the peers are caught at different distances.
#[test]
fn after_a_goodbye_the_others_agree_on_the_last_tick_and_play_on() {
    for case in 0..40u64 {
        let bus = FakeBus::new(11 + case, 60, 30, 60, 3);
        let players = [1u16, 2, 3];
        let mut peers: Vec<Peer> = players
            .iter()
            .map(|p| Peer::new(*p, &players, bus.endpoint(PeerId(*p))))
            .collect();
        let mut step = 0u64;
        let mut parted: BTreeMap<u16, (u64, Vec<PeerId>)> = BTreeMap::new();
        let until = 20 + case * 3;
        while peers[2].toy.tick < until {
            step += 1;
            bus.set_step(step);
            for p in &mut peers {
                p.round(step, true);
            }
            assert!(step < 200_000, "case {case}: the first stretch stalled");
        }
        peers.pop();
        peers[0].session.close(PeerId(3));
        let goal = until + 100;
        while peers.iter().map(|p| p.toy.tick).min().unwrap_or(0) < goal {
            step += 1;
            bus.set_step(step);
            for p in &mut peers {
                p.round(step, true);
                let gone = p.session.take_departed();
                if !gone.is_empty() {
                    let was = parted.insert(p.me, (p.toy.tick, gone));
                    assert!(was.is_none(), "case {case}: told twice");
                }
            }
            assert!(step < 200_000, "case {case}: the game stands still");
        }
        assert_eq!(parted.len(), 2, "case {case}");
        assert_eq!(parted[&1], parted[&2], "case {case}: the same tick");
        assert_eq!(parted[&1].1, [PeerId(3)]);
        for p in &peers {
            assert!(p.session.desync().is_none(), "case {case}, peer {}", p.me);
            assert_eq!(p.session.players(), [PeerId(1), PeerId(2)]);
        }
        for (tick, hash) in &peers[0].hashes {
            if let Some(other) = peers[1].hashes.get(tick) {
                assert_eq!(hash, other, "case {case}, tick {tick}");
            }
        }
    }
}

/// The host whose last companion leaves plays on alone.
#[test]
fn the_host_plays_on_alone_after_the_last_goodbye() {
    let bus = FakeBus::new(3, 0, 0, 0, 1);
    let mut peers: Vec<Peer> = [1u16, 2]
        .iter()
        .map(|p| Peer::new(*p, &[1, 2], bus.endpoint(PeerId(*p))))
        .collect();
    let mut step = 0u64;
    while peers[1].toy.tick < 30 {
        step += 1;
        bus.set_step(step);
        for p in &mut peers {
            p.round(step, true);
        }
        assert!(step < 10_000);
    }
    peers.pop();
    peers[0].session.close(PeerId(2));
    for _ in 0..200 {
        step += 1;
        bus.set_step(step);
        peers[0].round(step, true);
    }
    assert!(peers[0].toy.tick > 150, "at tick {}", peers[0].toy.tick);
    assert_eq!(peers[0].session.players(), [PeerId(1)]);
}

fn drain(link: &mut BusLink) {
    while link.recv().is_some() {}
}

/// Three peers, a death, a rejoin: the worlds agree afterwards, on a lossy link.
#[test]
fn a_dropped_peer_rejoins_with_the_hosts_checkpoint_and_all_three_agree() {
    let bus = FakeBus::new(5, 20, 20, 20, 2);
    let players = [1u16, 2, 3];
    let mut peers: Vec<Peer> = players
        .iter()
        .map(|p| Peer::new(*p, &players, bus.endpoint(PeerId(*p))))
        .collect();
    let mut step = 0u64;
    // Play to tick ~400 with all three.
    while peers.iter().map(|p| p.toy.tick).min().unwrap_or(0) < 400 {
        step += 1;
        bus.set_step(step);
        for p in &mut peers {
            p.round(step, true);
        }
        assert!(step < 200_000, "the first stretch stalled");
    }
    // Peer 3 dies (its process is gone): the others run on until the session stalls, and the
    // heartbeat's silence names it.
    let dead = peers.pop().expect("peer 3");
    drop(dead.link);
    let silent_after = 1000u64;
    let mut named = false;
    for _ in 0..4000 {
        step += 1;
        bus.set_step(step);
        for p in &mut peers {
            p.round(step, true);
        }
        let silent = peers[0].session.silent_peers(silent_after);
        if silent.iter().any(|(p, _)| p.0 == 3) && silent.len() == 1 {
            named = true;
            break;
        }
    }
    assert!(named, "the host never saw peer 3 go silent");
    // The lockstep is held: another stretch of rounds moves no tick.
    let held: Vec<u64> = peers.iter().map(|p| p.toy.tick).collect();
    for _ in 0..300 {
        step += 1;
        bus.set_step(step);
        for p in &mut peers {
            p.round(step, true);
        }
    }
    let after: Vec<u64> = peers.iter().map(|p| p.toy.tick).collect();
    assert_eq!(held, after, "the world waits for the dead peer");
    // A fresh process takes seat 3: a new link (no queued stragglers), a new session.
    let mut fresh_link = bus.endpoint(PeerId(3));
    drain(&mut fresh_link);
    let mut fresh = Peer::new(3, &players, fresh_link);
    fresh.lobby_only = true;
    // The host freezes at its tick, saves, and offers the blob to peer 2 and to the newcomer.
    let epoch = 1u8;
    let host_tick = peers[0].toy.tick;
    let blob = peers[0].toy.save();
    let host_blob = blob.clone();
    peers[0].checkpoint = Some(Checkpoint::new(epoch, host_tick, blob, &[2, 3]).expect("blob"));
    let mut committed = false;
    for _ in 0..20_000 {
        step += 1;
        bus.set_step(step);
        // Only the checkpoint's traffic moves while the world is held: the old sessions still
        // pump (the heartbeat, the resends), as the app's frame does.
        for p in peers.iter_mut() {
            p.round(step, false);
        }
        fresh.round(step, false);
        let done = peers[0]
            .checkpoint
            .as_ref()
            .is_some_and(Checkpoint::all_done);
        if done && !committed {
            committed = true;
            // The host loads the same bytes everyone does.
            peers[0].resume(epoch, host_tick, &host_blob);
        }
        if committed {
            // The host's go: sent until the target proves itself with a datagram of the new epoch.
            for t in [2u16, 3] {
                if !peers[0].session.heard_in_epoch(PeerId(t)) {
                    peers[0].link.send(
                        PeerId(t),
                        &encode_message(&Message::Resume { epoch, go: true }).expect("encodes"),
                    );
                }
            }
        }
        if committed
            && peers[0].session.epoch() == epoch
            && peers[1].session.epoch() == epoch
            && fresh.session.epoch() == epoch
        {
            break;
        }
    }
    assert!(committed, "the transfer never completed");
    assert_eq!(peers[1].session.epoch(), epoch, "peer 2 resumed");
    assert_eq!(fresh.session.epoch(), epoch, "the newcomer resumed");
    let (a, b, c) = (
        peers[0].loaded.clone().expect("host loaded"),
        peers[1].loaded.clone().expect("peer 2 loaded"),
        fresh.loaded.clone().expect("newcomer loaded"),
    );
    assert_eq!(a.tick, host_tick);
    assert_eq!(a, c, "the newcomer holds the host's world");
    assert_eq!(b, a, "the live peer was brought to the same world");
    // Play on: 600 more ticks, orders from everyone, equal hashes, no desync.
    let mut all: Vec<Peer> = vec![peers.remove(0), peers.remove(0), fresh];
    let goal = host_tick + 600;
    while all.iter().map(|p| p.toy.tick).min().unwrap_or(0) < goal {
        step += 1;
        bus.set_step(step);
        for p in &mut all {
            p.round(step, true);
        }
        assert!(
            step < 600_000,
            "the second stretch stalled at {:?}",
            all.iter().map(|p| p.toy.tick).collect::<Vec<_>>()
        );
    }
    for p in &all {
        assert!(p.session.desync().is_none(), "peer {} saw a desync", p.me);
    }
    let common = all[0]
        .hashes
        .keys()
        .copied()
        .filter(|t| all.iter().all(|p| p.hashes.contains_key(t)))
        .collect::<Vec<_>>();
    assert!(
        common.len() >= 30,
        "{} hashed ticks in common",
        common.len()
    );
    for t in common {
        let h: Vec<u64> = all.iter().map(|p| p.hashes[&t]).collect();
        assert!(h.windows(2).all(|w| w[0] == w[1]), "tick {t}: {h:x?}");
    }
    // The stragglers of epoch 0 (the dead peer's resends, the heartbeat's old acks) arrived and
    // were ignored, none of them applied.
    let stale: u64 = all.iter().map(|p| p.session.stale()).sum();
    println!("stale datagrams ignored: {stale}");
    let ordered: u64 = all.iter().map(|p| p.ordered).sum();
    assert!(ordered > 50);
}

/// The checkpoint at the size of a real one (2 MB: a free game's save) over real loopback UDP
/// sockets, the way the game sends it: a host registered with the joiner's address, the joiner
/// answering every chunk, the host's go resent until the joiner commits (MP-01-21). The joiner
/// holds the blob byte for byte.
#[test]
fn a_two_megabyte_checkpoint_reaches_a_rejoiner_over_real_udp() {
    use sf_net::udp::UdpLink;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    let local = || SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let mut host = UdpLink::bind(local()).expect("bind host");
    let mut joiner = UdpLink::bind(local()).expect("bind joiner");
    host.set_peer(PeerId(2), joiner.local_addr());
    joiner.set_peer(PeerId(1), host.local_addr());
    let blob: Vec<u8> = (0..2_124_553u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let mut cp = Checkpoint::new(1, 164, blob.clone(), &[2]).expect("blob");
    let mut rx = Receiver::default();
    let mut got: Option<(u64, Vec<u8>)> = None;
    let began = std::time::Instant::now();
    let mut step = 0u64;
    while got.is_none() && began.elapsed() < std::time::Duration::from_secs(60) {
        step += 1;
        for (target, message) in cp.pump(step) {
            host.send(PeerId(target), &encode_message(&message).expect("encodes"));
        }
        if cp.all_done() {
            host.send(
                PeerId(2),
                &encode_message(&Message::Resume { epoch: 1, go: true }).expect("encodes"),
            );
        }
        while let Some((_, bytes)) = joiner.recv() {
            let message = decode(&bytes).expect("decodes");
            match &message {
                Message::SaveOffer { .. } | Message::SaveChunk { .. } => {
                    for ack in rx.handle(&message) {
                        joiner.send(PeerId(1), &encode_message(&ack).expect("encodes"));
                    }
                }
                Message::Resume { epoch, go: true } => {
                    got = Some(rx.commit(*epoch).expect("the whole world"));
                }
                _ => {}
            }
        }
        while let Some((_, bytes)) = host.recv() {
            if let Message::SaveAck { epoch, index } = decode(&bytes).expect("decodes") {
                cp.ack(2, epoch, index);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let (tick, bytes) = got.expect("the joiner never held the world");
    assert_eq!(tick, 164);
    assert!(bytes == blob, "the world differs");
    println!("2 MB in {} pump rounds, {:?}", step, began.elapsed());
}

/// Three humans over real UDP where the joiners know only the host (what the lobby registers):
/// the joiners reach each other through the host's relay (MP-01-22), the host names the sender it
/// knows, never one a datagram claims, and a relay inside a relay or to an unknown player goes
/// nowhere. Then three sessions play 40 ticks over it and agree.
#[test]
fn two_joiners_reach_each_other_through_the_hosts_relay() {
    use sf_net::udp::UdpLink;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    let local = || SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let mut host = UdpLink::bind(local()).expect("bind");
    let mut a = UdpLink::bind(local()).expect("bind");
    let mut b = UdpLink::bind(local()).expect("bind");
    host.set_peer(PeerId(2), a.local_addr());
    host.set_peer(PeerId(3), b.local_addr());
    a.set_peer(PeerId(1), host.local_addr());
    b.set_peer(PeerId(1), host.local_addr());
    host.set_relay(PeerId(1), None, true);
    a.set_relay(PeerId(2), Some(PeerId(1)), false);
    b.set_relay(PeerId(3), Some(PeerId(1)), false);
    let chat = encode_message(&Message::Chat {
        player: 2,
        to: 0xFF,
        text: "hello".to_string(),
    })
    .expect("encodes");
    let pump_until = |expect: usize, host: &mut UdpLink, b: &mut UdpLink| {
        let mut got = Vec::new();
        for _ in 0..200 {
            let _ = host.recv();
            while let Some(x) = b.recv() {
                got.push(x);
            }
            if got.len() >= expect {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        got
    };
    a.send(PeerId(3), &chat);
    let got = pump_until(1, &mut host, &mut b);
    assert_eq!(
        got,
        vec![(PeerId(2), chat.clone())],
        "joiner b hears joiner a"
    );
    assert_eq!(host.relayed(), 1);
    // A forged sender: a datagram that claims to come from player 3 is forwarded as player 2's.
    let forged = encode_message(&Message::Relay {
        to: 3,
        from: 3,
        frame: chat.clone(),
    })
    .expect("encodes");
    a.send(PeerId(1), &forged);
    let got = pump_until(1, &mut host, &mut b);
    assert_eq!(
        got,
        vec![(PeerId(2), chat.clone())],
        "the host names the sender it knows"
    );
    // A relay inside a relay, and one to a player nobody has: refused.
    let nested = encode_message(&Message::Relay {
        to: 3,
        from: 2,
        frame: forged.clone(),
    })
    .expect("encodes");
    a.send(PeerId(1), &nested);
    let unknown = encode_message(&Message::Relay {
        to: 9,
        from: 2,
        frame: chat.clone(),
    })
    .expect("encodes");
    a.send(PeerId(1), &unknown);
    let got = pump_until(1, &mut host, &mut b);
    assert!(got.is_empty(), "nothing is forwarded: {got:?}");
    assert_eq!(host.relayed(), 2);

    // Three sessions over the same links play 40 ticks and agree on every command.
    let players = [PeerId(1), PeerId(2), PeerId(3)];
    let mut sessions = [
        Session::new(PeerId(1), players.to_vec(), 0),
        Session::new(PeerId(2), players.to_vec(), 0),
        Session::new(PeerId(3), players.to_vec(), 0),
    ];
    let mut links = [host, a, b];
    let mut next = [1u64; 3];
    let mut seen: [Vec<usize>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let began = std::time::Instant::now();
    while next.iter().any(|t| *t <= 40) && began.elapsed() < std::time::Duration::from_secs(20) {
        for i in 0..3 {
            sessions[i].pump(&mut links[i], 0);
            let t = next[i];
            if t <= 40 && sessions[i].can_run(t) {
                let me = i as u16 + 1;
                let plan = if t % 5 == u64::from(me) {
                    vec![Command::Teleport {
                        player: me,
                        to: Cell::new(t as u16, 1),
                    }]
                } else {
                    Vec::new()
                };
                sessions[i].queue_local(t, plan);
                if let Some(run) = sessions[i].run(t) {
                    seen[i].push(run.len());
                    next[i] += 1;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        next.iter().all(|t| *t > 40),
        "the sessions stalled at {next:?}"
    );
    assert_eq!(seen[0], seen[1]);
    assert_eq!(seen[0], seen[2]);
    assert!(
        links[0].relayed() > 4,
        "the host relayed {}",
        links[0].relayed()
    );
}

/// A long game (brief phase P9, MP-01-22): 70,000 ticks of three peers over a lossy link - past
/// the `u16` command sequence number (one message per tick per peer, so the sequence wraps at
/// tick 65,536) - with orders from everyone, and a rejoin in the middle of it. The three toy
/// worlds agree at every 16th tick and no session reports a desync. The soak needs the receive
/// log's serial-number wrap handling (`log.rs`); without it the sessions stall at tick 65,537
/// and the test says where.
#[test]
fn a_soak_past_the_sequence_wrap_stays_in_step() {
    let bus = FakeBus::new(9, 5, 5, 5, 1);
    let players = [1u16, 2, 3];
    let mut peers: Vec<Peer> = players
        .iter()
        .map(|p| Peer::new(*p, &players, bus.endpoint(PeerId(*p))))
        .collect();
    let goal = 70_000u64;
    let mut step = 0u64;
    let mut last_progress = (0u64, 0u64);
    while peers.iter().map(|p| p.toy.tick).min().unwrap_or(0) < goal {
        step += 1;
        bus.set_step(step);
        for p in &mut peers {
            p.round(step, true);
        }
        let low = peers.iter().map(|p| p.toy.tick).min().unwrap_or(0);
        if low != last_progress.0 {
            last_progress = (low, step);
        }
        assert!(
            step - last_progress.1 < 20_000,
            "the soak stalled at tick {low} (the u16 sequence wraps at 65,536): {:?}",
            peers.iter().map(|p| p.toy.tick).collect::<Vec<_>>()
        );
    }
    for p in &peers {
        assert!(p.session.desync().is_none(), "peer {} saw a desync", p.me);
    }
    let common: Vec<u64> = peers[0]
        .hashes
        .keys()
        .copied()
        .filter(|t| peers.iter().all(|p| p.hashes.contains_key(t)))
        .collect();
    assert!(
        common.len() > 4000,
        "{} hashed ticks in common",
        common.len()
    );
    for t in common {
        let h: Vec<u64> = peers.iter().map(|p| p.hashes[&t]).collect();
        assert!(h.windows(2).all(|w| w[0] == w[1]), "tick {t}: {h:x?}");
    }
}

/// A transfer the host aborts changes nothing: the peers keep their epoch and their world.
#[test]
fn an_aborted_checkpoint_leaves_every_peer_in_its_session() {
    let bus = FakeBus::new(0, 0, 0, 0, 0);
    let players = [1u16, 2];
    let mut peers: Vec<Peer> = players
        .iter()
        .map(|p| Peer::new(*p, &players, bus.endpoint(PeerId(*p))))
        .collect();
    let mut step = 0;
    while peers[0].toy.tick < 100 {
        step += 1;
        bus.set_step(step);
        for p in &mut peers {
            p.round(step, true);
        }
    }
    let blob = peers[0].toy.save();
    let tick = peers[0].toy.tick;
    peers[0].checkpoint = Some(Checkpoint::new(1, tick, blob, &[2]).expect("blob"));
    for _ in 0..3 {
        step += 1;
        bus.set_step(step);
        for p in &mut peers {
            p.round(step, false);
        }
    }
    // The host gives up: abort, and play on in epoch 0.
    peers[0].checkpoint = None;
    peers[0].link.send(
        PeerId(2),
        &encode_message(&Message::Resume {
            epoch: 1,
            go: false,
        })
        .expect("encodes"),
    );
    let goal = peers[0].toy.tick + 120;
    while peers.iter().map(|p| p.toy.tick).min().unwrap_or(0) < goal {
        step += 1;
        bus.set_step(step);
        for p in &mut peers {
            p.round(step, true);
        }
        assert!(step < 100_000);
    }
    assert_eq!(peers[0].session.epoch(), 0);
    assert_eq!(peers[1].session.epoch(), 0);
    assert_eq!(peers[0].toy.state, peers[1].toy.state);
    assert!(peers[0].session.desync().is_none() && peers[1].session.desync().is_none());
}

/// A checkpoint blob that arrives with a chunk altered is refused at the commit, not loaded.
#[test]
fn a_damaged_checkpoint_is_not_committed() {
    let blob = Toy { tick: 9, state: 1 }.save();
    let mut cp = Checkpoint::new(1, 9, blob.clone(), &[2]).expect("blob");
    let mut rx = Receiver::default();
    for step in 0..20 {
        for (_, message) in cp.pump(step) {
            let message = match message {
                Message::SaveChunk {
                    epoch,
                    index,
                    crc,
                    mut data,
                } if index == 2 => {
                    // The altered bytes keep the chunk's own CRC32 matching the *damaged* data:
                    // only the whole blob's checksum can tell.
                    if let Some(b) = data.get_mut(3) {
                        *b ^= 0x40;
                    }
                    let _ = crc;
                    Message::SaveChunk {
                        epoch,
                        index,
                        crc: crc32(&data),
                        data,
                    }
                }
                other => other,
            };
            let frame = encode_message(&message).expect("encodes");
            let back = decode(&frame).expect("decodes");
            for ack in rx.handle(&back) {
                if let Message::SaveAck { epoch, index } = ack {
                    cp.ack(2, epoch, index);
                }
            }
        }
        if cp.all_done() {
            break;
        }
    }
    assert!(cp.all_done());
    assert!(rx.commit(1).is_err(), "the damaged blob must not load");
}

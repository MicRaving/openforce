// SPDX-License-Identifier: GPL-3.0-or-later
//! `mp.run` — the multiplayer harness (brief phase P1, assessment L7): N lockstep peers in one
//! process, each its own `World` + `Skirmish` built from the same map, seed and seat table,
//! exchanging their seat's commands over a fake link with a seeded chaos shim (loss,
//! duplication, reorder, latency). The report compares `World::sync_report()` (MP-01) every 16
//! ticks plus the beside-the-world AI digest, and names the first divergence and its subsystems.
//!
//! The rules the harness exercises are the ones the session (sf-net, phase P2) implements for
//! real: commands are stamped `(tick, player, seq)` with the tick `INPUT_DELAY` ahead, applied
//! at the start of their tick; a peer may not run tick T until every player's stream has passed
//! T; a peer runs at most `WINDOW` ticks ahead of the slowest peer's receipts; every `Cmd` is
//! resent until acked and deduped by `(player, seq)` on arrival. In this phase the messages are
//! typed values in memory; sf-net gives them their byte datagrams and its `Link` trait.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sf_ai::{Difficulty, SeatSetup, Skirmish};
use sf_core::error::{Error, ErrorKind, R};
use sf_game::figure::figure_flags;
use sf_game::orders::CastTarget;
use sf_game::rts::ProductionItem;
use sf_game::sync::SyncHasher;
use sf_game::{Cell, Command, GridPlanner, World};

use crate::skirmish::{seats_of, Kit};

/// The input delay: a command planned at tick T is applied at tick T + 2 (assessment C.3).
pub const INPUT_DELAY: u64 = 2;
/// The tick window: a peer runs at most this far ahead of the slowest peer's receipts (C.3).
pub const WINDOW: u64 = 4;
/// The hash cadence: one `sync_report` comparison every 16 ticks (`Net.SyncCheckSteps`).
pub const HASH_EVERY: u64 = 16;

fn fail(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(message.into())
}

// ---------------------------------------------------------------- the chaos shim

/// The harness's own xorshift64*: it decides only what the fake link does to a packet, never
/// anything in the simulation (the worlds' one stream is the world's `GameRng`, seeded once).
struct Chaos {
    state: u64,
}

impl Chaos {
    fn new(seed: u64) -> Self {
        Chaos {
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).max(1),
        }
    }

    fn next(&mut self) -> u64 {
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        self.state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A value in `0..bound` (`0` when the bound is 0).
    fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            0
        } else {
            self.next() % bound
        }
    }

    /// True `permille` times in 1000.
    fn permille(&mut self, permille: u32) -> bool {
        self.below(1000) < u64::from(permille)
    }
}

// ---------------------------------------------------------------- the fake link

/// One message on the wire. In P1 the commands travel as typed values; sf-net's datagrams
/// (phase P2) put the same fields into `u8 kind, u16 len_le, payload` bytes.
#[derive(Clone, Debug, PartialEq)]
enum Wire {
    /// One player's commands for one tick, in stream order (possibly none): resent until
    /// every peer has acked it.
    Cmd {
        tick: u64,
        player: u16,
        seq: u16,
        commands: Vec<Command>,
    },
    /// A receiver's contiguous progress on a player's stream.
    Ack { player: u16, seq: u16 },
}

/// The fake link every peer broadcasts on: a seeded chaos shim over an in-flight list. Loss
/// drops a packet (the sender resends until acked); duplication delivers it twice (the
/// receiver dedupes by `(player, seq)`); reorder swaps two in-flight packets; latency holds a
/// packet for 0..=`latency_rounds` extra rounds. A peer's packet to itself is loopback: never
/// chaos'd, delivered in the next round's drain.
struct FakeLink {
    inflight: Vec<(u64, u16, Wire)>,
    chaos: Chaos,
    loss_permille: u32,
    duplicate_permille: u32,
    reorder_permille: u32,
    latency_rounds: u64,
    sent: u64,
    dropped: u64,
    duplicated: u64,
    reordered: u64,
    delivered: u64,
}

impl FakeLink {
    fn new(seed: u64, loss: u32, duplicate: u32, reorder: u32, latency: u64) -> Self {
        FakeLink {
            inflight: Vec::new(),
            chaos: Chaos::new(seed),
            loss_permille: loss,
            duplicate_permille: duplicate,
            reorder_permille: reorder,
            latency_rounds: latency,
            sent: 0,
            dropped: 0,
            duplicated: 0,
            reordered: 0,
            delivered: 0,
        }
    }

    /// Hand a packet to the shim: it may drop, duplicate, delay or swap it.
    fn send(&mut self, round: u64, to: u16, from: u16, msg: Wire) {
        self.sent += 1;
        if to != from && self.chaos.permille(self.loss_permille) {
            self.dropped += 1;
            return;
        }
        let due = round
            + if to != from && self.latency_rounds > 0 {
                self.chaos.below(self.latency_rounds + 1)
            } else {
                0
            };
        self.inflight.push((due, to, msg.clone()));
        if to != from && self.chaos.permille(self.duplicate_permille) {
            self.duplicated += 1;
            self.inflight.push((due, to, msg));
        }
        if self.inflight.len() >= 2 && self.chaos.permille(self.reorder_permille) {
            let last = self.inflight.len() - 1;
            self.inflight.swap(last, last - 1);
            self.reordered += 1;
        }
    }

    /// The packets due this round, in flight order (the shim's reorder decides it).
    fn drain(&mut self, round: u64) -> Vec<(u16, Wire)> {
        let mut due = Vec::new();
        let mut keep = Vec::new();
        for packet in self.inflight.drain(..) {
            if packet.0 <= round {
                self.delivered += 1;
                due.push((packet.1, packet.2));
            } else {
                keep.push(packet);
            }
        }
        self.inflight = keep;
        due
    }
}

// ---------------------------------------------------------------- the receiver's inbox

/// What a peer holds of the other players' command streams: dedupe by `(player, seq)`,
/// contiguity per player, stamps monotone per player. `take_for` drains one tick's commands
/// in `(player, seq)` order — the arrival order every peer computes the same way.
#[derive(Default)]
struct Inbox {
    /// Highest seq whose whole prefix (from stream start) has been received, per player.
    have: BTreeMap<u16, u16>,
    /// Highest stamp seen in that contiguous prefix, per player.
    top_tick: BTreeMap<u16, u64>,
    /// Highest seq applied, per player.
    applied: BTreeMap<u16, u16>,
    /// Received in order, not yet applied messages, per player (contiguous from applied+1).
    held: BTreeMap<u16, BTreeMap<u16, (u64, Vec<Command>)>>,
    /// Received beyond a gap, per player: they wait for the missing predecessors.
    ahead: BTreeMap<u16, BTreeMap<u16, (u64, Vec<Command>)>>,
}

impl Inbox {
    /// Offer a message; `false` when it is a duplicate (nothing new to record).
    fn offer(&mut self, player: u16, seq: u16, tick: u64, commands: Vec<Command>) -> bool {
        let have = self.have.get(&player).copied().unwrap_or(0);
        if seq <= have {
            return false;
        }
        if seq == have.wrapping_add(1) {
            // In order: into the held map, then promote whatever the gaps held back.
            self.held
                .entry(player)
                .or_default()
                .insert(seq, (tick, commands));
            let top = self.top_tick.entry(player).or_insert(0);
            if tick > *top {
                *top = tick;
            }
            self.have.insert(player, seq);
            let mut next = seq;
            while let Some((stamp, _)) = self
                .ahead
                .get(&player)
                .and_then(|m| m.get(&next.wrapping_add(1)))
            {
                let stamp = *stamp;
                next = next.wrapping_add(1);
                if let Some(item) = self.ahead.get_mut(&player).and_then(|m| m.remove(&next)) {
                    self.held.entry(player).or_default().insert(next, item);
                }
                let top = self.top_tick.entry(player).or_insert(0);
                if stamp > *top {
                    *top = stamp;
                }
                self.have.insert(player, next);
            }
        } else {
            // Beyond the gap: hold back until the predecessors arrive.
            self.ahead
                .entry(player)
                .or_default()
                .insert(seq, (tick, commands));
        }
        true
    }

    /// Whether every player's stream has passed `tick` (their contiguous prefix saw a stamp
    /// `>= tick`): the peer may then run `tick`.
    fn complete(&self, players: &[u16], tick: u64) -> bool {
        players
            .iter()
            .all(|p| self.top_tick.get(p).is_some_and(|top| *top >= tick))
    }

    /// Drain the commands of `tick` (and anything older that slipped through) in `(player,
    /// seq)` order, removing them from the held maps.
    fn take_for(&mut self, tick: u64) -> Vec<Command> {
        let mut out = Vec::new();
        let players: Vec<u16> = self.held.keys().copied().collect();
        for player in players {
            let mut consumed = self.applied.get(&player).copied().unwrap_or(0);
            if let Some(map) = self.held.get_mut(&player) {
                let seqs: Vec<u16> = map
                    .iter()
                    .filter(|(_, (t, _))| *t <= tick)
                    .map(|(s, _)| *s)
                    .collect();
                for seq in seqs {
                    if let Some((_, commands)) = map.remove(&seq) {
                        out.extend(commands);
                    }
                    consumed = seq;
                }
            }
            self.applied.insert(player, consumed);
        }
        out
    }
}

// ---------------------------------------------------------------- the sender's log

/// The peer's broadcast log: every message keeps its seq and is resent, each round, to every
/// peer that has not acked it yet; acked by all, it is retired.
#[derive(Default)]
struct Outbox {
    next_seq: u16,
    unacked: BTreeMap<u16, (u64, Vec<Command>, BTreeSet<u16>)>,
}

impl Outbox {
    /// Record one broadcast and return its `(seq, tick, commands)`.
    fn push(
        &mut self,
        tick: u64,
        commands: Vec<Command>,
        peers: &[u16],
    ) -> (u16, u64, Vec<Command>) {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.unacked.insert(
            seq,
            (tick, commands.clone(), peers.iter().copied().collect()),
        );
        (seq, tick, commands)
    }

    /// Record a peer's ack; a message everyone acked leaves the log.
    fn ack(&mut self, from: u16, seq: u16) {
        if let Some((_, _, waiting)) = self.unacked.get_mut(&seq) {
            waiting.remove(&from);
        }
        let retired: Vec<u16> = self
            .unacked
            .iter()
            .filter(|(_, (_, _, waiting))| waiting.is_empty())
            .map(|(seq, _)| *seq)
            .collect();
        for seq in retired {
            self.unacked.remove(&seq);
        }
    }

    /// The resends this round owes: one per unacked message per peer still waiting for it.
    fn resends(&self) -> Vec<(u16, u64, Vec<Command>, u16)> {
        let mut out = Vec::new();
        for (seq, (tick, commands, waiting)) in &self.unacked {
            for peer in waiting {
                out.push((*seq, *tick, commands.clone(), *peer));
            }
        }
        out
    }

    fn len(&self) -> usize {
        self.unacked.len()
    }
}

// ---------------------------------------------------------------- a peer

/// One lockstep peer: the whole simulation (world + computer players) for the session, plus
/// its own broadcast log and inbox. `player` is the owner of the seat this peer plays
/// (owners 1..n to the open seats in seat order; the computer seats follow).
struct Peer {
    player: u16,
    world: World,
    ai: Skirmish,
    avatar: u16,
    home: Cell,
    monument: Option<u16>,
    /// The next tick this peer wants to run (starts at 1).
    next: u64,
    inbox: Inbox,
    outbox: Outbox,
    /// `(world report, beside-the-world AI digest)` per hashed tick.
    samples: BTreeMap<u64, (sf_game::sync::SyncReport, u64)>,
}

/// A cell on a fixed ring of 12 offsets around `centre` (index `k` picks one): a plan's walk
/// targets, deterministic and map-independent.
fn ring_cell(centre: Cell, k: u64) -> Cell {
    const RING: [(i32, i32); 12] = [
        (5, 0),
        (4, 3),
        (3, 4),
        (0, 5),
        (-3, 4),
        (-4, 3),
        (-5, 0),
        (-4, -3),
        (-3, -4),
        (0, -5),
        (3, -4),
        (4, -3),
    ];
    let (dx, dy) = RING.get((k % 12) as usize).copied().unwrap_or((0, 0));
    shift_cell(centre, dx, dy)
}

/// A cell offset by `(dx, dy)`, clamped into the positive quadrant.
fn shift_cell(centre: Cell, dx: i32, dy: i32) -> Cell {
    let x = (i32::from(centre.x) + dx).max(1);
    let y = (i32::from(centre.y) + dy).max(1);
    Cell::new(
        u16::try_from(x).unwrap_or(u16::MAX),
        u16::try_from(y).unwrap_or(u16::MAX),
    )
}

impl Peer {
    /// The commands this player's plan produces for `tick`, read from this peer's own world
    /// (the owner decides; every other peer only applies what arrives). The families are the
    /// scenario vocabulary's: `order` (walk, group walk, stop), `loot`, `cast`, `rts` (claim,
    /// rally, production). Called once per tick the peer runs, before the tick.
    fn plan(&self, tick: u64) -> Vec<Command> {
        let owner = self.player;
        let mut out = Vec::new();
        const CLAIM: u64 = 150;
        // rts: claim the nearest monument, then a rally point and a worker into its queue.
        if tick == CLAIM {
            if let Some(m) = self.monument {
                out.push(Command::ClaimMonument {
                    player: owner,
                    object: m,
                });
            }
        }
        if tick == CLAIM + 10 {
            if let Some(m) = self.monument {
                out.push(Command::SetRallyPoint {
                    player: owner,
                    monument: m,
                    cell: ring_cell(self.home, 3),
                });
            }
        }
        if tick == CLAIM + 20 {
            if let Some(m) = self.monument {
                out.push(Command::QueueProduction {
                    player: owner,
                    monument: m,
                    item: ProductionItem::Worker,
                });
            }
        }
        let avatar = self.world.avatar_of(owner).unwrap_or(self.avatar);
        let avatar_live = self
            .world
            .figure(avatar)
            .is_some_and(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD));
        if avatar_live {
            // order: the avatar walks a ring around its home.
            if tick > 0 && tick % 400 == 40 {
                out.push(Command::Walk {
                    figure: avatar,
                    to: ring_cell(self.home, 4 + (tick / 400) % 9),
                    run: tick % 800 == 40,
                });
            }
            // order: stop, so the order-cancel path runs too.
            if tick % 1000 == 500 {
                out.push(Command::Stop { figure: avatar });
            }
            // cast: the first spell of the book at a ground cell by the avatar.
            if tick % 300 == 100 {
                if let Some(spell) = self.first_spell(owner) {
                    let at = shift_cell(
                        self.world
                            .figure(avatar)
                            .map(|f| f.cell)
                            .unwrap_or(self.home),
                        ((tick / 300) % 5) as i32 - 2,
                        ((tick / 300) % 3) as i32 - 1,
                    );
                    out.push(Command::Cast {
                        caster: avatar,
                        spell,
                        target: CastTarget::Ground(at),
                        queued: false,
                    });
                }
            }
            // loot: a lootable corpse near the avatar is looted.
            if tick % 350 == 200 {
                if let Some(corpse) = self.nearest_lootable_corpse(avatar) {
                    out.push(Command::Loot {
                        figure: avatar,
                        corpse,
                    });
                }
            }
            // order: a group walk of the seat's own figures (the group spread path).
            if tick % 550 == 250 {
                let group: Vec<u16> = self
                    .world
                    .figures()
                    .filter(|(_, f)| {
                        !f.is_free()
                            && f.owner == owner
                            && !f.has_flag(figure_flags::DEAD)
                            && f.job.task != sf_game::figure::KIND_PET
                    })
                    .take(6)
                    .map(|(slot, _)| slot)
                    .collect();
                if group.len() > 1 {
                    out.push(Command::GroupWalk {
                        group,
                        to: ring_cell(self.home, 6 + (tick / 550) % 7),
                        run: false,
                    });
                }
            }
        }
        out
    }

    /// The first spell item of the player's book, mapped to its spell id.
    fn first_spell(&self, owner: u16) -> Option<u16> {
        let item = self.world.known_spell_items(owner).into_iter().next()?;
        self.world.handlers.spells.spell_of_item(item)
    }

    /// The nearest dead figure holding loot, within 20 cells of `figure`.
    fn nearest_lootable_corpse(&self, figure: u16) -> Option<u16> {
        let at = self.world.figure(figure)?.cell;
        let (distance, slot) = self
            .world
            .figures()
            .filter(|(_, f)| {
                !f.is_free() && f.has_flag(figure_flags::DEAD) && f.has_flag(figure_flags::HAS_LOOT)
            })
            .map(|(slot, f)| {
                (
                    u32::from(sf_game::buildings::engine_distance(at, f.cell)),
                    slot,
                )
            })
            .min()?;
        if distance > 20 {
            return None;
        }
        Some(slot)
    }

    /// The digest of the state beside the world (the computer seats), exactly
    /// `sf-scriptapi/tests/mp_sync.rs::beside`: the AI's own tables are not world state
    /// (MP-01-04) but must agree across peers all the same. Reported as subsystem `ai`.
    fn beside(&self) -> u64 {
        let mut h = SyncHasher::new();
        for seat in &self.ai.seats {
            h.debug(&(
                &seat.setup,
                &seat.brain,
                &seat.memory,
                &seat.sight,
                &seat.stats,
            ));
        }
        h.finish()
    }

    /// One tick of the simulation: the tick's commands at its start, then the core (the
    /// computer players' pass and the world's step) — the order `play/tick.rs` runs them.
    fn run_tick(&mut self, commands: Vec<Command>) {
        for command in commands {
            let _ = command.apply(&mut self.world);
        }
        self.ai.before_tick(&mut self.world);
        self.world.step(&mut GridPlanner);
    }

    fn record_sample(&mut self) {
        if self.world.tick.is_multiple_of(HASH_EVERY) {
            let report = self.world.sync_report();
            let beside = self.beside();
            self.samples.insert(self.world.tick, (report, beside));
        }
    }
}

// ---------------------------------------------------------------- the run

/// One harness run's fixed inputs.
pub struct MpSpec {
    pub map: PathBuf,
    /// How many seats are played by peers (the session's human seats, owners 1..n in seat
    /// order). The map seats after them are computer seats.
    pub humans: usize,
    pub seed: u64,
    pub ticks: u64,
    /// The chaos shim, in permille: loss, duplication, reorder, and the latency bound in
    /// rounds (0..=latency extra rounds per packet).
    pub chaos: (u32, u32, u32, u64),
    /// The computer seats' difficulty.
    pub difficulty: Difficulty,
    /// The negative control: the last peer's AI parameters differ by one ULP in one float
    /// (`retreat_ratio`), emulating a second build, so a clean run must be reported diverged.
    /// A one-process harness cannot run two builds side by side; the tilt is that control's
    /// per-peer equivalent, and the report names `ai` when it is caught.
    pub tilt: bool,
    /// When set, a divergence makes the run fail (the negative control's red exit).
    pub expect_clean: bool,
}

/// Build the peers and play the run; the JSON report names the first divergence.
pub fn play(kit: &Kit, spec: &MpSpec) -> R<Value> {
    let result = play_inner(kit, spec)?;
    let mut report = json!({
        "map": spec.map.display().to_string(),
        "humans": spec.humans,
        "seed": spec.seed,
        "ticks": spec.ticks,
        "input_delay": INPUT_DELAY,
        "window": WINDOW,
        "hash_every": HASH_EVERY,
        "chaos": {
            "loss_permille": spec.chaos.0,
            "duplicate_permille": spec.chaos.1,
            "reorder_permille": spec.chaos.2,
            "latency_rounds": spec.chaos.3,
        },
        "link": {
            "sent": result.link.0, "delivered": result.link.1, "dropped": result.link.2,
            "duplicated": result.link.3, "reordered": result.link.4,
        },
        "samples": result.samples,
        "resends_peak": result.resends_peak,
        "tilt": spec.tilt,
        "peers": result.per_peer.iter().map(|(p, t)| json!({"player": p, "tick": t})).collect::<Vec<_>>(),
        "diverged": result.diverged.is_some(),
        "stalled": result.stalled,
    });
    if let Some((tick, subsystems)) = &result.diverged {
        if let Some(obj) = report.as_object_mut() {
            obj.insert(
                "first_divergence".into(),
                json!({"tick": tick, "subsystems": subsystems}),
            );
        }
    }
    if result.stalled {
        return Err(fail(
            "the harness stalled: a peer never received every player's commands for its next \
             tick within the round budget",
        ));
    }
    if spec.expect_clean {
        if let Some((tick, subsystems)) = &result.diverged {
            return Err(fail(format!(
                "expected a clean run: the peers diverged at tick {tick} ({subsystems:?})"
            )));
        }
    }
    Ok(report)
}

fn play_inner(kit: &Kit, spec: &MpSpec) -> R<RunResult> {
    let (loss, duplicate, reorder, latency) = spec.chaos;
    let seats = seats_of_map(&spec.map, spec.humans)?;
    let n = spec.humans;
    // Every peer builds the same world: owners 1..n to the first seats in seat order, the
    // remaining seats computer (the lobby's seat -> owner rule, brief section 3).
    let mut peers: Vec<Peer> = Vec::new();
    for player in 1..=n as u16 {
        // The negative control tilts the last peer (the one a second build would differ).
        let tilt = spec.tilt && player == n as u16;
        peers.push(build_peer(
            kit,
            &spec.map,
            spec.seed,
            spec.difficulty,
            &seats,
            n,
            player,
            tilt,
        )?);
    }
    let players: Vec<u16> = (1..=n as u16).collect();
    let mut link = FakeLink::new(spec.seed, loss, duplicate, reorder, latency);
    let mut floor: u64 = 0; // the lowest ready point of all peers (the window's base)
    let mut resends_peak = 0usize;
    let max_rounds = spec.ticks * 8 + 1000;
    let mut round: u64 = 0;
    while round < max_rounds {
        round += 1;
        // 1. The link delivers this round's packets; receivers record them and always ack
        //    (a duplicate's ack is what retires the sender's resend).
        for (to, msg) in link.drain(round) {
            let Some(peer) = peers.iter_mut().find(|p| p.player == to) else {
                continue;
            };
            match msg {
                Wire::Cmd {
                    tick,
                    player,
                    seq,
                    commands,
                } => {
                    let _ = peer.inbox.offer(player, seq, tick, commands);
                    let ack_from = peer.player;
                    link.send(round, player, ack_from, Wire::Ack { player, seq });
                }
                Wire::Ack { player: _, seq } => peer.outbox.ack(to, seq),
            }
        }
        // 2. Every sender resends what is still unacked (the loss shim's recovery path).
        for peer in peers.iter_mut() {
            for (seq, tick, commands, to) in peer.outbox.resends() {
                link.send(
                    round,
                    to,
                    peer.player,
                    Wire::Cmd {
                        tick,
                        player: peer.player,
                        seq,
                        commands,
                    },
                );
            }
        }
        // 3. The peers that may, run one tick: plan (the player's decision moment, stamped
        //    INPUT_DELAY ahead, broadcast), then the tick's commands at its start, then the
        //    core. The first INPUT_DELAY ticks run without receipts: no peer could have
        //    planned a command before the session started.
        for peer in peers.iter_mut() {
            let may_run = peer.next <= spec.ticks
                && (peer.next <= INPUT_DELAY || peer.inbox.complete(&players, peer.next))
                && peer.next <= floor + WINDOW;
            if !may_run {
                continue;
            }
            let plan = peer.plan(peer.next);
            let (seq, tick, commands) = peer.outbox.push(peer.next + INPUT_DELAY, plan, &players);
            for other in &players {
                link.send(
                    round,
                    *other,
                    peer.player,
                    Wire::Cmd {
                        tick,
                        player: peer.player,
                        seq,
                        commands: commands.clone(),
                    },
                );
            }
            let commands = peer.inbox.take_for(peer.next);
            peer.run_tick(commands);
            peer.record_sample();
            peer.next += 1;
        }
        resends_peak = resends_peak.max(peers.iter().map(|p| p.outbox.len()).max().unwrap_or(0));
        floor = peers
            .iter()
            .map(|p| p.inbox.top_tick.values().copied().min().unwrap_or(0))
            .min()
            .unwrap_or(0);
        // 4. Done when every peer ran all its ticks.
        if peers.iter().all(|p| p.next > spec.ticks) {
            break;
        }
    }
    let stalled = !peers.iter().all(|p| p.next > spec.ticks);
    let per_peer = peers
        .iter()
        .map(|p| (p.player, p.next.saturating_sub(1)))
        .collect();
    let link_stats = (
        link.sent,
        link.delivered,
        link.dropped,
        link.duplicated,
        link.reordered,
    );
    // The comparison: every hashed tick must be identical across peers, world and AI alike.
    let mut diverged: Option<(u64, Vec<String>)> = None;
    if let Some(first) = peers.first() {
        'ticks: for (tick, (report, beside)) in &first.samples {
            let mut parts: Vec<String> = Vec::new();
            let mut same = true;
            for peer in peers.iter().skip(1) {
                match peer.samples.get(tick) {
                    Some((other_report, other_beside)) => {
                        if other_report != report {
                            same = false;
                            for name in report.differing(other_report) {
                                let name = name.name().to_string();
                                if !parts.contains(&name) {
                                    parts.push(name);
                                }
                            }
                        }
                        if other_beside != beside {
                            same = false;
                            if !parts.iter().any(|p| p == "ai") {
                                parts.push("ai".to_string());
                            }
                        }
                    }
                    None => {
                        same = false;
                        if !parts.contains(&"missing sample".to_string()) {
                            parts.push("missing sample".to_string());
                        }
                    }
                }
            }
            if !same {
                diverged = Some((*tick, parts));
                break 'ticks;
            }
        }
    }
    let sample_count = peers.first().map(|p| p.samples.len()).unwrap_or(0);
    Ok(RunResult {
        diverged,
        samples: sample_count,
        per_peer,
        link: link_stats,
        stalled,
        resends_peak,
    })
}

struct RunResult {
    diverged: Option<(u64, Vec<String>)>,
    samples: usize,
    /// `(player, last tick run)` per peer.
    per_peer: Vec<(u16, u64)>,
    /// sent, delivered, dropped, duplicated, reordered.
    link: (u64, u64, u64, u64, u64),
    stalled: bool,
    resends_peak: usize,
}

/// The map's seats, with the count the run needs (the lobby's `0x35` marker group, UI-01-66).
fn seats_of_map(map: &Path, humans: usize) -> R<Vec<crate::skirmish::MapSeat>> {
    let doc = sf_map::MapDocument::load(map)
        .map_err(|e| fail(format!("the map {} is not read: {e}", map.display())))?;
    let seats = seats_of(&doc);
    if seats.len() < humans {
        return Err(fail(format!(
            "the map has {} seats, the run needs {humans}",
            seats.len()
        )));
    }
    Ok(seats)
}

/// Build one peer's world exactly as `sf-scriptapi/tests/mp_sync.rs` builds its free game:
/// the map's world, one avatar per seat with a multiplayer hero template's kit, plan board and
/// rune board, the seats after the humans as computer seats, and the whole session's AI.
#[allow(clippy::too_many_arguments)] // one peer's whole build recipe, each a run parameter
fn build_peer(
    kit: &Kit,
    map: &Path,
    seed: u64,
    difficulty: Difficulty,
    seats: &[crate::skirmish::MapSeat],
    humans: usize,
    player: u16,
    tilt: bool,
) -> R<Peer> {
    let (mut world, _) = kit.cat.build_world(map)?;
    if kit.heroes.is_empty() {
        return Err(fail("no multiplayer hero template in the install"));
    }
    let mut ai = Skirmish::new(seed);
    let mut avatar_slot = 0u16;
    let mut home = Cell::default();
    for (n, seat) in seats.iter().enumerate() {
        let owner = u16::try_from(n + 1).unwrap_or(u16::MAX);
        let at = world
            .free_standing_near(seat.cell, 0, world.rules.bind_search_radius)
            .unwrap_or(seat.cell);
        let hero = kit
            .heroes
            .get(n % kit.heroes.len())
            .ok_or_else(|| fail("no multiplayer hero template"))?;
        let mut avatar = kit.cat.units.build_avatar(&hero.choice, &hero.kit, at);
        avatar.owner = owner;
        avatar.cell = at;
        avatar.destination = at;
        let Some(slot) = world.free_slot() else {
            return Err(fail("no free figure slot"));
        };
        world.insert(slot, avatar);
        world.start_idle(slot);
        world.apply_plan_kit(owner, &hero.plans);
        world.start_rune_board(owner, &hero.kit.runeboard);
        if owner == player {
            avatar_slot = slot;
            home = seat.cell;
        }
        if n >= humans {
            let race = sf_ai::home_race(&world, seat.cell).unwrap_or(seat.race.max(1));
            world.add_computer_seat(owner, race, seat.cell, difficulty.level());
            let others: Vec<Cell> = seats
                .iter()
                .filter(|s| s.cell != seat.cell)
                .map(|s| s.cell)
                .collect();
            ai.add_seat(
                &world,
                SeatSetup {
                    owner,
                    race,
                    home: seat.cell,
                    difficulty,
                    control_avatar: true,
                },
                others,
            );
        }
    }
    ai.start(&mut world);
    // The negative control (see `MpSpec::tilt`): one peer's AI parameters differ by one ULP,
    // emulating a second build. The beside digest hashes the brain's params, so the report
    // names `ai` at the first hashed tick, and the world follows as decisions change.
    if tilt {
        for seat in &mut ai.seats {
            seat.brain.params.retreat_ratio += f32::EPSILON;
        }
    }
    // The nearest monument to the peer's home: the plan's claim target.
    let monument = world
        .rts
        .monuments
        .iter()
        .min_by_key(|(_, m)| {
            (
                sf_game::buildings::engine_distance(m.cell, home),
                m.cell.x,
                m.cell.y,
            )
        })
        .map(|(id, _)| *id);
    Ok(Peer {
        player,
        world,
        ai,
        avatar: avatar_slot,
        home,
        monument,
        next: 1,
        inbox: Inbox::default(),
        outbox: Outbox::default(),
        samples: BTreeMap::new(),
    })
}

// ---------------------------------------------------------------- one peer per process (P7)

/// One peer of a session whose peers are separate processes talking real UDP (brief phase
/// P7: "P1's harness in two-process mode over real UDP"). The world, the computer seats and
/// the plan are the in-process harness's ([`build_peer`], [`Peer::plan`]); the lockstep is
/// `sf_net::Session` - the same code the game's session runs - over `sf_net::udp::UdpLink`.
pub struct UdpPeerSpec {
    pub map: PathBuf,
    pub humans: usize,
    pub seed: u64,
    pub ticks: u64,
    pub difficulty: Difficulty,
    /// This process's player (owner 1..=humans).
    pub me: u16,
    /// Every player's address in owner order (index `owner - 1`; this peer's own included).
    pub peers: Vec<std::net::SocketAddr>,
    /// How long the peer may wait for the others before it reports a stall.
    pub timeout: std::time::Duration,
}

/// The per-subsystem hashes of one sample, as the report carries them (hex).
fn sample_json(report: &sf_game::sync::SyncReport, beside: u64) -> Value {
    let mut parts = serde_json::Map::new();
    for (subsystem, hash) in report.parts() {
        parts.insert(subsystem.name().to_string(), json!(format!("{hash:016x}")));
    }
    parts.insert("ai".to_string(), json!(format!("{beside:016x}")));
    Value::Object(parts)
}

/// Play one peer over UDP; the report lists every hashed tick's subsystem hashes, the
/// session's own desync verdict and the link's counts.
pub fn play_udp_peer(kit: &Kit, spec: &UdpPeerSpec) -> R<Value> {
    use sf_net::PeerId;
    let seats = seats_of_map(&spec.map, spec.humans)?;
    let mut peer = build_peer(
        kit,
        &spec.map,
        spec.seed,
        spec.difficulty,
        &seats,
        spec.humans,
        spec.me,
        false,
    )?;
    let own = spec
        .peers
        .get(usize::from(spec.me).saturating_sub(1))
        .copied()
        .ok_or_else(|| fail("mp.peer: no address for this peer"))?;
    let mut link = sf_net::udp::UdpLink::bind(own)?;
    for (i, addr) in spec.peers.iter().enumerate() {
        let owner = u16::try_from(i + 1).unwrap_or(u16::MAX);
        if owner != spec.me {
            link.set_peer(PeerId(owner), *addr);
        }
    }
    let players: Vec<PeerId> = (1..=spec.humans)
        .map(|n| PeerId(u16::try_from(n).unwrap_or(u16::MAX)))
        .collect();
    let mut session = sf_net::Session::new(PeerId(spec.me), players, 0);
    let started = std::time::Instant::now();
    let mut step = 0u64;
    let mut samples = serde_json::Map::new();
    let mut stalled = false;
    while peer.next <= spec.ticks {
        step += 1;
        session.pump(&mut link, step);
        if session.desync().is_some() {
            break;
        }
        let tick = peer.next;
        if session.can_run(tick) {
            let plan = peer.plan(tick);
            session.queue_local(tick, plan);
            if let Some(commands) = session.run(tick) {
                peer.run_tick(commands);
                if tick.is_multiple_of(HASH_EVERY) {
                    let report = peer.world.sync_report();
                    let beside = peer.beside();
                    session.observe(tick, peer.world.sync_hash(), beside);
                    samples.insert(tick.to_string(), sample_json(&report, beside));
                }
                peer.next += 1;
                continue;
            }
        }
        if started.elapsed() > spec.timeout {
            stalled = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    // Linger: the others still need this peer's last acks and hashes.
    let linger = std::time::Instant::now();
    while linger.elapsed() < std::time::Duration::from_millis(1500) {
        step += 1;
        session.pump(&mut link, step);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let (sent, received, refused, _) = session.stats();
    Ok(json!({
        "player": spec.me,
        "ticks_run": peer.next.saturating_sub(1),
        "stalled": stalled,
        "desync": session.desync().map(|d| json!({
            "tick": d.tick,
            "expected": format!("{:016x}", d.expected),
            "actual": format!("{:016x}", d.actual),
            "from": d.from.0,
        })),
        "link": {"sent": sent, "received": received, "refused": refused},
        "samples": Value::Object(samples),
        "seconds": started.elapsed().as_secs_f64(),
    }))
}

/// Compare the peers' reports: the first hashed tick where any subsystem differs, and which.
fn compare_udp_reports(reports: &[Value]) -> Option<(u64, Vec<String>)> {
    let first = reports.first()?.get("samples")?.as_object()?;
    let mut ticks: Vec<u64> = first.keys().filter_map(|k| k.parse().ok()).collect();
    ticks.sort_unstable();
    for tick in ticks {
        let key = tick.to_string();
        let mine = first.get(&key)?;
        let mut parts = Vec::new();
        for other in reports.iter().skip(1) {
            match other.get("samples").and_then(|s| s.get(&key)) {
                Some(theirs) if theirs == mine => {}
                Some(theirs) => {
                    for (name, hash) in mine.as_object().into_iter().flatten() {
                        if theirs.get(name) != Some(hash) && !parts.contains(name) {
                            parts.push(name.clone());
                        }
                    }
                }
                None => parts.push("missing sample".to_string()),
            }
        }
        if !parts.is_empty() {
            return Some((tick, parts));
        }
    }
    None
}

/// The shared parameters of `mp.peer` and `mp.udp`.
fn udp_common(params: &Value) -> R<(Kit, PathBuf, usize, u64, u64, Difficulty)> {
    let install = path_param(params, "install", "SPELLFORCE_INSTALL")
        .ok_or_else(|| fail("no install (SPELLFORCE_INSTALL)"))?;
    let corpus = path_param(params, "corpus", "SPELLFORCE_CORPUS")
        .ok_or_else(|| fail("no corpus (SPELLFORCE_CORPUS)"))?;
    let kit = Kit::load(&install, &corpus)?;
    let map = params
        .get("map")
        .and_then(Value::as_str)
        .unwrap_or("map/lan/High_Frontier.map");
    let map = [install.join(map), corpus.join(map), PathBuf::from(map)]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| fail(format!("no map {map}")))?;
    let int = |key: &str, default: u64| {
        params
            .get(key)
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .unwrap_or(default)
    };
    let humans = usize::try_from(int("humans", 2)).unwrap_or(2).clamp(2, 4);
    let difficulty = params
        .get("difficulty")
        .and_then(Value::as_str)
        .and_then(Difficulty::parse)
        .unwrap_or(Difficulty::Medium);
    Ok((
        kit,
        map,
        humans,
        int("seed", 7),
        int("ticks", 3000),
        difficulty,
    ))
}

/// `mp.peer`: one peer of a multi-process session (spawned by `mp.udp`); its report goes to
/// `out` as JSON.
pub fn peer(_ctx: &crate::commands::Context, params: &Value) -> R<Value> {
    let (kit, map, humans, seed, ticks, difficulty) = udp_common(params)?;
    let me = params
        .get("me")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| fail("mp.peer: name `me` (the player, 1..=humans)"))?;
    let peers: Vec<std::net::SocketAddr> = params
        .get("peers")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split(',')
        .filter_map(|a| a.trim().parse().ok())
        .collect();
    if peers.len() != humans {
        return Err(fail(format!(
            "mp.peer: `peers` names {} addresses for {humans} players",
            peers.len()
        )));
    }
    let report = play_udp_peer(
        &kit,
        &UdpPeerSpec {
            map,
            humans,
            seed,
            ticks,
            difficulty,
            me,
            peers,
            timeout: std::time::Duration::from_secs(600),
        },
    )?;
    if let Some(out) = params.get("out").and_then(Value::as_str) {
        std::fs::write(out, report.to_string())
            .map_err(|e| fail(format!("mp.peer: write {out}: {e}")))?;
    }
    Ok(report)
}

/// `mp.udp`: the two-process proof - this process plays player 1 and spawns players 2..n as
/// child processes of the same binary (`mp.peer`), all over real loopback UDP; the report
/// compares every hashed tick's subsystem hashes across the processes. `tilt` makes the
/// first child's run differ (a different seed) for the negative control.
pub fn udp(_ctx: &crate::commands::Context, params: &Value) -> R<Value> {
    if params.get("ticks").is_none() {
        return Err(fail(
            "mp.udp: name the run's ticks; a parameterless call would play whole games in two processes",
        ));
    }
    let (kit, map, humans, seed, ticks, difficulty) = udp_common(params)?;
    let base = params
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or(25600);
    let tilt = params.get("tilt").and_then(Value::as_bool).unwrap_or(false);
    let out_dir = params
        .get("out_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&out_dir).map_err(|e| fail(format!("{}: {e}", out_dir.display())))?;
    let peers: Vec<std::net::SocketAddr> = (0..humans)
        .map(|i| {
            std::net::SocketAddr::from((
                [127, 0, 0, 1],
                base.saturating_add(u16::try_from(i).unwrap_or(0)),
            ))
        })
        .collect();
    let list = peers
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let exe = std::env::current_exe().map_err(|e| fail(format!("current exe: {e}")))?;
    let mut children = Vec::new();
    for me in 2..=humans {
        let out = out_dir.join(format!("mp_udp_peer{me}.json"));
        let _ = std::fs::remove_file(&out);
        let child_seed = if tilt && me == 2 { seed + 1 } else { seed };
        let child_params = json!({
            "map": map.display().to_string(),
            "humans": humans,
            "seed": child_seed,
            "ticks": ticks,
            "me": me,
            "peers": list,
            "out": out.display().to_string(),
        });
        let child = std::process::Command::new(&exe)
            .args(["command", "call", "mp.peer", "--params"])
            .arg(child_params.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| fail(format!("mp.udp: spawn peer {me}: {e}")))?;
        children.push((me, child, out));
    }
    let mine = play_udp_peer(
        &kit,
        &UdpPeerSpec {
            map: map.clone(),
            humans,
            seed,
            ticks,
            difficulty,
            me: 1,
            peers,
            timeout: std::time::Duration::from_secs(600),
        },
    );
    let mut reports = Vec::new();
    let mut exits = Vec::new();
    for (me, mut child, out) in children {
        let status = child.wait().map_err(|e| fail(format!("peer {me}: {e}")))?;
        exits.push(json!({"player": me, "exit": status.code()}));
        let text = std::fs::read_to_string(&out).unwrap_or_default();
        reports.push(serde_json::from_str::<Value>(&text).unwrap_or(Value::Null));
    }
    let mine = mine?;
    let mut all = vec![mine.clone()];
    all.extend(reports.iter().cloned());
    let diverged = compare_udp_reports(&all);
    let samples = mine
        .get("samples")
        .and_then(Value::as_object)
        .map_or(0, serde_json::Map::len);
    let ticks_run: Vec<Value> = all
        .iter()
        .map(|r| r.get("ticks_run").cloned().unwrap_or(Value::Null))
        .collect();
    let mut report = json!({
        "map": map.display().to_string(),
        "humans": humans,
        "seed": seed,
        "ticks": ticks,
        "tilt": tilt,
        "processes": humans,
        "children": exits,
        "ticks_run": ticks_run,
        "samples": samples,
        "session_desync": all.iter().map(|r| r.get("desync").cloned().unwrap_or(Value::Null)).collect::<Vec<_>>(),
        "diverged": diverged.is_some(),
    });
    if let (Some((tick, parts)), Some(obj)) = (&diverged, report.as_object_mut()) {
        obj.insert(
            "first_divergence".into(),
            json!({"tick": tick, "subsystems": parts}),
        );
    }
    let complete = all
        .iter()
        .all(|r| r.get("ticks_run").and_then(Value::as_u64) == Some(ticks));
    let expect_clean = params
        .get("expect_clean")
        .and_then(Value::as_bool)
        .unwrap_or(!tilt);
    if expect_clean && (diverged.is_some() || !complete || samples == 0) {
        return Err(fail(format!(
            "mp.udp: expected a clean, complete run: {report}"
        )));
    }
    Ok(report)
}

// ---------------------------------------------------------------- the registry command

/// `mp.seats2v2`: the multiplayer maps that seat a 2v2 (the owner's P6 ask, MP-02-06):
/// every map's seat count from the `0x35` marker group, in both of the install's multiplayer
/// folders (`map\lanfreegame` - the coop maps, three seats - and `map\lan` - the versus
/// maps), the 2v2-able ones (four seats or more) flagged per folder.
pub fn seats_2v2(_ctx: &crate::commands::Context, params: &Value) -> R<Value> {
    let install = path_param(params, "install", "SPELLFORCE_INSTALL")
        .ok_or_else(|| fail("no install (SPELLFORCE_INSTALL)"))?;
    let mut folders = serde_json::Map::new();
    let mut two_v_two = Vec::new();
    for folder in ["lanfreegame", "lan"] {
        let dir = install.join("map").join(folder);
        if !dir.is_dir() {
            continue;
        }
        let mut rows = Vec::new();
        let mut names: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map_err(|e| fail(format!("read {}: {e}", dir.display())))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("map")))
            .collect();
        names.sort_by_key(|p| p.to_string_lossy().to_lowercase());
        for path in names {
            let Ok(doc) = sf_map::MapDocument::load(&path) else {
                continue;
            };
            let seats = seats_of(&doc).len();
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            rows.push(json!({"map": stem, "seats": seats}));
            if seats >= 4 {
                two_v_two.push(format!("{folder}/{stem}"));
            }
        }
        folders.insert(folder.to_string(), Value::Array(rows));
    }
    if folders.is_empty() {
        return Ok(
            json!({"status": "skipped", "reason": "no map\\lanfreegame or map\\lan folder"}),
        );
    }
    Ok(json!({
        "seats2v2": two_v_two,
        "folders": folders,
    }))
}

fn path_param(params: &Value, key: &str, env: &str) -> Option<PathBuf> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os(env).map(PathBuf::from))
}

/// `mp.run`: N lockstep peers over a chaos'd fake link, `sync_report` compared every 16 ticks.
pub fn run(_ctx: &crate::commands::Context, params: &Value) -> R<Value> {
    let install = path_param(params, "install", "SPELLFORCE_INSTALL")
        .ok_or_else(|| fail("no install (SPELLFORCE_INSTALL)"))?;
    let corpus = path_param(params, "corpus", "SPELLFORCE_CORPUS")
        .ok_or_else(|| fail("no corpus (SPELLFORCE_CORPUS)"))?;
    for (what, root) in [("install", &install), ("corpus", &corpus)] {
        if !root.is_dir() {
            return Ok(json!({
                "status": "skipped",
                "reason": format!("the {what} {} is not present", root.display()),
            }));
        }
    }
    if params.get("map").is_none() && params.get("ticks").is_none() {
        return Err(fail(
            "mp.run: name the run (map, ticks); a parameterless call would play every peer's \
             whole game",
        ));
    }
    let kit = Kit::load(&install, &corpus)?;
    let map = params
        .get("map")
        .and_then(Value::as_str)
        .unwrap_or("map/lan/High_Frontier.map");
    let mut roots = vec![install.clone(), corpus.clone()];
    if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
        roots.push(gamedata.root().to_path_buf());
    }
    let map = [install.join(map), corpus.join(map), PathBuf::from(map)]
        .into_iter()
        .find(|p| p.is_file())
        .or_else(|| sf_mod::MapSources::new(&roots).find(map))
        .ok_or_else(|| fail(format!("no map {map}")))?;
    let humans = usize::try_from(params.get("humans").and_then(Value::as_u64).unwrap_or(2))
        .unwrap_or(2)
        .clamp(2, 4);
    let seed = params.get("seed").and_then(Value::as_u64).unwrap_or(7);
    let ticks = params.get("ticks").and_then(Value::as_u64).unwrap_or(3000);
    let chaos = (
        u32::try_from(params.get("loss").and_then(Value::as_u64).unwrap_or(50)).unwrap_or(50),
        u32::try_from(params.get("dup").and_then(Value::as_u64).unwrap_or(50)).unwrap_or(50),
        u32::try_from(params.get("reorder").and_then(Value::as_u64).unwrap_or(100)).unwrap_or(100),
        params.get("latency").and_then(Value::as_u64).unwrap_or(2),
    );
    let difficulty = match params.get("difficulty").and_then(Value::as_str) {
        Some(text) => Difficulty::parse(text).ok_or_else(|| {
            fail(format!(
                "difficulty {text}: not easy, medium, hard or extreme"
            ))
        })?,
        None => Difficulty::Hard,
    };
    let expect_clean = params
        .get("expect_clean")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let tilt = params.get("tilt").and_then(Value::as_bool).unwrap_or(false);
    let spec = MpSpec {
        map,
        humans,
        seed,
        ticks,
        chaos,
        difficulty,
        tilt,
        expect_clean,
    };
    play(&kit, &spec)
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// The harness's link, inbox and outbox logic proven without game data: four peers, one
    /// broadcast per tick per peer, chaos on; all four run every tick to the end.
    #[test]
    fn four_peers_converge_under_chaos_without_a_stall() {
        let n: u16 = 4;
        let players: Vec<u16> = (1..=n).collect();
        let mut peers: Vec<(u16, Inbox, Outbox, u64)> = players
            .iter()
            .map(|p| (*p, Inbox::default(), Outbox::default(), 1))
            .collect();
        let mut link = FakeLink::new(99, 200, 200, 300, 2);
        let ticks = 60u64;
        let mut round = 0;
        while round < ticks * 12 && peers.iter().any(|(_, _, _, next)| *next <= ticks) {
            round += 1;
            for (to, msg) in link.drain(round) {
                let peer = peers.iter_mut().find(|(p, _, _, _)| *p == to).unwrap();
                match msg {
                    Wire::Cmd {
                        tick,
                        player,
                        seq,
                        commands,
                    } => {
                        let _ = peer.1.offer(player, seq, tick, commands);
                        link.send(round, player, to, Wire::Ack { player, seq });
                    }
                    Wire::Ack { player: _, seq } => peer.2.ack(to, seq),
                }
            }
            for (player, _, outbox, _) in peers.iter_mut() {
                for (seq, tick, commands, to) in outbox.resends() {
                    link.send(
                        round,
                        to,
                        *player,
                        Wire::Cmd {
                            tick,
                            player: *player,
                            seq,
                            commands,
                        },
                    );
                }
            }
            for (player, inbox, outbox, next) in peers.iter_mut() {
                if *next <= ticks && (*next <= INPUT_DELAY || inbox.complete(&players, *next)) {
                    let (seq, tick, commands) = outbox.push(*next + INPUT_DELAY, vec![], &players);
                    for other in &players {
                        link.send(
                            round,
                            *other,
                            *player,
                            Wire::Cmd {
                                tick,
                                player: *player,
                                seq,
                                commands: commands.clone(),
                            },
                        );
                    }
                    let _ = inbox.take_for(*next);
                    *next += 1;
                }
            }
        }
        for (_, _, _, next) in &peers {
            assert!(*next > ticks, "a peer stalled at tick {next}");
        }
    }

    /// A duplicate or late message is never applied twice: the inbox dedupes by seq and
    /// promotes contiguity, so a peer's `take_for` drains exactly one copy, in order.
    #[test]
    fn duplicates_and_gaps_do_not_double_apply() {
        let mut inbox = Inbox::default();
        let cmd = |figure| vec![Command::Stop { figure }];
        assert!(inbox.offer(1, 1, 10, cmd(1)));
        assert!(
            !inbox.offer(1, 1, 10, cmd(1)),
            "the same seq is a duplicate"
        );
        assert!(!inbox.offer(1, 1, 10, cmd(1)));
        assert!(!inbox.offer(1, 0, 9, cmd(1)), "an old seq is a duplicate");
        // A gap: seq 3 arrives before seq 2; tick 20 is incomplete until 2 lands.
        assert!(inbox.offer(1, 3, 20, cmd(3)));
        assert!(!inbox.complete(&[1, 2], 20));
        assert!(inbox.offer(2, 1, 20, cmd(2)));
        assert!(inbox.complete(&[1, 2], 10), "tick 10 is complete for both");
        assert!(
            !inbox.complete(&[1, 2], 20),
            "player 1's seq 2 (tick 20) is missing"
        );
        assert!(inbox.offer(1, 2, 20, cmd(4)));
        assert!(inbox.complete(&[1, 2], 20));
        // Draining tick 10 takes only the tick-10 messages (player 2's first message is
        // stamped 20), in (player, seq) order.
        let taken = inbox.take_for(10);
        assert_eq!(taken.len(), 1);
        // The tick-20 messages survive for the next tick.
        let taken = inbox.take_for(20);
        assert_eq!(taken.len(), 3);
        let taken = inbox.take_for(30);
        assert!(taken.is_empty());
    }

    /// The install and corpus, or `None` (the corpus tests skip without them).
    fn kit() -> Option<Kit> {
        let install = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from)?;
        let corpus = std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from)?;
        Kit::load(&install, &corpus).ok()
    }

    /// The first map of the roots with at least `need` seats, in directory order; a run names
    /// its own map, so the proof does not depend on one file staying in the corpus. `skip`
    /// keeps an already-used map out of the second pick.
    fn map_with(roots: &[PathBuf], need: usize, skip: &str) -> Option<PathBuf> {
        for root in roots {
            for sub in ["map/lanfreegame", "map/lan"] {
                let dir = root.join(sub);
                let Ok(read) = std::fs::read_dir(&dir) else {
                    continue;
                };
                let mut paths: Vec<PathBuf> = read
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| {
                        p.extension().is_some_and(|e| e.eq_ignore_ascii_case("map"))
                            && !p
                                .file_stem()
                                .map(|s| s.eq_ignore_ascii_case(skip))
                                .unwrap_or(false)
                    })
                    .collect();
                paths.sort_by_key(|p| p.to_string_lossy().to_lowercase());
                for path in paths {
                    let Ok(doc) = sf_map::MapDocument::load(&path) else {
                        continue;
                    };
                    if seats_of(&doc).len() >= need {
                        return Some(path);
                    }
                }
            }
        }
        None
    }

    /// The proof (brief P1): 2 and 4 seats on two free-game maps, 3000 ticks, chaos on, zero
    /// divergence, world and AI alike.
    #[test]
    #[ignore = "heavy: corpus maps, five 3000-tick lockstep runs, about 15 minutes"]
    fn two_and_four_seats_on_two_maps_play_3000_ticks_without_divergence() {
        let Some(kit) = kit() else {
            println!("skipped: no SPELLFORCE_INSTALL / SPELLFORCE_CORPUS");
            return;
        };
        let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
        let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
        let roots = vec![install, corpus];
        let mut used_two = String::new();
        for need in [2usize, 4] {
            let skip = if need == 2 { "" } else { used_two.as_str() };
            let Some(map) = map_with(&roots, need, skip) else {
                println!("skipped: no corpus map with {need} seats");
                continue;
            };
            if need == 2 {
                used_two = map
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
            }
            for humans in [2usize, 4] {
                if humans > need {
                    continue;
                }
                let spec = MpSpec {
                    map: map.clone(),
                    humans,
                    seed: 7,
                    ticks: 3000,
                    chaos: (50, 50, 100, 2),
                    difficulty: Difficulty::Hard,
                    tilt: false,
                    expect_clean: true,
                };
                let report = play(&kit, &spec).unwrap();
                assert_eq!(
                    report.get("diverged").and_then(Value::as_bool),
                    Some(false),
                    "{humans} seats on {}: {report}",
                    map.display()
                );
                assert!(
                    report.get("samples").and_then(Value::as_u64).unwrap_or(0) >= 3000 / HASH_EVERY,
                    "the run hashed every 16th tick"
                );
                eprintln!("mp: {humans} seats, {}: clean", map.display());
            }
        }
    }
}

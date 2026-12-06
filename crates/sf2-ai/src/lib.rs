// SPDX-License-Identifier: GPL-3.0-or-later
//! SpellForce 2's computer player: the skeleton (`docs/spec/SF2-AI.md`, the tick entries
//! SF2-AI-SEAT, SF2-AI-STEP, SF2-AI-VIEW and SF2-AI-STATS).
//!
//! The engine's AI is one *clan* object per AI player. Its activation posts a tick into the
//! engine's timer queue, so the clan decides **once per game second**, and the tick runs a fixed
//! sequence of sub-steps. This crate keeps that shape and nothing else:
//!
//! - [`Clan`] - the clan object as the port needs it: the activation state (1 inactive, 2 active,
//!   3 deactivated), the ten-parameter map seeded with the constructor's defaults, a group
//!   registry and its [`Influence`] maps (`SF2-AI-INFLUENCE`);
//! - [`Seat`] / [`Seats`] - one seat per player, the one-second decision loop decided by the
//!   world tick (`sf2-game` ticks every 100 ms, so a decision is due every ten ticks) and the
//!   seat's statistics;
//! - [`ClanView`] - the read-only window a seat looks through, implemented for
//!   [`sf2_game::World`] here; a seat acts only by returning [`sf2_game::Command`]s;
//! - [`StepHooks`] - the tick's sub-steps as hooks, no-ops by default; [`Brain`] fills the
//!   construction and military ones ([`brain`], [`brain::military`]).
//!
//! The engine returns nothing the seat can cheat with: the view is the seat's own entities, its
//! goods, its queues and what its sight shows. Until the world keeps a fog grid the sight hook
//! answers "everything" and that is a recorded deviation (SF2-AI-VIEW).

pub mod brain;
pub mod clan;
pub mod influence;
pub mod step;
pub mod view;

use std::collections::BTreeMap;

use sf2_game::codec::{Codec, CodecError, Reader, Writer};
use sf2_game::{Command, World};

pub use brain::{Brain, GameMode, MilitaryState, TechBook};
pub use clan::{
    ActivationState, Clan, ClanParams, GoodsMap, Group, Groups, StrategicMap, HOME_DEFAULT,
};
pub use influence::{EnemyCell, Influence, InfluenceGrid, InfluenceView};
pub use step::{
    ClanTick, EmptyView, NoopSteps, StepHooks, SubStep, CLOCK_UNITS_PER_SECOND, STEP_PERIOD,
};
pub use view::{ClanView, Memory, SeenEntity};

/// The engine's clan parameters (`0x00A49AD0`, SF2-AI-PARAMS), re-exported so a caller of this
/// crate names the same table `sf2-data` ships.
pub use sf2_data::ai::{ClanParameter, CLAN_PARAMETERS};

/// What one seat did, for the reports and the tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeatStats {
    /// Decision ticks run.
    pub steps: u64,
    /// Commands the seat's sub-steps returned.
    pub commands: u64,
    /// Sub-steps executed (the gated construction and military steps are not counted).
    pub substeps: u64,
    /// Influence-map phases advanced (one per decision tick).
    pub influence_phases: u64,
    /// World ticks during which the seat was not active.
    pub inactive_ticks: u64,
    /// The world tick of the last decision.
    pub last_step: Option<u64>,
}

/// One computer seat: the player, the port's clock, memory and counters. The clan state a seat
/// decides on is the world's ([`sf2_game::clan::ClanState`], `SF2-AI-CLAN`); the seat reads it
/// through [`ClanView::clan`] and writes its tick back through [`ClanView::set_clan`].
#[derive(Debug, Clone, PartialEq)]
pub struct Seat {
    /// The player the seat plays (`pl_...`).
    pub player: String,
    /// What the seat saw the last time it looked (`SF2-AI-VIEW`).
    pub memory: Memory,
    /// The counters.
    pub stats: SeatStats,
    /// The world tick the next decision is due at; `None` while the seat is not active.
    pub next_step: Option<u64>,
    /// The first-decision delay the activation posted, in clock units (the stagger).
    pub stagger: Option<u64>,
}

impl Seat {
    /// A seat for a player: inactive until its clan is activated (`PlayerActivate`).
    #[must_use]
    pub fn new(player: impl Into<String>) -> Self {
        Self {
            player: player.into(),
            memory: Memory::default(),
            stats: SeatStats::default(),
            next_step: None,
            stagger: None,
        }
    }
}

/// Every computer seat of a match, stepped in player order (`SF2-AI-STEP`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seats {
    seats: Vec<Seat>,
}

/// The first delay an activation posts, in clock units: the clan's third entity id mod 10, with 0
/// meaning 10 (`0x00A3D760`). The port has no entity id to read, so it stands the seat's index in
/// player order in for it - the recorded deviation (`SF2-AI-STEP`, O-STAGGER).
#[must_use]
pub fn stagger_clock_units(seat_index: usize) -> u64 {
    let remainder = (seat_index % CLOCK_UNITS_PER_SECOND as usize) as u64;
    if remainder == 0 {
        CLOCK_UNITS_PER_SECOND
    } else {
        remainder
    }
}

impl Seats {
    /// No seats yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a seat for a player. `None` when the player already has one. The seats stay sorted by
    /// player name, which is the order the engine walks the players in.
    pub fn add(&mut self, player: impl Into<String>) -> Option<usize> {
        let player = player.into();
        if self.seats.iter().any(|seat| seat.player == player) {
            return None;
        }
        let name = player.clone();
        self.seats.push(Seat::new(player));
        self.seats.sort_by(|a, b| a.player.cmp(&b.player));
        self.index_of_str(&name)
    }

    fn index_of_str(&self, player: &str) -> Option<usize> {
        self.seats.iter().position(|seat| seat.player == player)
    }

    /// The seat's index in player order, which is also its stagger slot.
    #[must_use]
    pub fn index_of(&self, player: &str) -> Option<usize> {
        self.index_of_str(player)
    }

    /// The seat of a player.
    #[must_use]
    pub fn seat(&self, player: &str) -> Option<&Seat> {
        self.seats.iter().find(|seat| seat.player == player)
    }

    /// The seat of a player, for a caller that writes it (the script's clan actions do).
    pub fn seat_mut(&mut self, player: &str) -> Option<&mut Seat> {
        self.seats.iter_mut().find(|seat| seat.player == player)
    }

    /// The seats in player order.
    #[must_use]
    pub fn seats(&self) -> &[Seat] {
        &self.seats
    }

    /// Activate a player's clan (`PlayerActivate`, `0x00A3D760`): the world's clan state goes to
    /// activation state 2 with the clock stored, and the seat's first decision is posted
    /// `stagger` clock units later. Answers the previous state, `None` when the player has no
    /// seat.
    pub fn activate(
        &mut self,
        view: &mut dyn ClanView,
        player: &str,
        now: u64,
    ) -> Option<ActivationState> {
        let index = self.index_of_str(player)?;
        let stagger = stagger_clock_units(index);
        let mut clan = view.clan(player).unwrap_or_else(|| Clan::new(player));
        let previous = clan.activate(now);
        view.set_clan(player, clan);
        let seat = self.seats.get_mut(index)?;
        seat.stagger = Some(stagger);
        seat.next_step = Some(now.saturating_add(stagger));
        Some(previous)
    }

    /// Deactivate a player's clan (`AIPlayerDeactivate`, `0x00A3C940`): activation state 3 and no
    /// further decisions. Answers the previous state, `None` when the player has no seat.
    pub fn deactivate(&mut self, view: &mut dyn ClanView, player: &str) -> Option<ActivationState> {
        let mut clan = view.clan(player).unwrap_or_else(|| Clan::new(player));
        let previous = clan.deactivate();
        view.set_clan(player, clan);
        let seat = self.seat_mut(player)?;
        seat.next_step = None;
        Some(previous)
    }

    /// The tick boundary: every active seat whose decision is due reads its clan state, looks,
    /// decides, writes the clan state back and returns its commands, in player order. The caller
    /// pushes them onto the world (`World::push_command`).
    ///
    /// Call it before every [`sf2_game::World::step`]; a seat whose decision is not due does
    /// nothing, and an inactive or deactivated seat does nothing but count the tick. A seat whose
    /// clan a script activated (without [`Self::activate`]) picks the activation up here: the first
    /// decision is due `stagger` clock units after the look that found the clan active.
    pub fn before_tick(
        &mut self,
        view: &mut dyn ClanView,
        hooks: &mut dyn StepHooks,
    ) -> Vec<Command> {
        let now = view.tick();
        let mut commands = Vec::new();
        for index in 0..self.seats.len() {
            let player = self.seats.get(index).map(|seat| seat.player.clone());
            let Some(player) = player else { continue };
            let Some(mut clan) = view.clan(&player) else {
                if let Some(seat) = self.seats.get_mut(index) {
                    seat.stats.inactive_ticks = seat.stats.inactive_ticks.saturating_add(1);
                }
                continue;
            };
            if clan.state() != ActivationState::Active {
                if let Some(seat) = self.seats.get_mut(index) {
                    seat.stats.inactive_ticks = seat.stats.inactive_ticks.saturating_add(1);
                    seat.next_step = None;
                }
                continue;
            }
            let stagger = stagger_clock_units(index);
            let due = match self.seats.get_mut(index) {
                Some(seat) => {
                    let due = *seat.next_step.get_or_insert(now.saturating_add(stagger));
                    seat.stagger = Some(stagger);
                    due
                }
                None => continue,
            };
            if now < due {
                continue;
            }
            if let Some(seat) = self.seats.get_mut(index) {
                seat.memory.observe(&*view, &player);
            }
            let tick = crate::step::tick(&mut clan, &*view, hooks);
            view.set_clan(&player, clan);
            if let Some(seat) = self.seats.get_mut(index) {
                seat.stats.steps = seat.stats.steps.saturating_add(1);
                seat.stats.commands = seat
                    .stats
                    .commands
                    .saturating_add(u64::try_from(tick.commands.len()).unwrap_or(u64::MAX));
                seat.stats.substeps = seat
                    .stats
                    .substeps
                    .saturating_add(u64::try_from(tick.substeps.len()).unwrap_or(u64::MAX));
                if tick.substeps.contains(&SubStep::InfluencePhase) {
                    seat.stats.influence_phases = seat.stats.influence_phases.saturating_add(1);
                }
                seat.stats.last_step = Some(now);
                seat.next_step = Some(now.saturating_add(STEP_PERIOD));
            }
            commands.extend(tick.commands);
        }
        commands
    }

    /// The counters of every seat, by player.
    #[must_use]
    pub fn stats(&self) -> BTreeMap<&str, &SeatStats> {
        self.seats
            .iter()
            .map(|seat| (seat.player.as_str(), &seat.stats))
            .collect()
    }
}

// The save format's encoding (`SF2-SAVE-AI`): the seats. The memory is a cache the next look
// rewrites and the counters are port-side, so neither is saved; what a load needs is which seats
// exist and when each one's next decision is due.
impl Codec for Seats {
    fn put(&self, w: &mut Writer) {
        let rows: Vec<(String, Option<u64>, Option<u64>)> = self
            .seats
            .iter()
            .map(|seat| (seat.player.clone(), seat.next_step, seat.stagger))
            .collect();
        w.put(&rows);
    }

    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        let rows: Vec<(String, Option<u64>, Option<u64>)> = r.get()?;
        if rows
            .windows(2)
            .any(|pair| match (pair.first(), pair.get(1)) {
                (Some(first), Some(second)) => first.0.as_str() >= second.0.as_str(),
                _ => false,
            })
        {
            return Err(CodecError::Invalid("seats out of player order"));
        }
        Ok(Self {
            seats: rows
                .into_iter()
                .map(|(player, next_step, stagger)| Seat {
                    player,
                    memory: Memory::default(),
                    stats: SeatStats::default(),
                    next_step,
                    stagger,
                })
                .collect(),
        })
    }
}

/// The computer player a save carries (`SF2-AI-CLAN`, `SF2-SAVE-AI`): one seat per AI player, and
/// the brain with its own random stream. The world's clan state is the world's and travels in the
/// world save; what is here is what the world does not hold - the seats' clocks, the brain's
/// stream, plans, timers and counters.
#[derive(Debug, Clone)]
pub struct Ai {
    /// The seats, in player order.
    pub seats: Seats,
    /// The construction, production, tech and military brain.
    pub brain: Brain,
}

impl Ai {
    /// No seats yet, over a book. The brain's seed starts every player's own random stream.
    #[must_use]
    pub fn new(book: TechBook, mode: GameMode, seed: u16) -> Self {
        Self {
            seats: Seats::new(),
            brain: Brain::new(book, mode, seed),
        }
    }

    /// One seat for every computer player of the map (`SF2-AI-SEATSET`): every player of the
    /// player table or of a team link that the map does not link as human. The engine makes one
    /// clan for each of them, so the seats exist from the start and decide nothing until their
    /// clan is activated; the set is stable, so the stagger slots do not move during a game.
    /// Players that already have a seat keep it.
    pub fn seat_computers(&mut self, world: &World) {
        let humans = world.human_players();
        let linked = world
            .teams()
            .iter()
            .flat_map(|team| team.links.iter())
            .map(|link| link.player.as_str());
        for player in world
            .players()
            .iter()
            .map(|row| row.name.as_str())
            .chain(linked)
        {
            if !player.is_empty() && !humans.contains(&player) {
                self.seats.add(player);
            }
        }
    }

    /// The computer players' turn at the tick boundary: every due seat decides and its commands
    /// are pushed onto the world. Call it before each [`World::step`].
    pub fn drive(&mut self, world: &mut World) {
        for command in self.seats.before_tick(world, &mut self.brain) {
            world.push_command(command);
        }
    }

    /// The byte form the save carries and the hash reads: the seats, then the brain's state.
    #[must_use]
    pub fn state_bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.put(&self.seats);
        self.brain.put_state(&mut w);
        w.finish()
    }

    /// A hash of the seats and the brain state, random stream included; two runs that agree on it
    /// decide alike from here.
    #[must_use]
    pub fn state_hash(&self) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in self.state_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }

    /// Write both halves (the save's AI section).
    pub fn put_state(&self, w: &mut Writer) {
        w.put(&self.seats);
        self.brain.put_state(w);
    }

    /// Read both halves back over the caller's book. The book, the game mode and the seed are the
    /// session's own (rebuilt from the product), so the section carries only the brains' state.
    ///
    /// # Errors
    ///
    /// [`CodecError`] when the bytes do not hold the state.
    pub fn get_state(r: &mut Reader<'_>, book: TechBook) -> Result<Self, CodecError> {
        let seats: Seats = r.get()?;
        let mut brain = Brain::new(book, GameMode::default(), 0);
        brain.restore_state(r)?;
        Ok(Self { seats, brain })
    }
}

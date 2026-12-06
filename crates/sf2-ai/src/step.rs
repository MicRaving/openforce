// SPDX-License-Identifier: GPL-3.0-or-later
//! One decision tick of a clan (`SF2-AI-STEP`, `SF2-AI-TICK`, `SF2-AI-TICKORDER`).
//!
//! The engine decides **once per game second**. The clock is 600 units per minute, so ten units
//! per second and one unit per [`sf2_game::TICK_MS`] (100 ms) step; the tick handler
//! `0x00A3D290` re-posts itself ten units later (`0x007F1070`). The tick then runs a fixed
//! sequence, the *only* order the engine uses:
//!
//! 1. the base entity hook (`0x007E39B0`);
//! 2. the influence-map phase of the cycle `0x00A3A5E0` (0 once, then 1..10);
//! 3. the home point, while it is still 128/128 (`0x00A3CBD0`);
//! 4. the registry refresh (`0x00A3CCD0`), whose answer 0 skips the next two steps unless
//!    parameter 5 is 1;
//! 5. the construction step (`+0x1A0` slot 0x14, `0x00A5A1F0`);
//! 6. the military step (`+0x1A4` slot 0x14, `0x00A5E1E0` and its variants).
//!
//! Every step is a [`StepHooks`] method here. `sf2ai0` ships them as no-ops that return no
//! command; `sf2ai1` grows the construction half and `sf2ai2` the military half.

use sf2_data::ai::ClanParameter;
use sf2_game::Command;

use crate::clan::Clan;
use crate::view::ClanView;

/// Clock units in one game second: the military step's two `600 x minutes` comparisons prove 600
/// per minute, so 10 per second (`src: 0x00A5E1E0 [decomp]`).
pub const CLOCK_UNITS_PER_SECOND: u64 = 10;

/// The steady period: the tick handler re-posts its event ten clock units later
/// (`src: 0x00A3D290 [decomp]`), so one decision per game second and no jitter.
pub const STEP_PERIOD: u64 = CLOCK_UNITS_PER_SECOND;

/// One sub-step of the decision tick, in the engine's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SubStep {
    /// The base entity's event hook (`0x007E39B0`).
    EntityHook,
    /// One phase of the influence-map cycle (`0x00A3A5E0`).
    InfluencePhase,
    /// The home point while it is still 128/128 (`0x00A3CBD0`).
    HomePoint,
    /// The registry refresh that gates the two planning steps (`0x00A3CCD0`).
    RegistryRefresh,
    /// The construction step (`0x00A5A1F0`).
    Construction,
    /// The military step (`0x00A5E1E0`).
    Military,
}

impl SubStep {
    /// The engine's order, the one [`Clan::tick`] runs.
    pub const ORDER: [Self; 6] = [
        Self::EntityHook,
        Self::InfluencePhase,
        Self::HomePoint,
        Self::RegistryRefresh,
        Self::Construction,
        Self::Military,
    ];

    /// The name a report or a test prints.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::EntityHook => "entity hook",
            Self::InfluencePhase => "influence phase",
            Self::HomePoint => "home point",
            Self::RegistryRefresh => "registry refresh",
            Self::Construction => "construction",
            Self::Military => "military",
        }
    }
}

/// What one decision tick did: the sub-steps that ran, their commands and the influence phase.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClanTick {
    /// The sub-steps that ran, in order. Construction and military are missing when the refresh
    /// gate skipped them.
    pub substeps: Vec<SubStep>,
    /// The commands the sub-steps returned, in sub-step order.
    pub commands: Vec<Command>,
    /// The influence-map phase this tick ran.
    pub phase: Option<u8>,
}

/// The tick's sub-steps as hooks: each answers the commands it wants the world to apply.
///
/// The default implementations are the engine's steps as no-ops, so the skeleton runs a complete
/// tick without ordering anything. A later lane replaces one hook at a time.
pub trait StepHooks {
    /// The base entity's event hook (`0x007E39B0`).
    fn entity_hook(&mut self, _clan: &mut Clan, _view: &dyn ClanView) -> Vec<Command> {
        Vec::new()
    }

    /// One influence-map phase (`0x00A3A5E0`). The counter has already advanced; `phase` is the
    /// value that ran.
    fn influence_phase(
        &mut self,
        _clan: &mut Clan,
        _view: &dyn ClanView,
        _phase: u8,
    ) -> Vec<Command> {
        Vec::new()
    }

    /// The home point while it is still 128/128 (`0x00A3CBD0`); a hook that resolves it calls
    /// [`Clan::set_home`].
    fn home_point(&mut self, _clan: &mut Clan, _view: &dyn ClanView) -> Vec<Command> {
        Vec::new()
    }

    /// The registry refresh (`0x00A3CCD0`). Answers whether the two planning steps run; the
    /// engine skips them when this is false and parameter 5 is not 1.
    fn registry_refresh(&mut self, _clan: &mut Clan, _view: &dyn ClanView) -> (bool, Vec<Command>) {
        (true, Vec::new())
    }

    /// The construction step (`0x00A5A1F0`).
    fn construction(&mut self, _clan: &mut Clan, _view: &dyn ClanView) -> Vec<Command> {
        Vec::new()
    }

    /// The military step (`0x00A5E1E0`).
    fn military(&mut self, _clan: &mut Clan, _view: &dyn ClanView) -> Vec<Command> {
        Vec::new()
    }
}

/// The no-op hooks: the engine's tick with every planning step still empty.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoopSteps;

impl StepHooks for NoopSteps {}

/// One decision tick (`0x00A3D290`), the sub-steps in [`SubStep::ORDER`], with the parameter-5
/// gate between the refresh and the two planning steps.
///
/// The clan is the world's state; a caller that keeps it (the seat in [`crate::Seats`]) reads it
/// from its view, ticks it here and writes it back.
pub fn tick(clan: &mut Clan, view: &dyn ClanView, hooks: &mut dyn StepHooks) -> ClanTick {
    let mut tick = ClanTick::default();

    tick.substeps.push(SubStep::EntityHook);
    tick.commands.extend(hooks.entity_hook(clan, view));

    tick.substeps.push(SubStep::InfluencePhase);
    let phase = crate::influence::step(&mut clan.influence, &clan.player, view);
    tick.phase = Some(phase);
    tick.commands
        .extend(hooks.influence_phase(clan, view, phase));

    tick.substeps.push(SubStep::HomePoint);
    if clan.home_is_default() {
        tick.commands.extend(hooks.home_point(clan, view));
    }

    tick.substeps.push(SubStep::RegistryRefresh);
    let (ready, commands) = hooks.registry_refresh(clan, view);
    tick.commands.extend(commands);

    // The engine skips both planning steps when the refresh answers 0, unless parameter 5 is
    // 1 (`src: 0x00A3D290 [decomp]`).
    if ready || clan.params.parameter(ClanParameter::ActivationKind) == 1 {
        tick.substeps.push(SubStep::Construction);
        tick.commands.extend(hooks.construction(clan, view));
        tick.substeps.push(SubStep::Military);
        tick.commands.extend(hooks.military(clan, view));
    }
    tick
}

/// A view that never changes and holds nothing: what a caller needs to tick a clan with no world
/// (a unit test that only checks the order). Production code always passes a real [`World`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmptyView {
    /// The tick the view reports.
    pub tick: u64,
}

impl ClanView for EmptyView {
    fn tick(&self) -> u64 {
        self.tick
    }

    fn map_size(&self) -> (u32, u32) {
        (0, 0)
    }

    fn entities(&self) -> Vec<crate::view::SeenEntity> {
        Vec::new()
    }

    fn goods(&self, _player: &str, _kind: u8) -> i64 {
        0
    }

    fn population(&self, _player: &str) -> sf2_game::Population {
        sf2_game::Population::default()
    }

    fn queued_units(&self, _building: sf2_game::EntityId) -> Vec<u32> {
        Vec::new()
    }

    fn deposits(&self) -> Vec<sf2_game::Deposit> {
        Vec::new()
    }
}

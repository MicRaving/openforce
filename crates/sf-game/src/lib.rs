// SPDX-License-Identifier: GPL-3.0-or-later
//! `sf-game` — the SpellForce world, built from the engine's own rules.
//!
//! This crate replaces `sf-sim`, whose rules were invented. Everything here comes from a behaviour
//! spec in `docs/spec/` that was read from the original binary and checked against traces of the
//! original game (`docs/spec/TRACES.md`); each module names the spec entries it implements.
//!
//! The world is deterministic: a fixed 10 Hz tick, one random stream ([`GameRng`]) and figures
//! visited in ascending index order. Rendering, sound and UI only read it.
//!
//! What exists so far (M-A lane L1, first slice): the random stream, attribute blocks, the figure
//! record, the job table and job records, directions with the stored path code, and the walking
//! step time. Each is checked against the T-001 trace by `tests/trace_t001.rs`.

pub mod ai;
pub mod autoset;
pub mod avatar;
pub mod battle;
mod battle_score;
pub mod buildings;
pub mod campaign;
pub mod collision;
pub mod combat;
pub mod commands;
pub mod corpse;
pub mod creature;
pub mod daytime;
pub mod direction;
pub mod effects;
pub mod experience;
pub mod figure;
mod figure_index;
pub mod fog;
pub mod footprint;
pub mod formation;
pub mod goto_range;
pub mod handlers;
pub mod heroes;
pub mod heroimport;
pub mod items;
pub mod job;
pub mod jobs;
pub mod leave;
pub mod loot;
pub mod map;
pub mod midnight;
pub mod monument_bullet;
pub mod objects;
pub mod order_trail;
pub mod orders;
mod parallel;
pub mod path;
pub mod player_stats;
pub mod probe;
pub mod quad;
pub mod quickbar;
pub mod race;
pub mod ranged;
pub mod regen;
pub mod rng;
pub mod rts;
pub mod rules;
pub mod savegame;
pub mod script_events;
pub mod scrolls;
pub mod sight;
pub mod spawn;
pub mod spawner;
pub mod spellmemory;
pub mod spells;
pub mod stance;
pub mod stats;
pub mod trade;
pub mod units;
mod view;
pub mod visibility;
pub mod walk;
pub mod weather;
pub mod world;

pub use avatar::{campaign_start_cell, Archetype, AvatarChoice, StarterKit, Stat};
pub use battle::{BattleOutcome, BattleRules, Standing};
pub use campaign::{
    campaign_bind_point, BindLabels, BindPoint, CampaignTables, MapChange, PendingRespawn,
    PlayerCarry, PortalObject, PortalTarget, BINDSTONE_OBJECT,
};
pub use commands::{Applied, Command, CommandQueue, CommandResult, Placement, Queued};
pub use corpse::CorpsePose;
pub use direction::{Direction, PathCode};
pub use figure::{Cell, Figure, ENGINE_RECORD_SIZE};
pub use items::{ItemCatalog, Requirement};
pub use job::{JobId, JobRecord, JobTable, JobTarget};
pub use loot::{Inventory, LootCatalog, LootEvent, LootState};
pub use map::{CellState, MapGrid};
pub use objects::{MapObject, MapObjectTable, SavedObject};
pub use orders::{CastTarget, Order, OrderMode, MAX_QUEUED_ORDERS};
pub use race::{daylight_hit_scale, HUMAN_RACE};
pub use rng::GameRng;
pub use rules::Rules;
pub use scrolls::{replacement as scroll_replacement, ScrollData, VIOLET_GEM};
pub use stats::{Attribute, AttributeId, Stats};
pub use trade::{TradeCatalog, TradeState};
pub use units::{Placed, UnitCatalog, UnitDef};
pub use walk::{step_timing, StepInput, StepTiming};
pub use world::sync;
pub use world::{ClaimedMonument, GridPlanner, InfoLine, InfoText, Planner, WalkPlan, World};

/// Simulation ticks per second (CORE-01-01); moved to `sf-view`, re-exported here.
pub use sf_view::TICKS_PER_SECOND;

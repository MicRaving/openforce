// SPDX-License-Identifier: GPL-3.0-or-later
//! sf2-script - SpellForce 2's GDS scripting, hosted on the Lua 5.0 dialect of `sf-lua`.
//!
//! A SpellForce 2 map's scripting is a Lua library (`base\script\gds\*`) that runs **once at
//! load time**. It turns `State{...}`, `OnEvent{...}` and every `Define*` command into a graph
//! of engine objects — `CScriptStateMachine`, `CScriptState`, `CScriptTransition`,
//! `CScriptCondition*`, `CScriptAction*` — and from then on the engine evaluates that graph in
//! C++ without asking Lua anything (`SF2-SCRIPT-BOOT`, `docs/spec/SF2-SCRIPT.md` of the
//! SpellForce 2 workspace). This crate is both halves:
//!
//! - **Which scripts a map has** ([`entity_scripts`]): the platform scripts come from the
//!   platform itself and, on every addon platform, from its `<tag>_ScriptList.lua`. The base
//!   campaign ships no list: its entity scripts are named by the map's own records, every entity
//!   whose type-1 aspect carries a tag, and the file is `<map>\script\<tag>.lua`
//!   (`SF2-SCRIPT-ENTITYSCRIPTS`). That loader is the one place `sf2-map` is used; the runtime
//!   never sees it.
//! - **Build** ([`host`], [`obj`], [`defs`]): the engine-side userdata GDS's `dofile`d scripts
//!   call while building — `ScriptMain:CreateStateMachine`, `machine:AddState`,
//!   `state:AddTransition`, `transition:AddCondition`/`AddAction`, and one luabind-style
//!   constructor per engine class the engine binds (the shipped `definitions\*.lua` plus the
//!   exe's Lua constructor table, which is where a dialog script's direct
//!   `CScriptConditionDialogStarted(...)` comes from). The command table (name → class →
//!   parameters) is read from the loaded Lua state, never hand-written.
//! - **Run** ([`runtime`]): the `CScriptMain` replacement. One owner per map, machines keyed
//!   by upper-cased script tag, one GD step of a tenth of a second, self transitions first and
//!   the first state change winning, conditions a flat AND in list order, actions after the
//!   change, one-time guards as map variables, timers as a timestamp plus a running flag, and
//!   one seeded generator for the randomisers.
//!
//! Conditions and actions that need the game talk through [`world::ScriptWorld`], so the
//! evaluator depends on no game crate: the documented rules are implemented against the store
//! and the world, and every class the spec does not model is forwarded to the world by its
//! engine class name with its constructor arguments. [`world::RecordingWorld`] is the test
//! world; [`game_world::GameWorld`] answers from the real `sf2-game` world for everything the
//! world models (`SF2-SCRIPT-WORLD`) and is the only module that touches that crate.
//!
//! # Coverage policy
//!
//! `classes.rs` lists every class the engine binds (the exe's constructor table, the command
//! surface and the shipped definitions) and the subset the four campaigns and the three DLC
//! campaigns build, measured from the corpus run (`SF2-SCRIPT-COVERAGE`). [`obj::class_rule`]
//! decides per class: a rule in this crate, a forward to the world, a logged no-op stub for a
//! class no campaign builds, or — for a class no table knows — an `Unknown` the host reports.
//! The corpus build fails if a campaign map ever constructs a stubbed class.
//!
//! # Open questions kept open
//!
//! The spec leaves these open and this crate states the reading it uses instead of inventing:
//! the interval reset value on a state change (`SF2-SCRIPT-OPEN`: this crate resets the
//! counter to 0), the generator's seeding (`-RANDOM`: one seeded xorshift per map load), and
//! the machine erase for a current state without transitions (`-TICK`: machines are kept and
//! do nothing, which is the same behaviour).
//!
//! A missing store entry reads **0, i.e. false** (the lead's ruling, 2026-11-24): the store has
//! no record until a write, so an unset flag is false, and that is what lets the one-time guard
//! `EntityFlagIsFalse` be true before its own `SetTrue` writes the 1 (`SF2-SCRIPT-VARS`,
//! `SF2-SCRIPT-ONETIME`). Only a store that cannot be resolved at all — a player the world does
//! not know — makes the condition false as an error case.
//!
//! Two gaps are known and reported by the corpus build rather than hidden: `ScriptMain`'s
//! `GetEntityX/Y/Direction/Level` answer 0 when a *platform* script asks for a tag the world
//! does not have (entity scripts get their own position through `DoScript`'s `iX`/`iY`/
//! `fAngle`, so they are exact), and the three Faith in Destiny DLC maps use a container
//! version the shared map reader does not accept yet, so their entity scripts are not
//! enumerable (their platform script lists still build).
//!
//! # Corpus acceptance
//!
//! With `SPELLFORCE2_INSTALL` pointing at the Gold install (and Faith in Destiny / Demons of
//! the Past beside it):
//!
//! ```text
//! cargo test -p sf2-script --test corpus -- --ignored
//! ```
//!
//! builds every campaign map of the four campaigns plus the three Faith in Destiny DLC
//! campaigns through the userdata, its platform scripts, its entity scripts and its dialog
//! scripts (`every_campaign_map_builds_its_state_machines`), then builds each twice and steps
//! 600 GD steps against [`world::RecordingWorld`], requiring identical state hashes and
//! world-call sequences (`every_campaign_map_runs_60s_deterministically`).
//! `SF2_PROBE_MAP=<substring>` restricts both to matching map directories, and
//! `SF2_TAG_LIST=1` prints a map's tag/file cross-check.

pub mod arg;
pub mod classes;
pub mod defs;
pub mod entity_scripts;
pub mod game_world;
pub mod host;
pub mod obj;
pub mod runtime;
pub mod speech;
pub mod trace;
pub mod tracediff;
pub mod world;

pub use arg::Arg;
pub use defs::{Command, CommandKind, CommandTable, Param};
pub use entity_scripts::{
    base_path, read_map_scripts, read_map_scripts_bytes, EntityCategory, EntityScript, MapScripts,
};
pub use game_world::{
    EffectRequest, GameOver, GameWorld, GameWorldNotes, LookAt, MinimapAlert, SoundRequest,
    SpeechFiles, Staging, TakeFiles, TeamCast, WalkOrder, WalkTarget, FOLLOW_MODE,
    MODELLED_ACTIONS, MODELLED_CONDITIONS,
};
pub use host::{EntityRunReport, MapBuild, MapBuildReport, ScriptHost, GDS_ENTRY};
pub use obj::{class_rule, ClassRule};
pub use runtime::{BuildStats, RestoreError, ScriptMain, ScriptSnapshot, STEPS_PER_SECOND};
pub use world::{Camera, RecordingWorld, ScriptWorld};

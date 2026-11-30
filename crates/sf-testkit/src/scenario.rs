// SPDX-License-Identifier: GPL-3.0-or-later
//! Scenarios: the replayable unit of verification (`docs/AGENT_SURFACE.md` §3, test class).
//!
//! Two shapes live here.
//!
//! * The **v1 scenario file** ([`ScenarioFile`], `schema: "openforce.scenario.v1"`) is the
//!   format T17.8 defines: a seed, a map, an input log of simulation commands each carrying the
//!   tick it lands on, a run length, and the assertions a run must satisfy. This module owns the
//!   format and its structural validation only. **Executing** a scenario needs the simulator,
//!   which is layer 3, so the runner lives above this crate (the old one, `sfkit`'s `scenario.run`, is
//!   archived in `archive/sf-sim/` (local only): it ran the retired `sf-sim`'s invented rules).
//! * The **legacy step list** ([`Scenario`], `name`/`seed`/`steps`) is kept for the existing
//!   `sfkit scenario` behaviour. It folds its steps into a replay hash and never touches the
//!   simulator.
//!
//! Determinism is the point of both: the same file must produce the same run.
//!
//! # The v1 scenario file
//!
//! ```json
//! {
//!   "schema": "openforce.scenario.v1",
//!   "id": "probe-walk",
//!   "seed": 2026,
//!   "map": "probe",
//!   "ticks": 31,
//!   "input": [
//!     { "tick": 0,  "command": { "kind": "spawn", "entity": 1, "owner": 1, "at": { "x": 0, "y": 0 } } },
//!     { "tick": 3,  "command": { "kind": "order_move", "entity": 1, "target": { "x": 8, "y": 8 } } }
//!   ],
//!   "assert": {
//!     "final_tick": 31,
//!     "state_hash": "0000000000000000",
//!     "entities": 1,
//!     "entity": [ { "id": 1, "owner": 1, "position": [8, 8], "target": null } ]
//!   }
//! }
//! ```
//!
//! * `schema` — always `openforce.scenario.v1`. A file without a `schema` key is the legacy
//!   step list, not this format.
//! * `id` — a stable name for the run and its report; empty means the runner uses the file stem.
//! * `map` — the world's identity. `map` is recorded and hashed; it is a label on *our*
//!   runs, not a retail map.
//! * `grid` — optional. A synthetic terrain grid for a corpus-free run (the `grid` object
//!   `sim.world.create` accepts). Absent means the grid-less probe world, unchanged.
//! * `avatar` — optional. The **player's own figure**: the `avatar` object `sim.world.create`
//!   accepts (`{x, y, owner}`). Figure 0 is the avatar (`script/GdsDefines.lua:33`: `Avatar =
//!   0`) and no map places it, so a run that wants the player's figure states where it stands.
//!   Absent means the world holds no avatar, unchanged.
//! * `input` — the input log. Each entry is a `tick` and a `command`; the `command` object is
//!   exactly what the registry's `sim.command.apply` accepts under its `command` key. Entries
//!   must be in non-decreasing tick order and every tick must be **below** `ticks`: a command
//!   that would never land is a contradiction, refused at load.
//! * `ticks` — how many ticks to simulate. The run ends **at** this tick, and the final state is
//!   observed there. The world starts at tick 0; at each tick the commands for that tick are
//!   applied, then the world advances one tick — the same delivery order as
//!   `sf_sim::run` (retired, `archive/sf-sim/crate`) so a scenario and an `InputLog` of the same
//!   commands agree.
//! * `assert` — what the run must satisfy. All parts are optional, but an `assert` that asserts
//!   nothing is refused: a check that cannot fail is not a check (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
//!   * `final_tick` — the tick the run must end on.
//!   * `state_hash` — the final state hash, 16 lowercase hex digits (the canonical form the
//!     simulator's `ReplayHash` prints).
//!   * `entities` — the final entity count.
//!   * `entity` — per-entity expectations; omitted fields are not asserted, `"target": null`
//!     asserts the entity has no move order, `figure` asserts the `Creos` id the entity carries
//!     (read out of the dump's `figures` map), and `dialog` asserts the figure's conversation flag
//!     (`unspecified` / `disabled` / `main_quest` / `side_quest`, retired sf-sim, `entity.rs`).
//!     Entity ids must be unique.
//!   * `resources` — what owners must hold: `{owner, resource, amount}`, with the resource named
//!     either the way the database names it (`"wood"`) or by its `ResourceID` (`1`).
//!   * `buildings` — what owners must have built: `{owner, building, count, ready, level, cells}`,
//!     with `building` the database's `BuildingID` (chunk 2029), `ready` the number of those whose
//!     construction has finished, `level` the level every matching building must be at, and
//!     `cells` the exact cells **the** matching building occupies (so `count` must be 1) — the way
//!     a scenario asserts a multi-cell footprint. A building is not counted by `entities`, which
//!     counts every entity.
//!   * `influence` — the influence map at named cells: `{owner, x, y, value}`, decided through
//!     `sim.influence` at the end of the run (retired sf-sim, `influence.rs`).
//!   * `visibility` — visibility and fog at named cells: `{owner, x, y, visible, explored?}`,
//!     decided through `sim.visibility`; `explored` is optional and asserts nothing when absent.
//!   * `combat` — one entity's combat state: `{entity, life?, dead?, hits?, misses?,
//!     damage_dealt?, casting?, cooldown_remaining?}`, read out of the run's `sim.state.dump`
//!     combat section (retired sf-sim, `combat.rs`). Omitted fields assert nothing; a field that
//!     names a row the dump does not carry (a combatant never armed, an attack order never given)
//!     fails with `null`.
//!   * `ai` — one owner's AI plan: `{owner, status?, reason?, commands_issued?, refusals?}`, read
//!     out of the run's `sim.state.dump` AI section (retired sf-sim, `ai.rs`). `status` is one of
//!     `active`/`reached`/`stalled`, `reason` one of the names in [`AI_REASONS`], and a plan the
//!     dump does not carry is `null`, so an assertion on an owner that never attached a plan fails
//!     rather than passes.
//!   * `quest` — one quest book row: `{quest, state?, parent?, sort_order?}`, read out of the
//!     run's `sim.state.dump` quest section (retired sf-sim, `quest.rs`). `state` is one of
//!     [`QUEST_STATES`]; a quest the dump does not carry is `null`, so an assertion on an id the
//!     run never defined fails rather than passes.
//!   * `quest_chain` — one chain's progress: `{quest, stage?, stages?, solved?, awarded_xp?,
//!     awarded_items?}`, from the same section. `stage` is the active stage (equal to `stages`
//!     once solved) and the award figures are the reward rows the completed stages applied.
//!   * `conversation` — whether a figure can be spoken to: `{entity, dialog?, refused?,
//!     reason_contains?}`, decided at the end of the run by the registry's own
//!     `sim.conversation.check`, which refuses a `disabled` figure with `RemoveDialog`'s words and
//!     an `unspecified` one as an explicit unknown. This is the assertion that makes the
//!     conversation flag a **behaviour**: a script clears the flag, and the check refuses.
//!
//! Unknown keys anywhere are refused, so a misspelled field is a load error rather than a
//! silently ignored one. Every refusal names the field it is about; nothing is half-run.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sf_core::error::{Error, ErrorKind, R};
use sf_core::hash::{fnv1a64, ReplayHash};
use std::collections::BTreeSet;
use std::path::Path;

/// One scenario step. `id` names a command from the registry; `params` is its JSON
/// payload (default `{}`).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Step {
    pub id: String,
    #[serde(default)]
    pub params: Value,
}

/// A scenario: a name, a seed, and the ordered steps a replay must reproduce.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Scenario {
    pub name: String,
    pub seed: u64,
    #[serde(default)]
    pub steps: Vec<Step>,
}

/// The outcome of one run. `replay_hash` is the acceptance signal; two runs of the same
/// scenario must produce the same hash, a changed step must move it.
#[derive(Clone, Debug)]
pub struct RunReport {
    pub scenario: String,
    pub seed: u64,
    pub steps: usize,
    pub replay_hash: ReplayHash,
}

impl RunReport {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "scenario": self.scenario,
            "seed": self.seed,
            "steps": self.steps,
            "replay_hash": self.replay_hash.to_string(),
        })
    }
}

/// Fold bytes into an FNV-1a accumulator (kept local so the fold is explicit).
fn fold(mut state: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        state ^= u64::from(b);
        state = state.wrapping_mul(0x0000_0100_0000_01b3);
    }
    state
}

/// Run a scenario. Deterministic by construction: no clock, no threads, no map iteration
/// order. Once real commands are wired (M8+), each step dispatches through the command
/// registry and folds the command's result; the folding contract stays the same.
pub fn run(scenario: &Scenario) -> R<RunReport> {
    let mut state = fnv1a64(b"openforce.scenario.v1");
    let meta = serde_json::to_vec(&serde_json::json!({
        "name": scenario.name,
        "seed": scenario.seed,
    }))
    .map_err(|e| {
        Error::new(ErrorKind::Internal)
            .context("serialise scenario metadata")
            .context(e.to_string())
    })?;
    state = fold(state, &meta);
    for step in &scenario.steps {
        let encoded = serde_json::to_vec(step).map_err(|e| {
            Error::new(ErrorKind::Internal)
                .context(format!("serialise step '{}'", step.id))
                .context(e.to_string())
        })?;
        state = fold(state, &encoded);
    }
    Ok(RunReport {
        scenario: scenario.name.clone(),
        seed: scenario.seed,
        steps: scenario.steps.len(),
        replay_hash: ReplayHash(state),
    })
}

/// Load and run a scenario file.
pub fn run_file(path: &Path) -> R<RunReport> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read scenario {}", path.display()))
            .context(e.to_string())
    })?;
    let scenario: Scenario = serde_json::from_str(&text).map_err(|e| {
        Error::new(ErrorKind::Schema)
            .context(format!("parse scenario {}", path.display()))
            .context(e.to_string())
    })?;
    run(&scenario)
}

// ---------------------------------------------------------------------------------------------
// The v1 scenario file (T17.8).
// ---------------------------------------------------------------------------------------------

/// The `schema` value of the v1 scenario file. A different value is a different format and is
/// refused, never guessed at.
pub const SCHEMA_V1: &str = "openforce.scenario.v1";

/// The largest scenario file that will be read, checked against the file's size before any
/// allocation (`AGENTS.md`, rule "No panics on input": bound every size read from input).
pub const MAX_SCENARIO_BYTES: u64 = 16 * 1024 * 1024;

/// The most input entries one scenario may carry. The runner delivers them one at a time, so
/// this bounds the work a single file can ask for.
pub const MAX_SCENARIO_ENTRIES: usize = 100_000;

/// The longest run one scenario may ask for; it matches the simulator's own `MAX_RUN_TICKS`
/// ceiling, so a scenario can never ask the simulator for a run the simulator would refuse.
pub const MAX_SCENARIO_TICKS: u64 = 10_000_000;

/// The longest map id a scenario may name. It is stored and hashed, so it is bounded like any
/// other count read from input.
pub const MAX_MAP_ID_BYTES: usize = 1024;

/// The most rows one assertion list (`influence`, `visibility`, …) may carry. A chosen ceiling:
/// the runner decides each row by calling a command, so this bounds the work one file can ask
/// for (`AGENTS.md`, rule "No panics on input").
pub const MAX_SCENARIO_ASSERTIONS: usize = 4096;

/// The largest Lua program a scenario's `script` block may carry. The runner hands it to
/// `script.host.run`, which enforces the same bound; this one refuses it at load, before the run
/// starts, so a file is either runnable or not.
pub const MAX_SCRIPT_BYTES: usize = 64 * 1024;

/// The most script figure bindings a scenario's `script` block may carry.
pub const MAX_SCRIPT_BINDINGS: usize = 4096;

/// A v1 scenario file. See the module documentation for the field-by-field description.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioFile {
    /// Always [`SCHEMA_V1`].
    pub schema: String,
    /// A stable name for the run and its report; empty means the runner uses the file stem.
    #[serde(default)]
    pub id: String,
    /// The seed for the world's RNG.
    pub seed: u64,
    /// The map id the world records and hashes.
    pub map: String,
    /// An optional synthetic terrain grid (`sim.world.create`'s `grid` parameter). Present for a
    /// corpus-free scenario that needs terrain — influence and visibility are grid concepts, so a
    /// scenario asserting them needs a grid. Absent means the world is built exactly as before
    /// (a real map when `map_path`-style input is used, else the grid-less probe world), so old
    /// scenario files parse and run unchanged. Its own shape is validated by `sim.world.create`
    /// against that command's published schema, not duplicated here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<Value>,
    /// An optional **avatar** — the player's own figure (the `avatar` object
    /// `sim.world.create` accepts: `{x, y, owner}`).
    ///
    /// Figure 0 is the avatar (`script/GdsDefines.lua:33`: `Avatar = 0`), and no map places it,
    /// so a run that wants the player's figure states where it stands. Absent means the world
    /// holds no avatar, exactly as before, so every earlier scenario file parses and runs
    /// unchanged. Its own shape is validated by `sim.world.create` against that command's
    /// published schema, not duplicated here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<Value>,
    /// The commands to deliver, in delivery order.
    #[serde(default)]
    pub input: Vec<InputEntry>,
    /// A Lua program the run drives the world through (WP-10f). It runs **after** the last input
    /// entry and **before** the final `ticks` step: the script host queues the commands its
    /// action constructors describe and applies them through the registry when the program ends,
    /// so a scenario can assert their effect on the world exactly as it asserts a command's.
    /// Absent means the run is a plain command log, so every earlier scenario file parses and
    /// runs unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<ScriptBlock>,
    /// How many ticks to simulate; the run ends at this tick.
    pub ticks: u64,
    /// What the run must satisfy.
    pub assert: Assertions,
}

/// The `script` block of a v1 scenario: a program and the figure table it needs.
///
/// The program is the Lua 4.0 the game itself runs (`script.host.run`'s `source`). `bind` is the
/// only way a script figure id (`NpcId`) becomes a sim entity: no rule in this tree establishes
/// that hop, so a scenario that drives a figure states it rather than leaving it to a guess.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptBlock {
    /// The program, at most [`MAX_SCRIPT_BYTES`].
    pub source: String,
    /// Script figure id → sim entity id.
    #[serde(default)]
    pub bind: Vec<FigureBinding>,
}

/// One `script.bind` row.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FigureBinding {
    /// The id the script names (`CGdsFigureGoto:new(<npc>, x, y)`).
    pub npc: i64,
    /// The sim entity it names in this run.
    pub entity: u64,
}

/// One line of the input log: a command and the tick it lands on.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputEntry {
    /// The tick the command is delivered on; must be below the scenario's `ticks`.
    pub tick: u64,
    /// The command object, exactly the form `sim.command.apply` takes under its `command` key.
    pub command: Value,
}

/// The assertions a run must satisfy. Every field is optional; an `assert` with none of them is
/// refused at load.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assertions {
    /// The tick the run must end on.
    #[serde(default)]
    pub final_tick: Option<u64>,
    /// The final state hash, in the canonical 16-lowercase-hex form.
    #[serde(default)]
    pub state_hash: Option<String>,
    /// The final number of entities.
    #[serde(default)]
    pub entities: Option<usize>,
    /// Expectations about individual entities.
    #[serde(default)]
    pub entity: Vec<EntityExpectation>,
    /// Expectations about what owners hold (the economy's stock), so a scenario asserts its
    /// outcome directly instead of leaving it to a test beside it.
    #[serde(default)]
    pub resources: Vec<ResourceExpectation>,
    /// Expectations about the buildings owners have placed, so a scenario can assert that
    /// something was built (a building is not an entity a scenario can count with `entities`,
    /// which counts every entity including workers).
    #[serde(default)]
    pub buildings: Vec<BuildingExpectation>,
    /// Expectations about the influence map: the exact value one owner has at one cell
    /// (retired sf-sim, `influence.rs`). The map is derived, so this is decided by asking the
    /// world through `sim.influence` at the end of the run.
    #[serde(default)]
    pub influence: Vec<InfluenceExpectation>,
    /// Expectations about visibility and fog: whether one owner can see a cell, and (optionally)
    /// whether it has explored it.
    #[serde(default)]
    pub visibility: Vec<VisibilityExpectation>,
    /// Expectations about combat: one entity's life, whether it is dead, its attack order's
    /// running totals, whether it is casting and how long its recast cooldown has left
    /// (retired sf-sim, `combat.rs`). Read out of the run's `sim.state.dump` combat section.
    #[serde(default)]
    pub combat: Vec<CombatExpectation>,
    /// Expectations about items and inventories: one figure's stack in a slot, what it has
    /// equipped, and how many stacks and items it holds (retired sf-sim, `item.rs`). Read out
    /// of the run's `sim.state.dump` items section.
    #[serde(default)]
    pub items: Vec<ItemExpectation>,
    /// Expectations about the AI: one owner's plan, its status and reason, and how many commands
    /// it issued and had refused (retired sf-sim, `ai.rs`). Read out of the run's
    /// `sim.state.dump` AI section; a plan the dump does not carry is `null`, which is what makes
    /// "assert a status on an owner that never attached a plan" fail rather than pass.
    #[serde(default)]
    pub ai: Vec<AiExpectation>,
    /// Expectations about the quest book: one row's state (retired sf-sim, `quest.rs`), read
    /// out of the run's `sim.state.dump` quest section. A quest the dump does not carry is
    /// `null`, so an assertion on an id the run never defined fails rather than passes.
    #[serde(default)]
    pub quest: Vec<QuestExpectation>,
    /// Expectations about the quest chains: one chain's stage, whether it is solved and what it
    /// awarded. Read out of the same dump section.
    #[serde(default)]
    pub quest_chain: Vec<QuestChainExpectation>,
    /// Expectations about **conversations**: whether one figure can be spoken to, decided at the
    /// end of the run by asking the registry's own `sim.conversation.check` (`apps/sfkit`), which
    /// refuses a `disabled` figure and an `unspecified` one. This is the reader the conversation
    /// flag exists for: a scenario that clears a figure's flag asserts here that the conversation
    /// is refused, and the reason it is refused is recorded in the event log.
    #[serde(default)]
    pub conversation: Vec<ConversationExpectation>,
}

/// The conversation-flag names an `assert.conversation` row may name, mirroring
/// `sf_sim::DialogFlag`. `sf-testkit` is layer 1 and cannot depend on `sf-sim`, so the list is
/// spelled out here and a test in `sfkit` checks the two agree.
pub const DIALOG_FLAGS: [&str; 4] = ["unspecified", "disabled", "main_quest", "side_quest"];

/// What one figure's conversation must look like at the end of a run. An omitted field asserts
/// nothing; `refused` is the interesting one, because it is decided by the **rule** (a conversation
/// check on a figure the sim will not let you speak to) and not by a flag read back.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationExpectation {
    /// The figure this expectation is about.
    pub entity: u64,
    /// The flag the dump must carry: one of [`DIALOG_FLAGS`].
    #[serde(default)]
    pub dialog: Option<String>,
    /// Whether `sim.conversation.check` must **refuse** a conversation. Omitted asserts nothing.
    #[serde(default)]
    pub refused: Option<bool>,
    /// A phrase the refusal must carry, so an assertion cannot pass on a refusal about something
    /// else (e.g. `"no longer be spoken to"` for a disabled figure, `"[unknown]"` for an
    /// unspecified one).
    #[serde(default)]
    pub reason_contains: Option<String>,
}

impl ConversationExpectation {
    /// True when at least one field of this expectation is actually asserted.
    pub fn asserts_anything(&self) -> bool {
        self.dialog.is_some() || self.refused.is_some() || self.reason_contains.is_some()
    }
}

/// The status names an `assert.ai` row may name, mirroring `sf_sim::AiStatus`. `sf-testkit` is
/// layer 1 and cannot depend on `sf-sim`, so the list is spelled out here and a test in `sfkit`
/// checks the two agree.
pub const AI_STATUSES: [&str; 3] = ["active", "reached", "stalled"];

/// The stop-reason names an `assert.ai` row may name, mirroring `sf_sim::AiStopReason`.
pub const AI_REASONS: [&str; 7] = [
    "goal_reached",
    "no_combatants",
    "no_units",
    "no_workers",
    "no_nodes",
    "no_progress",
    "decision_budget",
];

/// What one owner's AI plan must look like at the end of a run. An omitted field asserts nothing;
/// a present field must match exactly, and a field that names a row the dump does not carry (an
/// owner that never attached a plan) fails with `null`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiExpectation {
    /// The owner whose plan this expectation is about (non-zero: 0 is no owner).
    pub owner: u32,
    /// The plan's status: `active`, `reached` or `stalled`.
    #[serde(default)]
    pub status: Option<String>,
    /// Why the plan stopped: one of [`AI_REASONS`]. A present `null` asserts that the plan has no
    /// reason (it is still active), which is why the option is doubled.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some_option"
    )]
    pub reason: Option<Option<String>>,
    /// Commands the plan issued and the sim applied.
    #[serde(default)]
    pub commands_issued: Option<i64>,
    /// Commands the sim refused (a refusal is counted, never silently ignored).
    #[serde(default)]
    pub refusals: Option<i64>,
}

impl AiExpectation {
    /// True when at least one field of this expectation is actually asserted.
    pub fn asserts_anything(&self) -> bool {
        self.status.is_some()
            || self.reason.is_some()
            || self.commands_issued.is_some()
            || self.refusals.is_some()
    }
}

/// The state names a `assert.quest` row may name, mirroring `sf_sim::QuestState`. `sf-testkit` is
/// layer 1 and cannot depend on `sf-sim`, so the list is spelled out here and a test in `sfkit`
/// checks the two agree.
pub const QUEST_STATES: [&str; 5] = ["unknown", "unsolvable", "known", "active", "solved"];

/// What one quest book row must hold at the end of a run. An omitted field asserts nothing; a
/// present field must match exactly, and a quest the dump does not carry (an id the run never
/// defined) fails with `null`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestExpectation {
    /// The database's `QuestID` (chunk 2061).
    pub quest: u32,
    /// The row's state: one of [`QUEST_STATES`], or a present `null` for "the row is absent".
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some_option"
    )]
    pub state: Option<Option<String>>,
    /// The row's `ParentQuestID` (the chain parent for a stage row).
    #[serde(default)]
    pub parent: Option<u32>,
    /// The row's `SortOrder`.
    #[serde(default)]
    pub sort_order: Option<u32>,
}

impl QuestExpectation {
    /// True when at least one field of this expectation is actually asserted.
    pub fn asserts_anything(&self) -> bool {
        self.state.is_some() || self.parent.is_some() || self.sort_order.is_some()
    }
}

/// What one quest chain must look like at the end of a run. An omitted field asserts nothing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestChainExpectation {
    /// The chain's parent `QuestID` (chunk 2061).
    pub quest: u32,
    /// The active stage, 0-based (equal to `stages` once solved).
    #[serde(default)]
    pub stage: Option<i64>,
    /// How many stages the chain was defined with.
    #[serde(default)]
    pub stages: Option<i64>,
    /// Whether the chain is solved.
    #[serde(default)]
    pub solved: Option<bool>,
    /// The total experience the completed stages awarded (the reward table's `XP`, summed).
    #[serde(default)]
    pub awarded_xp: Option<i64>,
    /// The total item rows the reward rows granted (one per `TransferItem{GiveItem}`).
    #[serde(default)]
    pub awarded_items: Option<i64>,
}

impl QuestChainExpectation {
    /// True when at least one field of this expectation is actually asserted.
    pub fn asserts_anything(&self) -> bool {
        self.stage.is_some()
            || self.stages.is_some()
            || self.solved.is_some()
            || self.awarded_xp.is_some()
            || self.awarded_items.is_some()
    }
}

/// What one entity's combat state must hold at the end of a run. An omitted field asserts nothing;
/// a field that is present must match exactly, and a field that names a row the dump does not carry
/// (a combatant that was never armed, an attack order that was never given) fails with `null`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CombatExpectation {
    /// The entity this expectation is about.
    pub entity: u64,
    /// Life remaining (a combatant's `life`).
    #[serde(default)]
    pub life: Option<i64>,
    /// Whether the combatant is dead (life ≤ 0).
    #[serde(default)]
    pub dead: Option<bool>,
    /// The attack order's landed swings.
    #[serde(default)]
    pub hits: Option<i64>,
    /// The attack order's missed swings.
    #[serde(default)]
    pub misses: Option<i64>,
    /// The attack order's total damage dealt, after resistance.
    #[serde(default)]
    pub damage_dealt: Option<i64>,
    /// Whether a cast is in progress.
    #[serde(default)]
    pub casting: Option<bool>,
    /// Ticks until the entity may cast again (`ready_at − final_tick`, floored at 0). A caster
    /// with no cooldown is 0, which is what "may cast now" already means.
    #[serde(default)]
    pub cooldown_remaining: Option<i64>,
}

impl CombatExpectation {
    /// True when at least one field of this expectation is actually asserted.
    pub fn asserts_anything(&self) -> bool {
        self.life.is_some()
            || self.dead.is_some()
            || self.hits.is_some()
            || self.misses.is_some()
            || self.damage_dealt.is_some()
            || self.casting.is_some()
            || self.cooldown_remaining.is_some()
    }
}

/// What one figure's inventory must hold at the end of a run. An omitted field asserts nothing; a
/// field that is present must match exactly, and a field that names a stack the dump does not carry
/// (an empty slot, an item never picked up) fails with `null`.
///
/// A `slot` asserts the stack in that slot: an empty slot is `null`, which is what makes the
/// assertion fail rather than pass. `equipped_item` asserts what the figure has equipped — a
/// present `null` means "nothing equipped", which is why the option is doubled.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemExpectation {
    /// The figure this expectation is about.
    pub entity: u64,
    /// The slot whose stack is asserted. An empty slot fails with `null`.
    #[serde(default)]
    pub slot: Option<u16>,
    /// The item in the asserted slot, by its database `ItemID` (chunk 2003). Only meaningful with
    /// `slot`.
    #[serde(default)]
    pub item: Option<u16>,
    /// The stack count in the asserted slot. Only meaningful with `slot`.
    #[serde(default)]
    pub count: Option<i64>,
    /// What the figure has equipped, by `ItemID`. A present `null` asserts that nothing is
    /// equipped; omitted asserts nothing.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some_option"
    )]
    pub equipped_item: Option<Option<u16>>,
    /// The sum of every stack's count.
    #[serde(default)]
    pub total_count: Option<i64>,
    /// How many stacks the inventory holds.
    #[serde(default)]
    pub stacks: Option<i64>,
}

impl ItemExpectation {
    /// True when at least one field of this expectation is actually asserted.
    pub fn asserts_anything(&self) -> bool {
        self.slot.is_some()
            || self.equipped_item.is_some()
            || self.total_count.is_some()
            || self.stacks.is_some()
    }
}

/// What one owner's influence map must hold at one cell. A cell the owner has no influence at is
/// an amount of 0, which is a real expectation here.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InfluenceExpectation {
    /// The owner whose map this expectation is about (non-zero: 0 is no owner).
    pub owner: u32,
    pub x: i32,
    pub y: i32,
    /// The exact influence at `(x, y)`.
    pub value: i64,
}

/// What one owner must see (and optionally have explored) at one cell.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisibilityExpectation {
    /// The owner whose fog this expectation is about (non-zero).
    pub owner: u32,
    pub x: i32,
    pub y: i32,
    /// Whether the owner can see the cell now.
    pub visible: bool,
    /// Whether the owner has explored the cell. Omitted asserts nothing.
    #[serde(default)]
    pub explored: Option<bool>,
}

/// What one owner must have built. An omitted field asserts nothing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingExpectation {
    /// The owner whose buildings this expectation is about.
    pub owner: u32,
    /// The building kind, by the database's `BuildingID` (chunk 2029).
    pub building: u16,
    /// The exact number of buildings of that kind the owner has placed.
    pub count: i64,
    /// The exact number of those that have finished construction. Omitted asserts nothing.
    #[serde(default)]
    pub ready: Option<i64>,
    /// The level **every** matching building must be at — the number of upgrades it has completed
    /// (retired sf-sim, `upgrade.rs`). Omitted asserts nothing.
    #[serde(default)]
    pub level: Option<i64>,
    /// The exact cells **the** matching building occupies, absolute and sorted row-major. Present
    /// only when exactly one building matches (`count` must be 1), because a footprint belongs to
    /// one building; this is how a scenario asserts a multi-cell footprint.
    #[serde(default)]
    pub cells: Option<Vec<[i32; 2]>>,
}

/// What one owner must hold at the end of a run. An omitted field asserts nothing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceExpectation {
    /// The owner whose stock this expectation is about.
    pub owner: u32,
    /// The resource, by its database name (`wood`) or its id (`1`).
    pub resource: ResourceRef,
    /// The exact amount held.
    pub amount: i64,
}

/// A resource named either the way the database names it or by its id.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ResourceRef {
    /// The database name, e.g. `"wood"`.
    Name(String),
    /// The database id, e.g. `1`.
    Id(u16),
}

/// What one entity must look like in the final state. An omitted field asserts nothing; a field
/// that is present must match exactly.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityExpectation {
    /// The entity this expectation is about.
    pub id: u64,
    /// The owning player or actor id.
    #[serde(default)]
    pub owner: Option<u32>,
    /// The final position.
    #[serde(default)]
    pub position: Option<[i32; 2]>,
    /// The final facing, in whole degrees.
    #[serde(default)]
    pub facing: Option<u16>,
    /// The movement speed in world units per tick.
    #[serde(default)]
    pub speed: Option<i32>,
    /// The move target: `null` asserts the entity has no order (it arrived); omitted asserts
    /// nothing. The doubled option is what makes "no target" expressible at all.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some_option"
    )]
    pub target: Option<Option<[i32; 2]>>,
    /// The figure the entity carries, by its `Creos` id (retired sf-sim, `figure.rs`), read out
    /// of the run's `sim.state.dump` `figures` map. Omitted asserts nothing; a figure the dump
    /// does not carry (an entity with none) fails with `null`. **A synthetic placement names the
    /// figure directly** (`sim.world.create {grid.figures}`): a corpus-free world has no database
    /// to resolve a map's unit reference through.
    #[serde(default)]
    pub figure: Option<u16>,
    /// The figure's conversation flag, one of [`DIALOG_FLAGS`] (retired sf-sim, `entity.rs`),
    /// read out of the run's `sim.state.dump` entity row. A figure that has never had its flag set
    /// carries `unspecified` — the explicit unknown, which is what makes "this script cleared the
    /// flag" distinguishable from "this script did nothing".
    #[serde(default)]
    pub dialog: Option<String>,
}

/// Wrap a deserialised option in an outer `Some`, so a field that is present as `null` becomes
/// `Some(None)` while a field that is absent stays `None` (from the field's `default`).
fn some_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

impl EntityExpectation {
    /// True when at least one field of this expectation is actually asserted.
    pub fn asserts_anything(&self) -> bool {
        self.owner.is_some()
            || self.position.is_some()
            || self.facing.is_some()
            || self.speed.is_some()
            || self.target.is_some()
            || self.figure.is_some()
            || self.dialog.is_some()
    }
}

impl Assertions {
    /// True when at least one assertion is present.
    pub fn is_empty(&self) -> bool {
        self.final_tick.is_none()
            && self.state_hash.is_none()
            && self.entities.is_none()
            && self.entity.is_empty()
            && self.resources.is_empty()
            && self.buildings.is_empty()
            && self.influence.is_empty()
            && self.visibility.is_empty()
            && self.combat.is_empty()
            && self.items.is_empty()
            && self.ai.is_empty()
            && self.quest.is_empty()
            && self.quest_chain.is_empty()
            && self.conversation.is_empty()
    }
}

impl ScenarioFile {
    /// Parse and validate `text`. A refusal names the field it is about.
    pub fn parse(text: &str) -> R<Self> {
        let scenario: ScenarioFile = serde_json::from_str(text).map_err(|e| {
            Error::new(ErrorKind::Schema)
                .context("scenario file did not parse")
                .context(e.to_string())
        })?;
        scenario.validate()?;
        Ok(scenario)
    }

    /// Read `path` with a size bound, then [`ScenarioFile::parse`].
    pub fn load(path: &Path) -> R<Self> {
        let bytes = read_bounded(path)?;
        let text = std::str::from_utf8(&bytes).map_err(|e| {
            Error::new(ErrorKind::Schema)
                .context(format!("scenario {} is not UTF-8", path.display()))
                .context(e.to_string())
        })?;
        ScenarioFile::parse(text).map_err(|e| {
            // The field is already named; name the file too, so a suite of files is diagnosable.
            Error::new(ErrorKind::Schema)
                .context(format!("in scenario {}", path.display()))
                .context(e.to_string())
        })
    }

    /// The structural checks that never need a simulator. Contradictions are refusals here, not
    /// surprises half-way through a run.
    pub fn validate(&self) -> R<()> {
        if self.schema != SCHEMA_V1 {
            return Err(field(format!(
                "scenario field 'schema': expected '{SCHEMA_V1}', got '{}'",
                self.schema
            )));
        }
        if self.map.trim().is_empty() {
            return Err(field("scenario field 'map' is empty"));
        }
        if self.map.len() > MAX_MAP_ID_BYTES {
            return Err(field(format!(
                "scenario field 'map' is {} bytes; the maximum is {MAX_MAP_ID_BYTES}",
                self.map.len()
            )));
        }
        if self.ticks > MAX_SCENARIO_TICKS {
            return Err(field(format!(
                "scenario field 'ticks' is {}; the maximum is {MAX_SCENARIO_TICKS}",
                self.ticks
            )));
        }
        if self.input.len() > MAX_SCENARIO_ENTRIES {
            return Err(field(format!(
                "scenario field 'input' has {} entries; the maximum is {MAX_SCENARIO_ENTRIES}",
                self.input.len()
            )));
        }
        let mut previous_tick: Option<u64> = None;
        for (index, entry) in self.input.iter().enumerate() {
            if entry.tick >= self.ticks {
                return Err(field(format!(
                    "scenario field 'input[{index}].tick' is {} but the run is only {} ticks long",
                    entry.tick, self.ticks
                )));
            }
            if let Some(previous) = previous_tick {
                if entry.tick < previous {
                    return Err(field(format!(
                        "scenario field 'input[{index}].tick' is {} after {}; the input log must \
                         be in non-decreasing tick order",
                        entry.tick, previous
                    )));
                }
            }
            previous_tick = Some(entry.tick);
            if !entry.command.is_object() {
                return Err(field(format!(
                    "scenario field 'input[{index}].command' must be a JSON object, the form \
                     sim.command.apply takes"
                )));
            }
        }
        if self.assert.is_empty() {
            return Err(field(
                "scenario field 'assert' asserts nothing; a check that cannot fail is not a check",
            ));
        }
        if let Some(script) = &self.script {
            if script.source.trim().is_empty() {
                return Err(field("scenario field 'script.source' is empty"));
            }
            if script.source.len() > MAX_SCRIPT_BYTES {
                return Err(field(format!(
                    "scenario field 'script.source' is {} bytes; the maximum is {MAX_SCRIPT_BYTES}",
                    script.source.len()
                )));
            }
            if script.bind.len() > MAX_SCRIPT_BINDINGS {
                return Err(field(format!(
                    "scenario field 'script.bind' has {} rows; the maximum is {MAX_SCRIPT_BINDINGS}",
                    script.bind.len()
                )));
            }
        }
        if let Some(hash) = &self.assert.state_hash {
            let canonical = hash.len() == 16
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !canonical {
                return Err(field(format!(
                    "scenario field 'assert.state_hash' is '{hash}'; 16 lowercase hex digits are \
                     expected"
                )));
            }
        }
        let mut seen: BTreeSet<u64> = BTreeSet::new();
        for (index, expectation) in self.assert.entity.iter().enumerate() {
            if !expectation.asserts_anything() {
                return Err(field(format!(
                    "scenario field 'assert.entity[{index}]' asserts nothing about entity {}",
                    expectation.id
                )));
            }
            if !seen.insert(expectation.id) {
                return Err(field(format!(
                    "scenario field 'assert.entity[{index}].id' repeats entity {}; each entity may \
                     be expected once",
                    expectation.id
                )));
            }
        }
        let mut seen_buildings: BTreeSet<(u32, u16)> = BTreeSet::new();
        for (index, expectation) in self.assert.buildings.iter().enumerate() {
            if expectation.building == 0 {
                return Err(field(format!(
                    "scenario field 'assert.buildings[{index}].building' is 0, which is not a row \
                     of the building table"
                )));
            }
            if expectation.count < 0 {
                return Err(field(format!(
                    "scenario field 'assert.buildings[{index}].count' is {}; a count cannot be \
                     negative",
                    expectation.count
                )));
            }
            if let Some(ready) = expectation.ready {
                if ready < 0 || ready > expectation.count {
                    return Err(field(format!(
                        "scenario field 'assert.buildings[{index}].ready' is {ready}; it must be \
                         between 0 and the count ({})",
                        expectation.count
                    )));
                }
            }
            if let Some(level) = expectation.level {
                if level < 0 {
                    return Err(field(format!(
                        "scenario field 'assert.buildings[{index}].level' is {level}; a level \
                         cannot be negative"
                    )));
                }
            }
            if let Some(cells) = &expectation.cells {
                if expectation.count != 1 {
                    return Err(field(format!(
                        "scenario field 'assert.buildings[{index}].cells' needs a count of 1 \
                         (it is {}); a footprint belongs to one building",
                        expectation.count
                    )));
                }
                if cells.is_empty() {
                    return Err(field(format!(
                        "scenario field 'assert.buildings[{index}].cells' is empty; name at least \
                         the cell the building stands on"
                    )));
                }
                let mut seen_cells: BTreeSet<(i32, i32)> = BTreeSet::new();
                for cell in cells {
                    if !seen_cells.insert((cell[0], cell[1])) {
                        return Err(field(format!(
                            "scenario field 'assert.buildings[{index}].cells' repeats ({}, {}); \
                             each cell may be expected once",
                            cell[0], cell[1]
                        )));
                    }
                }
            }
            if !seen_buildings.insert((expectation.owner, expectation.building)) {
                return Err(field(format!(
                    "scenario field 'assert.buildings[{index}]' repeats owner {} building {}; each \
                     pair may be expected once",
                    expectation.owner, expectation.building
                )));
            }
        }
        let mut seen_resources: BTreeSet<(u32, String)> = BTreeSet::new();
        for (index, expectation) in self.assert.resources.iter().enumerate() {
            if expectation.amount < 0 {
                return Err(field(format!(
                    "scenario field 'assert.resources[{index}].amount' is {}; an amount cannot be \
                     negative",
                    expectation.amount
                )));
            }
            let label = match &expectation.resource {
                ResourceRef::Name(name) => name.clone(),
                ResourceRef::Id(id) => id.to_string(),
            };
            if !seen_resources.insert((expectation.owner, label.clone())) {
                return Err(field(format!(
                    "scenario field 'assert.resources[{index}]' repeats owner {} resource \
                     '{label}'; each pair may be expected once",
                    expectation.owner
                )));
            }
        }
        if self.assert.influence.len() > MAX_SCENARIO_ASSERTIONS {
            return Err(field(format!(
                "scenario field 'assert.influence' has {} rows; the maximum is \
                 {MAX_SCENARIO_ASSERTIONS}",
                self.assert.influence.len()
            )));
        }
        let mut seen_influence: BTreeSet<(u32, i32, i32)> = BTreeSet::new();
        for (index, expectation) in self.assert.influence.iter().enumerate() {
            if expectation.owner == 0 {
                return Err(field(format!(
                    "scenario field 'assert.influence[{index}].owner' is 0, which is no owner"
                )));
            }
            if expectation.value < 0 {
                return Err(field(format!(
                    "scenario field 'assert.influence[{index}].value' is {}; influence cannot be \
                     negative",
                    expectation.value
                )));
            }
            if !seen_influence.insert((expectation.owner, expectation.x, expectation.y)) {
                return Err(field(format!(
                    "scenario field 'assert.influence[{index}]' repeats owner {} at ({}, {}); \
                     each cell may be expected once",
                    expectation.owner, expectation.x, expectation.y
                )));
            }
        }
        if self.assert.visibility.len() > MAX_SCENARIO_ASSERTIONS {
            return Err(field(format!(
                "scenario field 'assert.visibility' has {} rows; the maximum is \
                 {MAX_SCENARIO_ASSERTIONS}",
                self.assert.visibility.len()
            )));
        }
        let mut seen_visibility: BTreeSet<(u32, i32, i32)> = BTreeSet::new();
        for (index, expectation) in self.assert.visibility.iter().enumerate() {
            if expectation.owner == 0 {
                return Err(field(format!(
                    "scenario field 'assert.visibility[{index}].owner' is 0, which is no owner"
                )));
            }
            if !seen_visibility.insert((expectation.owner, expectation.x, expectation.y)) {
                return Err(field(format!(
                    "scenario field 'assert.visibility[{index}]' repeats owner {} at ({}, {}); \
                     each cell may be expected once",
                    expectation.owner, expectation.x, expectation.y
                )));
            }
        }
        if self.assert.combat.len() > MAX_SCENARIO_ASSERTIONS {
            return Err(field(format!(
                "scenario field 'assert.combat' has {} rows; the maximum is \
                 {MAX_SCENARIO_ASSERTIONS}",
                self.assert.combat.len()
            )));
        }
        let mut seen_combat: BTreeSet<u64> = BTreeSet::new();
        for (index, expectation) in self.assert.combat.iter().enumerate() {
            if !expectation.asserts_anything() {
                return Err(field(format!(
                    "scenario field 'assert.combat[{index}]' asserts nothing about entity {}",
                    expectation.entity
                )));
            }
            if !seen_combat.insert(expectation.entity) {
                return Err(field(format!(
                    "scenario field 'assert.combat[{index}].entity' repeats entity {}; each \
                     entity may be expected once",
                    expectation.entity
                )));
            }
            for (name, value) in [
                ("life", expectation.life),
                ("hits", expectation.hits),
                ("misses", expectation.misses),
                ("damage_dealt", expectation.damage_dealt),
                ("cooldown_remaining", expectation.cooldown_remaining),
            ] {
                if let Some(value) = value {
                    if value < 0 {
                        return Err(field(format!(
                            "scenario field 'assert.combat[{index}].{name}' is {value}; a combat \
                             count cannot be negative"
                        )));
                    }
                }
            }
        }
        if self.assert.items.len() > MAX_SCENARIO_ASSERTIONS {
            return Err(field(format!(
                "scenario field 'assert.items' has {} rows; the maximum is {MAX_SCENARIO_ASSERTIONS}",
                self.assert.items.len()
            )));
        }
        let mut seen_item_slots: BTreeSet<(u64, u16)> = BTreeSet::new();
        for (index, expectation) in self.assert.items.iter().enumerate() {
            if expectation.slot.is_none()
                && (expectation.item.is_some() || expectation.count.is_some())
            {
                return Err(field(format!(
                    "scenario field 'assert.items[{index}]' names an item or a count without a \
                     slot; a stack is asserted at a slot"
                )));
            }
            if !expectation.asserts_anything() {
                return Err(field(format!(
                    "scenario field 'assert.items[{index}]' asserts nothing about entity {}",
                    expectation.entity
                )));
            }
            // Several rows may name one figure (a stack per slot, plus the totals), but a slot may
            // be asserted only once, so two rows cannot contradict each other about one stack.
            if let Some(slot) = expectation.slot {
                if !seen_item_slots.insert((expectation.entity, slot)) {
                    return Err(field(format!(
                        "scenario field 'assert.items[{index}].slot' repeats slot {slot} for entity \
                         {}; each slot may be expected once",
                        expectation.entity
                    )));
                }
            }
            for (name, value) in [
                ("count", expectation.count),
                ("total_count", expectation.total_count),
                ("stacks", expectation.stacks),
            ] {
                if let Some(value) = value {
                    if value < 0 {
                        return Err(field(format!(
                            "scenario field 'assert.items[{index}].{name}' is {value}; an item \
                             count cannot be negative"
                        )));
                    }
                }
            }
        }
        if self.assert.ai.len() > MAX_SCENARIO_ASSERTIONS {
            return Err(field(format!(
                "scenario field 'assert.ai' has {} rows; the maximum is {MAX_SCENARIO_ASSERTIONS}",
                self.assert.ai.len()
            )));
        }
        let mut seen_ai: BTreeSet<u32> = BTreeSet::new();
        for (index, expectation) in self.assert.ai.iter().enumerate() {
            if expectation.owner == 0 {
                return Err(field(format!(
                    "scenario field 'assert.ai[{index}].owner' is 0, which is no owner"
                )));
            }
            if !expectation.asserts_anything() {
                return Err(field(format!(
                    "scenario field 'assert.ai[{index}]' asserts nothing about owner {}",
                    expectation.owner
                )));
            }
            if !seen_ai.insert(expectation.owner) {
                return Err(field(format!(
                    "scenario field 'assert.ai[{index}].owner' repeats owner {}; each owner may be \
                     expected once",
                    expectation.owner
                )));
            }
            if let Some(status) = &expectation.status {
                if !AI_STATUSES.contains(&status.as_str()) {
                    return Err(field(format!(
                        "scenario field 'assert.ai[{index}].status' is '{status}'; the known \
                         statuses are {}",
                        AI_STATUSES.join(", ")
                    )));
                }
            }
            if let Some(Some(reason)) = &expectation.reason {
                if !AI_REASONS.contains(&reason.as_str()) {
                    return Err(field(format!(
                        "scenario field 'assert.ai[{index}].reason' is '{reason}'; the known \
                         reasons are {}",
                        AI_REASONS.join(", ")
                    )));
                }
            }
            for (name, value) in [
                ("commands_issued", expectation.commands_issued),
                ("refusals", expectation.refusals),
            ] {
                if let Some(value) = value {
                    if value < 0 {
                        return Err(field(format!(
                            "scenario field 'assert.ai[{index}].{name}' is {value}; a command \
                             count cannot be negative"
                        )));
                    }
                }
            }
        }
        if self.assert.quest.len() > MAX_SCENARIO_ASSERTIONS {
            return Err(field(format!(
                "scenario field 'assert.quest' has {} rows; the maximum is {MAX_SCENARIO_ASSERTIONS}",
                self.assert.quest.len()
            )));
        }
        let mut seen_quests: BTreeSet<u32> = BTreeSet::new();
        for (index, expectation) in self.assert.quest.iter().enumerate() {
            if expectation.quest == 0 {
                return Err(field(format!(
                    "scenario field 'assert.quest[{index}].quest' is 0, which is not a quest"
                )));
            }
            if !expectation.asserts_anything() {
                return Err(field(format!(
                    "scenario field 'assert.quest[{index}]' asserts nothing about quest {}",
                    expectation.quest
                )));
            }
            if !seen_quests.insert(expectation.quest) {
                return Err(field(format!(
                    "scenario field 'assert.quest[{index}].quest' repeats quest {}; each quest may \
                     be expected once",
                    expectation.quest
                )));
            }
            if let Some(Some(state)) = &expectation.state {
                if !QUEST_STATES.contains(&state.as_str()) {
                    return Err(field(format!(
                        "scenario field 'assert.quest[{index}].state' is '{state}'; the known \
                         states are {}",
                        QUEST_STATES.join(", ")
                    )));
                }
            }
        }
        if self.assert.quest_chain.len() > MAX_SCENARIO_ASSERTIONS {
            return Err(field(format!(
                "scenario field 'assert.quest_chain' has {} rows; the maximum is \
                 {MAX_SCENARIO_ASSERTIONS}",
                self.assert.quest_chain.len()
            )));
        }
        let mut seen_chains: BTreeSet<u32> = BTreeSet::new();
        for (index, expectation) in self.assert.quest_chain.iter().enumerate() {
            if expectation.quest == 0 {
                return Err(field(format!(
                    "scenario field 'assert.quest_chain[{index}].quest' is 0, which is not a quest"
                )));
            }
            if !expectation.asserts_anything() {
                return Err(field(format!(
                    "scenario field 'assert.quest_chain[{index}]' asserts nothing about quest {}",
                    expectation.quest
                )));
            }
            if !seen_chains.insert(expectation.quest) {
                return Err(field(format!(
                    "scenario field 'assert.quest_chain[{index}].quest' repeats quest {}; each \
                     chain may be expected once",
                    expectation.quest
                )));
            }
            for (name, value) in [
                ("stage", expectation.stage),
                ("stages", expectation.stages),
                ("awarded_xp", expectation.awarded_xp),
                ("awarded_items", expectation.awarded_items),
            ] {
                if let Some(value) = value {
                    if value < 0 {
                        return Err(field(format!(
                            "scenario field 'assert.quest_chain[{index}].{name}' is {value}; a \
                             count cannot be negative"
                        )));
                    }
                }
            }
            if let (Some(stage), Some(stages)) = (expectation.stage, expectation.stages) {
                if stage > stages {
                    return Err(field(format!(
                        "scenario field 'assert.quest_chain[{index}].stage' is {stage}, past the \
                         chain's {stages} stages"
                    )));
                }
            }
        }
        if self.assert.conversation.len() > MAX_SCENARIO_ASSERTIONS {
            return Err(field(format!(
                "scenario field 'assert.conversation' has {} rows; the maximum is \
                 {MAX_SCENARIO_ASSERTIONS}",
                self.assert.conversation.len()
            )));
        }
        let mut seen_conversations: BTreeSet<u64> = BTreeSet::new();
        for (index, expectation) in self.assert.conversation.iter().enumerate() {
            if !expectation.asserts_anything() {
                return Err(field(format!(
                    "scenario field 'assert.conversation[{index}]' asserts nothing about entity {}",
                    expectation.entity
                )));
            }
            if !seen_conversations.insert(expectation.entity) {
                return Err(field(format!(
                    "scenario field 'assert.conversation[{index}].entity' repeats entity {}; each \
                     figure may be expected once",
                    expectation.entity
                )));
            }
            if let Some(dialog) = &expectation.dialog {
                if !DIALOG_FLAGS.contains(&dialog.as_str()) {
                    return Err(field(format!(
                        "scenario field 'assert.conversation[{index}].dialog' is '{dialog}'; the \
                         known flags are {}",
                        DIALOG_FLAGS.join(", ")
                    )));
                }
            }
            if expectation.reason_contains.is_some() && expectation.refused != Some(true) {
                return Err(field(format!(
                    "scenario field 'assert.conversation[{index}].reason_contains' needs \
                     'refused': true; a reason is what a refusal says"
                )));
            }
        }
        Ok(())
    }
}

/// One refusal shaped the same way everywhere: a schema error whose text names the field.
fn field(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(message.into())
}

/// Read a file after checking its size, so a hostile path cannot exhaust memory.
pub fn read_bounded(path: &Path) -> R<Vec<u8>> {
    let meta = std::fs::metadata(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("stat scenario {}", path.display()))
            .context(e.to_string())
    })?;
    if !meta.is_file() {
        return Err(
            Error::new(ErrorKind::Schema).context(format!("{} is not a file", path.display()))
        );
    }
    if meta.len() > MAX_SCENARIO_BYTES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "scenario {} is {} bytes; the maximum is {MAX_SCENARIO_BYTES}",
            path.display(),
            meta.len()
        )));
    }
    std::fs::read(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read scenario {}", path.display()))
            .context(e.to_string())
    })
}

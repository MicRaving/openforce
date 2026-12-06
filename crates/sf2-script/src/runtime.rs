// SPDX-License-Identifier: GPL-3.0-or-later
//! The runtime half: the map's script main, its machines and the evaluator.
//!
//! This is the replacement for `CScriptMain`, `CScriptStateMachine`, `CScriptState`,
//! `CScriptTransition`, `CScriptCondition*` and `CScriptAction*` as far as one map's scripts
//! need them. It follows `SF2-SCRIPT.md` entry by entry:
//!
//! - [`ScriptMain::step`] is one GD step, a tenth of a second (`SF2-SCRIPT-STEP`,
//!   `SF2-SCRIPT-TICK`), and walks the machines in the lexicographic order of their
//!   upper-cased script tags.
//! - [`ScriptMain::step_machine`] makes the state's two sweeps: every self transition, then
//!   the first state change that wins (`SF2-SCRIPT-STATE-ORDER`).
//! - A transition is its condition list AND-ed in order with short-circuit
//!   (`SF2-SCRIPT-TRANSITION-EVAL`); on success the state changes, the new state's
//!   conditions are reset, the actions run, and the old state's conditions are reset.
//! - Variables, flags and timers live in the map store, or in a player's store when the
//!   command names one (`SF2-SCRIPT-VARS`); comparisons and the six modify operators follow
//!   `SF2-SCRIPT-VAROPS`; timers are a timestamp plus a running flag (`SF2-SCRIPT-TIMERS`).
//! - `AND`/`OR` are the binary tree GDS builds, short-circuiting left first
//!   (`SF2-SCRIPT-LOGIC`); `NOT` forwards evaluation to its child and inverts the read
//!   (`SF2-SCRIPT-NEGATION`); `SetUpdateInterval` is a gate condition
//!   (`SF2-SCRIPT-INTERVAL`).
//! - `MapValueRandomize` and friends draw from the map's one seeded generator
//!   (`SF2-SCRIPT-RANDOM`).
//!
//! Everything else — every class whose rule the spec does not give — is forwarded to
//! [`ScriptWorld`] by class name, so the decision stays with the game layer and this crate
//! only states what the spec states.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::rc::Rc;

use crate::arg::Arg;
use crate::classes::{ALL_CLASSES, CAMPAIGN_CLASSES};
use crate::world::{Camera, ScriptWorld};

mod state;
pub use state::{ConditionState, RestoreError, ScriptSnapshot};

/// The script system's time unit is the GD step, one tenth of a second
/// (`SF2-SCRIPT-STEP`).
pub const STEPS_PER_SECOND: u64 = 10;

/// A script condition: its immutable rule, the update-interval state, and the cached truth
/// the read slot returns (`SF2-SCRIPT-INTERVAL`, `SF2-SCRIPT-TRANSITION-EVAL`).
pub struct Cond {
    pub class: String,
    pub kind: Rc<CondKind>,
    pub interval: u32,
    pub counter: u32,
    pub truth: bool,
    pub previous: bool,
}

pub type CondRef = Rc<std::cell::RefCell<Cond>>;

/// A condition's rule. Composite nodes hold their children by shared handle, exactly as the
/// engine's `AND`/`OR`/`NOT` nodes hold pointers (`SF2-SCRIPT-LOGIC`).
pub enum CondKind {
    /// `CScriptConditionValue`: compare a stored 32-bit value with a literal (`SF2-SCRIPT-VAROPS`),
    /// or with another stored value (the five-argument constructor).
    Value {
        player: String,
        name: String,
        value: i32,
        compare: Compare,
        other: Option<(String, String)>,
    },
    /// `CScriptConditionTimeElapsed`: `running && steps <= now - timestamp`
    /// (`SF2-SCRIPT-TIMERS`).
    TimerElapsed {
        player: String,
        name: String,
        steps: u32,
    },
    /// `CScriptConditionScriptTagAlive`: any entity carrying the tag is alive
    /// (`SF2-SCRIPT-CMD-FIGUREISDEAD`).
    FigureAlive {
        tag: String,
    },
    /// `CScriptConditionScriptTagInCircleRange` with a fixed point:
    /// `d = sqrt(dx^2 + dy^2) <= range` on the 2-D distance
    /// (`SF2-SCRIPT-CMD-FIGUREISINRANGETOENTITY`).
    InRangePoint {
        tag: String,
        range: f64,
        x: f64,
        y: f64,
    },
    /// The same class with a target entity: the target's *current* position is read on every
    /// evaluation (`SF2-SCRIPT-CMD-FIGUREISINRANGETOENTITY`).
    InRangeTag {
        tag: String,
        target: String,
        range: f64,
    },
    /// `CScriptConditionCutSceneSayEnded`: a one-shot latch on the script main's "say
    /// finished" word, inhibited while the inhibit counter runs
    /// (`SF2-SCRIPT-CMD-CUTSCENESAYISDONE`).
    SayDone,
    /// `CScriptConditionUpdateInterval`: true once every `interval` updates, and the counter
    /// is incremented on every evaluation (`SF2-SCRIPT-INTERVAL`).
    Interval,
    /// `CScriptConditionNOT`: forwards evaluation to the child, inverts the read
    /// (`SF2-SCRIPT-NEGATION`).
    Not(CondRef),
    And(CondRef, CondRef),
    Or(CondRef, CondRef),
    /// A rule this crate does not model: the world answers.
    World {
        class: String,
        args: Vec<Arg>,
    },
    /// A class no campaign builds: a deterministic false that is logged once at build.
    Stub,
}

/// The value condition's operator byte: `0` greater, `1` less, `2` equal
/// (`SF2-SCRIPT-VAROPS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    Greater,
    Less,
    Equal,
}

impl Compare {
    pub fn from_i32(v: i32) -> Option<Compare> {
        match v {
            0 => Some(Compare::Greater),
            1 => Some(Compare::Less),
            2 => Some(Compare::Equal),
            _ => None,
        }
    }

    fn test(self, a: i32, b: i32) -> bool {
        match self {
            Compare::Greater => a > b,
            Compare::Less => a < b,
            Compare::Equal => a == b,
        }
    }
}

/// The value modify action's operator byte: `0` add, `1` subtract, `2` divide, `3` multiply,
/// `4` assign, `5` toggle-as-boolean (`SF2-SCRIPT-VAROPS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modify {
    Add,
    Subtract,
    Divide,
    Multiply,
    Assign,
    Toggle,
}

impl Modify {
    pub fn from_i32(v: i32) -> Option<Modify> {
        match v {
            0 => Some(Modify::Add),
            1 => Some(Modify::Subtract),
            2 => Some(Modify::Divide),
            3 => Some(Modify::Multiply),
            4 => Some(Modify::Assign),
            5 => Some(Modify::Toggle),
            _ => None,
        }
    }

    fn apply(self, current: i32, operand: i32) -> i32 {
        match self {
            Modify::Add => current.wrapping_add(operand),
            Modify::Subtract => current.wrapping_sub(operand),
            // Integer division by zero keeps the value: a script cannot crash the sim.
            Modify::Divide => {
                if operand == 0 {
                    current
                } else {
                    current.wrapping_div(operand)
                }
            }
            Modify::Multiply => current.wrapping_mul(operand),
            Modify::Assign => operand,
            // "value = (current < 1)", i.e. a boolean toggle written as 0/1.
            Modify::Toggle => i32::from(current < 1),
        }
    }
}

/// A script action object.
pub struct Action {
    pub class: String,
    pub kind: Rc<ActionKind>,
    /// `CScriptActionCommandGoto`'s point list, appended by the action's own
    /// `AddGotoPoint`/`AddGotoEntity` (`SF2-SCRIPT-CMD-FIGURERUNTOENTITY`).
    pub goto_points: Vec<GotoPoint>,
    /// `NoSpawnEffect{}` sets `SpawnEffectDisable` on the spawn action it wraps.
    pub effects_off: bool,
    /// Strings appended by the action's own `Add` member: map scripts set
    /// `tModFuncs = { Add = { "'tag'", ... } }` on a cutscene render list, which
    /// `GdsStateMachineSystem.AddTransitionAction` runs as `uAction:Add('tag')`.
    pub added: Vec<String>,
}

pub type ActionRef = Rc<std::cell::RefCell<Action>>;

/// One entry of a goto action's point list.
#[derive(Clone, Debug)]
pub enum GotoPoint {
    Point(f64, f64, f64),
    Entity(String),
}

pub enum ActionKind {
    /// `CScriptActionValueModify` (`SF2-SCRIPT-CMD-MAPFLAGSETTRUE`).
    ValueModify {
        player: String,
        name: String,
        value: i32,
        modify: Modify,
    },
    /// `CScriptActionValueRandom`, including the flag forms with their fixed 0/1 bounds
    /// (`SF2-SCRIPT-RANDOM`).
    ValueRandom {
        player: String,
        name: String,
        min: i32,
        max: i32,
    },
    /// `CScriptActionCounterModify`: the operand is another stored value, and the operator
    /// byte keeps the same six meanings (`SF2-SCRIPT-VAROPS`).
    CounterModify {
        player: String,
        name: String,
        other_player: String,
        other_name: String,
        modify: Modify,
    },
    /// `CScriptActionTimeStampSet` (`SF2-SCRIPT-CMD-ENTITYTIMERSTART`).
    TimerStart { player: String, name: String },
    /// `CScriptActionTimeStampReset`.
    TimerStop { player: String, name: String },
    /// A rule this crate does not model: the world performs it.
    World { args: Vec<Arg> },
    /// A class no campaign builds: a deterministic no-op that was logged once at build.
    Stub,
}

/// A timer record: a timestamp and a running flag (`SF2-SCRIPT-TIMERS`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimerRec {
    pub timestamp: u64,
    pub running: bool,
}

/// One transition of a state.
#[derive(Clone)]
pub struct Transition {
    pub name: String,
    /// `1` when the destination is the source state: a self transition
    /// (`SF2-SCRIPT-TRANSITION`).
    pub self_transition: bool,
    pub to: u32,
    pub conditions: Vec<CondRef>,
    pub actions: Vec<ActionRef>,
}

/// One state of a machine.
pub struct MachineState {
    pub id: u32,
    pub name: String,
    pub transitions: Vec<Transition>,
}

/// The `DoScript` chunk a machine was built by: the file, the tag and the entity kind the
/// host passed (`SF2-SCRIPT-TRACEDIFF`: the identity mapping compares it with the trace's
/// `machine` line). Empty until the host sets it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptContext {
    pub file: String,
    pub tag: String,
    pub platform_script: bool,
    pub entity_type: u32,
}

/// One transition that fired in a step, recorded when [`ScriptMain::record_fires`] is on
/// (`SF2-SCRIPT-TRACEDIFF`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FireEvent {
    /// The script clock after the step's increment: the first step is 1.
    pub step: u64,
    /// The machine's serial.
    pub machine: u32,
    pub from: u32,
    pub to: u32,
    /// The transition's index inside its source state.
    pub index: usize,
    pub conditions: usize,
}

/// One state machine, addressed by its upper-cased script tag (`SF2-SCRIPT-MACHINE`).
pub struct Machine {
    /// The chunk that built this machine.
    pub script: ScriptContext,
    /// The machine's serial: the script main's counter, 1, 2, 3 per map
    /// (`SF2-SCRIPT-MACHINE`). Two machines can share a name; the map keeps the first.
    pub id: u32,
    pub name: String,
    pub log: bool,
    pub serial: u32,
    pub states: BTreeMap<u32, MachineState>,
    /// `+0x44`/`+0x48`: the current state id and pointer. The first state a script adds
    /// becomes the entry state (`SF2-SCRIPT-STATE`).
    pub current: Option<u32>,
    next_state: u32,
}

/// What the build produced, for the lane's report.
#[derive(Clone, Debug, Default)]
pub struct BuildStats {
    pub machines: usize,
    pub states: usize,
    pub transitions: usize,
    pub conditions: usize,
    pub actions: usize,
    /// Objects built per engine class.
    pub classes: BTreeMap<String, usize>,
    /// Classes no table knows: a real build failure.
    pub unknown: BTreeMap<String, usize>,
    /// `ScriptMain` member functions this host answered generically, by name.
    pub methods: BTreeMap<String, usize>,
}

impl BuildStats {
    /// Fold another map's stats into this one.
    pub fn merge(&mut self, other: &BuildStats) {
        self.machines += other.machines;
        self.states += other.states;
        self.transitions += other.transitions;
        self.conditions += other.conditions;
        self.actions += other.actions;
        for (k, v) in &other.classes {
            *self.classes.entry(k.clone()).or_insert(0) += v;
        }
        for (k, v) in &other.unknown {
            *self.unknown.entry(k.clone()).or_insert(0) += v;
        }
        for (k, v) in &other.methods {
            *self.methods.entry(k.clone()).or_insert(0) += v;
        }
    }
}

/// The world calls this crate types: one class → the [`ScriptWorld`] hook its `Execute` reaches
/// (`docs/spec/SF2-SCRIPT.md`, one `SF2-SCRIPT-CMD-*` entry each). Every other class is forwarded
/// by its engine class name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorldCall {
    /// `FigureVanish` (`SF2-SCRIPT-CMD-FIGUREVANISH`).
    Vanish,
    /// `AvatarGoldGive`/`AvatarSilverGive` (`CScriptActionPlayerAddMoney`).
    GiveMoney,
    /// `DialogBegin` (`CScriptActionRequestDialogBegin`).
    BeginDialog,
    /// `CameraTrackPlay` (`SF2-SCRIPT-CMD-CAMERATRACKPLAY`).
    CameraPlay,
    /// `CameraTrackClear` (`SF2-SCRIPT-CMD-CAMERATRACKCLEAR`).
    CameraClear,
    /// `CameraTakeAddToTrack` (`SF2-SCRIPT-CMD-CAMERATAKEADDTOTRACK`).
    CameraAddTake,
    /// `CutsceneSay` (`SF2-SCRIPT-CMD-CUTSCENESAY`).
    CutsceneSay,
    /// `FigureRunToEntity` and the walk/run family (`SF2-SCRIPT-CMD-FIGURERUNTOENTITY`).
    CommandGoto,
    /// The spawn family's shared `Spawn*` shape.
    Spawn,
}

/// The engine classes whose `Execute` reaches a typed world hook, and the hook. The names are the
/// engine's own surface (`sf2_surface.tsv`).
const WORLD_CALLS: &[(&str, WorldCall)] = &[
    ("CScriptActionFigureVanish", WorldCall::Vanish),
    ("CScriptActionPlayerAddMoney", WorldCall::GiveMoney),
    ("CScriptActionRequestDialogBegin", WorldCall::BeginDialog),
    ("CScriptActionCameraTrackBegin", WorldCall::CameraPlay),
    ("CScriptActionCameraTrackEnd", WorldCall::CameraClear),
    ("CScriptActionAddCameraTake", WorldCall::CameraAddTake),
    ("CScriptActionCutSceneSay", WorldCall::CutsceneSay),
    ("CScriptActionCommandGoto", WorldCall::CommandGoto),
    ("CScriptActionPlaceObject", WorldCall::Spawn),
];

/// The prefix every spawn action's class carries (`CScriptActionSpawn*`): the spec's spawn
/// commands share one engine shape, so the prefix is the family's rule.
const SPAWN_CLASS_PREFIX: &str = "CScriptActionSpawn";

/// Which world hook a class's `Execute` reaches, when this crate types it.
fn world_call(class: &str) -> Option<WorldCall> {
    WORLD_CALLS
        .iter()
        .find(|(name, _)| *name == class)
        .map(|(_, call)| *call)
        .or_else(|| {
            class
                .starts_with(SPAWN_CLASS_PREFIX)
                .then_some(WorldCall::Spawn)
        })
}

/// The map's script main: every machine, the map's variable store and timers, the script
/// clock, and the one seeded generator (`SF2-SCRIPT-MACHINE`, `-VARS`, `-RANDOM`).
pub struct ScriptMain {
    pub now: u64,
    rng: Rng,
    /// Every machine the build made, by its serial. A duplicate script tag still builds a
    /// machine (`CScriptStateMachine` is allocated and returned), but the map's map (below)
    /// keeps the first, so the duplicate's states are never stepped
    /// (`src: 0x00982CE0`: `std::map::insert` keeps the existing node).
    pub machines: BTreeMap<u32, Machine>,
    /// The map's machines, by upper-cased script tag: the ones the update walks
    /// (`SF2-SCRIPT-MACHINE`, `SF2-SCRIPT-TICK`).
    pub named: BTreeMap<String, u32>,
    /// One store per player name; `""` is the map's own store (`SF2-SCRIPT-VARS`).
    pub stores: BTreeMap<String, BTreeMap<String, i32>>,
    /// Timer records, by (store, name) (`SF2-SCRIPT-TIMERS`).
    pub timers: BTreeMap<(String, String), TimerRec>,
    /// The "say finished" word and its inhibit counter (`SF2-SCRIPT-CMD-CUTSCENESAYISDONE`).
    pub say_finished: bool,
    pub say_inhibit: u32,
    /// The steps the line being shown still has; 0 when none is shown
    /// (`SF2-SCRIPT-CMD-CUTSCENESAYTIME`).
    pub say_left: u32,
    /// The lengths of the lines waiting behind it, oldest first.
    pub say_queue: Vec<u32>,
    pub stats: BuildStats,
    /// Classes stubbed as no-ops, each logged once.
    pub stubbed: BTreeSet<String>,
    /// Transitions that fired at least once since the map loaded, as
    /// `(machine, from state id, index)`: the opening sequence a run reports.
    pub fired_transitions: BTreeSet<(String, u32, usize)>,
    /// The chunk the host is running now; copied into every machine built meanwhile.
    pub context: ScriptContext,
    /// Record every fired transition into [`ScriptMain::fire_log`] (off by default).
    pub record_fires: bool,
    pub fire_log: Vec<FireEvent>,
    next_machine_serial: u32,
}

impl ScriptMain {
    pub fn new(seed: u64) -> ScriptMain {
        ScriptMain {
            now: 0,
            rng: Rng::new(seed),
            machines: BTreeMap::new(),
            named: BTreeMap::new(),
            stores: BTreeMap::new(),
            timers: BTreeMap::new(),
            say_finished: false,
            say_inhibit: 0,
            say_left: 0,
            say_queue: Vec::new(),
            stats: BuildStats::default(),
            stubbed: BTreeSet::new(),
            fired_transitions: BTreeSet::new(),
            context: ScriptContext::default(),
            record_fires: false,
            fire_log: Vec::new(),
            next_machine_serial: 1,
        }
    }

    /// The engine sets the "say finished" word when a `CutsceneSay` line ends; the condition
    /// clears it when it consumes it (`SF2-SCRIPT-CMD-CUTSCENESAYISDONE`).
    pub fn notify_say_finished(&mut self) {
        self.say_finished = true;
    }

    /// A line of `seconds` of clip begins, or waits behind the line being shown: its start sets
    /// the finished word and holds the condition off for the clip and the tail
    /// (`SF2-SCRIPT-CMD-CUTSCENESAYTIME`).
    pub fn say_line(&mut self, seconds: f32) {
        let steps = ((seconds.max(0.0) + crate::speech::LINE_TAIL_SECONDS) * 10.0).round() as u32;
        if self.say_left > 0 {
            self.say_queue.push(steps);
        } else {
            self.show_line(steps);
        }
    }

    fn show_line(&mut self, steps: u32) {
        self.say_finished = true;
        self.say_inhibit = self.say_inhibit.max(steps);
        self.say_left = steps;
    }

    // ---------------------------------------------------------------- build (Lua side)

    /// `ScriptMain:CreateStateMachine(name, log)` (`SF2-SCRIPT-MACHINE`). A machine serial
    /// comes from the main's own counter, so serials are 1, 2, 3 per map.
    ///
    /// Two scripts with the same tag both build a machine — `src: 0x00982CE0` allocates one
    /// and returns it without checking the map's insert result — but the map entry keeps the
    /// first, so only the first is ever stepped. The returned id is the machine that was
    /// built, exactly as the engine hands the new object back to Lua.
    pub fn create_machine(&mut self, name: &str, log: bool) -> u32 {
        let serial = self.next_machine_serial;
        self.next_machine_serial = self.next_machine_serial.saturating_add(1);
        self.machines.insert(
            serial,
            Machine {
                script: self.context.clone(),
                id: serial,
                name: name.to_string(),
                log,
                serial,
                states: BTreeMap::new(),
                current: None,
                next_state: 1,
            },
        );
        self.named.entry(name.to_string()).or_insert(serial);
        self.stats.machines += 1;
        serial
    }

    /// `machine:AddState(name)` (`SF2-SCRIPT-STATE`). The first state becomes the entry
    /// state.
    pub fn add_state(&mut self, machine: u32, name: &str) -> Result<u32, String> {
        let m = self
            .machines
            .get_mut(&machine)
            .ok_or_else(|| format!("no state machine {machine}"))?;
        let id = m.next_state;
        m.next_state = m.next_state.saturating_add(1);
        if m.states.contains_key(&id) {
            return Err(format!(
                "state id {id} is already used in machine {machine}"
            ));
        }
        m.states.insert(
            id,
            MachineState {
                id,
                name: name.to_string(),
                transitions: Vec::new(),
            },
        );
        if m.current.is_none() {
            m.current = Some(id);
        }
        self.stats.states += 1;
        Ok(id)
    }

    /// `state:AddTransition(name, toState)`: the self flag is the id comparison
    /// (`SF2-SCRIPT-TRANSITION`).
    pub fn add_transition(
        &mut self,
        machine: u32,
        from: u32,
        name: &str,
        to: u32,
    ) -> Result<usize, String> {
        let m = self
            .machines
            .get_mut(&machine)
            .ok_or_else(|| format!("no state machine {machine}"))?;
        if !m.states.contains_key(&to) {
            return Err(format!(
                "machine {machine}: a transition points at state id {to}, which does not exist"
            ));
        }
        let state = m
            .states
            .get_mut(&from)
            .ok_or_else(|| format!("machine {machine} has no state id {from}"))?;
        let index = state.transitions.len();
        state.transitions.push(Transition {
            name: name.to_string(),
            self_transition: from == to,
            to,
            conditions: Vec::new(),
            actions: Vec::new(),
        });
        self.stats.transitions += 1;
        Ok(index)
    }

    /// `transition:AddCondition(cond)`: appended in call order
    /// (`SF2-SCRIPT-LIST`).
    pub fn add_condition(
        &mut self,
        machine: u32,
        from: u32,
        index: usize,
        cond: CondRef,
    ) -> Result<(), String> {
        let t = self.transition_mut(machine, from, index)?;
        t.conditions.push(cond);
        self.stats.conditions += 1;
        Ok(())
    }

    /// `transition:AddAction(action)`, appended in call order (`SF2-SCRIPT-LIST`).
    pub fn add_action(
        &mut self,
        machine: u32,
        from: u32,
        index: usize,
        action: ActionRef,
    ) -> Result<(), String> {
        let t = self.transition_mut(machine, from, index)?;
        t.actions.push(action);
        self.stats.actions += 1;
        Ok(())
    }

    fn transition_mut(
        &mut self,
        machine: u32,
        from: u32,
        index: usize,
    ) -> Result<&mut Transition, String> {
        self.machines
            .get_mut(&machine)
            .and_then(|m| m.states.get_mut(&from))
            .and_then(|s| s.transitions.get_mut(index))
            .ok_or_else(|| format!("machine {machine}: no transition {index} in state id {from}"))
    }

    /// Note one built engine object: its class count, and whether the class is unknown.
    pub fn note_class(&mut self, class: &str) {
        *self.stats.classes.entry(class.to_string()).or_insert(0) += 1;
        if !is_known_class(class) {
            *self.stats.unknown.entry(class.to_string()).or_insert(0) += 1;
        }
    }

    /// Log a class stubbed as a no-op, once.
    pub fn note_stub(&mut self, class: &str) {
        self.stubbed.insert(class.to_string());
    }

    // ------------------------------------------------------------------- variables

    /// The store for `player`, or `None` when the world does not know that player. `""` is
    /// always the map's store (`SF2-SCRIPT-VARS`).
    fn store_mut(
        &mut self,
        player: &str,
        world: &mut dyn ScriptWorld,
    ) -> Option<&mut BTreeMap<String, i32>> {
        if !player.is_empty() && !self.stores.contains_key(player) && !world.player_exists(player) {
            return None;
        }
        Some(self.stores.entry(player.to_string()).or_default())
    }

    /// `resolve player -> store -> entry -> value`. A missing entry **is 0, i.e. false**
    /// (SF2-SCRIPT-VARS: the store has no record until a write, so an unset flag is false) -
    /// which is also what makes the one-time guard work: `EntityFlagIsFalse` has to be true
    /// before its own `SetTrue` writes the 1 (SF2-SCRIPT-ONETIME). A store that cannot be
    /// resolved at all (a player the world does not know) is the error case and answers
    /// `None`, which the condition turns into false.
    pub fn value(&mut self, player: &str, name: &str, world: &mut dyn ScriptWorld) -> Option<i32> {
        let store = self.store_mut(player, world)?;
        Some(store.get(name).copied().unwrap_or(0))
    }

    /// Write a value into the store, creating the entry (`0x00A1FF90`'s insert-or-assign,
    /// `SF2-SCRIPT-VARS`).
    pub fn set_value(&mut self, player: &str, name: &str, value: i32, world: &mut dyn ScriptWorld) {
        if let Some(store) = self.store_mut(player, world) {
            store.insert(name.to_string(), value);
        }
    }

    /// A timer record, when the store is known.
    fn timer(&mut self, player: &str, name: &str, world: &mut dyn ScriptWorld) -> Option<TimerRec> {
        if !player.is_empty() && !self.stores.contains_key(player) && !world.player_exists(player) {
            return None;
        }
        self.timers
            .get(&(player.to_string(), name.to_string()))
            .copied()
    }

    /// `timestamp = now`, `running = 1`; restarting a running timer restarts it
    /// (`SF2-SCRIPT-CMD-ENTITYTIMERSTART`).
    fn timer_start(&mut self, player: &str, name: &str, world: &mut dyn ScriptWorld) {
        if !player.is_empty() && !self.stores.contains_key(player) && !world.player_exists(player) {
            return;
        }
        self.timers.insert(
            (player.to_string(), name.to_string()),
            TimerRec {
                timestamp: self.now,
                running: true,
            },
        );
    }

    /// Clear the running flag; a stopped timer never elapses (`SF2-SCRIPT-TIMERS`).
    fn timer_stop(&mut self, player: &str, name: &str) {
        if let Some(rec) = self.timers.get_mut(&(player.to_string(), name.to_string())) {
            rec.running = false;
        }
    }

    /// One draw of the map's generator, in `0 ..= 0xFFFF` (`SF2-SCRIPT-RANDOM`).
    pub fn draw(&mut self) -> u32 {
        self.rng.next_u16()
    }

    /// `value = min + Round((max - min) * r / 65535)` (`SF2-SCRIPT-RANDOM`).
    pub fn random_between(&mut self, min: i32, max: i32) -> i32 {
        let r = self.draw();
        let span = f64::from(max) - f64::from(min);
        let scaled = span * f64::from(r) / 65535.0;
        let rounded = (scaled + 0.5).floor();
        let value = f64::from(min) + rounded;
        if value <= f64::from(i32::MIN) {
            i32::MIN
        } else if value >= f64::from(i32::MAX) {
            i32::MAX
        } else {
            value as i32
        }
    }

    // ------------------------------------------------------------------ evaluation

    /// One GD step: advance the clock, then every machine in lexicographic name order
    /// (`SF2-SCRIPT-TICK`). Returns how many transitions fired.
    pub fn step(&mut self, world: &mut dyn ScriptWorld) -> u32 {
        self.now = match world.clock() {
            Some(clock) => clock,
            None => self.now.saturating_add(1),
        };
        if self.say_inhibit > 0 {
            self.say_inhibit -= 1;
        }
        // The line shown runs out and the next one waiting begins.
        if self.say_left > 0 {
            self.say_left -= 1;
            if self.say_left == 0 && !self.say_queue.is_empty() {
                let next = self.say_queue.remove(0);
                self.show_line(next);
            }
        }
        let ids: Vec<u32> = self.named.values().copied().collect();
        let mut fired = 0u32;
        for id in ids {
            fired = fired.saturating_add(self.step_machine(id, world));
        }
        world.end_step();
        fired
    }

    /// One machine's pass over its current state (`SF2-SCRIPT-STATE-ORDER`).
    pub fn step_machine(&mut self, id: u32, world: &mut dyn ScriptWorld) -> u32 {
        let Some(current) = self.machines.get(&id).and_then(|m| m.current) else {
            return 0;
        };
        let Some(name) = self.machines.get(&id).map(|m| m.name.clone()) else {
            return 0;
        };
        let Some(transitions) = self
            .machines
            .get(&id)
            .and_then(|m| m.states.get(&current))
            .map(|s| s.transitions.clone())
        else {
            return 0;
        };
        let mut fired = 0u32;
        // Sweep 1: every self transition runs, and its result is otherwise ignored.
        for (i, t) in transitions.iter().enumerate() {
            if !t.self_transition {
                continue;
            }
            if self.transition_fires(t, world) {
                fired = fired.saturating_add(1);
                self.fired_transitions.insert((name.clone(), current, i));
                self.note_fire(id, current, t, i);
                self.run_actions(t, world);
            }
        }
        // Sweep 2: the first state change that wins ends the pass for this machine.
        for (i, t) in transitions.iter().enumerate() {
            if t.self_transition {
                continue;
            }
            if self.transition_fires(t, world) {
                fired = fired.saturating_add(1);
                self.fired_transitions.insert((name.clone(), current, i));
                self.note_fire(id, current, t, i);
                self.enter_state(id, t.to);
                self.reset_state(id, t.to);
                self.run_actions(t, world);
                self.reset_state(id, current);
                return fired;
            }
        }
        fired
    }

    fn note_fire(&mut self, machine: u32, from: u32, t: &Transition, index: usize) {
        if self.record_fires {
            self.fire_log.push(FireEvent {
                step: self.now,
                machine,
                from,
                to: t.to,
                index,
                conditions: t.conditions.len(),
            });
        }
    }

    /// A transition is its condition list AND-ed in order; the first false abandons it
    /// before any further condition is evaluated (`SF2-SCRIPT-TRANSITION-EVAL`).
    pub fn transition_fires(&mut self, t: &Transition, world: &mut dyn ScriptWorld) -> bool {
        for c in &t.conditions {
            if !self.evaluate(c, world) {
                return false;
            }
        }
        true
    }

    /// `Evaluate`: refresh the cached truth, keeping the previous one (`0x009ADD80`).
    pub fn evaluate(&mut self, cond: &CondRef, world: &mut dyn ScriptWorld) -> bool {
        let kind = Rc::clone(&cond.borrow().kind);
        let truth = match &*kind {
            // The NOT node forwards evaluation to its child and inverts only the read.
            CondKind::Not(child) => !self.evaluate(child, world),
            // Left first, short-circuiting the right operand.
            CondKind::And(left, right) => {
                if self.evaluate(left, world) {
                    self.evaluate(right, world)
                } else {
                    false
                }
            }
            CondKind::Or(left, right) => {
                if self.evaluate(left, world) {
                    true
                } else {
                    self.evaluate(right, world)
                }
            }
            // The gate: due = interval <= counter; on due the counter wraps; every evaluation
            // increments it afterwards.
            CondKind::Interval => {
                let mut c = cond.borrow_mut();
                let due = c.interval <= c.counter;
                if due && c.interval > 0 {
                    c.counter %= c.interval;
                }
                c.counter = c.counter.saturating_add(1);
                due
            }
            CondKind::Value {
                player,
                name,
                value,
                compare,
                other,
            } => {
                let left = self.value(player, name, world);
                match left {
                    None => false,
                    Some(stored) => {
                        let right = match other {
                            None => *value,
                            Some((p, n)) => match self.value(p, n, world) {
                                Some(v) => v,
                                None => return self.cache(cond, false),
                            },
                        };
                        compare.test(stored, right)
                    }
                }
            }
            CondKind::TimerElapsed {
                player,
                name,
                steps,
            } => match self.timer(player, name, world) {
                Some(rec) if rec.running => {
                    u64::from(*steps) <= self.now.saturating_sub(rec.timestamp)
                }
                _ => false,
            },
            CondKind::FigureAlive { tag } => world.figure_alive(tag),
            CondKind::InRangePoint { tag, range, x, y } => {
                let mut inside = false;
                for (px, py) in world.figures_with_tag(tag) {
                    let dx = px - x;
                    let dy = py - y;
                    if (dx * dx + dy * dy).sqrt() <= *range {
                        inside = true;
                        break;
                    }
                }
                inside
            }
            CondKind::InRangeTag { tag, target, range } => {
                let mut inside = false;
                if let Some((tx, ty)) = world.figure_position(target) {
                    for (px, py) in world.figures_with_tag(tag) {
                        let dx = px - tx;
                        let dy = py - ty;
                        if (dx * dx + dy * dy).sqrt() <= *range {
                            inside = true;
                            break;
                        }
                    }
                }
                inside
            }
            CondKind::SayDone => {
                if self.say_inhibit > 0 {
                    false
                } else if self.say_finished {
                    self.say_finished = false;
                    true
                } else {
                    false
                }
            }
            CondKind::World { class, args } => world.condition(class, args),
            CondKind::Stub => false,
        };
        self.cache(cond, truth)
    }

    fn cache(&mut self, cond: &CondRef, truth: bool) -> bool {
        let mut c = cond.borrow_mut();
        c.previous = c.truth;
        c.truth = truth;
        truth
    }

    /// Reset a state's transitions: every condition's counter returns to 0
    /// (`0x009AD4A0`, `0x009ADE30`; the exact reset value is **open**, see `SF2-SCRIPT-OPEN`).
    fn reset_state(&mut self, machine: u32, state: u32) {
        let Some(transitions) = self
            .machines
            .get(&machine)
            .and_then(|m| m.states.get(&state))
            .map(|s| s.transitions.clone())
        else {
            return;
        };
        for t in &transitions {
            for c in &t.conditions {
                c.borrow_mut().counter = 0;
            }
        }
    }

    /// `enter state`: look the id up in the state map and store it as the current state
    /// (`0x00989260`, `SF2-SCRIPT-TRANSITION-EVAL`).
    fn enter_state(&mut self, machine: u32, to: u32) {
        if let Some(m) = self.machines.get_mut(&machine) {
            if m.states.contains_key(&to) {
                m.current = Some(to);
            }
        }
    }

    fn run_actions(&mut self, t: &Transition, world: &mut dyn ScriptWorld) {
        for a in &t.actions {
            self.execute(a, world);
        }
    }

    /// `Execute` of one action.
    pub fn execute(&mut self, action: &ActionRef, world: &mut dyn ScriptWorld) {
        let kind = Rc::clone(&action.borrow().kind);
        match &*kind {
            ActionKind::ValueModify {
                player,
                name,
                value,
                modify,
            } => {
                let current = self.value(player, name, world).unwrap_or(0);
                let next = modify.apply(current, *value);
                self.set_value(player, name, next, world);
            }
            ActionKind::ValueRandom {
                player,
                name,
                min,
                max,
            } => {
                let next = self.random_between(*min, *max);
                self.set_value(player, name, next, world);
            }
            ActionKind::CounterModify {
                player,
                name,
                other_player,
                other_name,
                modify,
            } => {
                let Some(operand) = self.value(other_player, other_name, world) else {
                    return;
                };
                // Exchange (`5`) swaps the two stored values instead of toggling a boolean.
                if *modify == Modify::Toggle {
                    if let Some(current) = self.value(player, name, world) {
                        self.set_value(player, name, operand, world);
                        self.set_value(other_player, other_name, current, world);
                    }
                    return;
                }
                let current = self.value(player, name, world).unwrap_or(0);
                let next = modify.apply(current, operand);
                self.set_value(player, name, next, world);
            }
            ActionKind::TimerStart { player, name } => self.timer_start(player, name, world),
            ActionKind::TimerStop { player, name } => self.timer_stop(player, name),
            ActionKind::World { args } => {
                let class = action.borrow().class.clone();
                let added = action.borrow().added.clone();
                let mut all = args.to_vec();
                for s in added {
                    all.push(Arg::str(&s));
                }
                self.dispatch_world_action(&class, &all, action, world);
            }
            ActionKind::Stub => {}
        }
    }

    /// The documented world actions call their typed hook; every other class goes through
    /// [`ScriptWorld::action`] by name.
    fn dispatch_world_action(
        &mut self,
        class: &str,
        args: &[Arg],
        action: &ActionRef,
        world: &mut dyn ScriptWorld,
    ) {
        let text = |i: usize| {
            args.get(i)
                .and_then(Arg::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let Some(call) = world_call(class) else {
            world.action(class, args);
            return;
        };
        match call {
            WorldCall::Vanish => world.vanish(&text(0)),
            WorldCall::GiveMoney => {
                let amount = args.get(1).and_then(Arg::as_int).unwrap_or(0);
                world.give_money(&text(0), amount);
            }
            WorldCall::BeginDialog => world.begin_dialog(&text(0), &text(1)),
            WorldCall::CameraPlay => world.camera(Camera::Play, class, args),
            WorldCall::CameraClear => world.camera(Camera::Clear, class, args),
            WorldCall::CameraAddTake => world.camera(Camera::AddTake, class, args),
            WorldCall::CutsceneSay => {
                world.cutscene_say(
                    &text(0),
                    &text(1),
                    &text(2),
                    args.get(3).and_then(Arg::as_int).unwrap_or(0),
                );
                if let Some(seconds) = world.speech_seconds(&text(0), &text(1)) {
                    self.say_line(seconds);
                }
            }
            WorldCall::CommandGoto => {
                // The point list is appended after construction, so the world receives it with
                // the class and the action's own points (SF2-SCRIPT-CMD-FIGURERUNTOENTITY).
                let points = action.borrow().goto_points.clone();
                let mut all = args.to_vec();
                for p in points {
                    match p {
                        GotoPoint::Point(x, y, z) => {
                            all.push(Arg::Num(x));
                            all.push(Arg::Num(y));
                            all.push(Arg::Num(z));
                        }
                        GotoPoint::Entity(tag) => all.push(Arg::str(&tag)),
                    }
                }
                world.action(class, &all);
            }
            WorldCall::Spawn => {
                let spawn_effect = !action.borrow().effects_off;
                world.spawn(class, args, spawn_effect);
            }
        }
    }

    // -------------------------------------------------------------------- hashing

    /// A canonical text of everything the evaluator can change, for the determinism check.
    pub fn state_text(&self) -> String {
        let mut out = String::with_capacity(256);
        let _ = write!(
            out,
            "now={} rng={} say={}/{} line={}/{:?}",
            self.now,
            self.rng.state(),
            self.say_finished,
            self.say_inhibit,
            self.say_left,
            self.say_queue
        );
        for (player, store) in &self.stores {
            let _ = write!(out, "|store {player:?}");
            for (name, value) in store {
                let _ = write!(out, " {name}={value}");
            }
        }
        for ((player, name), rec) in &self.timers {
            let _ = write!(
                out,
                "|timer {player:?}/{name}={}/{}",
                rec.timestamp, rec.running
            );
        }
        for (name, id) in &self.named {
            let current = self.machines.get(id).map(|m| m.current);
            let _ = write!(out, "|machine {name:?}={current:?}");
        }
        out
    }

    /// FNV-1a over [`ScriptMain::state_text`].
    pub fn state_hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for b in self.state_text().as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }
}

/// The map's one seeded generator. The spec records the engine's 16-bit draw and leaves its
/// seeding open (`SF2-SCRIPT-RANDOM`, `SF2-SCRIPT-OPEN`); OpenForce's rule is one seeded
/// generator per simulation (AGENTS "Determinism"), so this is a xorshift whose low 16 bits
/// are the draw and whose seed comes from the map load.
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng {
            state: if seed == 0 {
                0x9e37_79b9_7f4a_7c15
            } else {
                seed
            },
        }
    }

    pub fn state(&self) -> u64 {
        self.state
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// The engine's `gen(0xFFFF)` (`SF2-SCRIPT-RANDOM`).
    pub fn next_u16(&mut self) -> u32 {
        (self.next_u64() >> 33) as u32 & 0xFFFF
    }
}

/// Is this class one a table knows? A class outside every list is a build-time surprise the
/// host reports (`SF2-SCRIPT-COVERAGE`).
pub fn is_known_class(class: &str) -> bool {
    ALL_CLASSES.contains(&class) || CAMPAIGN_CLASSES.contains(&class)
}

/// Does at least one campaign call a command of this class? Those classes may never be
/// stubbed (`SF2-SCRIPT-COVERAGE`).
pub fn is_campaign_class(class: &str) -> bool {
    CAMPAIGN_CLASSES.contains(&class)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::RecordingWorld;

    fn cond(class: &str, kind: CondKind) -> CondRef {
        Rc::new(std::cell::RefCell::new(Cond {
            class: class.to_string(),
            kind: Rc::new(kind),
            interval: 0,
            counter: 0,
            truth: false,
            previous: false,
        }))
    }

    fn value_cond(player: &str, name: &str, value: i32, compare: Compare) -> CondRef {
        cond(
            "CScriptConditionValue",
            CondKind::Value {
                player: player.to_string(),
                name: name.to_string(),
                value,
                compare,
                other: None,
            },
        )
    }

    fn action(class: &str, kind: ActionKind) -> ActionRef {
        Rc::new(std::cell::RefCell::new(Action {
            class: class.to_string(),
            kind: Rc::new(kind),
            goto_points: Vec::new(),
            effects_off: false,
            added: Vec::new(),
        }))
    }

    fn modify(name: &str, value: i32, modify: Modify) -> ActionRef {
        action(
            "CScriptActionValueModify",
            ActionKind::ValueModify {
                player: String::new(),
                name: name.to_string(),
                value,
                modify,
            },
        )
    }

    #[test]
    fn a_line_holds_the_say_condition_for_its_clip_and_tail_and_lines_queue() {
        let mut main = ScriptMain::new(1);
        let mut world = crate::RecordingWorld::new(true);
        let done = cond("CScriptConditionCutSceneSayEnded", CondKind::SayDone);
        main.say_line(1.0);
        main.say_line(0.4);
        // 15 steps of the first line (1.0 s and the 0.5 s tail), then 9 of the second, which
        // starts when the first runs out.
        let mut at = Vec::new();
        for step in 1..=40u32 {
            main.step(&mut world);
            if main.evaluate(&done, &mut world) {
                at.push(step);
            }
        }
        assert_eq!(at, [24]);
        main.say_line(5.0);
        for _ in 0..54 {
            main.step(&mut world);
        }
        assert!(!main.evaluate(&done, &mut world));
        main.step(&mut world);
        assert!(
            main.evaluate(&done, &mut world),
            "55 steps for a line without a clip"
        );
        assert!(!main.evaluate(&done, &mut world), "once");
    }

    #[test]
    fn one_gd_step_is_a_tenth_of_a_second() {
        // SF2-SCRIPT-STEP: every script-visible duration is in GD steps, one per 0.1 s, so a
        // host runs the script main at 10 Hz.
        assert_eq!(STEPS_PER_SECOND, 10);
    }

    #[test]
    fn the_condition_list_aborts_at_the_first_false_element() {
        // SF2-SCRIPT-TRANSITION-EVAL: no further condition is evaluated and no action runs.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let m = main.create_machine("M", false);
        let a = main.add_state(m, "A").unwrap_or(0);
        let i = main.add_transition(m, a, "[A] (event)", a).unwrap_or(0);
        let first = value_cond("", "mf_missing", 1, Compare::Equal);
        let second = cond(
            "CScriptConditionAnythingElse",
            CondKind::World {
                class: "CScriptConditionAnythingElse".to_string(),
                args: Vec::new(),
            },
        );
        main.add_condition(m, a, i, first).unwrap_or(());
        main.add_condition(m, a, i, second).unwrap_or(());
        assert_eq!(main.step(&mut world), 0);
        assert!(
            world.calls().is_empty(),
            "the second condition was evaluated after the first was false"
        );
    }

    #[test]
    fn a_missing_map_entry_reads_zero_so_an_is_false_guard_is_true() {
        // SF2-SCRIPT-VARS + SF2-SCRIPT-ONETIME: the one-time guard is an
        // EntityFlagIsFalse{Name = "GDS_OneTimeEvent_1_HasTriggered"}, which GDS rewrites to
        // `CScriptConditionValue("", name, 0, equal)` (SF2-SCRIPT-NEGATION).
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let c = value_cond("", "GDS_OneTimeEvent_1_HasTriggered", 0, Compare::Equal);
        assert!(main.evaluate(&c, &mut world));
    }

    #[test]
    fn an_unknown_player_makes_the_condition_false() {
        // SF2-SCRIPT-VARS: "a lookup that fails (unknown player, unknown tag) makes the
        // condition false".
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let c = value_cond("pl_Human9", "af_Anything", 0, Compare::Equal);
        assert!(!main.evaluate(&c, &mut world));
    }

    #[test]
    fn the_three_compare_operators_are_greater_less_and_equal() {
        // SF2-SCRIPT-VAROPS: 0 greater, 1 less, 2 equal, signed 32-bit.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        main.set_value("", "mv_x", 5, &mut world);
        assert!(main.evaluate(&value_cond("", "mv_x", 4, Compare::Greater), &mut world));
        assert!(!main.evaluate(&value_cond("", "mv_x", 5, Compare::Greater), &mut world));
        assert!(main.evaluate(&value_cond("", "mv_x", 6, Compare::Less), &mut world));
        assert!(main.evaluate(&value_cond("", "mv_x", 5, Compare::Equal), &mut world));
        assert!(main.evaluate(&value_cond("", "mv_x", -5, Compare::Greater), &mut world));
    }

    #[test]
    fn the_six_modify_operators_follow_the_enum() {
        // SF2-SCRIPT-VAROPS: add, subtract, divide, multiply, assign, toggle.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        main.execute(&modify("mv_x", 10, Modify::Assign), &mut world);
        assert_eq!(main.value("", "mv_x", &mut world), Some(10));
        main.execute(&modify("mv_x", 5, Modify::Add), &mut world);
        assert_eq!(main.value("", "mv_x", &mut world), Some(15));
        main.execute(&modify("mv_x", 3, Modify::Subtract), &mut world);
        assert_eq!(main.value("", "mv_x", &mut world), Some(12));
        main.execute(&modify("mv_x", 2, Modify::Multiply), &mut world);
        assert_eq!(main.value("", "mv_x", &mut world), Some(24));
        main.execute(&modify("mv_x", 5, Modify::Divide), &mut world);
        assert_eq!(main.value("", "mv_x", &mut world), Some(4));
        // Toggle writes (current < 1): 4 -> 0, then 0 -> 1.
        main.execute(&modify("mv_x", 0, Modify::Toggle), &mut world);
        assert_eq!(main.value("", "mv_x", &mut world), Some(0));
        main.execute(&modify("mv_x", 0, Modify::Toggle), &mut world);
        assert_eq!(main.value("", "mv_x", &mut world), Some(1));
    }

    #[test]
    fn a_divisor_of_zero_leaves_the_value_alone() {
        assert_eq!(Modify::Divide.apply(7, 0), 7);
    }

    #[test]
    fn a_timer_is_a_timestamp_and_a_running_flag() {
        // SF2-SCRIPT-TIMERS: elapsed <=> running and Steps(Seconds) <= now - timestamp.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let start = action(
            "CScriptActionTimeStampSet",
            ActionKind::TimerStart {
                player: String::new(),
                name: "et_t".to_string(),
            },
        );
        let elapsed = cond(
            "CScriptConditionTimeElapsed",
            CondKind::TimerElapsed {
                player: String::new(),
                name: "et_t".to_string(),
                steps: 10,
            },
        );
        assert!(
            !main.evaluate(&elapsed, &mut world),
            "a never-started timer is false"
        );
        main.execute(&start, &mut world);
        assert!(
            !main.evaluate(&elapsed, &mut world),
            "0 steps elapsed of 10"
        );
        for _ in 0..9 {
            main.step(&mut world);
        }
        assert!(
            !main.evaluate(&elapsed, &mut world),
            "9 steps elapsed of 10"
        );
        main.step(&mut world);
        assert!(
            main.evaluate(&elapsed, &mut world),
            "10 steps elapsed of 10"
        );
    }

    #[test]
    fn a_stopped_timer_never_elapses() {
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        main.timer_start("", "et_t", &mut world);
        main.step(&mut world);
        main.timer_stop("", "et_t");
        let elapsed = cond(
            "CScriptConditionTimeElapsed",
            CondKind::TimerElapsed {
                player: String::new(),
                name: "et_t".to_string(),
                steps: 0,
            },
        );
        assert!(!main.evaluate(&elapsed, &mut world));
    }

    #[test]
    fn the_interval_gate_is_due_once_every_n_evaluations() {
        // SF2-SCRIPT-INTERVAL: due = interval <= counter; on due the counter wraps; every
        // evaluation then increments.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let gate = cond("CScriptConditionUpdateInterval", CondKind::Interval);
        {
            let mut c = gate.borrow_mut();
            c.interval = 3;
        }
        let got: Vec<bool> = (0..7).map(|_| main.evaluate(&gate, &mut world)).collect();
        // counter starts at 0: 3<=0 false, then 1, 2, 3<=3 true -> 0 -> 1, ...
        assert_eq!(got, [false, false, false, true, false, false, true]);
    }

    #[test]
    fn set_update_interval_starts_the_counter_at_the_interval() {
        // SF2-SCRIPT-INTERVAL: `SetUpdateInterval(n)` sets the interval and resets the
        // counter to it, so the first evaluation is due.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let gate = cond("CScriptConditionUpdateInterval", CondKind::Interval);
        {
            let mut c = gate.borrow_mut();
            c.interval = 2;
            c.counter = 2;
        }
        assert!(main.evaluate(&gate, &mut world));
        assert!(!main.evaluate(&gate, &mut world));
        assert!(main.evaluate(&gate, &mut world));
    }

    #[test]
    fn and_short_circuits_before_the_right_operand() {
        // SF2-SCRIPT-LOGIC: left first, the right operand is only asked when the left is
        // true. The right operand here is a World query, which the recording world logs.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let left = value_cond("", "mf_missing", 1, Compare::Equal);
        let right = cond(
            "CScriptConditionAnythingElse",
            CondKind::World {
                class: "CScriptConditionAnythingElse".to_string(),
                args: vec![Arg::Int(1)],
            },
        );
        let and = cond(
            "CScriptConditionAND",
            CondKind::And(Rc::clone(&left), Rc::clone(&right)),
        );
        assert!(!main.evaluate(&and, &mut world));
        assert!(world.calls().is_empty(), "the right operand was evaluated");
    }

    #[test]
    fn or_short_circuits_when_the_left_is_true() {
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let left = value_cond("", "mf_missing", 0, Compare::Equal);
        let right = cond(
            "CScriptConditionAnythingElse",
            CondKind::World {
                class: "CScriptConditionAnythingElse".to_string(),
                args: Vec::new(),
            },
        );
        let or = cond(
            "CScriptConditionOR",
            CondKind::Or(Rc::clone(&left), Rc::clone(&right)),
        );
        assert!(main.evaluate(&or, &mut world));
        assert!(world.calls().is_empty(), "the right operand was evaluated");
    }

    #[test]
    fn not_forwards_to_the_child_and_inverts_the_read() {
        // SF2-SCRIPT-NEGATION.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let child = cond(
            "CScriptConditionScriptTagAlive",
            CondKind::FigureAlive {
                tag: "npc".to_string(),
            },
        );
        let not = cond("CScriptConditionNOT", CondKind::Not(Rc::clone(&child)));
        assert!(
            !main.evaluate(&not, &mut world),
            "the child is alive, so NOT is false"
        );
        assert!(child.borrow().truth, "the child was evaluated");
        assert_eq!(world.calls(), ["figure_alive(\"npc\")"]);
        assert!(child.borrow().truth, "the child was evaluated");
    }

    #[test]
    fn a_range_condition_counts_the_boundary_as_inside() {
        // SF2-SCRIPT-CMD-FIGUREISINRANGETOENTITY: d <= Range is inclusive, height ignored.
        struct Fixed;
        impl ScriptWorld for Fixed {
            fn figure_exists(&mut self, _: &str) -> bool {
                true
            }
            fn figures_with_tag(&mut self, _: &str) -> Vec<(f64, f64)> {
                vec![(3.0, 4.0)]
            }
        }
        let mut main = ScriptMain::new(1);
        let mut world = Fixed;
        let at = |range: f64| {
            cond(
                "CScriptConditionScriptTagInCircleRange",
                CondKind::InRangePoint {
                    tag: "npc".to_string(),
                    range,
                    x: 0.0,
                    y: 0.0,
                },
            )
        };
        assert!(main.evaluate(&at(5.0), &mut world));
        assert!(!main.evaluate(&at(4.999), &mut world));
    }

    #[test]
    fn a_missing_range_target_is_false() {
        // SF2-SCRIPT-CMD-FIGUREISINRANGETOENTITY: "A missing target makes the truth false".
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let c = cond(
            "CScriptConditionScriptTagInCircleRange",
            CondKind::InRangeTag {
                tag: "npc".to_string(),
                target: "nobody".to_string(),
                range: 100.0,
            },
        );
        assert!(!main.evaluate(&c, &mut world));
    }

    #[test]
    fn the_say_done_latch_fires_once_per_finished_line() {
        // SF2-SCRIPT-CMD-CUTSCENESAYISDONE: true exactly once per finished line, false while
        // the inhibit counter runs.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let c = cond("CScriptConditionCutSceneSayEnded", CondKind::SayDone);
        assert!(!main.evaluate(&c, &mut world));
        main.notify_say_finished();
        assert!(main.evaluate(&c, &mut world));
        assert!(!main.evaluate(&c, &mut world));
        main.notify_say_finished();
        main.say_inhibit = 2;
        assert!(!main.evaluate(&c, &mut world));
        main.say_inhibit = 0;
        assert!(main.evaluate(&c, &mut world));
    }

    #[test]
    fn the_first_state_a_script_adds_is_the_entry_state() {
        // SF2-SCRIPT-STATE.
        let mut main = ScriptMain::new(1);
        let m = main.create_machine("M", false);
        let a = main.add_state(m, "A").unwrap_or(0);
        let _b = main.add_state(m, "B").unwrap_or(0);
        assert_eq!(main.machines.get(&m).and_then(|m| m.current), Some(a));
    }

    #[test]
    fn a_duplicate_script_tag_builds_an_unstepped_machine() {
        // SF2-SCRIPT-MACHINE: `src: 0x00982CE0` allocates the machine and returns it, and its
        // `std::map::insert` keeps the existing entry, so only the first machine with a tag is
        // ever stepped. Two shipped maps do this (`TUTORIAL` on P500/P501, `QUESTREWARDS` on
        // P501), which is why it is a rule and not an error.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let first = main.create_machine("DUPE", false);
        let second = main.create_machine("DUPE", false);
        assert_ne!(first, second);
        assert_eq!(main.named.get("DUPE"), Some(&first));
        let a = main.add_state(second, "A").unwrap_or(0);
        let i = main
            .add_transition(second, a, "[A] (event)", a)
            .unwrap_or(0);
        let act = modify("mv_x", 1, Modify::Assign);
        main.add_action(second, a, i, act).unwrap_or(());
        assert_eq!(
            main.step(&mut world),
            0,
            "the second machine is not stepped"
        );
        assert_eq!(main.value("", "mv_x", &mut world), Some(0));
    }

    #[test]
    fn a_transition_to_the_same_state_is_a_self_transition() {
        // SF2-SCRIPT-TRANSITION: the flag is the id comparison.
        let mut main = ScriptMain::new(1);
        let m = main.create_machine("M", false);
        let a = main.add_state(m, "A").unwrap_or(0);
        let b = main.add_state(m, "B").unwrap_or(0);
        let self_i = main.add_transition(m, a, "[A] (x)", a).unwrap_or(0);
        let change_i = main.add_transition(m, a, "[A] to [B] (x)", b).unwrap_or(0);
        let transitions = main
            .machines
            .get(&m)
            .and_then(|m| m.states.get(&a))
            .map(|s| s.transitions.clone())
            .unwrap_or_default();
        assert!(transitions
            .get(self_i)
            .map(|t| t.self_transition)
            .unwrap_or(false));
        assert!(!transitions
            .get(change_i)
            .map(|t| t.self_transition)
            .unwrap_or(true));
    }

    #[test]
    fn self_transitions_all_run_and_the_first_state_change_ends_the_pass() {
        // SF2-SCRIPT-STATE-ORDER.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let m = main.create_machine("M", false);
        let a = main.add_state(m, "A").unwrap_or(0);
        let b = main.add_state(m, "B").unwrap_or(0);
        let c = main.add_state(m, "C").unwrap_or(0);
        // Two self transitions whose actions add 1 each.
        for _ in 0..2 {
            let i = main.add_transition(m, a, "[A] (self)", a).unwrap_or(0);
            let act = Rc::new(std::cell::RefCell::new(Action {
                class: "CScriptActionValueModify".to_string(),
                kind: Rc::new(ActionKind::ValueModify {
                    player: String::new(),
                    name: "mv_n".to_string(),
                    value: 1,
                    modify: Modify::Add,
                }),
                goto_points: Vec::new(),
                effects_off: false,
                added: Vec::new(),
            }));
            main.add_action(m, a, i, act).unwrap_or(());
        }
        // Two state changes, in order B then C: only B must win.
        let to_b = main.add_transition(m, a, "[A] to [B]", b).unwrap_or(0);
        let act_b = Rc::new(std::cell::RefCell::new(Action {
            class: "CScriptActionValueModify".to_string(),
            kind: Rc::new(ActionKind::ValueModify {
                player: String::new(),
                name: "mv_which".to_string(),
                value: 2,
                modify: Modify::Assign,
            }),
            goto_points: Vec::new(),
            effects_off: false,
            added: Vec::new(),
        }));
        main.add_action(m, a, to_b, act_b).unwrap_or(());
        let to_c = main.add_transition(m, a, "[A] to [C]", c).unwrap_or(0);
        let act_c = Rc::new(std::cell::RefCell::new(Action {
            class: "CScriptActionValueModify".to_string(),
            kind: Rc::new(ActionKind::ValueModify {
                player: String::new(),
                name: "mv_which".to_string(),
                value: 3,
                modify: Modify::Assign,
            }),
            goto_points: Vec::new(),
            effects_off: false,
            added: Vec::new(),
        }));
        main.add_action(m, a, to_c, act_c).unwrap_or(());

        let fired = main.step(&mut world);
        assert_eq!(fired, 3, "two self transitions and one state change");
        assert_eq!(main.value("", "mv_n", &mut world), Some(2));
        assert_eq!(main.value("", "mv_which", &mut world), Some(2));
        assert_eq!(main.machines.get(&m).and_then(|m| m.current), Some(b));
    }

    #[test]
    fn actions_run_after_the_state_change() {
        // SF2-SCRIPT-TRANSITION-EVAL: on success the current state is set, the new state's
        // conditions are reset, and then the actions execute. A transition that both changes
        // the state and records a world action proves the order the machine kept: the action
        // ran and the machine is in the destination state.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let m = main.create_machine("M", false);
        let a = main.add_state(m, "A").unwrap_or(0);
        let b = main.add_state(m, "B").unwrap_or(0);
        let i = main.add_transition(m, a, "[A] to [B]", b).unwrap_or(0);
        let act = action(
            "CScriptActionFigureVanish",
            ActionKind::World {
                args: vec![Arg::str("npc")],
            },
        );
        main.add_action(m, a, i, act).unwrap_or(());
        assert_eq!(main.step(&mut world), 1);
        assert_eq!(main.machines.get(&m).and_then(|m| m.current), Some(b));
        assert_eq!(world.calls(), ["action CScriptActionFigureVanish(\"npc\")"]);
    }

    #[test]
    fn the_machines_are_stepped_in_the_lexicographic_order_of_their_names() {
        // SF2-SCRIPT-TICK: the machine map is keyed by the upper-cased script tag.
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        main.create_machine("B", false);
        main.create_machine("A", false);
        let names: Vec<&str> = main.named.keys().map(String::as_str).collect();
        assert_eq!(names, ["A", "B"]);
        assert_eq!(main.step(&mut world), 0);
    }

    #[test]
    fn the_randomiser_stays_inside_the_inclusive_range() {
        // SF2-SCRIPT-RANDOM: min + Round((max - min) * r / 65535).
        let mut main = ScriptMain::new(7);
        let mut seen_min = false;
        let mut seen_max = false;
        for _ in 0..10_000 {
            let v = main.random_between(3, 9);
            assert!((3..=9).contains(&v), "{v}");
            seen_min |= v == 3;
            seen_max |= v == 9;
        }
        assert!(seen_min && seen_max);
        assert_eq!(main.random_between(5, 5), 5);
    }

    #[test]
    fn the_same_seed_replays_the_same_random_sequence() {
        let mut a = ScriptMain::new(42);
        let mut b = ScriptMain::new(42);
        let sa: Vec<i32> = (0..16).map(|_| a.random_between(0, 100)).collect();
        let sb: Vec<i32> = (0..16).map(|_| b.random_between(0, 100)).collect();
        assert_eq!(sa, sb);
        assert_ne!(a.state_hash(), ScriptMain::new(43).state_hash());
    }

    #[test]
    fn the_state_hash_moves_with_a_stored_value() {
        let mut main = ScriptMain::new(1);
        let mut world = RecordingWorld::new(true);
        let before = main.state_hash();
        main.set_value("", "mv_x", 1, &mut world);
        assert_ne!(before, main.state_hash());
    }
}

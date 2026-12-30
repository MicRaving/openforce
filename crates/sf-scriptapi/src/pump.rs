// SPDX-License-Identifier: GPL-3.0-or-later
//! The state-machine pump (SCRIPT-01-08, -09, -11, -13, and the T-001 timing of section 7).
//!
//! One call per tick, after `World::step`. Every machine is evaluated in creation order; in its
//! current state the transitions are tried in declaration order and the first whose conditions all
//! hold fires. A fired transition changes the machine's state at once, but its actions go on the
//! command bus and reach the world a fixed number of ticks later ([`ACTION_LATENCY`]).
//!
//! Pollers (SCRIPT-01-13, -T3) do not read the world every tick: a condition asks when the tick
//! is past its last request plus `UpdateInterval` (the request stamp starts at 0, so a fresh
//! platform asks first at `interval + 1` and a loaded one at once) and is false before its first
//! answer. World pollers keep the answer; variable, timer and quest pollers read a shared cache
//! entry that a transition writing the variable drops when it fires.

use std::collections::BTreeMap;

use sf_game::figure::{figure_flags, Cell};
use sf_game::spawn::FIGURE_SLOTS;
use sf_game::World;

use crate::client::ClientState;
use crate::conditions::{self, ItemSearch, ItemSource};
use crate::consts::{compare, operator, transfer};
use crate::coverage::Coverage;
use crate::cutscene::{
    CameraCue, CutLine, Cutscene, CutsceneEvent, FigureEffect, SpeechClock, SPEECH_TAIL_TICKS,
};
use crate::dialog::{DialogEvent, DialogOut};
use crate::model::{DbKind, Kind, Model, Node, NodeId, Val};
use crate::outputs::ScriptOut;
use crate::vars::{Scope, VarValue, Vars};

/// Ticks between a transition firing and its actions reaching the world.
///
/// [trace T-001] The first pump (tick 1) fires every `_INIT` transition and the effects show in
/// the tick-3 record; an event with no conditions fires at pump 2 and shows at tick 4. With this
/// constant at 1 every effect family of the T-001 window is exactly one tick early and at 2 the
/// whole window matches, so 2 is measured, not fitted (SCRIPT-01-41; the engine's order is one
/// command-bus hop: the command leaves after the group trigger and the figure pass applies it in
/// the next tick, CORE-01-05).
pub const ACTION_LATENCY: u64 = 1;

/// Ticks between a transition firing and its variable, timestamp and quest writes reaching the
/// script database: the engine's server executes them before it confirms the transition
/// (0x1F55, 0x00629ED0), and the machine is evaluated again on the next tick, after the
/// confirmation. [save T-001] Two transitions of one machine fired on consecutive ticks store
/// consecutive stamps (`ntRtsSpawnAllowConditions4_1` 9004, `ntRtsSpawnTimer4_1` 9005 in
/// `Grarg~000_Greyfell.sav`): a stamp is the tick the transition fired (SCRIPT-01-T3).
pub const DB_LATENCY: u64 = 1;

/// The `UpdateInterval` of a poller whose script never set one (the `CGdsDbVariable` default,
/// 0x3C, and what the Lua helpers pass for the others).
pub const DEFAULT_INTERVAL: u64 = 60;

/// An action waiting for the bus.
#[derive(Clone, Debug)]
pub(crate) struct Pending {
    pub due: u64,
    pub node: NodeId,
    /// The npc id of the machine that fired it.
    pub npc: u32,
}

/// One transition that fired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fired {
    pub tick: u64,
    pub npc: u32,
    pub transition: String,
    pub to: String,
}

/// A routine hand-back due at a tick: (due, npc).
type Release = (u64, u32);

/// The pump's own state.
#[derive(Debug, Default)]
pub struct PumpState {
    pub(crate) pending: Vec<Pending>,
    /// Npcs whose routine takes them home, due to be handed back to their map owner (tick, npc):
    /// an `OnIdleGoHome` home transition with no owner change of its own releases the figure
    /// (SCRIPT-01-40).
    pub(crate) releases: Vec<Release>,
    /// The tick of the first pump (kept in the saved run state; pollers no longer start from
    /// it, see [`eval_node`]).
    pub(crate) anchor: Option<u64>,
    pub(crate) rng: u64,
    pub fired: Vec<Fired>,
    /// Figures the pump changed or created: (tick, slot, what).
    pub effects: Vec<Effect>,
    /// Commands for the player's UI (talk lines, close), in order.
    pub(crate) dialog: Vec<DialogOut>,
    /// The tick of the latest pump.
    pub(crate) last_tick: u64,
    /// The script-database answers the conditions read (SCRIPT-01-T3).
    pub(crate) db: DbCache,
    /// The cutscene flag, camera programs, lines and script effects (CUTSCENE-01).
    pub(crate) cutscene: Cutscene,
    /// `EffectList` reversed: effect number -> name (`object/object_scripteffects.lua`).
    pub(crate) effect_names: BTreeMap<u32, String>,
    /// Set by a state import: the next pump rebuilds the scripted objects' door leaves.
    pub(crate) restore_leaves: bool,
    /// Set by a state import: the first pump raises the figure event of every npc of the map's
    /// table that has no figure while its own machine waits for that npc's death (SCRIPT-01-45).
    pub(crate) lost_npc_check: bool,
    /// The figures a `Spawn{NotPersistant = TRUE}` made (the engine's "KillOnExit", SAVE-01-R10):
    /// figure slot -> the unit it was made as. They do not stay on the map when it is left.
    pub(crate) non_persistent: BTreeMap<u16, u16>,
    /// The record of each NPC the scripts vanished, for its spawn as itself.
    pub(crate) npc_figures: BTreeMap<u32, sf_game::Figure>,
    /// Object actions the world refused since the last pump: (owner npc, what was refused). The
    /// host turns them into script warnings, so the error ledger shows them (STUBS-007).
    pub(crate) refused: Vec<(u32, String)>,
    /// The map's npc table as the spawn constructor reads it (`CGdsFigureSpawn::CGdsFigureSpawn`,
    /// 0x008D3E00): where each npc stood and the unit and clan it was built with. Captured on the
    /// first pump; a script's `Spawn` whose X or Y is 0 comes back here (the constructor's rule).
    pub(crate) npc_records: BTreeMap<u32, NpcRecord>,
    /// The figure a cutscene line made talk, and the tick its speech ends.
    pub(crate) talking: Option<(u16, u64)>,
    /// The quest table, for what a begin or solve does to the related quests (QUEST-01-4).
    pub(crate) quests: crate::quests::QuestTree,
    /// Experience the scripts handed the player (`TransferXP`).
    pub(crate) experience: u64,
    /// The platform's spawn placement stream (`gds_random`); starts at the platform id.
    pub(crate) spawn_state: u32,
    /// `Outcry` lines for the UI, in order.
    pub(crate) outcries: Vec<Outcry>,
    /// The figure slots that were dead at the last pump (`None` before the first pump after a
    /// start or a load: the figures dead then raise no event).
    pub(crate) dead_seen: Option<std::collections::BTreeSet<u16>>,
    /// The npc ids whose death event arrived in this pump. A machine that changes state in the
    /// same pump keeps the death: the latch is set again in the state it enters (`fire`), so the
    /// five troopers of Liannon's escort can fall in one tick and all reach `NumTroopsDead`
    /// (SIM-22, QUEST-01-8 stall 2). Cleared at the end of the pump.
    pub(crate) deaths_this_pump: Vec<u32>,
    /// The figure slots in use by a live figure at the last pump (`None` before the first pump
    /// after a start or a load: the figures present then raise no appearance event).
    pub(crate) used_seen: Option<std::collections::BTreeSet<u16>>,
    /// The npcs whose figure appeared in this pump, with its cell: the engine's figure event
    /// (0x006C37F0, type 0x0F kind 1) makes `CGdsMain` load `script/p<P>/n<id>.lua` for an npc
    /// that has no machine yet (SCRIPT-01-06, SCRIPT-01-48). `ScriptApi::pump` drains the list
    /// and calls the loader (SIM-20).
    pub(crate) appeared: Vec<(u32, (u32, u32))>,
    /// Figure events the pump's own actions raised this tick (a vanish): (slot, npc id).
    pub(crate) vanished: Vec<(u16, u32)>,
    /// The player's client as the scripts can ask it (SCRIPT-02-05).
    pub(crate) client: ClientState,
    /// Commands for the parts of the game outside the figure world (SCRIPT-02-06).
    pub(crate) outputs: Vec<ScriptOut>,
}

/// The engine class of the `Spawn` action (the class `Spawn{...}` builds, run by `0x008D98E0`).
pub(crate) const SPAWN_CLASS: &str = "CGdsFigureSpawn";

/// One npc of the map's figure table, as the spawn constructor reads it (0x008D3E00).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NpcRecord {
    pub cell: Cell,
    pub unit: u16,
    pub clan: u8,
    /// The owner the npc had when the pump first saw it (the map's, 0 for the npc side): the
    /// owner a routine return gives it back (`OnIdleGoHome`, SCRIPT-01-40).
    pub owner: u16,
    /// The race the npc has now (the map's at first sighting): a script's `ChangeRace` writes it
    /// here too, so the npc's own respawn (`Spawn{UnitId = self}`) comes back with it - Liannon's
    /// Terror from the Deep is race 152 after its change and hostile through the race matrix.
    pub race: u8,
}

/// An `Outcry` line: a figure calls something out (overhead text and the message log).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcry {
    pub tick: u64,
    pub npc: u32,
    pub tag: String,
    pub text: String,
    pub colour: u32,
    /// The script's `Delay` (`GdsActions.lua:861`): TRUE spaces the next outcry three seconds
    /// after this one, FALSE shows the outcries of a dialog or cutscene one right after the
    /// other. The host carries it; the screen that shows the lines applies the spacing.
    pub delay: bool,
}

/// Take `amount` of `take` out of `owner`'s backpack (as many as it holds) and put `amount` of
/// `give` in (0 = nothing), stacking as loot does (LOOT-01-6).
/// How many of `item` the player holds: the backpack's stacks plus every worn copy (the item find
/// of 0x0062C7A0 walks every page; 2, `EquipmentAll`). The worn copies are the avatar's own figure
/// **and** each of the player's heroes (DB `0x7DA`, HERO-01-11) - a waiting hero has only the store,
/// a summoned one wears the same set on its figure.
fn held_items(world: &World, owner: u16, item: u16) -> u32 {
    if item == 0 {
        return 0;
    }
    let bag = world.loot.inventory(owner).map_or(0, |b| b.count(item));
    bag + worn_items(world, owner, item)
}

/// The copies of `item` the player's characters *wear*: the avatar's figure and every hero's worn
/// set (the store, which is what a summoned hero wears; SCRIPT-02-04's "worn slots").
fn worn_items(world: &World, owner: u16, item: u16) -> u32 {
    if item == 0 {
        return 0;
    }
    let avatar = world
        .avatar()
        .filter(|s| world.figure(*s).is_some_and(|f| f.owner == owner))
        .and_then(|s| world.figure(s))
        .map_or(0, |f| {
            f.equipment.iter().filter(|i| **i == item).count() as u32
        });
    let heroes = world
        .heroes
        .equipment
        .iter()
        .filter(|((player, character), _)| *player == owner && *character != 0)
        .flat_map(|(_, worn)| worn.iter())
        .filter(|i| **i == item)
        .count() as u32;
    avatar + heroes
}

fn transfer_item(world: &mut World, owner: u16, take: u16, give: u16, amount: u16) {
    let mut bag = world.loot.inventory(owner).cloned().unwrap_or_default();
    if take != 0 {
        let mut left = amount;
        for entry in bag.entries.iter_mut().filter(|e| e.item == take) {
            let from = entry.count.min(left);
            entry.count -= from;
            left -= from;
        }
        bag.entries.retain(|e| e.count > 0);
        // The engine's find walks the player's **pages**, not the backpack alone (0x0062C7A0's
        // item find, flag 1): an item the avatar wears is taken off too, so a quest item that is
        // worn still completes. The equipment is the avatar's (the player's figure).
        if left > 0 {
            if let Some(slot) = world
                .avatar()
                .filter(|s| world.figure(*s).is_some_and(|f| f.owner == owner))
            {
                let worn: Vec<u8> = world
                    .figure(slot)
                    .map(|f| {
                        f.equipment
                            .iter()
                            .enumerate()
                            .filter(|(_, item)| **item == take)
                            .map(|(at, _)| at as u8)
                            .collect()
                    })
                    .unwrap_or_default();
                for at in worn {
                    if left == 0 {
                        break;
                    }
                    match world.units.clone() {
                        Some(units) => {
                            if let Some(f) = world.figure_mut(slot) {
                                units.unequip(f, at);
                            }
                        }
                        None => {
                            if let Some(f) = world.figure_mut(slot) {
                                if let Some(item) = f.equipment.get_mut(usize::from(at)) {
                                    *item = 0;
                                }
                            }
                        }
                    }
                    left -= 1;
                }
            }
        }
        // The player's **heroes** wear theirs from the store (DB `0x7DA`, character `place + 1`,
        // HERO-01-11) - "every inventory page, the worn slots included" (SCRIPT-02-04), so a quest
        // item a hero wears is taken too (a waiting hero has no figure, its store is all there is).
        if left > 0 {
            let units = world.units.clone();
            let worn: Vec<(u8, u8)> = world
                .heroes
                .equipment
                .iter()
                .filter(|((player, character), _)| *player == owner && *character != 0)
                .flat_map(|((_, character), set)| {
                    set.iter()
                        .enumerate()
                        .filter(|(_, item)| **item == take)
                        .map(move |(at, _)| (*character, at as u8))
                })
                .collect();
            for (character, at) in worn {
                if left == 0 {
                    break;
                }
                if let Some(set) = world.heroes.equipment.get_mut(&(owner, character)) {
                    if let Some(item) = set.get_mut(usize::from(at)) {
                        *item = 0;
                    }
                }
                if let Some(figure) = world.summoned_hero(owner, character.saturating_sub(1)) {
                    match units.clone() {
                        Some(units) => {
                            if let Some(f) = world.figure_mut(figure) {
                                units.unequip(f, at);
                            }
                        }
                        None => {
                            if let Some(f) = world.figure_mut(figure) {
                                if let Some(item) = f.equipment.get_mut(usize::from(at)) {
                                    *item = 0;
                                }
                            }
                        }
                    }
                }
                left -= 1;
            }
        }
    }
    if give != 0 {
        let stackable = world
            .loot
            .catalog
            .as_ref()
            .and_then(|c| c.item(give))
            .is_some_and(|i| i.flags & sf_game::loot::item_flags::STACKABLE != 0);
        world.give_to_bag(&mut bag, give, amount, stackable);
    }
    world.loot.set_inventory(owner, bag);
}

/// A change the pump made to the world.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effect {
    pub tick: u64,
    pub slot: u16,
    pub kind: EffectKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectKind {
    DialogSet,
    DialogCleared,
    Vanished,
    Spawned,
    WalkOrdered,
}

impl PumpState {
    pub fn new() -> PumpState {
        PumpState {
            rng: 0x9E37_79B9_7F4A_7C15,
            ..PumpState::default()
        }
    }

    /// A cold pump for a load (`ScriptApi::import_chunks`): the run state starts afresh, but the
    /// spawn stream (until the blob's own value replaces it) and the
    /// quest table `ScriptApi::new` read from GameData stays - without it `QuestSolve{ActivateNext
    /// Quest}` and every parent/sibling rule of QUEST-01-4 do nothing after a load. `persist.rs`
    /// replaced the whole pump with `PumpState::new()` (two sites) and so lost it (QUEST-001,
    /// found by `a_script_save_in_the_middle_of_the_march_keeps_the_chain`).
    pub fn cold_keeping_setup(&mut self) -> PumpState {
        let mut cold = PumpState::new();
        cold.quests = std::mem::take(&mut self.quests);
        cold.spawn_state = self.spawn_state;
        cold
    }

    fn next_random(&mut self, below: u64) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        if below == 0 {
            0
        } else {
            self.rng % below
        }
    }
}

/// Classes that are not pollers: logical combinations and event conditions.
fn is_logical(class: &str) -> bool {
    matches!(class, "CGdsConditionLogicalAnd" | "CGdsConditionLogicalOr")
}

/// Conditions that read the clock and need no request (SCRIPT-01-T3).
fn is_clock(class: &str) -> bool {
    // `CGdsFigureAlive` never sends a request either: its slot 3 is the empty base (GDS-A: not one
    // of the 2.2 million calls of 0x008E1110 named it), so its test reads the figure table at
    // every evaluation (SCRIPT-01-67). `CGdsFigureJob` shares that slot: its vtable at 0x00BE0970
    // holds the same empty slot-3 function (0x008E7AA0) as FigureAlive's at 0x00BE0930, and its
    // test (slot 13, 0x008E3CB0) reads the figure's job directly.
    matches!(class, "CGdsTimeOfDay" | "CGdsFigureAlive" | "CGdsFigureJob")
}

/// Actions that put the figure on a walk (SCRIPT-01-75: applied with the fire's own pump).
fn is_walk_order(class: &str) -> bool {
    matches!(class, "CGdsFigureGoto")
}

/// Pollers the server answers over the command bus: the request leaves at the end of the tick it
/// is made on and the answer is stored at the next tick's message step, before that tick's
/// pre-pass and evaluation (GDS-A: 40,060 of 40,800 variable requests, all 932 first-time timer
/// requests, 60,117 of 60,527 inventory and 24,900 of 25,843 quest requests are stored exactly one
/// tick after the ask). `CGdsPlayerCashRequest` is one of them: slot 3 0x008E9330 asks through
/// 0x008E1110 (message 0x1F97) and slot 7 0x008E3460 takes the answer 0x1F98, stamps +0x10 and
/// clears the pending word +0x1C; the test 0x008E4200 then reads the cached purse. Every other
/// poller computes its value in the request itself and answers in the same tick (BuildingInRange,
/// FigureHasAggro/HasHealth/InRange*/IsDominated, IsSpeechPlaying, MonumentOccupied,
/// PlayerFigureInRange: 0 ticks in every sample).
fn answers_next_tick(class: &str) -> bool {
    matches!(
        class,
        "CGdsDbVariable"
            | "CGdsDbTimeElapsed"
            | "CGdsQuestBookLookup"
            | "CGdsInventoryLookup"
            | "CGdsPlayerCashRequest"
    )
}

/// Pollers whose answer is dropped after every test of their transition (slot 8, 0x008E62D0):
/// the value is only there on the tick it was read.
fn answer_is_spent(class: &str) -> bool {
    class == "CGdsClanMember"
}

fn is_event(class: &str) -> bool {
    matches!(
        class,
        "CGdsDialogBegin"
            | "CGdsDialogAnswer"
            | "CGdsDialogEnd"
            | "CGdsFigureDeadEvent"
            | "CGdsAvatarLocalTeleport"
    )
}

/// The facts a node's class decides, worked out once when the node is built (see [`Facts`]): the
/// pump's dispatch, the constructor default `UpdateInterval` of the class table (SCRIPT-01-13) and
/// how the answer travels (SCRIPT-01-67). The pump asked all four at every evaluation before
/// (PERF-01-77).
pub(crate) fn facts_of(class: &str) -> crate::model::Facts {
    use crate::model::{DbKind, Facts, Kind};
    Facts {
        kind: if class == "CGdsConditionLogicalAnd" {
            Kind::LogicalAnd
        } else if class == "CGdsConditionLogicalOr" {
            Kind::LogicalOr
        } else if is_event(class) {
            Kind::Event
        } else if is_clock(class) {
            Kind::Clock
        } else {
            Kind::Plain
        },
        interval: crate::persist::default_interval_of(class).unwrap_or(DEFAULT_INTERVAL as u32),
        bus: answers_next_tick(class),
        spent: answer_is_spent(class),
        db: match class {
            "CGdsDbVariable" | "CGdsDbTimeElapsed" => DbKind::Var,
            "CGdsQuestBookLookup" => DbKind::Quest,
            "CGdsPlayerCashRequest" => DbKind::Purse,
            _ => DbKind::None,
        },
    }
}

/// What a condition reads: the world, the variable db and the clock.
#[derive(Clone, Copy)]
struct Reads<'a> {
    world: &'a World,
    vars: &'a Vars,
    items: &'a dyn ItemSource,
    client: &'a ClientState,
    tick: u64,
    /// The first tick the current cutscene line's speech is over (CUTSCENE-01-05).
    speech_until: u64,
    /// The figure lookups answered so far this pump (see [`ReadCache`]).
    cache: &'a ReadCache,
}

impl Reads<'_> {
    /// [`figure_of`] answered from the pump's cache.
    fn figure_of(&self, npc: f64) -> Option<u16> {
        if npc == 0.0 {
            self.avatar_slot()
        } else {
            self.cache.find_npc(self.world, npc as u32)
        }
    }

    /// [`avatar_slot`] answered from the pump's cache.
    fn avatar_slot(&self) -> Option<u16> {
        self.cache.avatar(self.world)
    }

    /// [`avatar_figure`] answered from the pump's cache.
    fn avatar_figure(&self) -> Option<&sf_game::Figure> {
        self.avatar_slot().and_then(|i| self.world.figure(i))
    }

    /// [`player_id`] answered from the pump's cache.
    fn player_id(&self) -> u16 {
        self.avatar_figure().map_or(1, |f| f.owner)
    }
}

/// The answers of the world's figure lookups while the pump only reads the world (PERF-01-69).
///
/// `World::find_npc` scans all 8192 figure slots, and a machine's state asks for the same few
/// figures in every one of its transitions, every tick (the clock-class conditions `FigureAlive`
/// / `FigureJob` read the figure table at each evaluation, SCRIPT-01-67): on the Eloni save the
/// lookups were ~1.2 ms of the 1.5-2.1 ms the machines cost. The world is borrowed shared for
/// the whole span a `ReadCache` lives (the pre-pass and the machines' evaluation), so a cached
/// answer is exactly what a fresh scan would give: nothing else is changed. A new cache is made
/// for every pump.
#[derive(Default)]
pub(crate) struct ReadCache {
    /// The npc id -> slot index of the figures that hold one, built once per pump from the
    /// figure table: `World::find_npc` scans all 8192 slots (and finds nothing when the npc has
    /// no figure), and a pump asks for ~90 different npcs - the clock classes `FigureAlive` /
    /// `FigureJob` read the figure table at every evaluation (SCRIPT-01-67). The index answers
    /// exactly what the scan gives: the lowest used slot whose npc id matches, later slots never
    /// overwrite an earlier one.
    index: std::cell::RefCell<Option<std::collections::BTreeMap<u32, u16>>>,
    avatar: std::cell::Cell<Option<Option<u16>>>,
}

impl ReadCache {
    /// `world.find_npc(npc)`.
    pub(crate) fn find_npc(&self, world: &World, npc: u32) -> Option<u16> {
        if let Some(index) = self.index.borrow().as_ref() {
            return index.get(&npc).copied();
        }
        let mut index: std::collections::BTreeMap<u32, u16> = std::collections::BTreeMap::new();
        for (slot, f) in world.figures() {
            if !f.is_free() && f.npc_id != 0 {
                index.entry(f.npc_id).or_insert(slot);
            }
        }
        let found = index.get(&npc).copied();
        *self.index.borrow_mut() = Some(index);
        found
    }

    /// `world.avatar()`.
    pub(crate) fn avatar(&self, world: &World) -> Option<u16> {
        if let Some(found) = self.avatar.get() {
            return found;
        }
        let found = avatar_slot(world);
        self.avatar.set(Some(found));
        found
    }
}
/// What an event condition waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wanted {
    Dialog(DialogEvent),
    /// `CGdsFigureDeadEvent` (slot 6 0x008E5460): a figure event of type 1, 7 or 8 (a figure,
    /// the avatar, a hero died or vanished; 0x006C37F0) whose npc word equals the condition's.
    FigureDied,
    /// `CGdsAvatarLocalTeleport` (slot 6 0x008E5370): event 0x33, the avatar teleported on the
    /// map.
    AvatarTeleported,
}

/// The latch kind an event condition waits for.
fn wanted_event(node: &Node) -> Option<Wanted> {
    match node.class.as_str() {
        "CGdsDialogBegin" => Some(Wanted::Dialog(DialogEvent::Begin)),
        "CGdsDialogAnswer" => Some(Wanted::Dialog(DialogEvent::Answer(
            node.arg(1).num().unwrap_or(0.0) as u32,
        ))),
        "CGdsDialogEnd" => Some(Wanted::Dialog(DialogEvent::End)),
        "CGdsFigureDeadEvent" => Some(Wanted::FigureDied),
        "CGdsAvatarLocalTeleport" => Some(Wanted::AvatarTeleported),
        _ => None,
    }
}

/// Whether an event condition's own latch is set. Each condition object latches by itself
/// (DIALOG-01-03), so two handlers for one answer id both fire, one pump after the other.
fn event_holds(node: &Node) -> bool {
    wanted_event(node).is_some() && node.latch.is_some() ^ node.negated
}

/// The condition nodes a list reaches, descending through `UND`/`ODER`: the engine hands an
/// event to every condition object of the state's transitions, nested ones included (the P206
/// Urias umspawn gates its `AvatarLocalTeleport` inside `ODER(AvatarLocalTeleport, IsNpcFlag…)`;
/// a nested event that never latches leaves the whole branch false).
fn event_conditions(model: &Model, roots: &[NodeId], out: &mut Vec<NodeId>) {
    for &c in roots {
        let Some(n) = model.nodes.get(c) else {
            continue;
        };
        if is_logical(&n.class) {
            for child in [n.arg(0).node(), n.arg(1).node()].into_iter().flatten() {
                event_conditions(model, &[child], out);
            }
        } else {
            out.push(c);
        }
    }
}

/// Latch the conditions of `machine`'s current state that wait for `wanted` of `npc`: an event
/// is delivered to a machine, and the conditions it is evaluated against are the current
/// state's transitions (DIALOG-01-03, SCRIPT-01-11).
///
/// Returns whether a condition took the message: a machine whose current state has no such
/// condition (the NPC is in a fight state, or has no handler for it) latches nothing.
fn latch_current_state(
    model: &mut Model,
    machine: usize,
    npc: u32,
    wanted: Wanted,
    tick: u64,
) -> bool {
    let Some(current) = model.machines.get(machine).and_then(|m| m.current) else {
        return false;
    };
    let transitions = model
        .states
        .get(current)
        .map(|s| s.transitions.clone())
        .unwrap_or_default();
    let mut conditions: Vec<NodeId> = Vec::new();
    for t in transitions {
        let Some(tr) = model.transitions.get(t) else {
            continue;
        };
        if tr.removed {
            continue;
        }
        event_conditions(model, &tr.conditions, &mut conditions);
    }
    let mut taken = false;
    for c in conditions {
        if let Some(n) = model.nodes.get_mut(c) {
            let same_npc = n.arg(0).num().unwrap_or(0.0) as u32 == npc;
            if same_npc && wanted_event(n) == Some(wanted) {
                if n.latch.is_none() {
                    model.latched.push(c);
                }
                n.latch = Some(tick);
                taken = true;
            }
        }
    }
    taken
}

/// A dialog message for `npc`'s machine (DIALOG-01-03). Returns whether a condition of the
/// machine's current state took it.
pub(crate) fn latch_event(model: &mut Model, npc: u32, event: DialogEvent, tick: u64) -> bool {
    let Some(machine) = model.machines.iter().position(|m| m.npc_id == npc) else {
        return false;
    };
    latch_current_state(model, machine, npc, Wanted::Dialog(event), tick)
}

/// The avatar teleported on the map (event 0x33): every machine's `CGdsAvatarLocalTeleport`
/// conditions in its current state latch.
pub(crate) fn latch_avatar_teleported(model: &mut Model, tick: u64) {
    for machine in 0..model.machines.len() {
        latch_current_state(model, machine, 0, Wanted::AvatarTeleported, tick);
    }
}

/// A figure with npc id `npc` died or vanished: the event goes to every machine (the pre-pass
/// hands each event to every group, SCRIPT-01-09).
fn latch_figure_died(model: &mut Model, npc: u32, tick: u64) {
    for machine in 0..model.machines.len() {
        latch_current_state(model, machine, npc, Wanted::FigureDied, tick);
    }
}

/// After a transition was tested, the answers of [`answer_is_spent`] conditions are gone
/// (slot 8 runs on every condition of a tested transition, SCRIPT-01-11).
fn spend_answers(nodes: &mut [Node], conditions: &[NodeId]) {
    for &c in conditions {
        spend_node(nodes, c);
    }
}

/// [`spend_answers`] for one node and the nodes its arguments name (no allocation).
fn spend_node(nodes: &mut [Node], id: NodeId) {
    let Some(n) = nodes.get_mut(id) else {
        return;
    };
    if n.facts.spent {
        n.cache = None;
    }
    for i in 0..n.args.len() {
        let child = nodes
            .get(id)
            .and_then(|n| n.args.get(i))
            .and_then(Val::node);
        if let Some(child) = child {
            spend_node(nodes, child);
        }
    }
}

/// Whether a condition (or an operand of a logical one) has asked this tick and is waiting for
/// the bus: the engine's `is_pending` (slot 4), which makes the state evaluation skip the
/// transition (0x008EDC30).
fn first_answer_pending(nodes: &[Node], id: NodeId, tick: u64) -> bool {
    let Some(n) = nodes.get(id) else {
        return false;
    };
    if matches!(n.facts.kind, Kind::LogicalAnd | Kind::LogicalOr) {
        return [n.arg(0).node(), n.arg(1).node()]
            .into_iter()
            .flatten()
            .any(|c| first_answer_pending(nodes, c, tick));
    }
    n.facts.bus && n.stamp == Some(tick)
}

/// Slot 8 of the event conditions (0x008E6340: the latch is set to 0) and of the logical
/// conditions that forward it to both operands (0x008E6300, 0x008E6320): the latches of a tested
/// transition's condition tree are gone, whether or not the transition fired.
fn clear_event_latches(nodes: &mut [Node], conditions: &[NodeId]) {
    // No list: the walk is the condition tree itself (an allocation per tested transition was
    // PERF-01-77's other cut on this path).
    for &c in conditions {
        clear_latches_of(nodes, c);
    }
}

/// [`clear_event_latches`] for one node and the nodes its arguments name.
fn clear_latches_of(nodes: &mut [Node], id: NodeId) {
    let Some(n) = nodes.get_mut(id) else {
        return;
    };
    if matches!(n.facts.kind, Kind::LogicalAnd | Kind::LogicalOr) {
        for i in 0..n.args.len() {
            let child = nodes
                .get(id)
                .and_then(|n| n.args.get(i))
                .and_then(Val::node);
            if let Some(child) = child {
                clear_latches_of(nodes, child);
            }
        }
    } else if n.latch.is_some() {
        n.latch = None;
    }
}

/// Drop the latches of every condition of a state's transitions.
fn clear_latches(model: &mut Model, state: usize) {
    let transitions = model
        .states
        .get(state)
        .map(|s| s.transitions.clone())
        .unwrap_or_default();
    for t in transitions {
        let conditions = model
            .transitions
            .get(t)
            .map(|t| t.conditions.clone())
            .unwrap_or_default();
        for c in conditions {
            if let Some(n) = model.nodes.get_mut(c) {
                n.latch = None;
            }
        }
    }
}

fn scope_of(v: &Val) -> Scope {
    // GlobalVariable and NpcVariable are both 0 in the scripts; npc variables carry the npc id
    // in their name (GdsVariables.lua), so only the player scope needs telling apart.
    if v.num() == Some(1.0) {
        Scope::Player
    } else {
        Scope::Global
    }
}

fn compare_values(cur: &VarValue, want: &Val, op: i64) -> bool {
    let ord = match (cur, want) {
        (VarValue::Int(a), Val::Num(b)) => (*a as f64).partial_cmp(b),
        (VarValue::Str(a), Val::Str(b)) => Some(a.as_str().cmp(b.as_str())),
        _ => None,
    };
    let Some(ord) = ord else {
        return op == compare::NOT_EQUAL;
    };
    use std::cmp::Ordering::{Equal, Greater, Less};
    match op {
        compare::EQUAL => ord == Equal,
        compare::LESS => ord == Less,
        compare::LESS_EQUAL => ord != Greater,
        compare::GREATER => ord == Greater,
        compare::GREATER_EQUAL => ord != Less,
        compare::NOT_EQUAL => ord != Equal,
        _ => false,
    }
}

/// The avatar's slot: the player's figure of kind 10 (see [`World::avatar`]).
pub(crate) fn avatar_slot(world: &World) -> Option<u16> {
    world.avatar()
}

/// The avatar's figure.
pub(crate) fn avatar_figure(world: &World) -> Option<&sf_game::Figure> {
    avatar_slot(world).and_then(|i| world.figure(i))
}

/// Where a script effect goes.
enum ScriptTarget {
    Figure(u16),
    /// An object or building by its script id (the start monument 4439).
    Npc(u32),
    Cell(u16, u16),
}

/// The target of `SetEffect` / `StopEffect` from (target type, npc, x, y): a map position for
/// types 4 and 5, else the figure of the npc (0 = the avatar), else the npc's object.
fn effect_target(world: &World, kind: f64, npc: f64, x: f64, y: f64) -> ScriptTarget {
    let cell = |v: f64| v.clamp(0.0, 65_535.0) as u16;
    if kind == 4.0 || kind == 5.0 {
        return ScriptTarget::Cell(cell(x), cell(y));
    }
    match figure_of(world, npc) {
        Some(slot) => ScriptTarget::Figure(slot),
        None => ScriptTarget::Npc(npc.max(0.0) as u32),
    }
}

/// The figure a script's npc argument names, the engine's one resolver for every figure
/// argument (0x008F25D0): npc **0 is the human player's avatar** (`kGdsFigureAvatar`,
/// `GdsDefines.lua:33`), any other value the live figure whose NPC id it is. The `GdsActions.lua`
/// wrappers substitute the machine's own npc for an omitted argument (`params.NpcId = params.NpcId
/// or NpcId`), so an explicit 0 in the data always means the avatar — never "self". A `Goto`
/// on the platform script (`Goto{NpcId = 0}`) therefore walks the avatar, as [trace T-001]'s
/// Greyfell opening does (SCRIPT-01-14).
fn figure_of(world: &World, npc: f64) -> Option<u16> {
    if npc == 0.0 {
        avatar_slot(world)
    } else {
        world.find_npc(npc as u32)
    }
}

/// The object a script's id names, when it is no figure (`CGdsFigureAttack`'s target resolver,
/// 0x008F25D0 -> 0x006AC960: the npc-id map holds figures, map objects and the specials, and a
/// kind-3 target is a map object - RTS-01-122/123). A monument or bindstone the world holds is
/// found by its handler id first, then a map object whose **script id** is `npc` (the `0x1D`
/// record's fifth word, the same id `n0.lua` names for a cutscene object) - and returns the
/// monument's object id when that object is a slot the world keeps in its monument table.
fn monument_object_of(world: &World, npc: f64) -> Option<u16> {
    if npc <= 0.0 || npc > f64::from(u16::MAX) {
        return None;
    }
    let id = npc as u16;
    if world.rts.monuments.contains_key(&id) {
        return Some(id);
    }
    let script_id = npc as u32;
    world
        .map_objects
        .iter()
        .find(|o| o.script_id == script_id)
        .map(|o| o.id)
        .filter(|object| world.rts.monuments.contains_key(object))
}

/// The damage `CGdsKillNpc` deals (0x00757730): the engine's "kill" amount, which also skips
/// the owner's units-lost count (COMBAT-01-06 step 11).
const KILL_DAMAGE: u16 = 0x7FFF;

/// The spell lines `CGdsFigureIsDominated` looks for (0x008E8300).
const DOMINATION_LINES: [u16; 3] = [120, 108, 197];

/// A poller's raw check. `None`: the class has no evaluator yet.
fn raw_check(node: &Node, r: &Reads) -> Option<bool> {
    let num = |i: usize| node.arg(i).num().unwrap_or(0.0);
    match node.class.as_str() {
        // Slot 13 (0x008E3B40): the npc's slot is used and neither DEAD nor RESERVED_ONLY. An
        // npc with **no live figure** (not yet spawned by `SpawnOnlyWhen`, vanished, or gone)
        // has no slot: `FigureAlive` is false and `FigureDead` is true (CUTSCENE-01-14: the Bone
        // Temple's extro begins while Belial is still BORN-DEAD; [trace T-000]).
        "CGdsFigureAlive" => Some(
            r.figure_of(num(0))
                .and_then(|i| r.world.figure(i))
                .is_some_and(|f| {
                    !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                }),
        ),
        "CGdsFigureInRangeCircle" => {
            let f = r.figure_of(num(0)).and_then(|i| r.world.figure(i));
            let (x, y, range) = (num(1), num(2), num(3));
            Some(f.is_some_and(|f| {
                let (dx, dy) = (f64::from(f.cell.x) - x, f64::from(f.cell.y) - y);
                dx * dx + dy * dy <= range * range
            }))
        }
        // Slot 13 (0x008E3CB0): the only job a script can ask for is `kJobIdle` (0; any other
        // value is an engine assertion and answers false). "Idle" is not a job id but a class
        // of them (0x006E3940, sf_game::job::is_idle_class): the figure's current job is in the
        // idle class and the figure has no aggro (record +22 bit 0x1000).
        "CGdsFigureJob" => {
            let f = r.figure_of(num(0)).and_then(|i| r.world.figure(i));
            Some(
                num(1) == 0.0
                    && f.is_some_and(|f| {
                        !f.is_free()
                            && sf_game::job::is_idle_class(f.job.id.0)
                            && !f.has_flag(figure_flags::GOT_AGGRO)
                    }),
            )
        }
        // Slot 3 0x008E8300: a live figure under one of the domination spell lines 120, 108
        // or 197 (the spell table's lines on the figure, SPELL-01).
        "CGdsFigureIsDominated" => Some(r.figure_of(num(0)).is_some_and(|i| {
            r.world.figure(i).is_some_and(|f| {
                !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
            }) && DOMINATION_LINES
                .iter()
                .any(|&l| r.world.has_spell_line(i, l))
        })),
        "CGdsFigureHasHealth" => Some(
            r.figure_of(num(0))
                .and_then(|i| r.world.figure(i))
                .is_some_and(|f| conditions::has_health(f, num(1).clamp(0.0, 255.0) as u8)),
        ),
        "CGdsFigureHasAggro" => Some(
            r.figure_of(num(0))
                .and_then(|i| r.world.figure(i))
                .is_some_and(|f| f.has_flag(figure_flags::GOT_AGGRO)),
        ),
        "CGdsFigureInRangeNpc" => {
            let at = |npc: f64| {
                r.figure_of(npc)
                    .and_then(|i| r.world.figure(i))
                    .map(|f| f.cell)
            };
            Some(match (at(num(0)), at(num(1))) {
                (Some(a), Some(b)) => conditions::within_circle(a, b, num(2).max(0.0) as u16),
                _ => false,
            })
        }
        "CGdsPlayerFigureInRangeCircle" => Some(conditions::player_figure_in_range(
            r.world,
            Cell::new(num(0).max(0.0) as u16, num(1).max(0.0) as u16),
            num(2).max(0.0) as u16,
            conditions::FigureKind::from_script(num(3).max(0.0) as u32),
        )),
        "CGdsMonumentOccupied" => Some(conditions::monument_occupied(
            r.world,
            Cell::new(num(0).max(0.0) as u16, num(1).max(0.0) as u16),
            num(2).max(0.0) as u16,
        )),
        "CGdsBuildingInRangeCircle" => Some(conditions::building_in_range(
            r.world,
            num(0).max(0.0) as u16,
            num(1).max(0.0) as u16,
            num(2).max(0.0) as u16,
            num(3).max(0.0) as u32,
            num(4).max(0.0) as u8,
        )),
        "CGdsClanMember" => {
            Some(conditions::clan_size(r.world, num(0).max(0.0) as u8) >= num(1).max(0.0) as u32)
        }
        "CGdsTimeOfDay" => Some(conditions::time_of_day(
            r.tick,
            num(0) as f32,
            num(1) as f32,
        )),
        "CGdsInventoryLookup" => Some(conditions::inventory_lookup(
            r.items,
            r.world,
            num(0).max(0.0) as u16,
            // The scripts' `EquipmentAll` is `kGtAll` = 2 (SCRIPT-02-01); a nil argument
            // (a script without the Gt package) reads as All too.
            node.arg(2).num().map_or(ItemSearch::All, |m| {
                ItemSearch::from_script(m.max(0.0) as u32)
            }),
            num(3).max(0.0) as u32,
        )),
        // The engine asks the client's sound system (0x008E40E0 reads the answer); here the
        // line's clip length decides (CUTSCENE-01-05).
        "CGdsIsSpeechPlaying" => Some(r.tick < r.speech_until),
        "CGdsFigureHasMana" => Some(
            r.figure_of(num(0))
                .and_then(|i| r.world.figure(i))
                .is_some_and(|f| conditions::has_mana(f, num(1).clamp(0.0, 255.0) as u8)),
        ),
        "CGdsFigureNotInRangeCircle" => {
            let f = r.figure_of(num(0)).and_then(|i| r.world.figure(i));
            let at = Cell::new(num(1).max(0.0) as u16, num(2).max(0.0) as u16);
            Some(f.is_some_and(|f| {
                !f.is_free() && conditions::outside_circle(f.cell, at, num(3).max(0.0) as u16)
            }))
        }
        // (player, level): the player's avatar has at least that level (slot 3 0x008E7490).
        "CGdsAvatarHasLevel" => Some(
            r.avatar_figure()
                .is_some_and(|f| f64::from(f.level) >= num(1)),
        ),
        "CGdsClanLevel" => Some(
            f64::from(conditions::clan_level(
                r.world,
                num(0).clamp(0.0, 255.0) as u8,
            )) >= num(1),
        ),
        "CGdsEnemyUnitInRangeCircle" => {
            // (x, y, range, source npc, unit): npc 0 is the player's avatar.
            let source = if num(3) == 0.0 {
                r.avatar_slot()
            } else {
                r.cache.find_npc(r.world, num(3) as u32)
            };
            Some(source.is_some_and(|s| {
                conditions::enemy_in_circle(
                    r.world,
                    s,
                    Cell::new(num(0).max(0.0) as u16, num(1).max(0.0) as u16),
                    num(2).max(0.0) as u16,
                    num(4).max(0.0) as u16,
                )
            }))
        }
        // (stat, value, base only), on the player's avatar (slot 3 0x008E9580).
        "CGdsPlayerHasAttrib" => Some(r.avatar_figure().is_some_and(|f| {
            conditions::has_attribute(
                f,
                num(0).max(0.0) as u32,
                num(1).max(0.0) as u32,
                num(2) != 0.0,
            )
        })),
        // (stat points, ability points, mode): more unspent points than given (0x008E3520):
        // mode 0 the stat points, 1 the ability points, 2 both.
        "CGdsAdvancementLookUp" => {
            let points = r
                .avatar_figure()
                .and_then(|f| r.world.xp.hero(f.owner))
                .map_or((0.0, 0.0), |h| {
                    (f64::from(h.stat_points), f64::from(h.ability_points))
                });
            let stat = points.0 > num(0);
            let ability = points.1 > num(1);
            Some(match num(2) as i64 {
                0 => stat,
                1 => ability,
                2 => stat && ability,
                _ => false,
            })
        }
        // (unit, amount, no workers): the player owns at least `amount` live figures of the
        // unit (0 = any). The engine's evaluate 0x008E9AF0 walks the player's live figures
        // (free slot at record +0x1C = -1 and flags 0x0A shut out) and, with unit 0, never
        // counts the hero-like kind 9 (hero) or 10 (avatar); with `no workers` it counts only
        // kinds 9..=12 (0x006C4DD0 through the `(kind - 9) > 3` revert), so 11 (unit-table
        // figure) and 12 (pet) - a worker (kind 2), a merchant (17) or a tower crew (28) is
        // left out. With a unit id set it counts every figure of that id, kinds unfiltered.
        // (SCRIPT-02-22.)
        "CGdsRTSUnitExists" => {
            let owner = r.avatar_figure().map(|f| f.owner);
            let unit = num(0).max(0.0) as u16;
            let no_workers = num(2) != 0.0;
            let skip = figure_flags::DEAD | figure_flags::RESERVED_ONLY;
            let count = r
                .world
                .figures()
                .filter(|(_, f)| {
                    Some(f.owner) == owner
                        && !f.is_free()
                        && f.flags & skip == 0
                        && if unit == 0 {
                            let kind = f.job.task;
                            if kind == sf_game::figure::KIND_HERO
                                || kind == sf_game::figure::KIND_AVATAR
                            {
                                false
                            } else if no_workers {
                                (sf_game::figure::KIND_HERO..=sf_game::figure::KIND_PET)
                                    .contains(&kind)
                            } else {
                                true
                            }
                        } else {
                            f.unit_id == unit
                        }
                })
                .count();
            Some(count as f64 >= num(1).max(1.0))
        }
        // The player's client (SCRIPT-02-05). `IsInventoryOpen(w)` asks whether a window is open
        // and, for w 0..=7, that it is the window of that interface mode (the tutorial asks 0
        // equipment, 1 spell book, 2 rune board, 3 plans, 4 quest book, 5 merchant, 6 character);
        // `8` is the wildcard: "any window at all". Its nine tutorial uses are all
        // `Negated(IsInventoryOpen:new(8))` - "the player closed every window again" (the
        // equipment-page, spell-book, plans, quest-book and character gates of n3358.lua) - and
        // the walkthrough run proved the equality model wrong: the state 13 -> 14 gate fired
        // while the character window was still open. No window answers false for every w.
        "CGdsIsInventoryOpen" => {
            let wanted = num(0).clamp(0.0, 8.0).trunc() as u32;
            Some(
                r.client.window != crate::client::WINDOW_NONE
                    && (wanted == 8 || f64::from(r.client.window) == num(0)),
            )
        }
        "CGdsIsIsoView" => Some(r.client.iso_view),
        "CGdsIsNpcSelected" => Some(r.client.selected_npcs.contains(&(num(0).max(0.0) as u32))),
        "CGdsIsMonumentSelected" => Some(r.client.selected_monument.is_some_and(|(x, y)| {
            sf_game::path::heuristic(
                Cell::new(x, y),
                Cell::new(num(0).max(0.0) as u16, num(1).max(0.0) as u16),
            ) <= num(2).max(0.0) as u32
        })),
        // The selected building's type; a script that asks 0 takes any building.
        "CGdsIsBuildingSelected" => Some(
            r.client
                .selected_building
                .is_some_and(|b| num(0) == 0.0 || f64::from(b) == num(0)),
        ),
        "CGdsIsInfoTextActive" => Some(r.client.info_text_active),
        "CGdsIsMeleeAbilityActive" => {
            Some(r.client.ability_lines.contains(&(num(0).max(0.0) as u32)))
        }
        "CGdsIsCreoActive" => Some(r.client.creos.contains(&(num(0).max(0.0) as u32))),
        "CGdsIsSpellMemorized" => Some(r.client.spell_memory.contains(&(num(0).max(0.0) as u32))),
        // (x, y, object): the Object cell flag and the object type standing there
        // (`ObjectExistXY`, test 0x008E9230).
        "CGdsObjectExistXY" => Some(r.world.map_objects.exists(
            Cell::new(num(0).max(0.0) as u16, num(1).max(0.0) as u16),
            num(2).max(0.0) as u16,
        )),
        // (player, building id, only built up, amount): how many buildings of the type the player
        // owns (`PlayerBuildingExists`, test 0x008E97C0 -> 0x006D72C0).
        "CGdsPlayerHasBuiltBuilding" => Some(
            r.world.count_player_buildings(
                num(0).clamp(0.0, 199.0) as u16,
                num(1).clamp(0.0, 255.0) as u8,
                num(2) != 0.0,
            ) >= num(3).max(1.0) as u32,
        ),
        // (player, side, good, amount): the player's goods stock (`PlayerHasGood`, test
        // 0x008E9880 -> the player's resource amount).
        "CGdsPlayerHasResource" => {
            let player = num(0).clamp(0.0, 199.0) as u16;
            let side = num(1).clamp(0.0, 1.0) as usize;
            // The engine tests the player slot's "active" byte first (0x008E9880); a world
            // without that player has no stock to read.
            Some(
                r.world.player_race(player).is_some()
                    && r.world
                        .stock_amount(player, side, num(2).clamp(0.0, 255.0) as u8)
                        >= num(3) as u32,
            )
        }
        // (skill, specialisation, level): the player's ability slots (`AvatarSkill`, test
        // 0x008E9960: ten slots, the stored level at least the asked one).
        "CGdsPlayerHasSkill" => Some(r.world.has_skill(
            r.player_id(),
            num(0).clamp(0.0, 255.0) as u8,
            num(1).clamp(0.0, 255.0) as u8,
            num(2).clamp(0.0, 255.0) as u8,
        )),
        // (player, limit, mode): the cap is at least `limit` (`IsUnitLimit`, test 0x008E8EE0:
        // mode 0 the army cap 0x00727C50, mode 1 the worker cap 0x00727880).
        "CGdsIsUnitLimit" => {
            let player = num(0).clamp(0.0, 199.0) as u16;
            Some(
                r.world.player_race(player).is_some()
                    && r.world.unit_limit(player, num(2).clamp(0.0, 1.0) as u8)
                        >= num(1).max(0.0) as u16,
            )
        }
        _ => None,
    }
}

/// The human player's number: the avatar's owner (1 in the campaign; the scripts ask about
/// "the player" rather than naming one).
fn player_id(world: &World) -> u16 {
    avatar_figure(world).map_or(1, |f| f.owner)
}

/// Evaluate one condition node (SCRIPT-01-11): logical nodes combine their operands, event
/// conditions hold while their latch is set, pollers answer from their cache and refresh it when
/// due (or at once when `force` is set: a dialog handler's conditions are read when the player's
/// message arrives, DIALOG-01-02).
fn eval_node(
    nodes: &mut [Node],
    id: NodeId,
    r: &Reads,
    force: bool,
    cov: &mut Coverage,
    db: &mut DbCache,
) -> bool {
    let Some(node) = nodes.get(id) else {
        return false;
    };
    if cov.track_classes {
        cov.hit_fired(&node.class);
    }
    // What the class decides is kept with the node (appcpu-r61 removed the class copy; the
    // comparisons below were one chain per node per evaluation, `Facts` is a load).
    let facts = node.facts;
    match facts.kind {
        Kind::LogicalAnd | Kind::LogicalOr => {
            let is_and = facts.kind == Kind::LogicalAnd;
            let (a, b) = (node.arg(0).node(), node.arg(1).node());
            let negated = node.negated;
            let va = a.is_some_and(|a| eval_node(nodes, a, r, force, cov, db));
            let vb = b.is_some_and(|b| eval_node(nodes, b, r, force, cov, db));
            let raw = if is_and { va && vb } else { va || vb };
            return raw ^ negated;
        }
        Kind::Event => return event_holds(node),
        Kind::Clock => {
            // TimeOfDay never requests a value: its "value available" stamp is the tick the
            // object was built (0x008E0550 / 0x008E0620) and its test reads the clock
            // (SCRIPT-01-T3).
            let raw = raw_check(node, r).unwrap_or(false);
            return raw ^ node.negated;
        }
        Kind::Plain => {}
    }
    // The pre-pass has already asked for this tick (`ask_condition`); a test only reads. A forced
    // read (a dialog handler's own) asks at once and reads what it got.
    let key = db_ref(node);
    if let Some(key) = key {
        if force {
            db.fetch_now(&key.owned(), r.vars, r.world);
        }
        // An answer that is still on the bus is not there: the transition is skipped (slot 4,
        // 0x008EDC30), and an unavailable value tests false whatever the negation.
        // A poller that never asked has no value of its own yet - the stamp of its last answer
        // (+0x10) is set by its own answer handler, not by another condition's answer to the same
        // variable - so it tests false until its first request has been answered (SCRIPT-01-81).
        let value = if !force && facts.bus && (node.stamp == Some(r.tick) || node.stamp.is_none()) {
            None
        } else {
            db.get(&key).and_then(|entry| db_check(node, entry, r.tick))
        };
        if force {
            if let Some(node) = nodes.get_mut(id) {
                node.stamp = Some(r.tick);
                node.cache = Some(true);
            }
        }
        return value.is_some_and(|v| v ^ negated_of(nodes, id));
    }
    if force {
        let raw = raw_check(node, r);
        if raw.is_none() {
            cov.hit_unevaluated(&node.class);
        }
        let Some(node) = nodes.get_mut(id) else {
            return false;
        };
        node.cache = Some(raw.unwrap_or(false));
        node.stamp = Some(r.tick);
    }
    let Some(node) = nodes.get(id) else {
        return false;
    };
    if facts.bus && !force && node.stamp == Some(r.tick) {
        return false;
    }
    match node.cache {
        Some(v) => v ^ node.negated,
        None => false,
    }
}

fn negated_of(nodes: &[Node], id: NodeId) -> bool {
    nodes.get(id).is_some_and(|n| n.negated)
}

/// The database key a condition's arguments name, from the class's [`DbKey`] fact: the mapping
/// `DbRef::of` gives, without the class match (PERF-01-77).
fn db_ref(node: &Node) -> Option<DbRef<'_>> {
    match node.facts.db {
        DbKind::None => None,
        DbKind::Var => Some(DbRef::Var(scope_of(node.arg(1)), node.arg(0).text()?)),
        DbKind::Quest => Some(DbRef::Quest(node.arg(0).num().unwrap_or(0.0) as u32)),
        DbKind::Purse => Some(DbRef::Purse),
    }
}

/// The request rule (0x008E1110, GDS-A: 150,198 sampled calls, 142,482 sent, 7,714 not, 2 odd):
/// a poller asks when `tick > last request + UpdateInterval` and nothing it asked is still on the
/// bus; the interval runs from the **request**, not from the answer (SCRIPT-01-67).
fn ask_due(node: &Node, tick: u64) -> bool {
    let interval = u64::from(node.interval.unwrap_or(node.facts.interval)).max(1);
    tick > node.stamp.unwrap_or(0).saturating_add(interval)
}

/// One-off census for `OPENFORCE_PUMP_PROFILE=1`: every condition class with the nodes that have
/// no `SetUpdateInterval` of their own (the class default decides their interval), and the
/// machines whose current state evaluates the most conditions.
fn profile_census(model: &Model) {
    thread_local! {
        static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    let mut per: BTreeMap<&str, (u32, u32, u32)> = BTreeMap::new();
    for n in &model.nodes {
        let e = per.entry(n.class.as_str()).or_insert((0, 0, 0));
        e.0 += 1;
        if n.interval.is_none() {
            e.1 += 1;
        } else if n.interval.is_some_and(|i| i != facts_of(&n.class).interval) {
            e.2 += 1;
        }
    }
    let mut line =
        String::from("pump census (class: nodes / without interval -> default / with another):");
    for (class, (all, none, other)) in &per {
        if *none > 0 || *other > 0 {
            line.push_str(&format!(
                " {class} {all}/{none} -> {}{}",
                facts_of(class).interval,
                if *other > 0 {
                    format!(" ({other} set by a script)")
                } else {
                    String::new()
                }
            ));
        }
    }
    eprintln!("{line}");
    let mut worst: Vec<(usize, String)> = Vec::new();
    for (i, m) in model.machines.iter().enumerate() {
        let Some(state) = m.current.and_then(|s| model.states.get(s)) else {
            continue;
        };
        let count: usize = state
            .transitions
            .iter()
            .filter_map(|&t| model.transitions.get(t))
            .filter(|tr| !tr.removed)
            .map(|tr| tr.conditions.len())
            .sum();
        worst.push((count, format!("m{i}/npc{}/{}", m.npc_id, state.name)));
    }
    worst.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    let top: Vec<String> = worst
        .iter()
        .take(8)
        .map(|(n, name)| format!("{name} {n} conds"))
        .collect();
    eprintln!(
        "pump census: {} machines, {} nodes, {} transitions; worst: {}",
        model.machines.len(),
        model.nodes.len(),
        model.transitions.len(),
        top.join(" | ")
    );
}

/// One condition's turn in the pre-pass, force 0: a bus poller sends its request (the answer
/// is the value as of now, stored next tick), a sync poller computes its value now. A logical
/// condition asks its two operands; an event, a clock or a never-asking condition asks nothing.
fn ask_condition(nodes: &mut [Node], db: &mut DbCache, id: NodeId, r: &Reads) {
    let Some(node) = nodes.get(id) else {
        return;
    };
    let facts = node.facts;
    match facts.kind {
        Kind::LogicalAnd | Kind::LogicalOr => {
            let (a, b) = (node.arg(0).node(), node.arg(1).node());
            if let Some(a) = a {
                ask_condition(nodes, db, a, r);
            }
            if let Some(b) = b {
                ask_condition(nodes, db, b, r);
            }
            return;
        }
        Kind::Event | Kind::Clock => return,
        Kind::Plain => {}
    }
    if !ask_due(node, r.tick) {
        return;
    }
    if let Some(key) = db_ref(node) {
        db.request(&key.owned(), r.vars, r.world, r.tick + 1);
        if let Some(node) = nodes.get_mut(id) {
            node.stamp = Some(r.tick);
            node.cache = Some(true);
        }
        return;
    }
    let Some(value) = raw_check(node, r) else {
        return;
    };
    if let Some(node) = nodes.get_mut(id) {
        node.cache = Some(value);
        node.stamp = Some(r.tick);
    }
}

/// The entry of the shared script-database cache a condition reads.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DbKey {
    Var(Scope, String),
    Quest(u32),
    /// The human player's purse (the cash cache of 0x008F4DA0). Not part of the variable cache a
    /// save keeps: the engine's cash answer lives in the database server's per-player tree, and
    /// the purse itself is saved with the player (SAVE-01-T4), so the next request rebuilds it.
    Purse,
}

impl DbKey {
    #[cfg(test)]
    fn of(node: &Node) -> Option<DbKey> {
        DbRef::of(node).map(|r| r.owned())
    }

    /// The entry an action writes, if it writes the database.
    ///
    /// Only a **variable** write resets the client cache: `CGdsDbVariableSet` 0x008D7670 and
    /// `CGdsDbSetTimestamp` 0x008D7270 call `DbCache_VarReset` 0x008F5A80 while they serialise, so
    /// nothing reads the variable again before a new request answers (SCRIPT-01-T3,
    /// SCRIPT-01-65). The quest trio (`CGdsQuestBegin` 0x008D7B90, `CGdsQuestSolve` 0x008D7CB0,
    /// `CGdsQuestChangeState` 0x008D7C20) calls 0x008F5700, which finds the quest's node in the
    /// cache tree by key and **erases** it (red-black delete, 0x008F1B80): a quest write drops the
    /// quest's cached answer just like a variable write does (SCRIPT-01-76). Read
    /// as a plain lookup before; GDS-L (the retry event fires twice, 26 ticks apart) shows the drop.
    fn written_by(node: &Node) -> Option<DbKey> {
        match node.class.as_str() {
            "CGdsDbVariableSet"
            | "CGdsDbVariableModify"
            | "CGdsDbSetTimestamp"
            | "CGdsDbVariableReset" => Some(DbKey::Var(
                scope_of(node.arg(1)),
                node.arg(0).text()?.to_string(),
            )),
            "CGdsQuestBegin" | "CGdsQuestSolve" | "CGdsQuestChangeState" => {
                Some(DbKey::Quest(node.arg(0).num()?.max(0.0) as u32))
            }
            _ => None,
        }
    }
}

/// The client side of the script database (0x008F5780 `VarGet`, 0x008F5940 `VarRequest`,
/// 0x008F5A80 `VarReset`): one entry per variable or quest, filled by the answer to a request
/// and dropped when an action that writes it fires; plus the human player's purse asked over the
/// same bus (0x008F4DA0, SCRIPT-02-04). Not saved by the engine.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DbCache {
    /// The variables by scope and name (a nested map so a test looks a name up without
    /// building a key); the order of [`DbCache::iter`] is [`DbKey`]'s: variables by scope,
    /// then name, then the quests by id.
    vars: BTreeMap<Scope, BTreeMap<String, DbEntry>>,
    quests: BTreeMap<u32, DbEntry>,
    /// The purse answer (0x1F98's cash). The engine keeps it in the database server's per-player
    /// cash tree, not in the variable cache, so a save does not carry it: the player's purse is
    /// saved with the player (SAVE-01-T4) and the poller's next request fills this again.
    purse: Option<DbEntry>,
    /// Answers on the bus: `(tick they are stored, key, value as of the request)`. The server
    /// reads the value when it takes the request, which is queued ahead of any write the same
    /// tick's transitions send, so the value is the one at the ask (SCRIPT-01-67).
    inflight: Vec<(u64, DbKey, DbEntry)>,
}

/// A [`DbKey`] that borrows its variable name (appcpu-r61: a poller's test no longer allocates).
#[derive(Clone, Copy, Debug)]
pub(crate) enum DbRef<'a> {
    Var(Scope, &'a str),
    Quest(u32),
    Purse,
}

impl<'a> DbRef<'a> {
    /// The entry a database poller reads (the same rule as [`DbKey::of`]). The pump takes the
    /// class from the node's [`Facts`] (`db_ref`); this class-name form is the test's reference.
    #[cfg(test)]
    fn of(node: &'a Node) -> Option<DbRef<'a>> {
        match node.class.as_str() {
            "CGdsDbVariable" | "CGdsDbTimeElapsed" => {
                Some(DbRef::Var(scope_of(node.arg(1)), node.arg(0).text()?))
            }
            "CGdsQuestBookLookup" => Some(DbRef::Quest(node.arg(0).num().unwrap_or(0.0) as u32)),
            "CGdsPlayerCashRequest" => Some(DbRef::Purse),
            _ => None,
        }
    }

    fn owned(&self) -> DbKey {
        match *self {
            DbRef::Var(scope, name) => DbKey::Var(scope, name.to_string()),
            DbRef::Quest(id) => DbKey::Quest(id),
            DbRef::Purse => DbKey::Purse,
        }
    }
}

/// A cached answer: the variable's value (`None` when the database has no row), a quest state, or
/// the player's purse in copper (`None` while there is no avatar, hence no player to ask).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DbEntry {
    Var(Option<VarValue>),
    Quest(u8),
    Purse(Option<u32>),
}

impl DbCache {
    fn snapshot(key: &DbKey, vars: &Vars, world: &World) -> DbEntry {
        match key {
            DbKey::Var(scope, name) => DbEntry::Var(vars.get(*scope, name).cloned()),
            DbKey::Quest(id) => DbEntry::Quest(vars.quest(*id)),
            // The player's purse as the database holds it: the avatar's owner's copper. No
            // avatar means no player, and no answer (0x008E4200's player check).
            DbKey::Purse => {
                DbEntry::Purse(avatar_figure(world).map(|figure| world.loot.copper(figure.owner)))
            }
        }
    }

    /// A forced read (a dialog handler's): the value is stored at once.
    fn fetch_now(&mut self, key: &DbKey, vars: &Vars, world: &World) {
        self.insert(key.clone(), Self::snapshot(key, vars, world));
    }

    /// A request on the bus: the answer is stored at the start of tick `due`.
    fn request(&mut self, key: &DbKey, vars: &Vars, world: &World, due: u64) {
        self.inflight
            .push((due, key.clone(), Self::snapshot(key, vars, world)));
    }

    /// The message step: every answer due by `tick` is stored, in the order it was asked.
    fn deliver(&mut self, tick: u64) {
        if self.inflight.is_empty() {
            return;
        }
        let (now, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.inflight)
            .into_iter()
            .partition(|(due, _, _)| *due <= tick);
        self.inflight = later;
        for (_, key, entry) in now {
            self.insert(key, entry);
        }
    }

    /// The cache with every answer on the bus stored: what a save keeps.
    pub(crate) fn settled(&self) -> DbCache {
        let mut copy = self.clone();
        copy.deliver(u64::MAX);
        copy
    }

    /// A write's cache reset (`DbCache_VarReset` 0x008F5A80 erases the key from the client's map).
    /// An answer already on the bus is not cancelled: it still arrives and stores the value the
    /// server read when it took the request.
    fn drop_entry(&mut self, key: &DbKey) {
        match key {
            DbKey::Var(scope, name) => {
                if let Some(names) = self.vars.get_mut(scope) {
                    names.remove(name);
                    if names.is_empty() {
                        self.vars.remove(scope);
                    }
                }
            }
            DbKey::Quest(id) => {
                self.quests.remove(id);
            }
            // A money write does not reset the cash cache: its answer is read until the
            // poller's next request replaces it (the engine's per-player cash tree).
            DbKey::Purse => {}
        }
    }

    pub(crate) fn insert(&mut self, key: DbKey, entry: DbEntry) {
        match key {
            DbKey::Var(scope, name) => {
                self.vars.entry(scope).or_default().insert(name, entry);
            }
            DbKey::Quest(id) => {
                self.quests.insert(id, entry);
            }
            DbKey::Purse => {
                self.purse = Some(entry);
            }
        }
    }

    fn get(&self, key: &DbRef<'_>) -> Option<&DbEntry> {
        match *key {
            DbRef::Var(scope, name) => self.vars.get(&scope)?.get(name),
            DbRef::Quest(id) => self.quests.get(&id),
            DbRef::Purse => self.purse.as_ref(),
        }
    }

    /// The entries a save writes (the variables and quests): the purse answer is the database
    /// server's and the purse itself is saved with the player (SAVE-01-T4).
    pub(crate) fn len(&self) -> usize {
        self.vars.values().map(BTreeMap::len).sum::<usize>() + self.quests.len()
    }

    /// The entries in [`DbKey`] order, without the purse (see [`DbCache::len`]).
    pub(crate) fn iter(&self) -> impl Iterator<Item = (DbKey, &DbEntry)> {
        let vars = self.vars.iter().flat_map(|(scope, names)| {
            names
                .iter()
                .map(move |(name, e)| (DbKey::Var(*scope, name.clone()), e))
        });
        let quests = self.quests.iter().map(|(id, e)| (DbKey::Quest(*id), e));
        vars.chain(quests)
    }
}

/// A database poller's test against the cache. `None`: the entry is not there (never asked, or
/// dropped by a write), which tests false whatever the negation ("var not updated", 0x008E3880).
fn db_check(node: &Node, entry: &DbEntry, tick: u64) -> Option<bool> {
    match (node.class.as_str(), entry) {
        ("CGdsDbVariable", DbEntry::Var(v)) => {
            let op = node.arg(3).num().unwrap_or(0.0) as i64;
            // A missing row reads as the empty string or zero; a present one is compared in
            // place (appcpu-r61: it was cloned per test).
            let missing;
            let cur = match v {
                Some(v) => v,
                None => {
                    missing = match node.arg(2) {
                        Val::Str(_) => VarValue::Str(String::new()),
                        _ => VarValue::Int(0),
                    };
                    &missing
                }
            };
            Some(compare_values(cur, node.arg(2), op))
        }
        // A timer compares the stamp it fetched with the clock at every test (0x008E3700).
        ("CGdsDbTimeElapsed", DbEntry::Var(v)) => {
            let wait = node.arg(2).num().unwrap_or(0.0).max(0.0) as i64;
            Some(match v {
                Some(VarValue::Int(stamp)) => (tick as i64).saturating_sub(*stamp) >= wait,
                _ => false,
            })
        }
        ("CGdsQuestBookLookup", DbEntry::Quest(q)) => {
            Some(*q == node.arg(1).num().unwrap_or(0.0) as u8)
        }
        // The purse the server read at the ask against the copper the script wants (0x008E4200:
        // `has >= needs`); no avatar at the ask means no player, and false.
        ("CGdsPlayerCashRequest", DbEntry::Purse(copper)) => {
            Some(copper.is_some_and(|copper| f64::from(copper) >= node.arg(0).num().unwrap_or(0.0)))
        }
        _ => Some(false),
    }
}

impl PumpState {
    /// One pump over the model (SCRIPT-01-09): apply what is due, then evaluate every machine.
    pub(crate) fn run(
        &mut self,
        model: &mut Model,
        vars: &mut Vars,
        cov: &mut Coverage,
        world: &mut World,
        items: &dyn ItemSource,
        speech: &dyn SpeechClock,
    ) {
        let tick = world.tick;
        self.last_tick = tick;
        self.anchor.get_or_insert(tick);
        // Take the first pump's "already dead" set **before** this pump's actions: a scripted
        // kill applied below must still raise its event, while a load's existing corpses must
        // not (SCRIPT-02-03, CUTSCENE-01-11).
        if self.dead_seen.is_none() {
            self.dead_seen = Some(
                world
                    .figures()
                    .filter(|(_, f)| !f.is_free() && f.has_flag(figure_flags::DEAD))
                    .map(|(i, _)| i)
                    .collect(),
            );
        }
        // The npc table the spawn constructor reads (0x008D3E00): every npc as the map placed it,
        // taken before this pump's actions move or vanish one.
        crate::plap::lap("head");
        self.record_npcs(world);
        crate::plap::lap("record_npcs");
        self.apply_due(model, vars, cov, world, speech, tick);
        crate::plap::lap("apply_due");
        self.figure_events(model, world, tick);
        crate::plap::lap("figure_events");
        if std::mem::take(&mut self.lost_npc_check) {
            self.raise_lost_npcs(model, world, tick);
        }
        self.end_speech(world, tick);
        self.cutscene.expire(tick);
        // The engine's per-tick pre-pass (0x008EE4F0) asks every condition of every machine's
        // current state for its value *before* the machines are evaluated, so a condition keeps
        // its own request tick even when an earlier transition of the state fires and the
        // evaluation stops there (SCRIPT-01-13). A world poller's first answer stays with its
        // transition's own test (SCRIPT-01-65), so the Greyfell opening keeps the T-001 ticks.
        let cache = ReadCache::default();
        let reads = Reads {
            world,
            vars,
            items,
            client: &self.client,
            tick,
            speech_until: self.cutscene.line.as_ref().map_or(0, |l| l.until),
            cache: &cache,
        };
        self.db.deliver(tick);
        // The group trigger's first step is the engine's second tick: GDS-A has no ask, no pre-pass
        // and no fire at tick 1, and the `_INIT` transitions of all 115 machines fire at tick 2
        // (SCRIPT-01-67). A machine set built at tick 1 waits one tick.
        if tick >= 2 {
            crate::plap::lap("pre");
            if crate::plap::enabled() {
                profile_census(model);
            }
            Self::pre_pass(model, &mut self.db, &reads);
            crate::plap::lap("pre_pass");
            let client = std::mem::take(&mut self.client);
            let profiling = crate::plap::enabled();
            for m in 0..model.machines.len() {
                let began = std::time::Instant::now(); // determinism: allow profiling clock (OPENFORCE_PUMP_PROFILE), read by no sim code
                self.evaluate_machine(model, vars, cov, world, items, &client, &cache, m, tick);
                if profiling {
                    let (npc, st) = model
                        .machines
                        .get(m)
                        .map_or((0, 0), |mc| (mc.npc_id, mc.current.unwrap_or(0)));
                    let name = model
                        .states
                        .get(st)
                        .map(|s| s.name.clone())
                        .unwrap_or_default();
                    crate::plap::keyed(
                        format!("m{m}/npc{npc}/{name}"),
                        began.elapsed().as_secs_f64() * 1000.0,
                    );
                }
            }
            self.client = client;
            crate::plap::lap("evaluate");
            // A walk order leaves with the fire and the engine's next tick takes it before the
            // figure pass; our world steps before the pump, so the order is applied at the end
            // of the firing pump and the next step already walks it (SCRIPT-01-75).
            self.apply_walk_orders(model, vars, cov, world, tick);
        }
        // A latch has no lifetime: the engine takes it with the first test of its transition
        // (slot 8, `clear_event_latches`). Only the list of latched nodes is pruned here.
        let nodes = &model.nodes;
        model
            .latched
            .retain(|&id| nodes.get(id).is_some_and(|n| n.latch.is_some()));
        // The pump's deaths are latched by now; a later pump's state change must not revive them.
        self.deaths_this_pump.clear();
    }

    /// The engine's per-tick pre-pass (0x008EE4F0): the request step (slot 3, 0x008E7B80 for
    /// `CGdsDbVariable`) of every condition of every machine's current state runs with force 0, so
    /// each poller asks for its value on its own tick whatever the evaluation below does.
    fn pre_pass(model: &mut Model, db: &mut DbCache, r: &Reads) {
        for m in 0..model.machines.len() {
            let Some(current) = model.machines.get(m).and_then(|mc| mc.current) else {
                continue;
            };
            let Some(count) = model.states.get(current).map(|s| s.transitions.len()) else {
                continue;
            };
            for k in 0..count {
                let Some(&t) = model.states.get(current).and_then(|s| s.transitions.get(k)) else {
                    continue;
                };
                let Some(tr) = model.transitions.get(t) else {
                    continue;
                };
                if tr.removed {
                    continue;
                }
                let n = tr.conditions.len();
                for i in 0..n {
                    let Some(&c) = model.transitions.get(t).and_then(|tr| tr.conditions.get(i))
                    else {
                        continue;
                    };
                    ask_condition(&mut model.nodes, db, c, r);
                }
            }
        }
    }

    /// The npc table as the spawn constructor reads it (0x008D3E00): the cell of the first
    /// sighting (where the map placed the npc) and the unit, race, clan, owner and faction the
    /// npc's figure carries now. The engine keeps this record itself, so everything the scripts
    /// change on a living npc is in it by the time a `Spawn{UnitId = self}` wants it back - a
    /// `ChangeRace`, `ChangeOwner`, `ChangeUnit`, `ChangeEquip` or faction setter survives the
    /// npc's death and respawn (SCRIPT-01-43, no death snapshot needed).
    fn record_npcs(&mut self, world: &World) {
        for (_, f) in world.figures() {
            if f.is_free() || f.npc_id == 0 {
                continue;
            }
            let record = self.npc_records.entry(f.npc_id).or_insert(NpcRecord {
                cell: f.cell,
                unit: f.unit_id,
                clan: f.clan,
                owner: f.owner,
                race: f.race,
            });
            record.unit = f.unit_id;
            record.race = f.race;
            record.clan = f.clan;
            // The owner stays the first sighting's (the map's, 0 for the npc side): it is the
            // owner a routine return gives an npc back (`OnIdleGoHome`, SCRIPT-01-40), so a
            // knight who joined the player must not make 1 the npc's own owner.
        }
    }

    /// The figure events of this tick (0x006C37F0, types 1/7/8): a figure died in the world
    /// step (the death cleanup 0x006FF7E3 raises it) or a script vanished it (the vanish
    /// command 0x006FCF91 raises it before it clears the npc id). The record's npc id goes with
    /// the event; `CGdsFigureDeadEvent` conditions of every machine's current state latch on it.
    ///
    /// The same pass sees the figures that **appeared** (a figure event of type 0x0F): a slot in
    /// use by a live figure this pump that was not at the last one with an npc id goes into
    /// [`PumpState::appeared`], and `ScriptApi::pump` loads the npc's script when it has no
    /// machine (SCRIPT-01-06, -48; SIM-20). A corpse's slot is not "in use": when it rots and a
    /// spawn takes the slot, that figure is an arrival like any other.
    fn figure_events(&mut self, model: &mut Model, world: &World, tick: u64) {
        let now: std::collections::BTreeSet<u16> = world
            .figures()
            .filter(|(_, f)| !f.is_free() && f.has_flag(figure_flags::DEAD))
            .map(|(i, _)| i)
            .collect();
        let used: std::collections::BTreeSet<u16> = world
            .figures()
            .filter(|(_, f)| !f.is_free() && !f.has_flag(figure_flags::DEAD))
            .map(|(i, _)| i)
            .collect();
        if let Some(seen) = &self.used_seen {
            for slot in used.difference(seen) {
                if let Some(f) = world.figure(*slot) {
                    if f.npc_id != 0 {
                        self.appeared
                            .push((f.npc_id, (u32::from(f.cell.x), u32::from(f.cell.y))));
                    }
                }
            }
        }
        self.used_seen = Some(used);
        let vanished = std::mem::take(&mut self.vanished);
        let mut events: Vec<u32> = vanished.iter().map(|(_, npc)| *npc).collect();
        if let Some(seen) = &self.dead_seen {
            for slot in now.difference(seen) {
                if vanished.iter().any(|(s, _)| s == slot) {
                    continue;
                }
                if let Some(f) = world.figure(*slot) {
                    events.push(f.npc_id);
                    // The npc's record is kept live by the setters that change it
                    // (`remember_npc`): a respawn's `Spawn{UnitId = self}` reads it (0x008D3E00)
                    // and comes back with the state the scripts gave the npc. A vanish still
                    // snapshots the whole figure, because the vanished npc has no record left.
                }
            }
        }
        self.dead_seen = Some(now);
        for npc in events {
            latch_figure_died(model, npc, tick);
            // The death is kept for the rest of the pump: a machine that fires a transition of
            // its own before its Dying transition is tested latches the death again in the state
            // it enters (`fire`). Five troopers falling in one tick must all count (SIM-22).
            self.deaths_this_pump.push(npc);
        }
    }

    /// The load's repair of a state the engine cannot reach (SCRIPT-01-45): an npc of the map's
    /// table that has **no figure at all** while its own machine's current state waits for its
    /// death (a `CGdsFigureDeadEvent` transition, the respawn system's "Dying" edge). In the
    /// engine a spawn always builds its figure and a death or a vanish raises the figure event
    /// (0x006C37F0), so such a machine always has a figure or has had its event. Saves made
    /// while this host's `Spawn{UnitId = self}` could not resolve a vanished npc's unit hold the
    /// state (Liannon's five portal troops in `_IDLE` with no figures, r68): the npc's own
    /// machine gets the event it missed, and its respawn system takes it from there (DYING ->
    /// DEAD -> its scripted respawn conditions). Only the npc's own machine is latched, so no
    /// other machine counts the death a second time.
    fn raise_lost_npcs(&mut self, model: &mut Model, world: &World, tick: u64) {
        for machine in 0..model.machines.len() {
            let Some(npc) = model.machines.get(machine).map(|m| m.npc_id) else {
                continue;
            };
            if npc == 0 || !self.npc_records.contains_key(&npc) || world.find_npc(npc).is_some() {
                continue;
            }
            latch_current_state(model, machine, npc, Wanted::FigureDied, tick);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_machine(
        &mut self,
        model: &mut Model,
        vars: &Vars,
        cov: &mut Coverage,
        world: &World,
        items: &dyn ItemSource,
        client: &ClientState,
        cache: &ReadCache,
        machine: usize,
        tick: u64,
    ) {
        let Some(m) = model.machines.get(machine) else {
            return;
        };
        if m.awaiting_commit() {
            // Saved between a fire and its commit message: the machine waits for a 0x1F55 that
            // no longer comes (SCRIPT-01-T3).
            return;
        }
        let (npc, Some(current)) = (m.npc_id, m.current) else {
            return;
        };
        let reads = Reads {
            world,
            vars,
            items,
            client,
            tick,
            speech_until: self.cutscene.line.as_ref().map_or(0, |l| l.until),
            cache,
        };
        // The state's transitions and a transition's conditions are read by index, so the
        // per-machine, per-transition copies of both lists are gone (appcpu-r61).
        let transition_count = model.states.get(current).map_or(0, |s| s.transitions.len());
        for ti in 0..transition_count {
            let Some(t) = model
                .states
                .get(current)
                .and_then(|s| s.transitions.get(ti))
                .copied()
            else {
                continue;
            };
            let Some(tr) = model.transitions.get(t) else {
                continue;
            };
            if tr.removed {
                continue;
            }
            let condition_count = tr.conditions.len();
            let mut holds = true;
            let mut forced = false;
            let mut pending = false;
            for ci in 0..condition_count {
                let Some(c) = model
                    .transitions
                    .get(t)
                    .and_then(|tr| tr.conditions.get(ci))
                    .copied()
                else {
                    break;
                };
                let is_msg = model
                    .nodes
                    .get(c)
                    .is_some_and(|n| n.facts.kind == Kind::Event);
                if !eval_node(&mut model.nodes, c, &reads, forced, cov, &mut self.db) {
                    holds = false;
                    // A forced read (a dialog handler's own, after its event) is answered at
                    // once, so nothing of it is on the bus and the transition is not skipped.
                    pending = !forced && first_answer_pending(&model.nodes, c, tick);
                    break;
                }
                forced |= is_msg;
            }
            if let Some(tr) = model.transitions.get(t) {
                // Slot 8 of every condition of a tested transition (0x008EDC30): the event
                // latches are taken and a spent answer (a clan count) goes, whether or not the
                // transition fired (SCRIPT-01-47). A transition with a poller still waiting for
                // its answer is skipped before that loop, so its latches and answers stay.
                if !pending {
                    spend_answers(&mut model.nodes, &tr.conditions);
                    clear_event_latches(&mut model.nodes, &tr.conditions);
                }
            }
            if !holds {
                continue;
            }
            self.fire(model, machine, t, npc, tick);
            return;
        }
    }

    fn fire(&mut self, model: &mut Model, machine: usize, t: usize, npc: u32, tick: u64) {
        let Some(tr) = model.transitions.get(t).cloned() else {
            return;
        };
        // The routine hands a figure back: entering an `OnIdleGoHome` home state through a
        // transition that names no owner change of its own releases the figure to the owner the
        // map gave it (SCRIPT-01-40). The hand-over's own transition names
        // `ChangeOwner{Owner = OwnerPlayer}`, so it keeps the figure; the second, plain home
        // transition releases it.
        let to_home = model
            .states
            .get(tr.target)
            .is_some_and(|s| s.name.contains("OnIdleGoHomeState"));
        if to_home && npc != 0 {
            let changes_owner = tr.actions.iter().any(|a| {
                model
                    .nodes
                    .get(*a)
                    .is_some_and(|n| n.class == "CGdsFigureChangeOwner")
            });
            if !changes_owner {
                self.releases.push((tick + ACTION_LATENCY, npc));
            }
        }
        for a in &tr.actions {
            let Some(node) = model.nodes.get(*a) else {
                continue;
            };
            if node.class == "CGdsRemoveTransition" {
                // Removal is the machine's own business, not a bus command: every transition
                // of the machine with that name goes (the copies in other states share it).
                let name = node.arg(1).text().unwrap_or_default().to_string();
                let states = model
                    .machines
                    .get(machine)
                    .map(|m| m.states.clone())
                    .unwrap_or_default();
                for s in states {
                    let ts = model
                        .states
                        .get(s)
                        .map(|s| s.transitions.clone())
                        .unwrap_or_default();
                    for ti in ts {
                        if let Some(other) = model.transitions.get_mut(ti) {
                            if other.name == name {
                                other.removed = true;
                            }
                        }
                    }
                }
                continue;
            }
            // Serialising a write drops the variable's cached answer at once (0x008D7670,
            // 0x008D7270): no condition tests it again before a new request.
            let latency = match DbKey::written_by(node) {
                Some(key) => {
                    self.db.drop_entry(&key);
                    DB_LATENCY
                }
                None => ACTION_LATENCY,
            };
            self.pending.push(Pending {
                due: tick + latency,
                node: *a,
                npc,
            });
        }
        // The event latches the transition consumed are spent.
        let mut stack: Vec<NodeId> = tr.conditions.clone();
        while let Some(c) = stack.pop() {
            if let Some(n) = model.nodes.get_mut(c) {
                n.latch = None;
                stack.extend(n.args.iter().filter_map(Val::node));
            }
        }
        if tr.from != tr.target {
            clear_latches(model, tr.from);
            clear_latches(model, tr.target);
        }
        let to = model.state_name(tr.target).to_string();
        if let Some(m) = model.machines.get_mut(machine) {
            m.current = Some(tr.target);
        }
        // A death that arrived in this pump is latched again in the state the machine entered:
        // the event belongs to the machine, so a daily-job transition that fires in the same pump
        // cannot carry the death away with the state it was set in (SIM-22, QUEST-01-8 stall 2).
        // The engine's literal slot-8 reading (clear the new state's own conditions) would drop
        // it; see PARITY.md.
        let deaths = std::mem::take(&mut self.deaths_this_pump);
        for &dead in &deaths {
            if dead != 0 {
                latch_current_state(model, machine, dead, Wanted::FigureDied, tick);
            }
        }
        self.deaths_this_pump = deaths;
        self.fired.push(Fired {
            tick,
            npc,
            transition: tr.name,
            to,
        });
    }

    /// The `Goto` actions the pump's fires queued this tick, applied now instead of at the next
    /// pump (their due tick is `tick + ACTION_LATENCY`).
    fn apply_walk_orders(
        &mut self,
        model: &mut Model,
        vars: &mut Vars,
        cov: &mut Coverage,
        world: &mut World,
        tick: u64,
    ) {
        let (now, later): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|p| {
                p.due == tick + ACTION_LATENCY
                    && model
                        .nodes
                        .get(p.node)
                        .is_some_and(|n| is_walk_order(&n.class))
            });
        self.pending = later;
        for p in now {
            let Some(node) = model.nodes.get(p.node).cloned() else {
                continue;
            };
            self.apply(&node, p.npc, vars, cov, world, tick);
        }
    }

    fn apply_due(
        &mut self,
        model: &mut Model,
        vars: &mut Vars,
        cov: &mut Coverage,
        world: &mut World,
        speech: &dyn SpeechClock,
        tick: u64,
    ) {
        let (due, later): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|p| p.due <= tick);
        self.pending = later;
        for p in due {
            let Some(node) = model.nodes.get(p.node).cloned() else {
                continue;
            };
            let events = self.cutscene.events.len();
            if !self.apply_cutscene(&node, world, speech, tick) {
                self.apply(&node, p.npc, vars, cov, world, tick);
            }
            // A cutscene began with this action: its speakers, read ahead from its state chain
            // (FACE-02-36).
            let began =
                self.cutscene.events.get(events..).is_some_and(|new| {
                    new.iter().any(|e| matches!(e, CutsceneEvent::Begin { .. }))
                });
            if began {
                self.cutscene.speakers = cutscene_speakers(model, p.node);
                self.cutscene.speaker_units = self
                    .cutscene
                    .speakers
                    .iter()
                    .filter(|n| **n != 0)
                    .filter_map(|n| self.spawned_unit(model, *n).map(|u| (*n, u)))
                    .collect();
            }
        }
        let (due_releases, later): (Vec<Release>, Vec<Release>) =
            std::mem::take(&mut self.releases)
                .into_iter()
                .partition(|(due, _)| *due <= tick);
        self.releases = later;
        for (_, npc) in due_releases {
            let original = self.npc_records.get(&npc).map_or(0, |r| r.owner);
            if let Some(slot) = world.find_npc(npc) {
                if world.figure(slot).is_some_and(|f| f.owner != original) {
                    crate::figures::change_owner(world, slot, original);
                }
            }
        }
    }

    /// The unit a spawn action of the scripts brings npc `npc` into the world as: the action's
    /// first listed unit, else the npc's placed unit (`UnitId = self`, as [`Self::spawn`] reads
    /// it). `None` when no spawn action names the npc.
    fn spawned_unit(&self, model: &Model, npc: u32) -> Option<u16> {
        let node = model.nodes.iter().find(|n| {
            n.class == SPAWN_CLASS && n.arg(0).num().is_some_and(|v| v as u32 == npc && v >= 1.0)
        })?;
        let listed = node
            .units
            .first()
            .filter(|u| u.is_finite() && **u >= 1.0 && **u <= f64::from(u16::MAX))
            .map(|u| *u as u16);
        listed
            .or_else(|| self.npc_records.get(&npc).map(|r| r.unit))
            .filter(|u| *u != 0)
    }

    /// The cutscene actions (CUTSCENE-01). `false`: not one of them.
    fn apply_cutscene(
        &mut self,
        node: &Node,
        world: &mut World,
        speech: &dyn SpeechClock,
        tick: u64,
    ) -> bool {
        let num = |i: usize| node.arg(i).num().unwrap_or(0.0);
        match node.class.as_str() {
            "CGdsCutScene" => {
                // Message 0x1F9D (0x008D7100): the client's cutscene screen slides in or out.
                if num(0) != 0.0 {
                    self.cutscene.since.get_or_insert(tick);
                    self.cutscene.events.push(CutsceneEvent::Begin { tick });
                } else {
                    self.cutscene.since = None;
                    self.cutscene.speakers.clear();
                    self.cutscene.speaker_units.clear();
                    self.cutscene.events.push(CutsceneEvent::End { tick });
                }
            }
            "CGdsExecuteCameraScript" => {
                // [trace T-001] 8 of the 9 programs start their flight on the tick the action
                // applies (the first one 2 ticks earlier, open; CUTSCENE-01-04).
                let cue = CameraCue {
                    tick,
                    script: node.arg(0).text().unwrap_or_default().to_string(),
                };
                self.cutscene.camera = Some(cue.clone());
                self.cutscene.events.push(CutsceneEvent::Camera(cue));
            }
            "CGdsCutSceneText" => {
                let npc = num(0).max(0.0) as u32;
                let slot = figure_of(world, f64::from(npc));
                let tag = node.arg(1).text().unwrap_or_default().to_string();
                let clip = speech.ticks(&tag, npc == 0);
                // A new line cuts the previous speaker off.
                self.end_speech(world, u64::MAX);
                let until = tick + clip + SPEECH_TAIL_TICKS;
                if let Some(i) = slot {
                    if let Some(f) = world.figure_mut(i) {
                        f.flags |= figure_flags::IS_TALKING;
                    }
                    self.talking = Some((i, until));
                }
                let line = CutLine {
                    tick,
                    npc,
                    slot,
                    tag,
                    text: node.arg(2).text().unwrap_or_default().to_string(),
                    colour: num(3).max(0.0) as u32,
                    until,
                };
                self.cutscene.line = Some(line.clone());
                self.cutscene.events.push(CutsceneEvent::Line(line));
            }
            "CGdsSetDirection" => {
                // Mode 1 (FaceNpc): toward the target figure; mode 0 (FaceDirection): the
                // direction argument (East = 0, the grid's +x, then clockwise on screen).
                let Some(i) = figure_of(world, num(1)) else {
                    return true;
                };
                let direction = if num(0) == 1.0 {
                    let from = world.figure(i).map(|f| f.cell);
                    let to = figure_of(world, num(2))
                        .and_then(|t| world.figure(t))
                        .map(|f| f.cell);
                    from.zip(to)
                        .and_then(|(a, b)| sf_game::handlers::direction_toward(a, b))
                } else {
                    Some(sf_game::Direction::new(num(3).max(0.0) as u8))
                };
                if let (Some(d), Some(f)) = (direction, world.figure_mut(i)) {
                    f.direction = d;
                }
            }
            "CGdsSetEffect" => {
                // (target type, npc, x, y, effect number, length in ms); target types 1 figure,
                // 2 building, 3 object, 4 world, 5 area (`GdsDefines.lua`, EFFECT-01-15).
                let id = num(4).max(0.0) as u32;
                let name = self
                    .effect_names
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| id.to_string());
                let length = num(5).max(0.0) as u64;
                let effect = FigureEffect {
                    name,
                    number: id,
                    since: tick,
                    until: (length > 0).then(|| tick + length.div_ceil(100)),
                    stopped: None,
                };
                match effect_target(world, num(0), num(1), num(2), num(3)) {
                    ScriptTarget::Figure(slot) => {
                        self.cutscene.effects.entry(slot).or_default().push(effect)
                    }
                    ScriptTarget::Npc(npc) => self
                        .cutscene
                        .object_effects
                        .entry(npc)
                        .or_default()
                        .push(effect),
                    ScriptTarget::Cell(x, y) => self
                        .cutscene
                        .world_effects
                        .entry((x, y))
                        .or_default()
                        .push(effect),
                }
            }
            "CGdsStopEffect" => {
                // (target type, npc, x, y): the effects there are **removed**, as the engine's
                // client command for `StopEffect` does (`*cmd = 0xFD9`, 0x008DA400: the slot
                // `SetEffect` filled is cleared; `GdsActions.lua:427` calls it "off"). The 30-tick
                // fade 0x008AA3B0 belongs to the sim's spell records, not to a script's effect:
                // fading left the closed door leaf hanging over the opening one for 3 s (gates).
                let stop = |list: Option<&mut Vec<FigureEffect>>| {
                    if let Some(list) = list {
                        list.clear();
                    }
                };
                match effect_target(world, num(0), num(1), num(2), num(3)) {
                    ScriptTarget::Figure(slot) => stop(self.cutscene.effects.get_mut(&slot)),
                    ScriptTarget::Npc(npc) => stop(self.cutscene.object_effects.get_mut(&npc)),
                    ScriptTarget::Cell(x, y) => stop(self.cutscene.world_effects.get_mut(&(x, y))),
                }
            }
            // Command 0xFCC (0x00757FA0): the figure drops what it does and stands (job 42).
            // "Drops what it does" is the order-cancel path (0x006FA3CE, as `OrderMode::Now`):
            // the pending order and the Shift queue go too. A cutscene's `Stop{NpcId = Avatar}`
            // (every `CreateCutScene` begin) must leave the avatar nothing to do when the
            // cutscene ends, or the commands queued before it walk out of the scene.
            "CGdsFigureStop" => {
                if let Some(i) = figure_of(world, num(0)) {
                    if world
                        .figure(i)
                        .is_some_and(|f| !f.is_free() && !f.has_flag(figure_flags::DEAD))
                    {
                        if let Some(f) = world.figure_mut(i) {
                            f.destination = f.cell;
                            f.order_queue.clear();
                            f.next_job = sf_game::JobRecord::default();
                            // The stop ends an ordered attack or cast too (COMBAT-01-14): without
                            // this the manual hit target mode resumes the old fight on the next
                            // check and the figure never stands.
                            f.manual = None;
                            f.job.flags &= !sf_game::job::job_flags::MANUAL_HIT_TARGET;
                        }
                        world.start_idle(i);
                    }
                }
            }
            // Message 0x1F9C to the client: the fog of war is the UI's (FOG-01).
            "CGdsRevealUnExplored" => self.outputs.push(ScriptOut::Reveal {
                x: num(0).max(0.0) as u16,
                y: num(1).max(0.0) as u16,
                range: num(2).max(0.0) as u16,
            }),
            _ => return false,
        }
        true
    }

    /// The speaker stops talking when the line's speech is over (`tick` past its end).
    fn end_speech(&mut self, world: &mut World, tick: u64) {
        let Some((slot, until)) = self.talking else {
            return;
        };
        if tick < until {
            return;
        }
        if let Some(f) = world.figure_mut(slot) {
            f.flags &= !figure_flags::IS_TALKING;
        }
        self.talking = None;
    }

    fn apply(
        &mut self,
        node: &Node,
        owner_npc: u32,
        vars: &mut Vars,
        cov: &mut Coverage,
        world: &mut World,
        tick: u64,
    ) {
        let num = |i: usize| node.arg(i).num().unwrap_or(0.0);
        if cov.track_classes {
            cov.hit_fired(&node.class);
        }
        match node.class.as_str() {
            "CGdsDbVariableSet" => {
                if let Some(name) = node.arg(0).text() {
                    let value = match node.arg(2) {
                        Val::Str(s) => VarValue::Str(s.clone()),
                        other => VarValue::Int(other.num().unwrap_or(0.0) as i64),
                    };
                    vars.set(scope_of(node.arg(1)), name, value);
                }
            }
            "CGdsDbVariableModify" => {
                if let Some(name) = node.arg(0).text() {
                    let scope = scope_of(node.arg(1));
                    let cur = match vars.get(scope, name) {
                        Some(VarValue::Int(v)) => *v,
                        _ => 0,
                    };
                    let next = match num(2) as i64 {
                        operator::ADD => cur + num(3) as i64,
                        operator::INVERT_BOOL => i64::from(cur == 0),
                        // `kDbScriptVariableOperatorSetRandom` (0x0062CED0): the server draws
                        // from the **database controller's own stream** (0x00631510, the
                        // CORE-01-11 generator on the three words at controller +0x700C, the
                        // same stream the loot rolls use, LOOT-01-2), not from the sim's and
                        // not from the pump's. The range is 0..=max inclusive: the draw is
                        // `((max + 1) * word) >> 16`, and the scaled result replaces the
                        // stream's first word. A range of 0 draws 0 (the engine asserts in
                        // debug builds only). Our `GameRng::draw` is exactly that generator
                        // and rule; `World::loot` keeps that separate stream.
                        operator::SET_RANDOM => {
                            let max = num(3).clamp(0.0, f64::from(u16::MAX)) as u16;
                            if max == 0 {
                                0
                            } else {
                                i64::from(world.loot.rng.draw(max))
                            }
                        }
                        _ => cur,
                    };
                    vars.set(scope, name, VarValue::Int(next));
                }
            }
            "CGdsDbSetTimestamp" => {
                if let Some(name) = node.arg(0).text() {
                    // The tick the transition fired.
                    let fired = tick.saturating_sub(DB_LATENCY);
                    vars.set(scope_of(node.arg(1)), name, VarValue::Int(fired as i64));
                }
            }
            "CGdsDbVariableReset" => {
                if let Some(name) = node.arg(0).text() {
                    vars.reset(scope_of(node.arg(1)), name);
                }
            }
            // The quest-book server's rules for the related quests (QUEST-01-4).
            "CGdsQuestBegin" => self
                .quests
                .begin(vars, num(0).max(0.0) as u32, num(1) != 0.0),
            "CGdsQuestSolve" => self
                .quests
                .solve(vars, num(0).max(0.0) as u32, num(1) != 0.0),
            "CGdsFigureChangeRace" => {
                if let Some(i) = figure_of(world, num(0)) {
                    world.change_race(i, num(1).clamp(0.0, 255.0) as u8);
                }
            }
            "CGdsFigureFollow" => {
                // (npc, target, on): `Follow` passes TRUE, `StopFollow` FALSE. 0x006F9215 tests a
                // follow order before the cancel; a stop is not tested (SCRIPT-01-101).
                if let Some(i) = figure_of(world, num(0)) {
                    let target = (num(2) != 0.0).then(|| figure_of(world, num(1))).flatten();
                    world.set_follow(i, target);
                }
            }
            "CGdsFigureSetVIP" => {
                if let Some(i) = figure_of(world, num(0)) {
                    world.set_vip(i, num(1) != 0.0);
                }
            }
            "CGdsFigureAttack" => {
                // Command 0xFE4 -> 0x007570A0 -> 0x006FAF7A (SCRIPT-02-37): the third argument is
                // the attack validator's friendly-fire gate (FALSE: the target must be hostile,
                // TRUE: the relation test is skipped), and a passed order writes its own 5000
                // hate - a refused one writes nothing. The target is resolved as 0x008F25D0 does
                // (0x006AC960's id map): a live figure, else a kind-3 map object the world keeps a
                // monument slot for - a script's `AttackTarget` on a stone (RTS-01-122) - which
                // arms job 8 and drains the slot's power (RTS-01-48).
                let me = figure_of(world, num(0));
                if let Some(i) = me {
                    let all = num(2) != 0.0;
                    if let Some(t) = figure_of(world, num(1)) {
                        world.order_attack_checked(i, t, all, false);
                    } else if let Some(object) = monument_object_of(world, num(1)) {
                        world.order_attack_monument_checked(i, object, all);
                    }
                }
            }
            "CGdsFigureCastSpell" => {
                // (npc, spell, target, target type, x, y); command 0xFCE, the player's cast
                // order (INPUT-01). Target types `World` (4) and `Area` (5) name a map position
                // (`GdsDefines.lua`, the same two the effects use): the cast goes to the ground
                // cell (x, y); any other type casts at the figure of the target npc.
                let me = figure_of(world, num(0));
                let spell = num(1).clamp(0.0, 65_535.0) as u16;
                if let Some(i) = me {
                    if matches!(num(3) as i64, 4 | 5) {
                        let at = Cell::new(
                            num(4).clamp(0.0, 65_535.0) as u16,
                            num(5).clamp(0.0, 65_535.0) as u16,
                        );
                        world.order_cast_at(i, spell, at);
                    } else if let Some(t) = figure_of(world, num(2)) {
                        world.order_cast(i, spell, t);
                    }
                }
            }
            "CGdsTransferMoney" => {
                // (copper, direction): the database server (0x0062CBC0) pays the player for
                // `Give` (2) and takes the money for `Take` (1) only when the purse holds it;
                // another direction does nothing.
                if let Some(owner) = avatar_figure(world).map(|f| f.owner) {
                    let copper = num(0).max(0.0) as u32;
                    let purse = world.loot.copper(owner);
                    match num(1) as i64 {
                        transfer::GIVE => {
                            world.loot.set_copper(owner, purse.saturating_add(copper))
                        }
                        transfer::TAKE if purse >= copper => {
                            world.loot.set_copper(owner, purse - copper);
                        }
                        _ => {}
                    }
                }
            }
            "CGdsTransferXP" => {
                // (xp, direction): the server (0x0062CD10) adds the experience for `Give` (2)
                // and does nothing else. The amount goes to the avatar's hero as a plain award
                // (no falloff, FIG-STAT-T6); the host also counts it (`ScriptApi::experience`).
                if num(1) as i64 == transfer::GIVE {
                    let amount = num(0).max(0.0) as u64;
                    self.experience = self.experience.saturating_add(amount);
                    if let Some(owner) = avatar_figure(world).map(|f| f.owner) {
                        world.award_xp(owner, u32::try_from(amount).unwrap_or(u32::MAX));
                    }
                }
            }
            "CGdsTransferItem" => {
                // (take item, give item, direction, amount), seen from the npc (0x0062C7A0):
                // `Take` (1) takes the take item from the player, who must hold it; `Give` (2)
                // gives the give item; `Exchange` (3) does both, only when the player holds the
                // take item and there is a give item to hand over (no row for item 0: the body
                // looks the give item up before it removes anything, SCRIPT-02-04). Another
                // direction does nothing. "Hold" and "take" cover the worn slots as well as
                // the backpack (the find walks every page, `EquipmentAll`).
                if let Some(owner) = avatar_figure(world).map(|f| f.owner) {
                    let amount = num(3).clamp(1.0, 65_535.0) as u16;
                    let (take, give) = (num(0).max(0.0) as u16, num(1).max(0.0) as u16);
                    let held = held_items(world, owner, take);
                    let has = take != 0 && held >= u32::from(amount);
                    match num(2) as i64 {
                        transfer::TAKE if has => transfer_item(world, owner, take, 0, amount),
                        transfer::GIVE if give != 0 => transfer_item(world, owner, 0, give, amount),
                        transfer::EXCHANGE if has && give != 0 => {
                            transfer_item(world, owner, take, give, amount);
                        }
                        _ => {}
                    }
                }
            }
            "CGdsInterferenceText" => {
                // `Outcry{NpcId, Tag, String, Color}` (message 0x1FA9): a line over the
                // figure's head and in the message log, for the UI to show.
                self.outcries.push(Outcry {
                    tick,
                    npc: num(0).max(0.0) as u32,
                    tag: node.arg(1).text().unwrap_or_default().to_string(),
                    text: node.arg(2).text().unwrap_or_default().to_string(),
                    colour: num(3).max(0.0) as u32,
                    delay: num(4) != 0.0,
                });
            }
            "CGdsFigureSetHealth" => {
                if let Some(i) = figure_of(world, num(0)) {
                    world.set_life(
                        i,
                        num(1).clamp(0.0, 65_535.0) as u16,
                        num(2).max(0.0) as u32,
                    );
                }
            }
            "CGdsFigureSetDialogFlag" => {
                if figure_of(world, num(0)).is_none() {
                    // No figure by that id: a scripted map object (a locked chest) keeps the
                    // dialog bit the player's click reads.
                    world
                        .map_objects
                        .set_dialog_by_script(num(0).max(0.0) as u32, true);
                }
                if let Some(i) = figure_of(world, num(0)) {
                    // Argument 1 is `Important` (`EnableDialog` forces TRUE, `SetDialogType`
                    // passes `MainQuest` = TRUE / `SideQuest` = FALSE): the command 0x0FCB sets
                    // HAS_DIALOG and sets or clears IS_IMPORTANT_DIALOG, the main-quest mark
                    // (DIALOG-01-07).
                    let important = num(1) != 0.0;
                    if let Some(f) = world.figure_mut(i) {
                        f.flags |= figure_flags::HAS_DIALOG;
                        if important {
                            f.flags |= figure_flags::IMPORTANT_DIALOG;
                        } else {
                            f.flags &= !figure_flags::IMPORTANT_DIALOG;
                        }
                    }
                    self.effects.push(Effect {
                        tick,
                        slot: i,
                        kind: EffectKind::DialogSet,
                    });
                }
            }
            "CGdsFigureClearDialogFlag" => {
                if figure_of(world, num(0)).is_none() {
                    world
                        .map_objects
                        .set_dialog_by_script(num(0).max(0.0) as u32, false);
                }
                if let Some(i) = figure_of(world, num(0)) {
                    if let Some(f) = world.figure_mut(i) {
                        f.flags &= !figure_flags::HAS_DIALOG;
                    }
                    self.effects.push(Effect {
                        tick,
                        slot: i,
                        kind: EffectKind::DialogCleared,
                    });
                }
            }
            "CGdsFigureVanish" => {
                if let Some(i) = figure_of(world, num(0)) {
                    // A vanished NPC that spawns again later (`SpawnOnlyWhen`, `Respawn`) comes
                    // back as its own unit (`UnitId = self` is 0 in the spawn action).
                    if let Some(f) = world.figure(i) {
                        self.npc_figures.insert(num(0) as u32, f.clone());
                        if !f.has_flag(figure_flags::DEAD) {
                            self.vanished.push((i, f.npc_id));
                        }
                    }
                    world.vanish(i);
                    self.effects.push(Effect {
                        tick,
                        slot: i,
                        kind: EffectKind::Vanished,
                    });
                }
            }
            // `Goto{X, Y, NpcId, Range, GotoMode, WalkMode}` (ctor 0x008D3640, run 0x008D90F0):
            // the figure walks to (X, Y). The npc is the engine's figure argument (0x008F25D0),
            // so `Goto{NpcId = 0}` walks the **avatar** — the cutscenes' own moves of it, which
            // the tutorial's opening uses twice. A range (argument 3) walks to the first standing
            // place within it instead of the cell (DoCmdScriptGoto, CUTSCENE-01-18); no place, no
            // order: the figure keeps what it does.
            "CGdsFigureGoto" => {
                if let Some(i) = figure_of(world, num(0)) {
                    let (x, y) = (num(1).max(0.0) as u16, num(2).max(0.0) as u16);
                    let range = num(3).clamp(0.0, f64::from(u16::MAX)) as u16;
                    let run = num(5) == 1.0;
                    // The goto mode (`GotoNormal` 0, `GotoForced` 1, `GotoContinuous` 2) is the
                    // job record's walking-mode byte (+0x1C): 0x006FD07C stores its sixth argument
                    // there. Modes 0 and 2 check for a battle on the way, 1 ignores aggro
                    // (SCRIPT-01-49). A mode the engine does not define stays a plain walk (0).
                    let mode = match num(4) as i64 {
                        1 => 1u8,
                        2 => 2,
                        _ => 0,
                    };
                    // A target that is the figure's own cell orders nothing: the command compares
                    // the two cells and returns before it writes a job or runs the order cancel
                    // (0x006FD07C via 0x006F4270, SCRIPT-01-84).
                    let own = world.figure(i).map(|f| f.cell);
                    if let Some(to) = world
                        .script_goto_target(i, Cell::new(x, y), range)
                        .filter(|to| Some(*to) != own)
                    {
                        world.order_walk(i, to, run);
                        if let Some(f) = world.figure_mut(i) {
                            f.next_job.flags |= sf_game::job::job_flags::SCRIPT_GOTO;
                            f.next_job.walking_mode = mode;
                        }
                        self.effects.push(Effect {
                            tick,
                            slot: i,
                            kind: EffectKind::WalkOrdered,
                        });
                    }
                }
            }
            "CGdsFigureSetFreezeFlag" => {
                // Command 0xFF7 -> 0x006FCD9C: a live figure (npc 0 is the avatar, resolved by
                // 0x008F25D0) gets or loses FREEZED (EFFECT-01-13).
                if let Some(i) = figure_of(world, num(0)) {
                    if let Some(f) = world.figure_mut(i) {
                        let alive = !f.is_free()
                            && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY);
                        if alive {
                            if num(1) == 0.0 {
                                f.flags &= !figure_flags::FREEZED;
                            } else {
                                f.flags |= figure_flags::FREEZED;
                            }
                        }
                    }
                }
            }
            SPAWN_CLASS => self.spawn(node, world, tick),
            "CGdsFigureSetTalkingFlag" => {
                // The command 0xFE8 handler 0x00757810 sets or clears IS_TALKING (DIALOG-01-04)
                // and marks the figure's dialog active (CUR_ACTIVE_DIALOG 0x80000): the traced
                // `Say` of T-001 turns 0x800400 into 0xC80400, both bits on the same tick
                // (DIALOG-01-06). `TalkAnimPlay` is this command with TRUE, `TalkAnimStop` with
                // FALSE, so a scripted line animates the figure's talk clip like a clicked dialog.
                if let Some(i) = figure_of(world, num(0)) {
                    if let Some(f) = world.figure_mut(i) {
                        if num(1) != 0.0 {
                            f.flags |= figure_flags::IS_TALKING | figure_flags::CUR_ACTIVE_DIALOG;
                        } else {
                            f.flags &=
                                !(figure_flags::IS_TALKING | figure_flags::CUR_ACTIVE_DIALOG);
                        }
                    }
                }
            }
            "CGdsTalk" => {
                if let Some(talk) = node.talk.clone() {
                    self.dialog.push(DialogOut::Talk {
                        tick,
                        npc: owner_npc,
                        talk,
                    });
                }
            }
            "CGdsEndDialog" => self.dialog.push(DialogOut::End {
                tick,
                npc: owner_npc,
            }),
            // Command 0xFFE (0x00757730): a live figure takes 0x7FFF damage from nobody and dies
            // as in a fight (loot, the death event; no kill credit).
            "CGdsKillNpc" => {
                if let Some(i) = figure_of(world, num(0)) {
                    let alive = world.figure(i).is_some_and(|f| {
                        !f.is_free()
                            && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                    });
                    if alive {
                        world.deal_damage(0, i, KILL_DAMAGE);
                    }
                }
            }
            "CGdsFigureChangeOwner" => {
                if let Some(i) = figure_of(world, num(0)) {
                    crate::figures::change_owner(world, i, num(1).clamp(0.0, 65_535.0) as u16);
                }
            }
            "CGdsFigureChangeUnit" => {
                if let Some(i) = figure_of(world, num(0)) {
                    crate::figures::change_unit(
                        world,
                        i,
                        num(1).clamp(0.0, 65_535.0) as u16,
                        num(2) != 0.0,
                    );
                }
            }
            "CGdsFigureChangeEquip" => {
                if let Some(i) = figure_of(world, num(0)) {
                    crate::figures::change_equipment(
                        world,
                        i,
                        num(1).clamp(0.0, 15.0) as u8,
                        num(2).clamp(0.0, 65_535.0) as u16,
                    );
                }
            }
            // (npc, mana, decrease) -> command 0x1003 (0x006FCE8A): set the current mana, or
            // use up `mana` more when `decrease` is set (as `CGdsFigureSetHealth`).
            "CGdsFigureSetMana" => {
                if let Some(f) = figure_of(world, num(0)).and_then(|i| world.figure_mut(i)) {
                    if !f.is_free() {
                        let value = num(1).clamp(0.0, 65_535.0) as u16;
                        let mana = &mut f.stats.mana;
                        mana.used = if num(2) == 0.0 {
                            mana.max().wrapping_sub(value)
                        } else {
                            mana.used.wrapping_add(value)
                        };
                    }
                }
            }
            "CGdsFigureHoldPosition" => {
                if let Some(i) = figure_of(world, num(0)) {
                    crate::figures::hold_position(world, i, num(1) != 0.0);
                }
            }
            "CGdsFigureSetAnimType" => self.outputs.push(ScriptOut::AnimType {
                npc: num(0).max(0.0) as u32,
                kind: num(1).max(0.0) as u32,
            }),
            "CGdsAvatarTeleport" => {
                let to = Cell::new(num(0).max(0.0) as u16, num(1).max(0.0) as u16);
                if to != Cell::new(0, 0) {
                    if let Some(i) = avatar_slot(world) {
                        crate::figures::teleport(world, i, to);
                    }
                }
            }
            // Only a clan whose goal is Script takes it (AI-01-13, 0x006CE560).
            "CGdsClanAttack" => {
                world.ai_clan_attack(
                    num(0).clamp(0.0, 65535.0) as u16,
                    num(1).clamp(0.0, 255.0) as u8,
                    Cell::new(num(2).max(0.0) as u16, num(3).max(0.0) as u16),
                    num(4) == 1.0,
                );
            }
            // (quest, state) -> message 0x1F7E; the server (0x0062C5E0) takes the states
            // Unsolvable, Known and Active only.
            "CGdsQuestChangeState" => {
                let state = num(1) as i64;
                if (1..=3).contains(&state) {
                    vars.set_quest(num(0).max(0.0) as u32, state as u8);
                }
            }
            "CGdsInfoText" => self.outputs.push(ScriptOut::InfoText {
                tag: node.arg(0).text().unwrap_or_default().to_string(),
                text: node.arg(1).text().unwrap_or_default().to_string(),
                colour: num(2).max(0.0) as u32,
                clear_after_speech: num(3) != 0.0,
            }),
            "CGdsLogString" => self.outputs.push(ScriptOut::Log {
                npc: num(0).max(0.0) as u32,
                text: node.arg(1).text().unwrap_or_default().to_string(),
            }),
            "CGdsSetMinimapAlert" => self.outputs.push(ScriptOut::MinimapAlert {
                x: num(0).max(0.0) as u16,
                y: num(1).max(0.0) as u16,
                kind: num(2).max(0.0) as u32,
            }),
            "CGdsUISoundEvent" => self.outputs.push(ScriptOut::UiSound {
                npc: owner_npc,
                sound: num(0).max(0.0) as u32,
            }),
            "CGdsEndGame" => self.outputs.push(ScriptOut::EndGame),
            "CGdsAddBindPoint" => self.outputs.push(ScriptOut::BindPoint {
                x: num(0).max(0.0) as u16,
                y: num(1).max(0.0) as u16,
            }),
            // The map-object table (SCRIPT-02-06): `ChangeObject` changes a misc object (a gate
            // opens or closes), `SetObject` places or removes one, `SpecialSetObject` places
            // several. The table is the world's, so `ObjectExists` sees the change at once. A
            // refused change is not dropped silently: it goes to the error ledger as a script
            // warning (STUBS-007), because a gate a script meant to open and that stayed shut is
            // exactly the kind of thing a playtest must see.
            "CGdsChangeObject" => {
                let cell = Cell::new(num(0).max(0.0) as u16, num(1).max(0.0) as u16);
                let kind = num(2).max(0.0) as u16;
                if kind != 0
                    && !world.change_map_object(
                        cell,
                        kind,
                        (num(4) != 0.0).then(|| num(3).max(0.0) as u16),
                    )
                {
                    self.refused.push((
                        owner_npc,
                        format!(
                            "ChangeObject refused at ({}, {}): no changeable object for kind {kind}",
                            cell.x, cell.y
                        ),
                    ));
                }
            }
            "CGdsSetObject" => {
                let cell = Cell::new(num(0).max(0.0) as u16, num(1).max(0.0) as u16);
                let (kind, delete) = (num(2).max(0.0) as u16, num(4) != 0.0);
                let angle = num(3).max(0.0) as u16;
                // The figure goes before the object comes (0x00757B70).
                let free = delete || clear_for_object(world, cell, kind, num(5) != 0.0);
                if !free || !world.set_map_object(cell, kind, angle, delete, false) {
                    self.refused.push((
                        owner_npc,
                        format!(
                            "SetObject refused at ({}, {}) for kind {kind} ({}): the cell has no \
                             such object, a figure stands on it or the cell is taken",
                            cell.x,
                            cell.y,
                            if delete { "delete" } else { "place" }
                        ),
                    ));
                }
            }
            "CGdsSpecialSetObject" => {
                let objects: Vec<(u16, u16, u16, u16)> = node
                    .units
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&[x, y, object, angle]| {
                        let w = |v: f64| v.clamp(0.0, 65_535.0) as u16;
                        (w(x), w(y), w(object), w(angle))
                    })
                    .collect();
                let mut refused = Vec::new();
                // One type the script may not place stops the whole list (0x00757CF0).
                let valid = objects.iter().all(|o| sf_game::objects::is_misc(o.2));
                for &(x, y, kind, angle) in &objects {
                    let cell = Cell::new(x, y);
                    if !valid
                        || !clear_for_object(world, cell, kind, true)
                        || !world.set_map_object(cell, kind, angle, false, false)
                    {
                        refused.push((x, y, kind));
                    }
                }
                if valid {
                    drop_cut_off_base_points(world);
                }
                if !refused.is_empty() {
                    self.refused.push((
                        owner_npc,
                        format!(
                            "SpecialSetObject placed {} of {}: refused {:?}",
                            objects.len() - refused.len(),
                            objects.len(),
                            refused
                        ),
                    ));
                }
            }
            // (resource, amount, side, flag): Give (2) adds, Take (1) subtracts only when the
            // stock holds it (SCRIPT-02-04's transfer flags). Exchange (3) is not defined for a
            // single good and does nothing (draft).
            "CGdsTransferResource" => {
                let (good, amount, side, flag) = (
                    num(0).clamp(0.0, 255.0) as u8,
                    num(1).max(0.0) as u32,
                    num(2).clamp(0.0, 1.0) as usize,
                    num(3) as i64,
                );
                let player = player_id(world);
                match flag {
                    transfer::GIVE => {
                        world.transfer_good(player, side, good, amount, true);
                    }
                    transfer::TAKE => {
                        world.transfer_good(player, side, good, amount, false);
                    }
                    _ => {}
                }
            }
            // The building the cell names goes to the player (`ChangeBuildingOwner`).
            "CGdsChangeBuildingOwner" => {
                let cell = Cell::new(num(0).max(0.0) as u16, num(1).max(0.0) as u16);
                if let Some(found) = building_cell_near(world, cell) {
                    world.change_building_owner(found, player_id(world));
                }
            }
            // `BuildingChangeRace{X, Y, Race}`: the building's record changes race.
            "CGdsBuildingChangeRace" => {
                world.change_building_race(
                    Cell::new(num(0).max(0.0) as u16, num(1).max(0.0) as u16),
                    num(2).clamp(0.0, 255.0) as u8,
                );
            }
            // The world's strategy AI takes both (AI-01-15). The goal is set here and nowhere else:
            // a second application would throw the clan's groups away once more. The free game's
            // `GdsRtsCoopSpawnSystem.lua` gives each creep camp its goal this way, ten seconds
            // after the camp's first units.
            "CGdsAiChangeGoal" => {
                let (clan, goal) = (num(0).max(0.0) as u32, num(1).max(0.0) as u32);
                world.ai_change_goal(clan.min(255) as u8, goal);
            }
            "CGdsAttackWave" => {
                let (source_race, target_race, percent) = (
                    num(0).max(0.0) as u32,
                    num(1).max(0.0) as u32,
                    num(2).max(0.0) as u32,
                );
                world.ai_attack_wave(source_race, target_race, percent);
                self.outputs.push(ScriptOut::AttackWave {
                    source_race,
                    target_race,
                    percent,
                });
            }
            other => cov.hit_unevaluated(other),
        }
    }

    /// `Spawn`: one figure of one of the action's units at the first free place around the
    /// point (see `sf_game::spawn`).
    ///
    /// The engine's constructor (0x008D3E00) resolves three of the action's arguments against
    /// the npc table when the action is built: the **unit** comes from the npc's record when the
    /// action names none (`UnitId = self` is 0), and when **X or Y is 0** the cell is the npc's
    /// own placed cell (the "appear where the map put it" rule of `Respawn`/`Umspawn`); a `Clan`
    /// of 0 takes the record's clan. `SpawnRelative` (`Target` set) puts it at the target's cell
    /// instead - the avatar for `Target = 0`.
    fn spawn(&mut self, node: &Node, world: &mut World, tick: u64) {
        let num = |i: usize| node.arg(i).num().unwrap_or(0.0);
        // The placement draw runs first, for every spawn (0x008D98E0), on the tick the action
        // is serialised: one tick before it shows in the figure table.
        let offsets = self.spawn_draw(tick.saturating_sub(1), num(5));
        let npc = num(0).max(0.0) as u32;
        // Every `Spawn` lists its `UnitId` (`AddUnit`); a 0 there means the npc's own unit.
        let listed = if node.units.is_empty() {
            0
        } else {
            let pick = self.next_random(node.units.len() as u64) as usize;
            node.units.get(pick).copied().unwrap_or(0.0) as u16
        };
        let placement = (npc != 0)
            .then(|| self.npc_records.get(&npc).copied())
            .flatten();
        let unit = if listed != 0 {
            listed
        } else {
            placement.map_or(0, |p| p.unit)
        };
        // `UnitId = self` (0) with an npc id: the vanished NPC comes back as itself, its
        // figure record as it was (stats, unit, owner), alive (CUTSCENE-01-08).
        let own = (listed == 0 && npc != 0)
            .then(|| self.npc_figures.get(&npc).cloned())
            .flatten();
        if unit == 0 && own.is_none() {
            return;
        }
        // `SpawnRelative`: the target npc's cell (the avatar for `Target = 0`).
        let relative = if num(3) == 1.0 {
            let target = num(4);
            if target == 0.0 {
                avatar_figure(world).map(|f| f.cell)
            } else {
                figure_of(world, target)
                    .and_then(|i| world.figure(i))
                    .map(|f| f.cell)
            }
        } else {
            None
        };
        let point = relative.unwrap_or_else(|| {
            let (x, y) = (num(1).max(0.0) as u16, num(2).max(0.0) as u16);
            if x == 0 || y == 0 {
                placement.map_or(Cell::new(x, y), |p| p.cell)
            } else {
                Cell::new(x, y)
            }
        });
        let Some(cell) = world.spawn_cell(spawn_point(world, point, offsets), &[]) else {
            return;
        };
        // The spawned figure carries the action's npc id unless a live figure has it already.
        // The spawn takes the npc's identity when no figure carries it; a dead holder (the
        // corpse of the killed npc the respawn brings back) does not keep it.
        let takes_npc = npc != 0
            && world.find_npc(npc).is_none_or(|old| {
                world
                    .figure(old)
                    .is_some_and(|f| f.has_flag(figure_flags::DEAD))
            });
        let spawned = match own {
            Some(mut f) => world
                .spawn_figure(f.unit_id, cell, f.owner)
                .inspect(|&slot| {
                    // The engine builds the respawn from the npc's unit (0x008D3E00 copies the
                    // unit, cell and clan bytes, never the race), so the race is the unit's, not
                    // the one a script gave the figure before it vanished: Liannon's Terror from
                    // the Deep turns neutral (`ChangeRace{152}`) and despawns (`Vanish`), and comes
                    // back hostile (SCRIPT-01-44, r68). The unit table's figure carries it; a world
                    // without the table keeps the snapshot's.
                    if let Some(race) = world
                        .units
                        .as_ref()
                        .and_then(|u| u.build_figure(f.unit_id, cell, f.owner, 0))
                        .map(|built| built.race)
                    {
                        f.race = race;
                    }
                    f.cell = cell;
                    f.destination = cell;
                    f.flags = (f.flags & !figure_flags::DEAD) | sf_game::spawn::SPAWN_FLAG;
                    // The job record is reset, its kind byte is not: the figure keeps what it was
                    // created as (FIG-STAT-T5: 11 for a unit-table figure, 9/10 for a hero), the
                    // byte the job dispatcher 0x006DF980 sorts the routine job by.
                    f.job = sf_game::JobRecord {
                        task: f.job.task,
                        ..sf_game::JobRecord::default()
                    };
                    f.next_job = sf_game::JobRecord::default();
                    f.countdown = 0;
                    f.master = 0;
                    world.insert(slot, f);
                    // Back in the world it stands idle like every new figure ([trace T-001]
                    // job 42, 0xA0).
                    world.start_idle(slot);
                }),
            None => world.spawn_figure(unit, cell, 0),
        };
        if let Some(slot) = spawned {
            // `NotPersistant` (argument 7, the engine's "KillOnExit"): the figure goes when the
            // platform is left. A slot a persistent spawn takes over is no longer one.
            match world
                .figure(slot)
                .map(|f| f.unit_id)
                .filter(|_| num(7) != 0.0)
            {
                Some(unit) => {
                    self.non_persistent.insert(slot, unit);
                }
                None => {
                    self.non_persistent.remove(&slot);
                }
            }
            // The spawn's clan (argument 6; [trace T-001] record +509 of the post-load goblins
            // is the 27 / 26 their groups name), what `ClanMember` counts. A 0 takes the npc
            // record's clan (0x008D3E00's last rule).
            if let Some(f) = world.figure_mut(slot) {
                let clan = num(6).max(0.0) as u8;
                f.clan = if clan == 0 {
                    placement.map_or(0, |p| p.clan)
                } else {
                    clan
                };
                // The npc's own record gives the respawn its cell, unit and clan (0x008D3E00
                // copies record +0x28, +2/+4 and +0x1FF - the byte the faction setter 0x006F834F
                // writes, i.e. the clan; the race byte is not read). The race therefore comes
                // from the unit again: a Terror from the Deep that a script made neutral
                // (`ChangeRace{152}`) is hostile again when it respawns (SCRIPT-01-43, r66).
                if takes_npc {
                    f.npc_id = npc;
                    // The dead holder of the id loses it: the respawn is the npc now, and the
                    // finds and machines must not answer on its corpse.
                    if let Some(old) =
                        world
                            .find_npc(npc)
                            .filter(|&old| old != slot)
                            .filter(|&old| {
                                world
                                    .figure(old)
                                    .is_some_and(|f| f.has_flag(figure_flags::DEAD))
                            })
                    {
                        if let Some(old) = world.figure_mut(old) {
                            old.npc_id = 0;
                        }
                    }
                }
            }
            // The spawn's `Effect` (argument 8, the number the Lua maps from the name, 0 = none)
            // and `Length` (argument 9, already in ticks: `GdsActions.lua`'s `Spawn` divides the
            // milliseconds by 100): the command's executor (0x006FD399) adds the effect to the
            // new figure with 0x006DDB80, the same effect table `SetEffect` fills (SPAWN-006:
            // the camps' `Materialize`, `GroundWave`).
            let effect = num(8).max(0.0) as u32;
            if effect != 0 {
                let length = num(9).max(0.0) as u64;
                let name = self
                    .effect_names
                    .get(&effect)
                    .cloned()
                    .unwrap_or_else(|| effect.to_string());
                self.cutscene
                    .effects
                    .entry(slot)
                    .or_default()
                    .push(FigureEffect {
                        name,
                        number: effect,
                        since: tick,
                        until: (length > 0).then(|| tick + length),
                        stopped: None,
                    });
            }
            self.effects.push(Effect {
                tick,
                slot,
                kind: EffectKind::Spawned,
            });
        }
    }
}

/// One step of the script layer's random stream (the multiplier `0xC1C64E6D`, increment
/// `0x00BC614E`, bits 16..30 kept), used by `FigureSpawn` for its placement (0x008D98E0).
pub(crate) fn gds_random(x: u32) -> u32 {
    (x.wrapping_mul(0xC1C6_4E6D).wrapping_add(0x00BC_614E) >> 16) & 0x7FFF
}

/// A spawn's random offset on one axis: `draw mod 2*range`; 0 stays, `1..=range` goes that far
/// toward lower coordinates, `range+1..2*range` that far toward higher ones (so +1..+range are
/// never drawn; [trace T-001] the deer of tick 41 at (223, 278), range 3: offsets -3..-1, 0, 4,
/// 5 only).
fn spawn_offset(draw: u32, range: u16) -> i32 {
    let span = u32::from(range) * 2;
    if span == 0 {
        return 0;
    }
    let d = (draw % span) as i32;
    if d != 0 && d <= i32::from(range) {
        -d
    } else {
        d
    }
}

/// Take the figure off a cell an object is to be placed on (0x00757B70, 0x00757CF0;
/// SCRIPT-02-06). `true`: the object may be placed. A type a script may not place moves nobody,
/// and without `remove` (the script's `DestroyNpc`) a figure on the cell keeps the object away.
/// Else the figure vanishes, whoever owns it; the avatar instead takes 30000 damage from nobody
/// and its body goes to the first place no figure holds in the rings 1..=10 around the cell.
fn clear_for_object(world: &mut World, cell: Cell, kind: u16, remove: bool) -> bool {
    /// The damage the avatar takes (0x00757B70 -> 0x006F4A57).
    const CRUSH_DAMAGE: u16 = 30_000;
    /// The rings the body is moved within (0x0074EAE0 with 0xA0001).
    const BODY_RINGS: u16 = 10;
    if !sf_game::objects::is_misc(kind) {
        return false;
    }
    let standing = world.figures().find(|(_, f)| {
        !f.is_free()
            && f.cell == cell
            && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
    });
    let Some((slot, avatar)) =
        standing.map(|(i, f)| (i, f.job.task == sf_game::figure::KIND_AVATAR))
    else {
        return true;
    };
    if !remove {
        return false;
    }
    if !avatar {
        world.vanish(slot);
        return true;
    }
    world.deal_damage(0, slot, CRUSH_DAMAGE);
    if let Some(to) = world.standing_place_from(slot, cell, 1, BODY_RINGS, true) {
        if let Some(f) = world.figure_mut(slot) {
            f.cell = to;
        }
    }
    true
}

/// After a list of placements every figure whose base point lies in another sector than the
/// figure itself loses it (0x00757CF0): the new objects may have cut the way back.
fn drop_cut_off_base_points(world: &mut World) {
    let cut: Vec<u16> = world
        .figures()
        .filter(|(_, f)| {
            !f.is_free() && world.grid.sector(f.cell) != world.grid.sector(f.destination)
        })
        .map(|(i, _)| i)
        .collect();
    for i in cut {
        if let Some(f) = world.figure_mut(i) {
            f.destination = Cell::default();
        }
    }
}

/// The building a `ChangeBuildingOwner{X, Y}` names: the object on the cell, or - when that cell
/// holds no building - the first building met walking out ring by ring to five cells
/// (0x008D86B0: the cell's occupancy is tested, then rings r = 1..5 east column, south row, west
/// column, north row, each from low to high; SCRIPT-01-62). The rotation point a script names
/// need not be the anchor the building table keeps.
fn building_cell_near(world: &World, cell: Cell) -> Option<Cell> {
    let holds = |cell: Cell| {
        world.buildings.iter().any(|(_, b)| b.cell == cell)
            || world.rts.records.values().any(|r| r.cell == cell)
    };
    if holds(cell) {
        return Some(cell);
    }
    let (x, y) = (i32::from(cell.x), i32::from(cell.y));
    let at = |dx: i32, dy: i32| {
        Some(Cell::new(
            u16::try_from(x + dx).ok()?,
            u16::try_from(y + dy).ok()?,
        ))
    };
    for r in 1..=5i32 {
        for k in 1..=2 * r {
            let ring = [(r, r - k), (r - k, -r), (-r, -r + k), (r - k, r)];
            for (dx, dy) in ring {
                if let Some(candidate) = at(dx, dy) {
                    if holds(candidate) {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    None
}

/// Where a spawn looks for its place: the point moved by the drawn offsets, unless that lands in
/// another sector of the grid (or off the map), then the point itself.
fn spawn_point(world: &World, point: Cell, offsets: Option<(i32, i32)>) -> Cell {
    let Some((dx, dy)) = offsets else {
        return point;
    };
    let moved = (
        u16::try_from(i32::from(point.x) + dx),
        u16::try_from(i32::from(point.y) + dy),
    );
    match moved {
        (Ok(x), Ok(y)) if world.grid.sector(Cell::new(x, y)) == world.grid.sector(point) => {
            Cell::new(x, y)
        }
        _ => point,
    }
}

impl PumpState {
    /// The placement draw of one `FigureSpawn` (0x008D98E0): the platform's spawn stream steps
    /// once (it starts at the platform id), the clock tick is added and stirred five times, then
    /// two further steps give the x and the y offset when the spawn has a range.
    ///
    /// [trace T-001] Greyfell (platform 63): after the 30 patrol spawns of ticks 35..40 the
    /// stream stands where 30 steps from 63 put it, and the ten deer of `TiereSuedOsten1`,
    /// serialised at tick 40, land on the drawn cells (8 of 8 comparable figures; the others'
    /// units come from the Lua shuffle).
    fn spawn_draw(&mut self, tick: u64, range: f64) -> Option<(i32, i32)> {
        self.spawn_state = gds_random(self.spawn_state);
        let mut stir = (tick as u32).wrapping_add(self.spawn_state);
        for _ in 0..5 {
            stir = gds_random(stir);
        }
        let range = range.clamp(0.0, f64::from(u16::MAX)) as u16;
        if range == 0 {
            return None;
        }
        let dx = gds_random(stir);
        let dy = gds_random(dx);
        Some((spawn_offset(dx, range), spawn_offset(dy, range)))
    }
}

/// The npc ids that speak (`CGdsCutSceneText`, the `CutSceneSay` action) in the cutscene begun by
/// action `begin` (`CGdsCutScene(1)`), in script order and each once (FACE-02-36). The cutscene
/// is the state chain `CreateCutScene` (`GdsCameraHelper.lua`) builds after the transition that
/// holds the begin action; the walk follows the chain's transitions from that one's target and
/// does not go past a transition that ends the cutscene (`CGdsCutScene(0)`), so another cutscene
/// of the same machine is not read.
pub fn cutscene_speakers(model: &Model, begin: NodeId) -> Vec<u32> {
    let is = |id: &NodeId, class: &str| model.node(*id).is_some_and(|n| n.class == class);
    let Some(start) = model
        .transitions
        .iter()
        .find(|t| t.actions.contains(&begin))
    else {
        return Vec::new();
    };
    let mut speakers = Vec::new();
    let mut seen_states = std::collections::BTreeSet::new();
    let mut todo = vec![start.target];
    let mut first = Some(start);
    while let Some(state) = todo.pop() {
        if !seen_states.insert(state) {
            continue;
        }
        let Some(s) = model.states.get(state) else {
            continue;
        };
        let transitions = first.take().into_iter().chain(
            s.transitions
                .iter()
                .filter_map(|t| model.transitions.get(*t)),
        );
        for t in transitions {
            for a in &t.actions {
                if is(a, "CGdsCutSceneText") {
                    let npc = model
                        .node(*a)
                        .and_then(|n| n.arg(0).num())
                        .map_or(0, |n| n.max(0.0) as u32);
                    if !speakers.contains(&npc) {
                        speakers.push(npc);
                    }
                }
            }
            let ends = t.actions.iter().any(|a| {
                is(a, "CGdsCutScene")
                    && model
                        .node(*a)
                        .is_some_and(|n| n.arg(0).num().unwrap_or(0.0) == 0.0)
            });
            // The script as written: a play-once chain's transitions are marked removed
            // (`RemoveTransitionAfterUse`), and still name the chain's next step.
            if !ends {
                todo.push(t.target);
            }
        }
    }
    speakers
}

/// An index of the npc ids a world holds, for tests and reports.
pub fn npc_slots(world: &World) -> BTreeMap<u32, u16> {
    (1..FIGURE_SLOTS)
        .filter_map(|i| {
            let f = world.figure(i)?;
            (!f.is_free() && f.npc_id != 0).then_some((f.npc_id, i))
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// The facts kept with a node are what the class-name predicates answered (PERF-01-77): the
    /// dispatch, the bus and spent answers, the class table's constructor default and the
    /// database key. Every condition class of the class table and the classes the pump dispatches
    /// on by name are held to it, so a new class cannot silently take another's interval.
    #[test]
    fn the_class_facts_agree_with_the_class_functions() {
        let mut classes: Vec<String> = crate::persist::condition_classes().collect();
        for class in [
            "CGdsConditionLogicalAnd",
            "CGdsConditionLogicalOr",
            "CGdsDialogBegin",
            "CGdsDialogAnswer",
            "CGdsDialogEnd",
            "CGdsFigureDeadEvent",
            "CGdsAvatarLocalTeleport",
            "CGdsTimeOfDay",
            "CGdsFigureAlive",
            "CGdsFigureJob",
            "CGdsPlayerHasAttrib",
        ] {
            classes.push(class.to_string());
        }
        for class in &classes {
            let facts = facts_of(class);
            assert_eq!(
                facts.kind == Kind::LogicalAnd,
                class == "CGdsConditionLogicalAnd",
                "{class}"
            );
            assert_eq!(
                facts.kind == Kind::LogicalOr,
                class == "CGdsConditionLogicalOr",
                "{class}"
            );
            assert_eq!(facts.kind == Kind::Event, is_event(class), "{class}");
            assert_eq!(facts.kind == Kind::Clock, is_clock(class), "{class}");
            assert_eq!(facts.bus, answers_next_tick(class), "{class}");
            assert_eq!(facts.spent, answer_is_spent(class), "{class}");
            assert_eq!(
                facts.interval,
                crate::persist::default_interval_of(class).unwrap_or(DEFAULT_INTERVAL as u32),
                "{class}"
            );
            // The database key of a node with a name in argument 0: both paths agree.
            let n = node(
                class,
                vec![
                    Val::Str("SomeVariable".into()),
                    Val::Num(1.0),
                    Val::Num(7.0),
                ],
            );
            assert_eq!(
                db_ref(&n).map(|r| r.owned()),
                DbRef::of(&n).map(|r| r.owned()),
                "{class}"
            );
        }
    }

    /// The cache keeps the order a save writes (variables by scope then name, then quests),
    /// finds a name without a key, and drops an entry (appcpu-r61).
    #[test]
    fn db_cache_keeps_key_order_and_borrowed_lookup() {
        let mut db = DbCache::default();
        db.insert(DbKey::Quest(7), DbEntry::Quest(2));
        db.insert(DbKey::Var(Scope::Npc(3), "b".into()), DbEntry::Var(None));
        db.insert(DbKey::Var(Scope::Global, "z".into()), DbEntry::Var(None));
        db.insert(DbKey::Var(Scope::Global, "a".into()), DbEntry::Var(None));
        let keys: Vec<DbKey> = db.iter().map(|(k, _)| k).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        assert_eq!(db.len(), 4);
        assert!(db.get(&DbRef::Var(Scope::Global, "a")).is_some());
        assert!(db.get(&DbRef::Var(Scope::Global, "q")).is_none());
        assert!(db.get(&DbRef::Quest(7)).is_some());
        db.drop_entry(&DbKey::Var(Scope::Npc(3), "b".into()));
        assert_eq!(db.len(), 3);
        assert!(db.get(&DbRef::Var(Scope::Npc(3), "b")).is_none());
        // The purse answer is read like the others but is not part of the entries a save writes:
        // the cash cache is the database server's, and the purse itself is saved with the player
        // (SCRIPT-02-04, SAVE-01-T4).
        db.insert(DbKey::Purse, DbEntry::Purse(Some(42)));
        assert_eq!(db.get(&DbRef::Purse), Some(&DbEntry::Purse(Some(42))));
        assert_eq!(db.len(), 3);
        assert_eq!(db.iter().count(), 3);
    }
    use crate::conditions::EquippedItems;
    use crate::model::{Machine, MachineHeader};
    use sf_game::{JobTable, MapGrid};

    fn node(class: &str, args: Vec<Val>) -> Node {
        Node {
            facts: facts_of(class),
            class: class.to_string(),
            args,
            negated: false,
            interval: None,
            owner_npc: 0,
            cache: None,
            stamp: None,
            units: Vec::new(),
            latch: None,
            talk: None,
            saved: None,
        }
    }

    /// One machine, one state, one self-transition `flag == 1 -> flag = 0`.
    fn flag_machine(header: Option<MachineHeader>) -> Model {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_7".into(),
            npc_id: 7,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header,
        });
        let s = m.add_state(machine, "_IDLE".into()).unwrap();
        let t = m.add_transition(s, "t".into(), s).unwrap();
        let flag = || Val::Str("gfFlag".into());
        let c = m.add_node(node(
            "CGdsDbVariable",
            vec![flag(), Val::Num(0.0), Val::Num(1.0), Val::Num(0.0)],
        ));
        let a = m.add_node(node(
            "CGdsDbVariableSet",
            vec![flag(), Val::Num(0.0), Val::Num(0.0)],
        ));
        m.transitions[t].conditions = vec![c];
        m.transitions[t].actions = vec![a];
        m
    }

    /// One machine, one state, one self-transition gated on the player's purse: the copper the
    /// script wants, `has >= needs` (0x008E4200).
    fn purse_machine(needs: f64) -> Model {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_9".into(),
            npc_id: 9,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let s = m.add_state(machine, "_IDLE".into()).unwrap();
        let t = m.add_transition(s, "cash".into(), s).unwrap();
        let c = m.add_node(node("CGdsPlayerCashRequest", vec![Val::Num(needs)]));
        m.transitions[t].conditions = vec![c];
        m
    }

    fn run(model: &mut Model, ticks: std::ops::RangeInclusive<u64>) -> Vec<u64> {
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let mut vars = Vars::default();
        vars.set(Scope::Global, "gfFlag", VarValue::Int(1));
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        for t in ticks {
            world.tick = t;
            pump.run(
                model,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        }
        pump.fired.iter().map(|f| f.tick).collect()
    }

    /// `CGdsAddBindPoint{X,Y}` (the script's action 53, CAMPAIGN-01-17) reaches the app as the
    /// `BindPoint` output with the cell it was built with: the 0xFFF command the engine's action
    /// sends. The map decides where the stone lands; the pump carries the coordinates.
    #[test]
    fn the_add_bind_point_action_publishes_its_cell() {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_7".into(),
            npc_id: 7,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let s = m.add_state(machine, "_IDLE".into()).unwrap();
        let t = m.add_transition(s, "start".into(), s).unwrap();
        let a = m.add_node(node(
            "CGdsAddBindPoint",
            vec![Val::Num(188.0), Val::Num(291.0)],
        ));
        m.transitions[t].actions = vec![a];
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        for tick in 1..=10 {
            world.tick = tick;
            pump.run(
                &mut m,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        }
        assert!(
            pump.outputs
                .iter()
                .any(|o| matches!(o, crate::outputs::ScriptOut::BindPoint { x: 188, y: 291 })),
            "outputs: {:?}",
            pump.outputs
        );
    }

    /// STUBS-007: a map-object change the world refuses is not dropped silently - the pump keeps
    /// it (owner npc + what was refused) so the host publishes it as a script warning and the
    /// error ledger shows it. The engine's handler refuses a cell that holds no changeable object
    /// (`0x00757240`: a misc object's type at the cell), and a script that meant to open a gate
    /// then stays shut.
    #[test]
    fn a_refused_object_change_is_kept_for_the_error_ledger() {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_7".into(),
            npc_id: 7,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let s = m.add_state(machine, "_IDLE".into()).unwrap();
        let t = m.add_transition(s, "start".into(), s).unwrap();
        // The shipped form (`p101/n0.lua:290`): ChangeObject{X, Y, Object} at a cell with no
        // object at all on a flat world.
        let a = m.add_node(node(
            "CGdsChangeObject",
            vec![Val::Num(9.0), Val::Num(9.0), Val::Num(803.0)],
        ));
        m.transitions[t].actions = vec![a];
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        for tick in 1..=3 {
            world.tick = tick;
            pump.run(
                &mut m,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        }
        assert!(
            pump.refused.iter().any(|(npc, m)| *npc == 7
                && m.contains("ChangeObject refused")
                && m.contains("(9, 9)")),
            "refused: {:?}",
            pump.refused
        );
    }

    /// Run one action of npc 7 on a flat world with `figures` in it.
    fn world_after(action: Node, figures: &[(u16, sf_game::Figure)]) -> World {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_7".into(),
            npc_id: 7,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let s = m.add_state(machine, "_IDLE".into()).unwrap();
        let done = m.add_state(machine, "DONE".into()).unwrap();
        let t = m.add_transition(s, "start".into(), done).unwrap();
        let a = m.add_node(action);
        m.transitions[t].actions = vec![a];
        let mut world = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        for (slot, f) in figures {
            world.insert(*slot, f.clone());
        }
        let (mut vars, mut cov) = (Vars::default(), Coverage::default());
        let mut pump = PumpState::new();
        for tick in 1..=3 {
            world.tick = tick;
            pump.run(
                &mut m,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        }
        world
    }

    fn living(kind: u8, owner: u16, cell: Cell) -> sf_game::Figure {
        let mut f = sf_game::Figure {
            owner,
            cell,
            ..Default::default()
        };
        f.job.task = kind;
        f.stats.life.base = 200;
        f
    }

    fn place(x: u16, y: u16, destroy: f64) -> Node {
        let args = [f64::from(x), f64::from(y), 852.0, 0.0, 0.0, destroy];
        node("CGdsSetObject", args.map(Val::Num).to_vec())
    }

    /// SCRIPT-02-06 (0x00757B70): with `DestroyNpc` any figure on the cell goes, a player's
    /// soldier without an npc id too; without it the figure stays and no object comes.
    #[test]
    fn an_object_placed_on_a_figure_removes_it_only_with_destroy_npc() {
        let at = Cell::new(9, 9);
        let soldier = [(3u16, living(sf_game::figure::KIND_UNIT, 1, at))];
        let w = world_after(place(9, 9, 1.0), &soldier);
        assert!(w.map_objects.at(at).is_some(), "the rock lies there");
        assert!(w
            .figure(3)
            .is_some_and(|f| f.has_flag(figure_flags::DEAD) && World::is_released(f)));

        let w = world_after(place(9, 9, 0.0), &soldier);
        assert!(w.map_objects.at(at).is_none(), "the cell is held");
        assert!(w.figure(3).is_some_and(|f| !f.has_flag(figure_flags::DEAD)));
    }

    /// The avatar under the rock dies of 30000 damage and its body lies beside it.
    #[test]
    fn an_object_placed_on_the_avatar_kills_it_and_moves_the_body() {
        let at = Cell::new(9, 9);
        let avatar = [(3u16, living(sf_game::figure::KIND_AVATAR, 1, at))];
        let w = world_after(place(9, 9, 1.0), &avatar);
        assert!(w.map_objects.at(at).is_some());
        let f = w.figure(3).unwrap();
        assert!(f.has_flag(figure_flags::DEAD) && !World::is_released(f));
        assert_ne!(f.cell, at);
        assert!(f.cell.x.abs_diff(9) <= 10 && f.cell.y.abs_diff(9) <= 10);
    }

    /// `SpecialPlaceObjects` (0x00757CF0) needs no flag, and one type it may not place stops the
    /// whole list.
    #[test]
    fn a_list_of_objects_clears_its_cells_or_places_nothing() {
        let at = Cell::new(9, 9);
        let npc = [(3u16, living(sf_game::figure::KIND_UNIT, 0, at))];
        let list = |second: f64| {
            let mut n = node("CGdsSpecialSetObject", Vec::new());
            n.units = vec![9.0, 9.0, 852.0, 0.0, 15.0, 15.0, second, 0.0];
            n
        };
        let w = world_after(list(852.0), &npc);
        assert!(w.map_objects.at(at).is_some());
        assert!(w.map_objects.at(Cell::new(15, 15)).is_some());
        assert!(w.figure(3).is_some_and(|f| f.has_flag(figure_flags::DEAD)));
        // 0x301 is a bindstone.
        let w = world_after(list(769.0), &npc);
        assert!(w.map_objects.at(at).is_none());
        assert!(w.figure(3).is_some_and(|f| !f.has_flag(figure_flags::DEAD)));
    }

    #[test]
    fn a_poller_asks_once_past_its_interval_and_a_write_drops_the_answer() {
        // Default interval 60: the first request is at tick 61 (the stamp starts at 0). A
        // variable poller is answered over the bus, so the answer is stored at tick 62 and the
        // transition fires then (GDS-A: one tick after the ask, SCRIPT-01-67). The action's write
        // drops the cached answer, so the transition does not fire again before the next request
        // (tick 122, after the interval that runs from the first request), which sees the cleared
        // flag.
        let mut m = flag_machine(None);
        assert_eq!(run(&mut m, 1..=200), vec![62]);

        // SCRIPT-02-04: the purse poller is a database poller on the same bus (slot 3 0x008E9330
        // asks through 0x008E1110, slot 7 0x008E3460 stores the answer 0x1F98), so it asks at 61
        // and answers from the cash cache at 62: the transition fires one tick after the ask,
        // not at the ask. The bus carries the copper the server read when it took the request.
        let mut m = purse_machine(20.0);
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let mut avatar = sf_game::Figure {
            owner: 1,
            ..sf_game::Figure::default()
        };
        avatar.job.task = 10;
        world.insert(1, avatar);
        world.loot.set_copper(1, 50);
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        for tick in 1..=61 {
            world.tick = tick;
            pump.run(
                &mut m,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        }
        assert!(
            pump.fired.is_empty(),
            "the purse poller answered at its ask tick: {:?}",
            pump.fired
        );
        assert_eq!(
            pump.db.inflight,
            vec![(62, DbKey::Purse, DbEntry::Purse(Some(50)))],
            "the ask at 61 is not on the bus"
        );
        world.tick = 62;
        pump.run(
            &mut m,
            &mut vars,
            &mut cov,
            &mut world,
            &EquippedItems,
            &crate::cutscene::Silent,
        );
        assert_eq!(
            pump.fired.iter().map(|f| f.tick).collect::<Vec<_>>(),
            vec![62]
        );
        assert!(
            pump.db.inflight.is_empty(),
            "the answer is still on the bus"
        );
    }

    /// Every class `api::SURFACE` calls implemented is evaluated or applied by the pump: a
    /// condition has an evaluator (or is a logical, event, clock or database condition), an
    /// action does not land in the unevaluated bucket.
    #[test]
    fn every_implemented_class_is_handled() {
        use crate::api::{Kind, Status, SURFACE};
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let vars = Vars::default();
        let client = ClientState::default();
        for e in SURFACE.iter().filter(|e| e.status != Status::Missing) {
            let n = node(e.class, vec![Val::Num(0.0); 6]);
            match e.kind {
                Kind::Condition => {
                    let r = Reads {
                        world: &world,
                        vars: &vars,
                        items: &EquippedItems,
                        client: &client,
                        tick: 1,
                        speech_until: 0,
                        cache: &ReadCache::default(),
                    };
                    let handled = raw_check(&n, &r).is_some()
                        || is_logical(e.class)
                        || is_event(e.class)
                        || is_clock(e.class)
                        || DbKey::of(&Node {
                            args: vec![Val::Str("x".into()), Val::Num(0.0)],
                            ..n.clone()
                        })
                        .is_some();
                    assert!(handled, "{} has no evaluator", e.class);
                }
                Kind::Action => {
                    let mut pump = PumpState::new();
                    let mut cov = Coverage::default();
                    let mut v = Vars::default();
                    if !pump.apply_cutscene(&n, &mut world, &crate::cutscene::Silent, 1)
                        && e.class != "CGdsRemoveTransition"
                    {
                        pump.apply(&n, 0, &mut v, &mut cov, &mut world, 1);
                    }
                    assert!(cov.unevaluated.is_empty(), "{} is not applied", e.class);
                }
            }
        }
    }

    /// `CGdsFigureDeadEvent{7}` in the current state latches when npc 7's figure dies in the
    /// world and the transition fires on that pump.
    #[test]
    fn a_death_fires_the_dying_transition() {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_7".into(),
            npc_id: 7,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let idle = m.add_state(machine, "_IDLE".into()).unwrap();
        let dying = m.add_state(machine, "DYING".into()).unwrap();
        let t = m.add_transition(idle, "die".into(), dying).unwrap();
        let c = m.add_node(node("CGdsFigureDeadEvent", vec![Val::Num(7.0)]));
        m.transitions[t].conditions = vec![c];
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        world.insert(
            3,
            sf_game::Figure {
                owner: 0,
                npc_id: 7,
                ..sf_game::Figure::default()
            },
        );
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        let mut step = |world: &mut World, pump: &mut PumpState, m: &mut Model| {
            world.tick += 1;
            pump.run(
                m,
                &mut vars,
                &mut cov,
                world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        };
        step(&mut world, &mut pump, &mut m);
        step(&mut world, &mut pump, &mut m);
        assert!(pump.fired.is_empty());
        world.figure_mut(3).unwrap().flags |= figure_flags::DEAD;
        step(&mut world, &mut pump, &mut m);
        assert_eq!(pump.fired.len(), 1);
        assert_eq!(pump.fired[0].to, "DYING");
        assert_eq!(pump.fired[0].tick, 3);
    }

    /// An event condition nested in `ODER`/`UND` latches like a top-level one: P206 Urias'
    /// umspawn waits on `ODER(AvatarLocalTeleport{}, IsNpcFlagTrue{...})`, and a nested event
    /// that never latched left the whole branch false (the ghost never followed the jump).
    #[test]
    fn an_event_nested_in_a_logical_condition_latches() {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_8404".into(),
            npc_id: 8404,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let idle = m.add_state(machine, "_IDLE".into()).unwrap();
        let nirvana = m.add_state(machine, "NIRVANA".into()).unwrap();
        let t = m.add_transition(idle, "umspawn".into(), nirvana).unwrap();
        let event = m.add_node(node("CGdsAvatarLocalTeleport", vec![]));
        let alive = m.add_node(node("CGdsFigureAlive", vec![Val::Num(999.0)]));
        let or = m.add_node(node(
            "CGdsConditionLogicalOr",
            vec![Val::Node(event), Val::Node(alive)],
        ));
        m.transitions[t].conditions = vec![or];
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        let mut step = |world: &mut World, pump: &mut PumpState, m: &mut Model| {
            world.tick += 1;
            pump.run(
                m,
                &mut vars,
                &mut cov,
                world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        };
        step(&mut world, &mut pump, &mut m);
        step(&mut world, &mut pump, &mut m);
        assert!(pump.fired.is_empty(), "the OR is false");
        latch_avatar_teleported(&mut m, 3);
        step(&mut world, &mut pump, &mut m);
        assert_eq!(pump.fired.len(), 1, "the nested event latched");
        assert_eq!(pump.fired[0].to, "NIRVANA");
    }

    /// SCRIPT-01-49: `Goto{GotoMode}` is the job's walking-mode byte (0x006FD07C stores it): normal
    /// 0 and continuous 2 check for a battle on the way, forced 1 ignores aggro. Before the host
    /// ordered every script goto as a manual (forced) walk.
    #[test]
    fn a_script_goto_carries_its_goto_mode_into_the_job() {
        for (mode, run) in [(0.0, 0.0), (1.0, 1.0), (2.0, 0.0)] {
            let mut m = Model::default();
            let machine = m.add_machine(Machine {
                name: "_NPC_7".into(),
                npc_id: 7,
                kind: 1,
                states: Vec::new(),
                current: None,
                pos: (0, 0),
                header: None,
            });
            let idle = m.add_state(machine, "_IDLE".into()).unwrap();
            let t = m.add_transition(idle, "go".into(), idle).unwrap();
            let a = m.add_node(node(
                "CGdsFigureGoto",
                vec![
                    Val::Num(7.0),
                    Val::Num(20.0),
                    Val::Num(20.0),
                    Val::Num(1.0),
                    Val::Num(mode),
                    Val::Num(run),
                ],
            ));
            m.transitions[t].actions = vec![a];
            let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
            world.insert(
                3,
                sf_game::Figure {
                    owner: 0,
                    npc_id: 7,
                    cell: Cell::new(10, 10),
                    ..sf_game::Figure::default()
                },
            );
            let mut vars = Vars::default();
            let mut cov = Coverage::default();
            let mut pump = PumpState::new();
            for _ in 0..6 {
                world.tick += 1;
                pump.run(
                    &mut m,
                    &mut vars,
                    &mut cov,
                    &mut world,
                    &EquippedItems,
                    &crate::cutscene::Silent,
                );
            }
            let f = world.figure(3).unwrap();
            assert_eq!(
                f.next_job.walking_mode, mode as u8,
                "goto mode {mode} is the job's walking mode"
            );
            assert_eq!(
                f.next_job.flags & sf_game::job::job_flags::RUN_MODE != 0,
                run == 1.0,
                "the walk mode is the run flag"
            );
        }
    }

    /// SCRIPT-01-84: a script goto whose target (after the range search) is the figure's own cell
    /// orders nothing, as 0x006FD07C does; a goto to another cell still orders the walk.
    #[test]
    fn a_script_goto_to_the_figures_own_cell_orders_nothing() {
        for (target, ordered) in [((10.0, 10.0), false), ((20.0, 20.0), true)] {
            let mut m = Model::default();
            let machine = m.add_machine(Machine {
                name: "_NPC_7".into(),
                npc_id: 7,
                kind: 1,
                states: Vec::new(),
                current: None,
                pos: (0, 0),
                header: None,
            });
            let idle = m.add_state(machine, "_IDLE".into()).unwrap();
            let t = m.add_transition(idle, "go".into(), idle).unwrap();
            let a = m.add_node(node(
                "CGdsFigureGoto",
                vec![
                    Val::Num(7.0),
                    Val::Num(target.0),
                    Val::Num(target.1),
                    Val::Num(0.0),
                    Val::Num(0.0),
                    Val::Num(0.0),
                ],
            ));
            m.transitions[t].actions = vec![a];
            let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
            world.insert(
                3,
                sf_game::Figure {
                    owner: 0,
                    npc_id: 7,
                    cell: Cell::new(10, 10),
                    ..sf_game::Figure::default()
                },
            );
            let mut vars = Vars::default();
            let mut cov = Coverage::default();
            let mut pump = PumpState::new();
            for _ in 0..6 {
                world.tick += 1;
                pump.run(
                    &mut m,
                    &mut vars,
                    &mut cov,
                    &mut world,
                    &EquippedItems,
                    &crate::cutscene::Silent,
                );
            }
            let f = world.figure(3).unwrap();
            assert_eq!(
                f.next_job.flags & sf_game::job::job_flags::SCRIPT_GOTO != 0,
                ordered,
                "goto to {target:?} from (10,10): ordered = {ordered}"
            );
        }
    }

    /// SCRIPT-008 / SPELL-004: `FigureCastSpell{TargetType = World/Area, X, Y}` is a cast at the
    /// map position (job target kind 4 and the cell), not nothing.
    #[test]
    fn a_cast_with_a_world_target_is_ordered_at_the_ground_cell() {
        for target_type in [4.0, 5.0] {
            let mut m = Model::default();
            let machine = m.add_machine(Machine {
                name: "_NPC_7".into(),
                npc_id: 7,
                kind: 1,
                states: Vec::new(),
                current: None,
                pos: (0, 0),
                header: None,
            });
            let idle = m.add_state(machine, "_IDLE".into()).unwrap();
            let t = m.add_transition(idle, "cast".into(), idle).unwrap();
            let a = m.add_node(node(
                "CGdsFigureCastSpell",
                vec![
                    Val::Num(7.0),
                    Val::Num(33.0),
                    Val::Num(0.0),
                    Val::Num(target_type),
                    Val::Num(21.0),
                    Val::Num(22.0),
                ],
            ));
            m.transitions[t].actions = vec![a];
            let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
            world.insert(
                3,
                sf_game::Figure {
                    owner: 0,
                    npc_id: 7,
                    cell: Cell::new(10, 10),
                    ..sf_game::Figure::default()
                },
            );
            let mut vars = Vars::default();
            let mut cov = Coverage::default();
            let mut pump = PumpState::new();
            for _ in 0..6 {
                world.tick += 1;
                pump.run(
                    &mut m,
                    &mut vars,
                    &mut cov,
                    &mut world,
                    &EquippedItems,
                    &crate::cutscene::Silent,
                );
            }
            let target = world.figure(3).unwrap().next_job.target;
            assert_eq!(
                (target.kind, target.x, target.y),
                (4, 21, 22),
                "type {target_type}: a cast at the position"
            );
        }
    }

    /// SCRIPT-01-51/SCRIPT-02-37: a script `Attack{}` is the player's attack order plus 5000 hate
    /// for the target in the attacker's table (0x006FAF7A -> 0x006B6AE0).
    #[test]
    fn a_script_attack_writes_hate_for_its_target() {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_7".into(),
            npc_id: 7,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let idle = m.add_state(machine, "_IDLE".into()).unwrap();
        let t = m.add_transition(idle, "hit".into(), idle).unwrap();
        let a = m.add_node(node("CGdsFigureAttack", vec![Val::Num(7.0), Val::Num(8.0)]));
        m.transitions[t].actions = vec![a];
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        for (slot, npc, owner, x) in [(3u16, 7u32, 0u16, 10u16), (4, 8, 1, 12)] {
            world.insert(
                slot,
                sf_game::Figure {
                    owner,
                    npc_id: npc,
                    cell: Cell::new(x, 10),
                    ..sf_game::Figure::default()
                },
            );
        }
        // The attacker holds a weapon block (the validator's 0x006B3050 test, SCRIPT-02-37).
        world.figure_mut(3).unwrap().melee = sf_game::figure::Weapon {
            min_damage: 1,
            max_damage: 2,
            min_range: 1,
            max_range: 1,
            speed: 100,
            ..sf_game::figure::Weapon::default()
        };
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        for _ in 0..6 {
            world.tick += 1;
            pump.run(
                &mut m,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        }
        let f = world.figure(3).unwrap();
        assert!(
            f.hate.iter().any(|h| h.figure == 4 && h.hate >= 5000),
            "the attacker holds hate for its target"
        );
        assert!(f.flags & figure_flags::AGGROED != 0);
    }

    /// SCRIPT-02-37: `AttackTarget`'s third argument is the attack validator's friendly-fire
    /// gate (0x006F85B2). Two figures of one owner are friends (0x006FE953), so the plain
    /// FALSE order is refused - no job, no hate, no AGGROED - and TRUE takes job 125 and writes
    /// `{target, 0, 5000}` into the attacker's table.
    #[test]
    fn a_script_attack_on_a_friend_needs_the_friendly_fire_flag() {
        let run = |friendly: bool| {
            let mut m = Model::default();
            let machine = m.add_machine(Machine {
                name: "_NPC_7".into(),
                npc_id: 7,
                kind: 1,
                states: Vec::new(),
                current: None,
                pos: (0, 0),
                header: None,
            });
            let idle = m.add_state(machine, "_IDLE".into()).unwrap();
            let done = m.add_state(machine, "DONE".into()).unwrap();
            // One shot: the transition leaves the loop, so the order is given exactly once.
            let t = m.add_transition(idle, "hit".into(), done).unwrap();
            let flag = if friendly { 1.0 } else { 0.0 };
            let a = m.add_node(node(
                "CGdsFigureAttack",
                vec![Val::Num(7.0), Val::Num(8.0), Val::Num(flag)],
            ));
            m.transitions[t].actions = vec![a];
            let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
            for (slot, npc) in [(3u16, 7u32), (4, 8)] {
                world.insert(
                    slot,
                    sf_game::Figure {
                        owner: 1,
                        npc_id: npc,
                        cell: Cell::new(10 + slot, 10),
                        ..sf_game::Figure::default()
                    },
                );
            }
            world.figure_mut(3).unwrap().melee = sf_game::figure::Weapon {
                min_damage: 1,
                max_damage: 2,
                min_range: 1,
                max_range: 1,
                speed: 100,
                ..sf_game::figure::Weapon::default()
            };
            let mut vars = Vars::default();
            let mut cov = Coverage::default();
            let mut pump = PumpState::new();
            for _ in 0..6 {
                world.tick += 1;
                pump.run(
                    &mut m,
                    &mut vars,
                    &mut cov,
                    &mut world,
                    &EquippedItems,
                    &crate::cutscene::Silent,
                );
            }
            world
        };
        let refused = run(false);
        let f = refused.figure(3).unwrap();
        assert_eq!(
            f.next_job.id,
            sf_game::JobId::default(),
            "a refused order leaves the next job alone"
        );
        assert!(
            f.hate.iter().all(|h| h.figure != 4),
            "a refused order writes no hate"
        );
        assert_eq!(f.flags & figure_flags::AGGROED, 0);
        let ordered = run(true);
        let f = ordered.figure(3).unwrap();
        assert_eq!(f.next_job.id, sf_game::JobId::MANUAL_WALK_TO_TARGET);
        assert_eq!(
            (f.next_job.target.kind, f.next_job.target.index),
            (1, 4),
            "job 125 at the friend"
        );
        assert!(
            f.hate
                .iter()
                .any(|h| h.figure == 4 && h.aggro == 0 && h.hate == 5000),
            "the friendly-fire order writes {{target, 0, 5000}}, table {:?}",
            f.hate
        );
    }

    /// SCRIPT-01-101: a script `Follow` runs the engine's validity test 0x006F9215. A
    /// follower of another clan is refused (no master, no FOLLOW flag) and the same order across
    /// the team line... in a campaign every player is clan 28, so the test with battle rules and
    /// two owners is exercised by [`spawn::tests::a_follow_order_runs_the_engine_validity_test`].
    /// Here: a building's npc id (P101's `Follow{Target = 5937}`) names no figure and is refused.
    #[test]
    fn a_follow_order_naming_a_building_is_refused() {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_7".into(),
            npc_id: 7,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let idle = m.add_state(machine, "_IDLE".into()).unwrap();
        let done = m.add_state(machine, "DONE".into()).unwrap();
        let t = m.add_transition(idle, "go".into(), done).unwrap();
        // `Follow{Target = 5937}`: the target's npc id resolves to no live figure.
        m.transitions[t].actions = vec![m.add_node(node(
            "CGdsFigureFollow",
            vec![Val::Num(7.0), Val::Num(5937.0), Val::Num(1.0)],
        ))];
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        world.insert(
            3,
            sf_game::Figure {
                owner: 1,
                npc_id: 7,
                cell: Cell::new(10, 10),
                ..sf_game::Figure::default()
            },
        );
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        for _ in 0..6 {
            world.tick += 1;
            pump.run(
                &mut m,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        }
        let f = world.figure(3).unwrap();
        assert_eq!(f.master, 0, "a building's npc id is no figure to follow");
        assert!(!f.has_flag(figure_flags::FOLLOW));
    }

    /// SCRIPT-01-101: a `StopFollow` (`on = 0`) is not tested (0x006FBBA0 reads the
    /// target only for `on != 0`), so a follower whose master died still stops.
    #[test]
    fn a_stop_follow_needs_no_live_target() {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_7".into(),
            npc_id: 7,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let idle = m.add_state(machine, "_IDLE".into()).unwrap();
        let done = m.add_state(machine, "DONE".into()).unwrap();
        let t = m.add_transition(idle, "go".into(), done).unwrap();
        m.transitions[t].actions = vec![m.add_node(node(
            "CGdsFigureFollow",
            vec![Val::Num(7.0), Val::Num(8.0), Val::Num(0.0)],
        ))];
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        for (slot, npc) in [(3u16, 7u32), (4, 8)] {
            world.insert(
                slot,
                sf_game::Figure {
                    owner: 1,
                    npc_id: npc,
                    cell: Cell::new(10 + slot, 10),
                    ..sf_game::Figure::default()
                },
            );
        }
        world.figure_mut(3).unwrap().master = 4;
        world.figure_mut(3).unwrap().flags |= figure_flags::FOLLOW;
        world.figure_mut(4).unwrap().flags |= figure_flags::DEAD;
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        for _ in 0..6 {
            world.tick += 1;
            pump.run(
                &mut m,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        }
        let f = world.figure(3).unwrap();
        assert_eq!(f.master, 0, "a stop clears a master whose figure died");
        assert!(!f.has_flag(figure_flags::FOLLOW));
    }

    /// SCRIPT-01-103 / RTS-01-122: a script's `AttackTarget` resolves a kind-3 target
    /// (0x008F25D0 -> 0x006AC960's id map). A stone named by its object id, and one named by its
    /// map object's **script id**, both take the order; a script id that names no slot changes
    /// nothing.
    #[test]
    fn a_script_attack_reaches_a_monument() {
        use sf_game::rts::objects::SpecialObject;
        use sf_game::rts::Monument;

        let run = |npc: f64, script_id: u32| {
            let mut m = Model::default();
            let machine = m.add_machine(Machine {
                name: "_NPC_7".into(),
                npc_id: 7,
                kind: 1,
                states: Vec::new(),
                current: None,
                pos: (0, 0),
                header: None,
            });
            let idle = m.add_state(machine, "_IDLE".into()).unwrap();
            let done = m.add_state(machine, "DONE".into()).unwrap();
            let t = m.add_transition(idle, "go".into(), done).unwrap();
            // `AttackTarget{NpcId = 7, Target = npc, FriendlyFire = TRUE}`: the own stone.
            m.transitions[t].actions = vec![m.add_node(node(
                "CGdsFigureAttack",
                vec![Val::Num(7.0), Val::Num(npc), Val::Num(1.0)],
            ))];
            let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
            let mut stone = Monument::placed(&SpecialObject {
                id: 40,
                kind: 0x303,
                cell: Cell::new(20, 20),
                angle: 0,
                capacity: 1,
            });
            stone.owner = 1;
            stone.power = 60;
            stone.power_max = 60;
            world.rts.monuments.insert(40, stone);
            if script_id != 0 {
                world.map_objects.place_at(
                    40,
                    sf_game::MapObject {
                        id: 0,
                        kind: 0x303,
                        cell: Cell::new(50, 50),
                        angle: 0,
                        script_id,
                        xdata: Default::default(),
                        dialog: false,
                    },
                );
            }
            world.insert(
                3,
                sf_game::Figure {
                    owner: 1,
                    npc_id: 7,
                    cell: Cell::new(14, 20),
                    ..sf_game::Figure::default()
                },
            );
            world.figure_mut(3).unwrap().melee = sf_game::figure::Weapon {
                min_damage: 1,
                max_damage: 2,
                min_range: 1,
                max_range: 1,
                speed: 100,
                ..sf_game::figure::Weapon::default()
            };
            let mut vars = Vars::default();
            let mut cov = Coverage::default();
            let mut pump = PumpState::new();
            for _ in 0..6 {
                world.tick += 1;
                pump.run(
                    &mut m,
                    &mut vars,
                    &mut cov,
                    &mut world,
                    &EquippedItems,
                    &crate::cutscene::Silent,
                );
            }
            world
        };
        // By the slot's object id.
        let by_id = run(40.0, 0);
        assert_eq!(
            by_id.figure(3).unwrap().next_job.id,
            sf_game::JobId::WALK_TO_ATTACK_MONUMENT,
            "a stone named by its object id arms job 8"
        );
        // By the map object's script id (the id `n0.lua` names for the object).
        let by_script = run(4439.0, 4439);
        assert_eq!(
            by_script.figure(3).unwrap().next_job.id,
            sf_game::JobId::WALK_TO_ATTACK_MONUMENT,
            "a stone named by its map object's script id arms job 8"
        );
        // An id that names no figure and no slot changes nothing.
        let nowhere = run(9999.0, 0);
        assert_ne!(
            nowhere.figure(3).unwrap().next_job.id,
            sf_game::JobId::WALK_TO_ATTACK_MONUMENT
        );
    }

    /// SCRIPT-01-47: the state evaluation calls slot 8 of every condition of a tested transition
    /// (0x008EDC30) and the event conditions' slot 8 zeroes the latch (0x008E6340), so a message
    /// is taken by the first test of its transition even when the transition does not fire. An
    /// answer whose sibling condition is false at that test is lost, not kept for a bound of
    /// ticks (the old 30-tick draft).
    #[test]
    fn a_tested_transition_takes_its_latches_whether_or_not_it_fires() {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_7".into(),
            npc_id: 7,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let idle = m.add_state(machine, "_IDLE".into()).unwrap();
        let done = m.add_state(machine, "DONE".into()).unwrap();
        let t = m.add_transition(idle, "both".into(), done).unwrap();
        // Two messages in one transition: the answer and the close of the dialog.
        let answer = m.add_node(node("CGdsDialogAnswer", vec![Val::Num(7.0), Val::Num(1.0)]));
        let end = m.add_node(node("CGdsDialogEnd", vec![Val::Num(7.0)]));
        m.transitions[t].conditions = vec![answer, end];
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        let mut step = |world: &mut World, pump: &mut PumpState, m: &mut Model| {
            world.tick += 1;
            pump.run(
                m,
                &mut vars,
                &mut cov,
                world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        };
        step(&mut world, &mut pump, &mut m);
        latch_event(&mut m, 7, DialogEvent::Answer(1), world.tick);
        assert!(m.nodes[answer].latch.is_some());
        // The next pump tests the transition: the End is not there, nothing fires, and the
        // answer's latch is gone.
        step(&mut world, &mut pump, &mut m);
        assert!(pump.fired.is_empty());
        assert!(m.nodes[answer].latch.is_none(), "the test took the answer");
        // The close arrives within the old 30-tick bound: it fires nothing on its own.
        for _ in 0..5 {
            step(&mut world, &mut pump, &mut m);
        }
        latch_event(&mut m, 7, DialogEvent::End, world.tick);
        step(&mut world, &mut pump, &mut m);
        assert!(
            pump.fired.is_empty(),
            "the answer was not kept for the close"
        );
        // Both in the same window fire.
        latch_event(&mut m, 7, DialogEvent::Answer(1), world.tick);
        latch_event(&mut m, 7, DialogEvent::End, world.tick);
        step(&mut world, &mut pump, &mut m);
        assert_eq!(pump.fired.len(), 1);
        assert_eq!(pump.fired[0].to, "DONE");
    }

    /// PERF-01-69: the pump's figure-lookup cache answers exactly what the world's own scans
    /// answer, for a duplicated npc id (the lowest slot), a missing npc, a repeated ask and the
    /// avatar.
    #[test]
    fn the_read_cache_equals_the_world_scans() {
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        for (slot, npc, owner) in [(9u16, 7u32, 0u16), (3, 7, 0), (5, 11, 2), (40, 12, 1)] {
            world.insert(
                slot,
                sf_game::Figure {
                    owner,
                    npc_id: npc,
                    ..sf_game::Figure::default()
                },
            );
        }
        let cache = ReadCache::default();
        for npc in [0u32, 7, 11, 12, 13, 7, 11, 99, 12] {
            assert_eq!(
                cache.find_npc(&world, npc),
                world.find_npc(npc),
                "npc {npc}"
            );
        }
        assert_eq!(
            cache.find_npc(&world, 7),
            Some(3),
            "the lowest slot holds the npc"
        );
        assert_eq!(cache.avatar(&world), world.avatar());
        assert_eq!(cache.avatar(&world), world.avatar(), "asked twice");
    }

    /// `FigureAlive` (slot 13 0x008E3B40) is false for an npc with **no live figure** - not yet
    /// spawned by `SpawnOnlyWhen`, vanished, or gone - so `FigureDead` is true for it. That is the
    /// engine rule (CUTSCENE-01-14: the Bone Temple's extro begins while Belial is still born-dead)
    /// and it is what the scripts' "all these npcs are dead" chains rely on. An earlier attempt
    /// made a never-born npc read alive; it stopped those cutscenes from triggering (round 47).
    #[test]
    fn a_missing_figure_reads_dead() {
        let alive = |world: &World, npc: f64| {
            let vars = Vars::default();
            let items = EquippedItems;
            let client = ClientState::default();
            let r = Reads {
                world,
                vars: &vars,
                items: &items,
                client: &client,
                tick: 1,
                speech_until: 0,
                cache: &ReadCache::default(),
            };
            raw_check(&node("CGdsFigureAlive", vec![Val::Num(npc)]), &r)
        };
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        world.insert(
            3,
            sf_game::Figure {
                owner: 0,
                npc_id: 7,
                ..sf_game::Figure::default()
            },
        );
        assert_eq!(alive(&world, 7.0), Some(true), "it stands");
        world.vanish(3);
        assert!(world.find_npc(7).is_none(), "the vanish clears the npc id");
        assert_eq!(
            alive(&world, 7.0),
            Some(false),
            "no live figure: not alive, so FigureDead is true"
        );
        assert_eq!(
            alive(&world, 8.0),
            Some(false),
            "an npc that never spawned reads the same"
        );
        world.insert(
            4,
            sf_game::Figure {
                owner: 0,
                npc_id: 9,
                flags: figure_flags::DEAD,
                ..sf_game::Figure::default()
            },
        );
        assert_eq!(alive(&world, 9.0), Some(false), "a dead table entry");
    }

    /// `FigureJob{Job = JobIdle}` holds for a figure standing in an idle job (42 after a walk,
    /// 1) without aggro, not for one that walks or fights, and never for another job argument.
    #[test]
    fn figure_job_idle_is_the_idle_job_class() {
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        world.insert(
            3,
            sf_game::Figure {
                owner: 0,
                npc_id: 7,
                ..sf_game::Figure::default()
            },
        );
        let vars = Vars::default();
        let client = ClientState::default();
        let ask = |world: &World, job: f64| {
            let r = Reads {
                world,
                vars: &vars,
                items: &EquippedItems,
                client: &client,
                tick: 1,
                speech_until: 0,
                cache: &ReadCache::default(),
            };
            raw_check(
                &node("CGdsFigureJob", vec![Val::Num(7.0), Val::Num(job)]),
                &r,
            )
        };
        for (job, idle) in [(42, true), (1, true), (38, false), (40, false), (0, false)] {
            world.figure_mut(3).unwrap().job.id = sf_game::job::JobId(job);
            assert_eq!(ask(&world, 0.0), Some(idle), "job {job}");
        }
        world.figure_mut(3).unwrap().job.id = sf_game::job::JobId::WARRIOR_NOTHING;
        assert_eq!(ask(&world, 42.0), Some(false), "only kJobIdle is asked");
        world.figure_mut(3).unwrap().flags |= figure_flags::GOT_AGGRO;
        assert_eq!(ask(&world, 0.0), Some(false), "aggro is not idle");
    }

    /// SCRIPT-02-03 / CUTSCENE-01-08: `Stop{NpcId = Avatar}` (0xFCC) drops what the figure does —
    /// the walking job, the pending order and the Shift queue — so a cutscene's begin leaves the
    /// avatar nothing to play after it ends.
    #[test]
    fn stop_drops_the_pending_orders_with_the_job() {
        use sf_game::orders::{Order, OrderMode};
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        world.insert(
            3,
            sf_game::Figure {
                owner: 1,
                cell: Cell::new(10, 10),
                ..sf_game::Figure::default()
            },
        );
        world.start_idle(3);
        assert!(world.issue(
            3,
            Order::Walk {
                to: Cell::new(14, 10),
                run: false
            },
            OrderMode::Now
        ));
        assert!(world.issue(
            3,
            Order::Walk {
                to: Cell::new(18, 10),
                run: false
            },
            OrderMode::Queue
        ));
        assert_eq!(world.figure(3).unwrap().order_queue.len(), 1);

        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_0".into(),
            npc_id: 0,
            kind: 0,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let s = m.add_state(machine, "_IDLE".into()).unwrap();
        let t = m.add_transition(s, "t".into(), s).unwrap();
        let stop = m.add_node(node("CGdsFigureStop", vec![Val::Num(0.0)]));
        m.transitions[t].actions = vec![stop];
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        for tick in 1..=4 {
            world.tick = tick;
            pump.run(
                &mut m,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        }

        let f = world.figure(3).unwrap();
        assert_eq!(
            f.job.id,
            sf_game::JobId::WARRIOR_NOTHING,
            "the walk is dropped"
        );
        assert!(f.order_queue.is_empty(), "the queued order is dropped");
        assert_eq!(
            f.next_job.id,
            sf_game::JobRecord::default().id,
            "no pending order"
        );
    }

    /// The engine's one figure resolver (0x008F25D0): npc 0 is the **avatar**, not "this
    /// script's npc". A `Goto{NpcId = 0}` walks the avatar (the cutscenes' own moves of it), and
    /// a non-zero npc walks that figure — never the other way round.
    #[test]
    fn an_npc_zero_argument_resolves_to_the_avatar() {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        // The avatar: owned, unit-less, race 0 (is_avatar).
        world.insert(
            3,
            sf_game::Figure {
                owner: 1,
                cell: Cell::new(10, 10),
                ..sf_game::Figure::default()
            },
        );
        world.start_idle(3);
        // A named npc (id 3354) on the same map.
        world.insert(
            4,
            sf_game::Figure {
                owner: 0,
                npc_id: 3354,
                cell: Cell::new(20, 20),
                ..sf_game::Figure::default()
            },
        );
        world.start_idle(4);

        // A machine whose own npc is 3354, so the resolver cannot fall back to "self".
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_3354".into(),
            npc_id: 3354,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let s = m.add_state(machine, "_IDLE".into()).unwrap();
        let t = m.add_transition(s, "t".into(), s).unwrap();
        // `Goto{NpcId = 0, X = 12, Y = 10}`: the avatar, not npc 3354.
        m.transitions[t].actions = vec![m.add_node(node(
            "CGdsFigureGoto",
            vec![
                Val::Num(0.0),
                Val::Num(12.0),
                Val::Num(10.0),
                Val::Num(5.0),
                Val::Num(0.0),
                Val::Num(0.0),
            ],
        ))];
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        for tick in 1..=4 {
            world.tick = tick;
            pump.run(
                &mut m,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
        }
        let avatar = world.figure(3).unwrap();
        assert_eq!(avatar.next_job.id, sf_game::JobId::GOTO, "the avatar walks");
        assert_eq!(avatar.next_job.walk_to, (12, 10));
        assert_eq!(
            world.figure(4).unwrap().next_job.id,
            sf_game::JobRecord::default().id,
            "the named npc is not moved by npc 0"
        );
    }

    #[test]
    fn a_machine_saved_mid_transition_waits() {
        let header = MachineHeader {
            entry_id: 0,
            entry_words: [0, 63, 7],
            words: [1, 7, 0, 1],
            header: [63, 0, 1],
        };
        let mut m = flag_machine(Some(header));
        assert!(m.machines[0].awaiting_commit());
        assert!(run(&mut m, 1..=200).is_empty());
    }

    /// SCRIPT-02-05: the tutorial's client conditions answer what the shell last saw — the open
    /// window's interface mode, the selection, the camera, the info text, the ability lines, the
    /// summons and the spell memory's items. No stub: each answer changes with `ClientState`.
    #[test]
    fn the_client_conditions_answer_the_client_state() {
        use crate::client::{WINDOW_MERCHANT, WINDOW_NONE, WINDOW_QUESTBOOK};
        let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let vars = Vars::default();
        let ask = |client: &ClientState, class: &str, args: Vec<f64>| {
            let r = Reads {
                world: &world,
                vars: &vars,
                items: &EquippedItems,
                client,
                tick: 1,
                speech_until: 0,
                cache: &ReadCache::default(),
            };
            raw_check(&node(class, args.into_iter().map(Val::Num).collect()), &r)
        };
        // `IsInventoryOpen(w)`: a window is open, and for w 0..=7 that it is that interface
        // mode; 8 is the wildcard "any window". The tutorial asks 0 (equipment), 4 (quest
        // book), 6 (character) and `Negated(8)` for "every window closed again" (nine gates of
        // n3358.lua; the walkthrough run showed the old equality model firing them early).
        let mut client = ClientState::default();
        for w in [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0] {
            assert_eq!(ask(&client, "CGdsIsInventoryOpen", vec![w]), Some(false));
        }
        client.window = WINDOW_QUESTBOOK;
        assert_eq!(ask(&client, "CGdsIsInventoryOpen", vec![4.0]), Some(true));
        assert_eq!(ask(&client, "CGdsIsInventoryOpen", vec![8.0]), Some(true));
        assert_eq!(ask(&client, "CGdsIsInventoryOpen", vec![5.0]), Some(false));
        client.window = WINDOW_MERCHANT;
        assert_eq!(ask(&client, "CGdsIsInventoryOpen", vec![5.0]), Some(true));
        client.window = WINDOW_NONE;
        // The camera: the standard isometric view, not the third person one (the tutorial's
        // state 3 asks `Negated(IsIsoView)` and its end state `IsIsoView`).
        client.iso_view = true;
        assert_eq!(ask(&client, "CGdsIsIsoView", vec![]), Some(true));
        client.iso_view = false;
        assert_eq!(ask(&client, "CGdsIsIsoView", vec![]), Some(false));
        // The selection: npc 0 is the avatar, the figures' own npc ids the rest.
        client.selected_npcs = vec![0, 3358];
        assert_eq!(ask(&client, "CGdsIsNpcSelected", vec![0.0]), Some(true));
        assert_eq!(ask(&client, "CGdsIsNpcSelected", vec![3358.0]), Some(true));
        assert_eq!(ask(&client, "CGdsIsNpcSelected", vec![3325.0]), Some(false));
        // The selected monument, by the cell and the distance estimate.
        client.selected_monument = Some((183, 443));
        assert_eq!(
            ask(&client, "CGdsIsMonumentSelected", vec![183.0, 443.0, 1.0]),
            Some(true)
        );
        assert_eq!(
            ask(&client, "CGdsIsMonumentSelected", vec![183.0, 442.0, 1.0]),
            Some(true)
        );
        assert_eq!(
            ask(&client, "CGdsIsMonumentSelected", vec![300.0, 300.0, 1.0]),
            Some(false)
        );
        // The selected building: its type, or any building for the argument 0.
        client.selected_building = Some(2);
        assert_eq!(
            ask(&client, "CGdsIsBuildingSelected", vec![2.0, 0.0, 0.0, 1.0]),
            Some(true)
        );
        assert_eq!(
            ask(&client, "CGdsIsBuildingSelected", vec![0.0, 0.0, 0.0, 1.0]),
            Some(true)
        );
        assert_eq!(
            ask(&client, "CGdsIsBuildingSelected", vec![5.0, 0.0, 0.0, 1.0]),
            Some(false)
        );
        // The info text box the tutorial chains its steps on.
        client.info_text_active = false;
        assert_eq!(ask(&client, "CGdsIsInfoTextActive", vec![]), Some(false));
        client.info_text_active = true;
        assert_eq!(ask(&client, "CGdsIsInfoTextActive", vec![]), Some(true));
        // The ability lines running on the avatar: n0.lua turns line 152 (Berserk) into its flag.
        client.ability_lines.clear();
        assert_eq!(
            ask(&client, "CGdsIsMeleeAbilityActive", vec![152.0]),
            Some(false)
        );
        client.ability_lines.push(152);
        assert_eq!(
            ask(&client, "CGdsIsMeleeAbilityActive", vec![152.0]),
            Some(true)
        );
        assert_eq!(
            ask(&client, "CGdsIsMeleeAbilityActive", vec![1588.0]),
            Some(false)
        );
        // The summons' creo ids.
        client.creos.clear();
        assert_eq!(ask(&client, "CGdsIsCreoActive", vec![7.0]), Some(false));
        client.creos.push(7);
        assert_eq!(ask(&client, "CGdsIsCreoActive", vec![7.0]), Some(true));
        // The spell memory holds items: the tutorial asks Berserk's item 3211.
        client.spell_memory.clear();
        assert_eq!(
            ask(&client, "CGdsIsSpellMemorized", vec![3211.0]),
            Some(false)
        );
        client.spell_memory.push(3211);
        assert_eq!(
            ask(&client, "CGdsIsSpellMemorized", vec![3211.0]),
            Some(true)
        );
    }

    /// DIALOG-01-04/-06: `TalkAnimPlay` / `TalkAnimStop` build the talk command 0xFE8 (handler
    /// 0x00757810), which sets IS_TALKING with CUR_ACTIVE_DIALOG and clears both. The traced `Say`
    /// of T-001 turns 0x800400 into 0xC80400 on one tick, so a scripted line animates the figure's
    /// talk clip as a clicked dialog does.
    #[test]
    fn a_script_talk_animation_sets_and_clears_is_talking() {
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        world.insert(
            3,
            sf_game::Figure {
                owner: 0,
                npc_id: 7,
                ..sf_game::Figure::default()
            },
        );
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        let on = node(
            "CGdsFigureSetTalkingFlag",
            vec![Val::Num(7.0), Val::Num(1.0)],
        );
        pump.apply(&on, 0, &mut vars, &mut cov, &mut world, 1);
        let f = world.figure(3).unwrap();
        assert!(
            f.has_flag(figure_flags::IS_TALKING),
            "the talk clip runs (0x00757810)"
        );
        assert!(f.has_flag(figure_flags::CUR_ACTIVE_DIALOG));
        let off = node(
            "CGdsFigureSetTalkingFlag",
            vec![Val::Num(7.0), Val::Num(0.0)],
        );
        pump.apply(&off, 0, &mut vars, &mut cov, &mut world, 2);
        let f = world.figure(3).unwrap();
        assert!(!f.has_flag(figure_flags::IS_TALKING | figure_flags::CUR_ACTIVE_DIALOG));
    }

    /// SCRIPT-01-20: `PlayerUnitInRange`'s kind is the job record's creation task - 10 the avatar,
    /// 9 a hero, neither of them "the rest" - and only the player's figures count, by the
    /// distance estimate.
    #[test]
    fn the_player_unit_kinds_split_by_creation_task() {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let mut avatar = sf_game::Figure {
            owner: 1,
            cell: Cell::new(10, 10),
            ..sf_game::Figure::default()
        };
        avatar.job.task = 10;
        world.insert(1, avatar);
        let mut hero = sf_game::Figure {
            owner: 1,
            cell: Cell::new(12, 10),
            ..sf_game::Figure::default()
        };
        hero.job.task = 9;
        world.insert(2, hero);
        let vars = Vars::default();
        let ask = |kind: f64, at: (u16, u16), range: f64| {
            let r = Reads {
                world: &world,
                vars: &vars,
                items: &EquippedItems,
                client: &ClientState::default(),
                tick: 1,
                speech_until: 0,
                cache: &ReadCache::default(),
            };
            raw_check(
                &node(
                    "CGdsPlayerFigureInRangeCircle",
                    vec![
                        Val::Num(f64::from(at.0)),
                        Val::Num(f64::from(at.1)),
                        Val::Num(range),
                        Val::Num(kind),
                    ],
                ),
                &r,
            )
        };
        // `FigureAvatar` 0, `FigureHero` 1, `FigureRest` 2, `FigureAll` 3.
        assert_eq!(ask(0.0, (10, 10), 1.0), Some(true), "the avatar is task 10");
        assert_eq!(ask(1.0, (10, 10), 1.0), Some(false));
        assert_eq!(ask(1.0, (12, 10), 1.0), Some(true), "the hero is task 9");
        assert_eq!(
            ask(2.0, (10, 10), 4.0),
            Some(false),
            "no other owned figure"
        );
        assert_eq!(ask(3.0, (10, 10), 4.0), Some(true));
    }

    /// SCRIPT-02-04 (0x008E7490, 0x008E3520): the level of the player's avatar and the unspent
    /// points of its hero record; mode 2 needs both.
    #[test]
    fn the_avatar_level_and_the_unspent_points() {
        use sf_game::experience::HeroProgress;
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let mut avatar = sf_game::Figure {
            owner: 1,
            level: 7,
            ..sf_game::Figure::default()
        };
        avatar.job.task = 10;
        world.insert(1, avatar);
        world.xp.set_hero(
            1,
            HeroProgress {
                stat_points: 3,
                ability_points: 0,
                ..HeroProgress::default()
            },
        );
        let vars = Vars::default();
        let ask = |class: &str, args: Vec<f64>| {
            let r = Reads {
                world: &world,
                vars: &vars,
                items: &EquippedItems,
                client: &ClientState::default(),
                tick: 1,
                speech_until: 0,
                cache: &ReadCache::default(),
            };
            raw_check(&node(class, args.into_iter().map(Val::Num).collect()), &r)
        };
        // `AvatarHasLevel{Player, Level}`.
        assert_eq!(ask("CGdsAvatarHasLevel", vec![0.0, 7.0]), Some(true));
        assert_eq!(ask("CGdsAvatarHasLevel", vec![0.0, 8.0]), Some(false));
        // `AdvancementLookUp{Stat, Ability, Mode}`: 0 stat, 1 ability, 2 both.
        assert_eq!(
            ask("CGdsAdvancementLookUp", vec![2.0, 0.0, 0.0]),
            Some(true)
        );
        assert_eq!(
            ask("CGdsAdvancementLookUp", vec![0.0, 0.0, 1.0]),
            Some(false)
        );
        assert_eq!(
            ask("CGdsAdvancementLookUp", vec![0.0, 0.0, 2.0]),
            Some(false)
        );
    }

    /// SCRIPT-02-03 (0x008E9010): a monument held by a player (1..=199) in the circle; a claim of
    /// player 0 (nobody) does not count.
    #[test]
    fn a_claimed_monument_is_in_use() {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        world.claimed_monuments.push(sf_game::ClaimedMonument {
            cell: Cell::new(20, 20),
            player: 1,
        });
        world.claimed_monuments.push(sf_game::ClaimedMonument {
            cell: Cell::new(40, 40),
            player: 0,
        });
        let vars = Vars::default();
        let r = Reads {
            world: &world,
            vars: &vars,
            items: &EquippedItems,
            client: &ClientState::default(),
            tick: 1,
            speech_until: 0,
            cache: &ReadCache::default(),
        };
        let ask = |x: f64, y: f64, range: f64| {
            raw_check(
                &node(
                    "CGdsMonumentOccupied",
                    vec![Val::Num(x), Val::Num(y), Val::Num(range)],
                ),
                &r,
            )
        };
        assert_eq!(ask(20.0, 20.0, 0.0), Some(true));
        assert_eq!(ask(25.0, 20.0, 5.0), Some(true));
        assert_eq!(ask(25.0, 20.0, 4.0), Some(false));
        assert_eq!(ask(40.0, 40.0, 0.0), Some(false), "player 0 holds nothing");
    }

    /// SIM-19 / `0x0062CED0` (`kDbScriptVariableOperatorSetRandom`): the operator draws from the
    /// **database controller's own stream** - the controller's three words at +0x700C run through
    /// the CORE-01-11 generator (`0x00631510`), the same stream the loot rolls use (LOOT-01-2) and
    /// not the sim's - in the range `0..=MaxValue` inclusive: the draw is
    /// `((max + 1) * word) >> 16` and the scaled result replaces the stream's first word. The host
    /// drew from the pump's xorshift in `0..max-1`, which shifted every add-on campaign's random
    /// branch. `World::loot.rng` is that controller stream (seeded 0, our choice, LOOT-01-2).
    #[test]
    fn set_random_draws_from_the_database_controllers_stream_in_the_engine_range() {
        let mut m = Model::default();
        let machine = m.add_machine(Machine {
            name: "_NPC_11".into(),
            npc_id: 11,
            kind: 1,
            states: Vec::new(),
            current: None,
            pos: (0, 0),
            header: None,
        });
        let s = m.add_state(machine, "_IDLE".into()).unwrap();
        let t = m.add_transition(s, "roll".into(), s).unwrap();
        let a = m.add_node(node(
            "CGdsDbVariableModify",
            vec![
                Val::Str("RandomCounter".into()),
                Val::Num(0.0),
                Val::Num(2.0),
                Val::Num(6.0),
            ],
        ));
        m.transitions[t].actions = vec![a];
        // The transition has no conditions, so it fires every pump from tick 2; the write lands a
        // tick later (DB_LATENCY) and the draw happens when the action is applied.
        let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let mut vars = Vars::default();
        let mut cov = Coverage::default();
        let mut pump = PumpState::new();
        let before = world.loot.rng;
        let pump_stream_before = pump.rng;
        let mut seen: Vec<i64> = Vec::new();
        for tick in 1..=9u64 {
            world.tick = tick;
            pump.run(
                &mut m,
                &mut vars,
                &mut cov,
                &mut world,
                &EquippedItems,
                &crate::cutscene::Silent,
            );
            // From tick 3 on, every pump applies one write (the fire at tick 2 lands at 3, and
            // the self-transition fires once per pump after it).
            if tick >= 3 {
                if let Some(VarValue::Int(v)) = vars.get(Scope::Global, "RandomCounter") {
                    seen.push(*v);
                }
            }
        }
        let mut expected = before;
        let want: Vec<i64> = (0..seen.len())
            .map(|_| i64::from(expected.draw(6)))
            .collect();
        assert!(!want.is_empty(), "the action fired at least once");
        assert_eq!(
            seen, want,
            "every draw is the controller stream's 0..=6 draw"
        );
        assert_eq!(
            world.loot.rng, expected,
            "the controller stream advanced once per draw"
        );
        assert_eq!(
            pump.rng, pump_stream_before,
            "the pump's own stream is not the controller's"
        );
        assert!(
            seen.iter().all(|v| (0..=6).contains(v)),
            "SetRandom's range is 0..=MaxValue: {seen:?}"
        );
    }
}

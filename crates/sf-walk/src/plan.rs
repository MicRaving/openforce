// SPDX-License-Identifier: GPL-3.0-or-later
//! The walker's goals, read from the script state: what the machines' current states wait on
//! that the player can bring about.
//!
//! For every machine, the transitions of its current state are read; each condition that names
//! the player (npc 0, the avatar) or a figure the player can kill or talk to becomes a goal. A
//! goal's weight is the quest work its transition (or the next state's) would do: a transition
//! whose actions begin, solve or change a quest weighs most. Nothing here is per map.

use std::collections::BTreeSet;

use sf_game::figure::figure_flags;
use sf_game::{Cell, World};
use sf_scriptapi::model::{Model, Node, NodeId};

/// What the walker can do for a machine.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Goal {
    /// Talk to the NPC with this script id.
    Talk(u32),
    /// Bring the avatar within `range` of a cell.
    Reach { x: u16, y: u16, range: u16 },
    /// Strike down this figure slot (it is hostile to the avatar).
    Kill(u16),
    /// Take the loot of this corpse.
    Loot(u16),
    /// Open the chest with this object handle at this cell.
    Chest { handle: u16, x: u16, y: u16 },
    /// Claim the monument (or runestone) object at this cell (RTS-01, the avatar's claim).
    Claim { object: u16, x: u16, y: u16 },
    /// Demolish the building with this engine index at this cell (a `!BuildingInRangeCircle`
    /// condition, COMBAT-01-14: the avatar's order is job 141, `World::order_attack_building`).
    Demolish { building: u16, x: u16, y: u16 },
    /// Walk into the portal with this index and take the map change (CAMPAIGN-01-05): the
    /// walker's last goal, when no machine has offered one for a while.
    Portal { index: u16, x: u16, y: u16 },
}

impl Goal {
    pub fn describe(&self) -> String {
        match self {
            Goal::Talk(npc) => format!("talk to npc {npc}"),
            Goal::Reach { x, y, range } => format!("reach ({x},{y}) r{range}"),
            Goal::Kill(slot) => format!("kill figure {slot}"),
            Goal::Loot(slot) => format!("loot corpse {slot}"),
            Goal::Chest { handle, x, y } => format!("open chest {handle} at ({x},{y})"),
            Goal::Claim { object, x, y } => format!("claim monument {object} at ({x},{y})"),
            Goal::Demolish { building, x, y } => {
                format!("demolish building {building} at ({x},{y})")
            }
            Goal::Portal { index, x, y } => format!("take portal {index} at ({x},{y})"),
        }
    }
}

/// A goal with the transition it serves.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub goal: Goal,
    pub weight: u32,
    pub machine: String,
    pub transition: String,
}

const QUEST_ACTIONS: [&str; 3] = ["CGdsQuestBegin", "CGdsQuestSolve", "CGdsQuestChangeState"];

/// Every quest id a platform's scripts can begin, solve or move (`CGdsQuestBegin`,
/// `CGdsQuestSolve`, `CGdsQuestChangeState` in any transition's actions): the denominator of a
/// platform's quest coverage in the report. The quest book only lists what a script already
/// moved, so the total comes from the transitions themselves, not from a map name.
pub fn quests_of(model: &Model) -> Vec<u32> {
    let mut out = BTreeSet::new();
    for t in &model.transitions {
        for n in t.actions.iter().filter_map(|a| model.node(*a)) {
            if !QUEST_ACTIONS.contains(&n.class.as_str()) {
                continue;
            }
            if let Some(q) = n.arg(0).num() {
                if q > 0.0 {
                    out.insert(q as u32);
                }
            }
        }
    }
    out.into_iter().collect()
}

/// The conditions of a transition as text (class, arguments and cached answer), the same shape
/// as [`quest_waits`]: what a stalled goal waits for in the platform's own Lua.
fn condition_text(model: &Model, t: &sf_scriptapi::model::Transition) -> Vec<String> {
    let mut conds = Vec::new();
    leaves(model, &t.conditions, &mut conds, 0);
    conds
        .iter()
        .filter_map(|c| model.node(*c))
        .map(|n| {
            let args: Vec<String> = n
                .args
                .iter()
                .map(|a| match a {
                    sf_scriptapi::model::Val::Num(v) => format!("{v}"),
                    sf_scriptapi::model::Val::Str(s) => format!("{s:?}"),
                    sf_scriptapi::model::Val::Node(_) => "node".into(),
                    _ => "_".into(),
                })
                .collect();
            format!(
                "{}{}({}){}",
                if n.negated { "!" } else { "" },
                n.class.trim_start_matches("CGds"),
                args.join(","),
                match n.cache {
                    Some(true) => "=T",
                    Some(false) => "=F",
                    None => "",
                }
            )
        })
        .collect()
}

/// The conditions of the transition `transition` of the machine `machine` in its current state:
/// the Lua transition a stalled goal was serving and what it waits for.
pub fn transition_waits(model: &Model, machine: &str, transition: &str) -> Vec<String> {
    find_transition(model, machine, transition)
        .map(|t| condition_text(model, t))
        .unwrap_or_default()
}

/// The quest ids the transition `transition` of `machine` begins, solves or moves (its actions):
/// the quests a stall on it would have advanced.
pub fn transition_quests(model: &Model, machine: &str, transition: &str) -> Vec<u32> {
    let Some(t) = find_transition(model, machine, transition) else {
        return Vec::new();
    };
    let mut out = BTreeSet::new();
    for n in t.actions.iter().filter_map(|a| model.node(*a)) {
        if !QUEST_ACTIONS.contains(&n.class.as_str()) {
            continue;
        }
        if let Some(q) = n.arg(0).num() {
            if q > 0.0 {
                out.insert(q as u32);
            }
        }
    }
    out.into_iter().collect()
}

/// The live transition named `transition` of `machine`'s current state.
fn find_transition<'m>(
    model: &'m Model,
    machine: &str,
    transition: &str,
) -> Option<&'m sf_scriptapi::model::Transition> {
    let m = model.machines.iter().find(|m| m.name == machine)?;
    let state = m.current.and_then(|s| model.states.get(s))?;
    state
        .transitions
        .iter()
        .filter_map(|id| model.transitions.get(*id))
        .find(|t| !t.removed && t.name == transition)
}

/// The quest work of a transition's actions: 10 when it changes a quest, else 0.
fn quest_work(model: &Model, actions: &[NodeId]) -> u32 {
    let hits = actions
        .iter()
        .filter_map(|a| model.node(*a))
        .any(|n| QUEST_ACTIONS.contains(&n.class.as_str()));
    if hits {
        10
    } else {
        0
    }
}

/// The weight of a transition: its own quest work, half of the best quest work one state on.
fn weight(model: &Model, transition: usize) -> u32 {
    let Some(t) = model.transitions.get(transition) else {
        return 0;
    };
    let own = quest_work(model, &t.actions);
    let next = model
        .states
        .get(t.target)
        .map(|s| {
            s.transitions
                .iter()
                .filter_map(|n| model.transitions.get(*n))
                .map(|n| quest_work(model, &n.actions))
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    1 + own + next / 2
}

/// The extra weight of a transition that leads to the end of the game: its actions, or those of
/// a state chain after it that does not come back to its own state, hold `CGdsEndGame` (the
/// finales' extro cutscenes: Sharrowdale's `n3028_CutsceneTheEnd`, the Bone Temple's
/// `n32592_CutsceneExtro`, CUTSCENE-01).
pub const FINALE_WORK: u32 = 50;

/// How many states the finale search follows from a transition.
const FINALE_SEARCH: usize = 64;

/// How many flag links back from a waiting transition its weight is passed on.
const PRODUCER_LINKS: usize = 4;

fn ends_game(model: &Model, actions: &[NodeId]) -> bool {
    actions
        .iter()
        .filter_map(|a| model.node(*a))
        .any(|n| n.class == "CGdsEndGame")
}

/// What taking a transition leads to: whether its actions, or those of the state chain after it
/// (followed for [`FINALE_SEARCH`] states, never into a machine's `_IDLE`), end the game; and
/// the flags it sets: its own actions', and for a figure's spawn (`SpawnOnlyWhen`:
/// `BORNDEAD -> RespawnWait_BornDead -> _IDLE`, GdsRespawnSystem.lua:347-390, whose second
/// transition carries the spawn's actions) those of the spawn and of the figure's death
/// (`OnDeath`, GdsGlobalEventSystem.lua: `_IDLE -> DYING` by `Respawn - Transition - Dying`,
/// then `DYING -> DEAD`, which carries the death actions, GdsRespawnSystem.lua:405-430). Dialog and other chains are not searched for flags: they set
/// flags on the way that the player's choices decide.
fn ahead(model: &Model, transition: usize) -> (bool, Vec<(&str, i64)>) {
    let Some(t) = model.transitions.get(transition) else {
        return (false, Vec::new());
    };
    let name = |state: usize| model.states.get(state).map_or("", |s| s.name.as_str());
    let live = |state: usize| {
        model
            .states
            .get(state)
            .into_iter()
            .flat_map(|s| s.transitions.iter())
            .filter_map(|n| model.transitions.get(*n))
            .filter(|n| !n.removed)
    };
    let mut flags = flags_set(model, &t.actions);
    // A figure's death: the actions of `DYING -> DEAD`.
    if name(t.target) == "DYING" {
        for die in live(t.target) {
            flags.extend(flags_set(model, &die.actions));
        }
    }
    if name(t.from) == "BORNDEAD" {
        for n in live(t.target) {
            flags.extend(flags_set(model, &n.actions));
            if name(n.target) == "_IDLE" {
                for d in live(n.target).filter(|d| d.name.starts_with(DYING_TRANSITION)) {
                    for die in live(d.target) {
                        flags.extend(flags_set(model, &die.actions));
                    }
                }
            }
        }
    }
    let mut end = ends_game(model, &t.actions);
    let mut seen = BTreeSet::from([t.from]);
    let mut queue = vec![t.target];
    while let Some(state) = queue.pop() {
        if end || name(state) == "_IDLE" || seen.len() > FINALE_SEARCH || !seen.insert(state) {
            continue;
        }
        for n in live(state) {
            end |= ends_game(model, &n.actions);
            queue.push(n.target);
        }
    }
    (end, flags)
}

/// The name GdsRespawnSystem gives a figure's transition into its `DYING` state.
const DYING_TRANSITION: &str = "Respawn - Transition - Dying";

/// A flag test `IsGlobalFlagTrue/False{Name}` (`CGdsDbVariable(name, scope, value, IsEqual)`,
/// GdsVariables.lua): the variable's name and the value it waits for.
fn flag_wanted(node: &Node) -> Option<(&str, i64)> {
    if node.class != "CGdsDbVariable" || node.negated || num(node, 3) != 0.0 {
        return None;
    }
    // The helpers' own flags (`GDS_PlayerIsTalking`, ...) are not goals.
    let name = node.arg(0).text().filter(|n| !n.starts_with("gfGDS_"))?;
    Some((name, num(node, 2) as i64))
}

/// The flags a transition's actions set (`SetGlobalFlagTrue/False`: `CGdsDbVariableSet(name,
/// scope, value)`).
fn flags_set<'m>(model: &'m Model, actions: &[NodeId]) -> Vec<(&'m str, i64)> {
    actions
        .iter()
        .filter_map(|a| model.node(*a))
        .filter(|n| n.class == "CGdsDbVariableSet")
        .filter_map(|n| Some((n.arg(0).text()?, num(n, 2) as i64)))
        .collect()
}

/// The conditions of a transition, the logical And/Or nodes opened.
pub(crate) fn leaves(model: &Model, ids: &[NodeId], out: &mut Vec<NodeId>, depth: usize) {
    for id in ids {
        let Some(node) = model.node(*id) else {
            continue;
        };
        if depth < 6
            && matches!(
                node.class.as_str(),
                "CGdsConditionLogicalAnd" | "CGdsConditionLogicalOr"
            )
        {
            let inner: Vec<NodeId> = node.args.iter().filter_map(|a| a.node()).collect();
            leaves(model, &inner, out, depth + 1);
        } else {
            out.push(*id);
        }
    }
}

fn num(node: &Node, i: usize) -> f64 {
    node.arg(i).num().unwrap_or(-1.0)
}

fn cell_of(x: f64, y: f64) -> Option<(u16, u16)> {
    (x >= 0.0 && y >= 0.0 && x < 1024.0 && y < 1024.0).then_some((x as u16, y as u16))
}

/// The live, hostile figures for the avatar `avatar` that `pick` selects.
fn hostile_slots(world: &World, avatar: u16, pick: impl Fn(&sf_game::Figure) -> bool) -> Vec<u16> {
    let (Some(me), Some(rules)) = (world.figure(avatar), world.battle.as_ref()) else {
        return Vec::new();
    };
    world
        .figures()
        .filter(|(i, f)| {
            *i != avatar
                && !f.is_free()
                && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                && rules.hostile(me, f, |m| world.master_race(m), |o| world.clan_of(o))
                && pick(f)
        })
        .map(|(i, _)| i)
        .collect()
}

/// The goals the condition `node` of a machine owned by `owner_npc` offers.
fn goals_of(
    world: &World,
    avatar: u16,
    owner_npc: u32,
    node: &Node,
    chests: &[Chest],
) -> Vec<Goal> {
    let mut out = Vec::new();
    let npc_slot = |npc: f64| {
        if npc <= 0.0 {
            None
        } else {
            world.find_npc(npc as u32)
        }
    };
    match (node.class.as_str(), node.negated) {
        ("CGdsDialogBegin", false) => {
            let npc = if num(node, 0) > 0.0 {
                num(node, 0) as u32
            } else {
                owner_npc
            };
            // The player can talk only to a figure that shows the dialog marker (the scripts
            // set it, `SetDialogFlag`); a scripted object has no figure and is always offered.
            let figure = world.find_npc(npc).and_then(|s| world.figure(s));
            let open = figure.is_none_or(|f| f.has_flag(figure_flags::HAS_DIALOG));
            if npc != 0 && open {
                out.push(Goal::Talk(npc));
            }
        }
        ("CGdsFigureInRangeCircle", false) if num(node, 0) == 0.0 => {
            if let Some((x, y)) = cell_of(num(node, 1), num(node, 2)) {
                let range = num(node, 3).max(1.0) as u16;
                out.push(Goal::Reach { x, y, range });
            }
        }
        ("CGdsPlayerFigureInRangeCircle", false) => {
            if let Some((x, y)) = cell_of(num(node, 0), num(node, 1)) {
                let range = num(node, 2).max(1.0) as u16;
                out.push(Goal::Reach { x, y, range });
            }
        }
        ("CGdsFigureInRangeNpc", false) => {
            let (a, b) = (num(node, 0), num(node, 1));
            let other = if a == 0.0 {
                b
            } else if b == 0.0 {
                a
            } else {
                -1.0
            };
            if let Some(cell) = npc_slot(other)
                .and_then(|s| world.figure(s))
                .map(|f| f.cell)
            {
                let range = num(node, 2).max(1.0) as u16;
                out.push(Goal::Reach {
                    x: cell.x,
                    y: cell.y,
                    range,
                });
            }
        }
        // The machine waits for a figure to be gone: a hostile one is the player's to strike.
        ("CGdsFigureAlive", true) | ("CGdsFigureDeadEvent", false) => {
            let npc = if num(node, 0) > 0.0 {
                num(node, 0)
            } else {
                f64::from(owner_npc)
            };
            if let Some(slot) = npc_slot(npc) {
                let hostile = hostile_slots(world, avatar, |_| true);
                if hostile.contains(&slot) {
                    out.push(Goal::Kill(slot));
                }
            }
        }
        // A clan below a size: its hostile members are the player's to strike.
        ("CGdsClanMember", true) => {
            let clan = num(node, 0) as i64;
            for slot in hostile_slots(world, avatar, |f| i64::from(f.clan) == clan) {
                out.push(Goal::Kill(slot));
            }
        }
        // Enemies near a place, seen from the avatar or another figure (the goblins at a portal,
        // `EnemyUnitInRange{NpcId = 1240}`): the ones hostile to the avatar are its to strike.
        ("CGdsEnemyUnitInRangeCircle", true) => {
            if let Some((x, y)) = cell_of(num(node, 0), num(node, 1)) {
                let centre = Cell::new(x, y);
                let range = num(node, 2).max(0.0) as u32;
                for slot in hostile_slots(world, avatar, |f| {
                    sf_game::path::heuristic(f.cell, centre) <= range
                }) {
                    out.push(Goal::Kill(slot));
                }
            }
        }
        ("CGdsEnemyUnitInRangeCircle", false) if num(node, 3) == 0.0 => {
            if let Some((x, y)) = cell_of(num(node, 0), num(node, 1)) {
                let range = num(node, 2).max(1.0) as u16;
                out.push(Goal::Reach { x, y, range });
            }
        }
        // A monument in use near a place (`IsMonumentInUse`): the player's to claim.
        ("CGdsMonumentOccupied", false) => {
            if let Some((x, y)) = cell_of(num(node, 0), num(node, 1)) {
                let centre = Cell::new(x, y);
                let range = num(node, 2).max(0.0) as u32;
                let owner = world.figure(avatar).map_or(0, |f| f.owner);
                for (object, m) in &world.rts.monuments {
                    if m.owner != owner && sf_game::path::heuristic(m.cell, centre) <= range {
                        out.push(Goal::Claim {
                            object: *object,
                            x: m.cell.x,
                            y: m.cell.y,
                        });
                    }
                }
            }
        }
        // The machine waits for a building gone (`!BuildingInRangeCircle{X, Y, Range, Owner,
        // BuildingId}`, 0x008E7570): a building of the accepted owner side within the circle is
        // the player's to demolish (job 141, `World::order_attack_building`).
        ("CGdsBuildingInRangeCircle", true) => {
            if let Some((x, y)) = cell_of(num(node, 0), num(node, 1)) {
                let centre = Cell::new(x, y);
                let range = num(node, 2).max(0.0) as u16;
                let kind = num(node, 4).max(0.0) as u8;
                if let Some(side) =
                    sf_game::buildings::OwnerFilter::from_script(num(node, 3) as u32)
                {
                    let mine = world.figure(avatar).map_or(0, |f| f.owner);
                    for (index, b) in world.buildings.iter() {
                        let accepted = match side {
                            sf_game::buildings::OwnerFilter::Npc => b.owner == 0,
                            sf_game::buildings::OwnerFilter::Player => b.owner != 0,
                            sf_game::buildings::OwnerFilter::All => true,
                        };
                        // A player cannot demolish its own buildings: an `OwnerAll` condition
                        // must be served by a building the attack order accepts (P206's
                        // `!BuildingInRangeCircle(324,277,10,2,0)` is such a case).
                        if accepted
                            && b.owner != mine
                            && (kind == 0 || b.kind == kind)
                            && sf_game::buildings::engine_distance(b.cell, centre) <= range
                        {
                            out.push(Goal::Demolish {
                                building: index,
                                x: b.cell.x,
                                y: b.cell.y,
                            });
                        }
                    }
                }
            }
        }
        // The machine waits for an item: a corpse or a chest that holds it, or a hostile figure
        // whose drop table can give it.
        ("CGdsInventoryLookup", false) if num(node, 0) > 0.0 => {
            let item = num(node, 0) as u16;
            for (corpse, items) in world.loot.corpses() {
                if items.contains(&item) {
                    out.push(Goal::Loot(corpse));
                }
            }
            for c in chests {
                if world
                    .loot
                    .chest_items(c.handle)
                    .is_some_and(|i| i.contains(&item))
                {
                    out.push(Goal::Chest {
                        handle: c.handle,
                        x: c.cell.x,
                        y: c.cell.y,
                    });
                }
            }
            if let Some(catalog) = world.loot.catalog.as_ref() {
                for slot in hostile_slots(world, avatar, |f| {
                    catalog
                        .unit_slots(f.unit_id)
                        .iter()
                        .any(|s| s.first.0 == item || s.second.0 == item || s.fallback == item)
                }) {
                    out.push(Goal::Kill(slot));
                }
            }
        }
        _ => {}
    }
    out
}

/// A chest of the map: its object handle (the save's numbering) and cell.
#[derive(Clone, Copy, Debug)]
pub struct Chest {
    pub handle: u16,
    pub object: u16,
    pub cell: Cell,
}

/// Attempts per goal while the quest book stands still, and in all.
pub const TRIES_PER_EPOCH: u32 = 2;
pub const TRIES_TOTAL: u32 = 6;

/// The weight of a talk to an NPC that shows the main-quest mark (`SetDialogType{MainQuest}`):
/// what a player follows, as much as a quest step ([`QUEST_WEIGHT`]) - the mark is the game's own
/// pointer to the next story beat, so a quest goal that appears does not drop the walk to it.
/// The nearer of two equal goals wins, so a mark across the map waits for the work near the
/// avatar.
pub const MAIN_MARK_WEIGHT: u32 = QUEST_WEIGHT;

/// The weight of a transition that itself begins, solves or moves a quest ([`quest_work`]): a
/// goal below it cannot change the quest book on its own, so it is a look - a dialog marker, a
/// walk to a person - and the player drops it when a quest goal appears.
pub const QUEST_WEIGHT: u32 = 10;

/// The planner's goal choice and its attempt book (CAMPAIGN-WALK-01): the heaviest goal the
/// machines offer that is still worth trying, then the nearest, then the first. A quest-book
/// change (an epoch) re-opens a goal a couple more times. Shared by the headless walker and the
/// game app's player, so both follow the same rules.
#[derive(Clone, Debug, Default)]
pub struct Chooser {
    attempts: std::collections::BTreeMap<Goal, (u32, u32)>,
    epoch: u32,
    /// NPCs whose last dialog offered no answer: the player has learned there is nothing to do
    /// there, so the walker does not walk back to them (Greyfell's cave n4879 before quest 332
    /// opens it says one line and offers nothing; the walk spent 2 600 ticks on a second visit,
    /// WALK-GREYFELL). A dialog that offers an answer clears the entry.
    no_answer: BTreeSet<u32>,
    /// The quest book the chooser plans by ([`candidates`] drops a transition whose `QuestState`
    /// condition is not met). `None` when the caller does not hand it one.
    quests: Option<std::collections::BTreeMap<u32, u32>>,
    /// The avatar died serving a goal: until the economy stands (a monument is claimed) the claim
    /// goes before everything else, as a player regroups before the next walk.
    regroup: bool,
}

impl Chooser {
    pub fn new() -> Chooser {
        Chooser::default()
    }

    /// The quest book the chooser plans by: a transition whose `QuestState` condition is not met
    /// is not a goal yet.
    pub fn set_quests(&mut self, quests: std::collections::BTreeMap<u32, u32>) {
        self.quests = Some(quests);
    }

    /// A quest-book change: a goal gets a fresh pair of tries.
    pub fn note_epoch(&mut self) {
        self.epoch += 1;
    }

    /// A dialog closed: `offered` says whether its script offered an answer. A dialog that only
    /// spoke a line is no goal for the player any more; one that offered an answer (a merchant, a
    /// quest giver) is a goal again.
    pub fn note_dialog(&mut self, npc: u32, offered: bool) {
        if offered {
            self.no_answer.remove(&npc);
        } else {
            self.no_answer.insert(npc);
        }
    }

    fn allowed(&self, goal: &Goal) -> bool {
        if let Goal::Talk(npc) = goal {
            if self.no_answer.contains(npc) {
                return false;
            }
        }
        match self.attempts.get(goal) {
            None => true,
            Some((tries, epoch)) => {
                *tries < TRIES_TOTAL && (*epoch < self.epoch || *tries < TRIES_PER_EPOCH)
            }
        }
    }

    /// Give up on a goal for good: the avatar died serving it (CAMPAIGN-WALK's death rule), so
    /// the chooser never picks it again. A quest-book change does not reopen it.
    pub fn ban(&mut self, goal: &Goal) {
        self.attempts.insert(goal.clone(), (TRIES_TOTAL, u32::MAX));
        self.regroup = true;
    }

    /// The next goal for `avatar`, with the transition it serves. `economy_claim` adds the honest
    /// player's RTS fallback (H15): claiming the nearest free race monument when none is held.
    pub fn choose(
        &mut self,
        world: &World,
        avatar: u16,
        model: &Model,
        chests: &[Chest],
        economy_claim: bool,
    ) -> Option<Candidate> {
        let c = self.best(world, avatar, model, chests, economy_claim)?;
        let entry = self.attempts.entry(c.goal.clone()).or_insert((0, 0));
        entry.0 += 1;
        entry.1 = self.epoch;
        Some(c)
    }

    /// The goal `choose` would take, without counting an attempt: what the plan offers now (used
    /// to drop a light goal when a quest goal appears, [`QUEST_WEIGHT`]).
    pub fn best(
        &self,
        world: &World,
        avatar: u16,
        model: &Model,
        chests: &[Chest],
        economy_claim: bool,
    ) -> Option<Candidate> {
        let here = world.figure(avatar)?.cell;
        let list = candidates_with_quests(model, world, avatar, chests, self.quests.as_ref());
        let mut best: Option<(u32, u32, Candidate)> = None;
        for c in list {
            if !self.allowed(&c.goal) {
                continue;
            }
            let Some(cell) = crate::order::goal_cell(world, &c.goal) else {
                continue;
            };
            let distance = sf_game::path::heuristic(here, cell);
            let better = match &best {
                None => true,
                Some((w, d, b)) => {
                    c.weight > *w || (c.weight == *w && (distance, &c.goal) < (*d, &b.goal))
                }
            };
            if better {
                best = Some((c.weight, distance, c));
            }
        }
        let best = best.map(|(_, _, c)| c);
        // The economy first (WALK-KIND): a player with no monument claims one, so the seat can
        // build, before a fight a lone level-1 hero cannot win and after any death. The claim
        // then carries a quest goal's weight so the light-goal drop never cancels it; with no
        // fight ahead and no death it stays the low-weight fallback.
        if economy_claim {
            if let Some(mut claim) = economy_claim_candidate(world, avatar) {
                if self.allowed(&claim.goal)
                    && crate::order::goal_cell(world, &claim.goal).is_some()
                {
                    let fight = best
                        .as_ref()
                        .is_some_and(|b| matches!(b.goal, Goal::Kill(_) | Goal::Demolish { .. }));
                    if self.regroup || fight {
                        claim.weight = QUEST_WEIGHT;
                        return Some(claim);
                    }
                    if best.is_none() {
                        return Some(claim);
                    }
                }
            }
        }
        best
    }
}

/// The honest player's next monument to claim for its economy (H15): the nearest free race
/// monument when it holds none, so its `sf-ai` seat has a home to produce at (RTS-01-04). `None`
/// when a monument is already held or none is free.
pub fn economy_claim_candidate(world: &World, avatar: u16) -> Option<Candidate> {
    let owner = world.figure(avatar).map(|f| f.owner)?;
    // A race monument the player holds is the seat's home; a bindstone (owner 1 from the start's
    // hand-over, CAMPAIGN-01-13) and the hero monument are not race monuments and do not count.
    if world
        .rts
        .monuments
        .values()
        .any(|m| m.owner == owner && world.monument_slot_race(m).is_some())
    {
        return None;
    }
    let here = world.figure(avatar).map(|f| f.cell)?;
    let (object, cell) = world
        .rts
        .monuments
        .iter()
        .filter(|(_, m)| m.owner == 0 && world.monument_slot_race(m).is_some())
        .map(|(o, m)| (*o, m.cell))
        .min_by_key(|(o, c)| (sf_game::path::heuristic(here, *c), *o))?;
    Some(Candidate {
        goal: Goal::Claim {
            object,
            x: cell.x,
            y: cell.y,
        },
        weight: 2,
        machine: "_RTS".into(),
        transition: "economy".into(),
    })
}

/// The map's chests: the world objects that have a loot table (chunk 2065), with their handles.
pub fn chests_of(doc: &sf_map::MapDocument, catalog: Option<&sf_game::LootCatalog>) -> Vec<Chest> {
    let Some(catalog) = catalog else {
        return Vec::new();
    };
    let handles = sf_gamesave::fresh::placed_object_handles(doc);
    doc.views
        .world_objects
        .iter()
        .zip(handles)
        .filter(|(o, _)| !catalog.object_slots(o.object_type).is_empty())
        .filter_map(|(o, handle)| {
            Some(Chest {
                handle: handle?,
                object: o.object_type,
                cell: Cell::new(o.id_low, o.id_high),
            })
        })
        .collect()
}

/// Every goal the machines' current states offer, with the transition's weight; plus a talk to
/// every NPC whose figure carries a dialog marker (the player sees the marker, not the script).
///
/// A `DialogBegin` that names the machine's *own* npc is that npc's dialog handler - the marker
/// a player can see, not a quest step - so its talk weighs the handler's own line only, never the
/// work behind an answer it may not offer. Greyfell's cave n4879 says one line until quest 332
/// opens it; its answer chain (quest 332's solve, 333's begin) made the cave the heaviest goal on
/// the map and cost the walk two 100-cell trips (WALK-GREYFELL).
///
/// A transition whose `QuestState` condition is not met cannot fire, so its other conditions are
/// no goals yet: the player walks to Greyfell's village when the village quest is active, not
/// while quest 439 is still unknown (the walk spent 1 100 ticks of 14 000 on such a walk).
/// [`candidates_with_quests`] without a quest book: every transition counts as a goal (the app's
/// observer sees what the machines offer, not what a player would do about it).
pub fn candidates(model: &Model, world: &World, avatar: u16, chests: &[Chest]) -> Vec<Candidate> {
    candidates_with_quests(model, world, avatar, chests, None)
}

pub fn candidates_with_quests(
    model: &Model,
    world: &World,
    avatar: u16,
    chests: &[Chest],
    quests: Option<&std::collections::BTreeMap<u32, u32>>,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    // The live transitions: every machine's current state's, with their conditions and weight
    // (a finale's transition weighs [`FINALE_WORK`] more).
    let mut live = Vec::new();
    for machine in &model.machines {
        let Some(state) = machine.current.and_then(|s| model.states.get(s)) else {
            continue;
        };
        for t in &state.transitions {
            let Some(tr) = model.transitions.get(*t) else {
                continue;
            };
            if tr.removed {
                continue;
            }
            let mut conds = Vec::new();
            leaves(model, &tr.conditions, &mut conds, 0);
            if let Some(quests) = quests {
                let waited = conds
                    .iter()
                    .filter_map(|c| model.node(*c))
                    .filter(|n| n.class == "CGdsQuestBookLookup" && !n.negated)
                    .any(|n| {
                        let quest = num(n, 0) as u32;
                        quests.get(&quest).copied().unwrap_or(0) != num(n, 1) as u32
                    });
                if waited {
                    continue;
                }
            }
            let mut w = weight(model, *t);
            let (end, sets) = ahead(model, *t);
            if end {
                w += FINALE_WORK;
            }
            live.push((machine, tr, conds, w, sets));
        }
    }
    // A transition that leads to setting a flag another live transition waits for weighs as
    // much as the waiting one, through a few links: Sharrowdale's end cutscene waits for
    // `GameOver`, which the third Soulforger's death sets (n4450 `OnDeath`); that figure spawns
    // when the second one is dead and `SoulForgerStageTwo` is set, and so on back.
    for _ in 0..PRODUCER_LINKS {
        let mut waited: std::collections::BTreeMap<(&str, i64), u32> = Default::default();
        for (_, _, conds, w, _) in &live {
            for flag in conds
                .iter()
                .filter_map(|c| model.node(*c))
                .filter_map(flag_wanted)
            {
                let e = waited.entry(flag).or_insert(0);
                *e = (*e).max(*w);
            }
        }
        for (_, _, _, w, sets) in &mut live {
            let producer = sets
                .iter()
                .filter_map(|f| waited.get(f).copied())
                .max()
                .unwrap_or(0);
            *w = (*w).max(producer);
        }
    }
    for (machine, tr, conds, w, _) in live {
        // A transition that asks for a talk *and* something else: the something else goes first
        // (a dialog's begin latch lives until a transition takes it, ENGINE dialog rule), so the
        // walker is not left talking while the position/item condition stays false.
        let mut goals = Vec::new();
        for c in &conds {
            let Some(node) = model.node(*c) else {
                continue;
            };
            goals.extend(goals_of(world, avatar, machine.npc_id, node, chests));
        }
        let talk_last = goals.iter().any(|g| !matches!(g, Goal::Talk(_)));
        // The npc's own dialog handler (`DialogBegin` naming the machine's own npc): the marker
        // the player sees, not a quest. Its weight is the handler's own actions.
        let own_handler = conds.iter().filter_map(|c| model.node(*c)).any(|n| {
            n.class == "CGdsDialogBegin" && !n.negated && num(n, 0) == f64::from(machine.npc_id)
        });
        // What the transition does by itself (its own actions, no half of a state on).
        let look = 1 + quest_work(model, &tr.actions);
        for goal in goals {
            let talk = matches!(goal, Goal::Talk(_));
            let weight = if talk && talk_last {
                1
            } else if talk && own_handler {
                // The handler of an NPC that shows the main-quest mark weighs what the mark
                // does: a player follows the marks nearest first, handler or not.
                let marked = match goal {
                    Goal::Talk(npc) => world
                        .find_npc(npc)
                        .and_then(|s| world.figure(s))
                        .is_some_and(|f| f.has_flag(figure_flags::IMPORTANT_DIALOG)),
                    _ => false,
                };
                if marked {
                    look.max(MAIN_MARK_WEIGHT)
                } else {
                    look
                }
            } else {
                w
            };
            out.push(Candidate {
                goal,
                weight,
                machine: machine.name.clone(),
                transition: tr.name.clone(),
            });
        }
    }
    let wanted: BTreeSet<u32> = out
        .iter()
        .filter_map(|c| match c.goal {
            Goal::Talk(n) => Some(n),
            _ => None,
        })
        .collect();
    for (_, f) in world.figures() {
        if f.is_free() || f.npc_id == 0 || f.has_flag(figure_flags::DEAD) {
            continue;
        }
        if f.has_flag(figure_flags::HAS_DIALOG) && !wanted.contains(&f.npc_id) {
            let important = f.has_flag(figure_flags::IMPORTANT_DIALOG);
            out.push(Candidate {
                goal: Goal::Talk(f.npc_id),
                weight: if important { MAIN_MARK_WEIGHT } else { 1 },
                machine: format!("_NPC_{}", f.npc_id),
                transition: "dialog marker".into(),
            });
        }
    }
    out
}

/// The unmet conditions of the transitions that would change `quest`, as text, for the stall
/// report: the class, its arguments and its last cached answer.
pub fn quest_waits(model: &Model, quest: u32) -> Vec<String> {
    let mut out = Vec::new();
    for (i, t) in model.transitions.iter().enumerate() {
        if t.removed {
            continue;
        }
        let touches = t.actions.iter().filter_map(|a| model.node(*a)).any(|n| {
            QUEST_ACTIONS.contains(&n.class.as_str()) && n.arg(0).num() == Some(f64::from(quest))
        });
        if !touches {
            continue;
        }
        let Some(from) = model.states.get(t.from) else {
            continue;
        };
        let Some(machine) = model.machines.get(from.machine) else {
            continue;
        };
        let current = machine.current == Some(t.from);
        let mut conds = Vec::new();
        leaves(model, &t.conditions, &mut conds, 0);
        let text: Vec<String> = conds
            .iter()
            .filter_map(|c| model.node(*c))
            .map(|n| {
                let args: Vec<String> = n
                    .args
                    .iter()
                    .map(|a| match a {
                        sf_scriptapi::model::Val::Num(v) => format!("{v}"),
                        sf_scriptapi::model::Val::Str(s) => format!("{s:?}"),
                        sf_scriptapi::model::Val::Node(_) => "node".into(),
                        _ => "_".into(),
                    })
                    .collect();
                format!(
                    "{}{}({}){}",
                    if n.negated { "!" } else { "" },
                    n.class.trim_start_matches("CGds"),
                    args.join(","),
                    match n.cache {
                        Some(true) => "=T",
                        Some(false) => "=F",
                        None => "",
                    }
                )
            })
            .collect();
        out.push(format!(
            "{} [{}{}] #{i} {}: {}",
            machine.name,
            from.name,
            if current { ", current" } else { "" },
            t.name,
            text.join(" & ")
        ));
        if out.len() >= 6 {
            break;
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// A goal the avatar died serving is banned for good: a quest-book change does not reopen it
    /// (round 2's death rule, the round-1 sweep died up to 231 times on one platform).
    #[test]
    fn a_banned_goal_is_never_chosen_again() {
        let mut chooser = Chooser::new();
        let goal = Goal::Reach {
            x: 1,
            y: 2,
            range: 1,
        };
        assert!(chooser.allowed(&goal));
        chooser.ban(&goal);
        assert!(!chooser.allowed(&goal));
        chooser.note_epoch();
        assert!(
            !chooser.allowed(&goal),
            "a quest-book change does not reopen a banned goal"
        );
    }

    /// WALK-GREYFELL: Greyfell's cave n4879 offers one line and no answer until quest 332 is
    /// active; the walk walked back to it once per quest-book change (2 600 ticks of 14 000). A
    /// dialog that offered no answer is not a goal again, and a quest-book change does not make
    /// the walker forget it; a dialog that does offer an answer is a goal again.
    #[test]
    fn a_dialog_that_offered_no_answer_is_not_a_goal_again() {
        let mut chooser = Chooser::new();
        let talk = Goal::Talk(4879);
        assert!(
            chooser.allowed(&talk),
            "a marker is a goal before the first talk"
        );
        chooser.note_dialog(4879, false);
        assert!(
            !chooser.allowed(&talk),
            "a dialog that offered nothing is not walked to twice"
        );
        chooser.note_epoch();
        assert!(
            !chooser.allowed(&talk),
            "a quest change elsewhere does not reopen it"
        );
        chooser.note_dialog(4879, true);
        assert!(chooser.allowed(&talk), "an answer makes it a goal again");
    }
}

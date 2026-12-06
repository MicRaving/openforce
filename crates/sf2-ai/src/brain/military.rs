// SPDX-License-Identifier: GPL-3.0-or-later
//! The military half of a clan's decision (`SF2-AI-MILITARY` and the entries after it): the
//! troop-size ramp, the group threshold, the group templates, the attack and defend groups, the
//! Clockwork variant, the clan flags that combat sets and the army flag.
//!
//! A decision first **observes** (what the engine's listeners would have told the clan), then
//! lets the existing **groups** act (their orders), then runs the **variant's step**, which may
//! form new groups. A group formed this decision gets its first order at the next one, as the
//! engine's group posts its own first tick ten clock units after it is made.
//!
//! The figures of the seat that are in no group are the **pool** (the engine's figure vector of
//! the clan). The clan's influence maps are read through [`InfluenceView`].

use std::collections::{BTreeMap, BTreeSet};

use sf2_data::ai::{ClanParameter, GroupTemplate, RANDOM_MEMBER, STOP_MEMBER};
use sf2_game::{Command, EntityClass, EntityId, Rng};

use super::tech::{Race, TechBook};
use super::{BrainState, Facts, GameMode};
use super::{
    FLAG_AIRBORNE_SEEN, FLAG_ARMY, FLAG_ATTACKED, FLAG_LOST, FLAG_NINE, FLAG_NO_TARGET,
    FLAG_NO_TARGET_TOO, FLAG_TEN, FLAG_WORKER_LOST_AWAY, FLAG_WORKER_THREATENED,
};
use crate::clan::Clan;
use crate::influence::InfluenceView;
use crate::view::{ClanView, SeenEntity};

/// The engine's race code of the Pact, which sets flag 10 (`src: 0x00A6BFA0 [decomp]`).
const PACT: u8 = 3;

/// Clock units in a minute (`src: 0x00A5E1E0 [decomp]`), one per world tick.
pub const MINUTE: u64 = 600;

/// The lowest group threshold (`src: 0x00A5E1E0 [decomp]`).
pub const THRESHOLD_FLOOR: u32 = 5;

/// The special groups alive at once (`src: 0x00A5E1E0 [decomp]`).
pub const SPECIAL_CAP: usize = 4;

/// Squared distance from home a restricted defend spot may lie at (`src: 0x00A7B560 [decomp]`).
pub const DEFEND_RANGE_SQ: f32 = 6400.0;

/// The radius around a spot the attack chooser looks for enemy things in
/// (`src: 0x00A7C8C0 [decomp]`).
pub const SPOT_RADIUS: f32 = 20.0;

/// The factor on the squared distance of a spot whose cell holds a deposit
/// (`src: 0x00A7C8C0 [decomp]`).
pub const DEPOSIT_PRIORITY: f32 = 0.01;

/// The spots the attack chooser picks among, at most (`src: 0x00A7C8C0 [decomp]`).
pub const SPOT_CHOICE: u32 = 6;

/// A group member this close to the spot counts as there (port stand-in).
pub const ARRIVED: f32 = 8.0;

/// The military variant a clan gets (`src: 0x00A4DC60 [decomp]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// The campaign's step.
    Standard,
    /// Game mode 3.
    Pvp,
    /// Game mode 2. The port plays it as [`Variant::Standard`].
    Coop,
    /// Activation kind 1.
    Clockwork,
}

/// The variant for parameter 5 and the game mode.
#[must_use]
pub fn variant(activation_kind: u32, mode: GameMode) -> Variant {
    if activation_kind == 1 {
        return Variant::Clockwork;
    }
    match mode {
        GameMode::Campaign => Variant::Standard,
        GameMode::Coop => Variant::Coop,
        GameMode::Skirmish => Variant::Pvp,
    }
}

/// The troop size `elapsed` clock units after activation: a line from `start` to `target` over
/// `minutes`, never above `target`, cut to a whole number (`src: 0x00A5E1E0 [decomp]`).
#[must_use]
pub fn troop_ramp(start: u32, target: u32, minutes: u32, elapsed: u64) -> u32 {
    let length = minutes as f32 * MINUTE as f32;
    if length <= 0.0 {
        return target;
    }
    let ramp = (target as f32 - start as f32) / length * elapsed as f32 + start as f32;
    if target as f32 <= ramp {
        target
    } else {
        ramp.max(0.0) as u32
    }
}

/// The troop size moved by up to a fifth each way: with `v = troop / 5` above one half, a draw
/// of `0..=2v` less `v`, never below zero (`src: 0x00A5E1E0 [decomp]`).
#[must_use]
pub fn jitter(troop: u32, rng: &mut Rng) -> u32 {
    let spread = troop as f32 * 0.2;
    if spread <= 0.5 {
        return troop;
    }
    let draw = rng.draw(u16::try_from((spread * 2.0) as u32).unwrap_or(u16::MAX - 1));
    let moved = i64::from(troop) + i64::from(draw) - i64::from(spread as u32);
    u32::try_from(moved.max(0)).unwrap_or(0)
}

/// The group threshold: `(100 - p2)` per cent of the troop size, at least five
/// (`src: 0x00A5E1E0 [decomp]`).
#[must_use]
pub fn group_threshold(offensive: u32, troop: u32) -> u32 {
    let share = u64::from(100u32.saturating_sub(offensive)) * u64::from(troop) / 100;
    u32::try_from(share)
        .unwrap_or(u32::MAX)
        .max(THRESHOLD_FLOOR)
}

/// A free figure of the seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolFigure {
    /// The entity.
    pub id: EntityId,
    /// Its unit id.
    pub unit: u32,
}

/// Move figures from the pool into `members` in pool order until `members` holds `size`; whether
/// it got there. A size of zero still takes one figure (`src: 0x00A6D3D0 [decomp]`).
pub fn top_up(pool: &mut Vec<PoolFigure>, members: &mut Vec<EntityId>, size: u32) -> bool {
    while !pool.is_empty() {
        members.push(pool.remove(0).id);
        if members.len() >= size as usize {
            return true;
        }
    }
    false
}

/// Move up to `count` pool figures picked at random into `members`
/// (`src: 0x00A6CE10 [decomp]`, `0x00A45F30`).
pub fn fill_random(
    pool: &mut Vec<PoolFigure>,
    members: &mut Vec<EntityId>,
    count: usize,
    rng: &mut Rng,
) {
    for _ in 0..count {
        if pool.is_empty() {
            return;
        }
        let last = u16::try_from(pool.len() - 1).unwrap_or(u16::MAX - 1);
        let index = usize::from(rng.draw(last)).min(pool.len() - 1);
        members.push(pool.remove(index).id);
    }
}

/// Compose a template into `members` up to `size` (`src: 0x00A6DC80 [decomp]`, `0x00A6DAC0`).
///
/// The template's rows are walked **in the order of their category names** (the engine keeps them
/// in a sorted map) and the walk ends at the first `Random` or `Stop` row. Each row takes
/// `percent * size / 100` figures of its category. A template with a `Stop` row fails when a row
/// cannot be filled or fewer than `size` figures were taken; every other template tops the group
/// up to `size` with random pool figures. `false` leaves the pool as it was.
pub fn compose(
    template: &GroupTemplate,
    categories: &BTreeMap<String, BTreeSet<u32>>,
    pool: &mut Vec<PoolFigure>,
    members: &mut Vec<EntityId>,
    size: u32,
    rng: &mut Rng,
) -> bool {
    let strict = template.members.iter().any(|m| m.category == STOP_MEMBER);
    let rows: BTreeMap<&str, u32> = template
        .members
        .iter()
        .map(|m| (m.category.as_str(), m.percent))
        .collect();
    let mut taken: Vec<usize> = Vec::new();
    for (category, percent) in rows {
        if category == STOP_MEMBER || category == RANDOM_MEMBER {
            break;
        }
        let quota = (u64::from(percent) * u64::from(size) / 100) as usize;
        let mut got = 0;
        if let Some(units) = categories.get(category) {
            for (index, figure) in pool.iter().enumerate() {
                if got == quota {
                    break;
                }
                if units.contains(&figure.unit) && !taken.contains(&index) {
                    taken.push(index);
                    got += 1;
                }
            }
        }
        if strict && got < quota {
            return false;
        }
    }
    if strict && taken.len() < size as usize {
        return false;
    }
    let chosen: Vec<EntityId> = taken
        .iter()
        .filter_map(|i| pool.get(*i))
        .map(|f| f.id)
        .collect();
    pool.retain(|f| !chosen.contains(&f.id));
    members.extend(chosen);
    if !strict && members.len() < size as usize {
        let missing = size as usize - members.len();
        fill_random(pool, members, missing, rng);
    }
    true
}

/// What a group is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaidKind {
    /// The flyer, rider or long-range group beside the waves.
    Special,
    /// An attack wave.
    Attack,
    /// A defend group; `restricted` keeps its spots within 80 of home.
    Defend {
        /// Only spots within 80 of home.
        restricted: bool,
    },
}

/// What a group is going for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    /// An enemy entity of the clan's list.
    Entity(EntityId),
    /// A place.
    Spot([f32; 2]),
}

/// The activity of one group of the clan's registry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Raid {
    /// What it is for.
    pub kind: RaidKind,
    /// What it goes for now.
    pub target: Option<Target>,
}

/// An entry of the clan's enemy list (`SF2-AI-OBJECTS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enemy {
    /// The entity.
    pub id: EntityId,
    /// 1 invalid, 2 seen fighting, 3 added by a script (`src: 0x00A495E0 [decomp]`).
    pub state: u8,
}

/// Counters of one clan's military side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MilitaryStats {
    /// Attack waves sent.
    pub attacks: u64,
    /// Defend groups formed.
    pub defends: u64,
    /// Special groups formed.
    pub specials: u64,
    /// Clockwork unit orders.
    pub waves_ordered: u64,
    /// The tick of the first attack wave.
    pub first_attack: Option<u64>,
    /// The ticks of the latest attack waves, oldest first, at most 64.
    pub attack_ticks: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Known {
    at: [f32; 2],
    worker: bool,
    building: bool,
    health: Option<f32>,
}

/// What the military side remembers for one player.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MilitaryState {
    /// The activity of every group in [`Clan::groups`], by group id.
    pub raids: BTreeMap<u32, Raid>,
    /// The tick of the last attack wave (the first look at an attack that must wait stores it).
    pub last_attack: Option<u64>,
    /// The Clockwork unit timer.
    pub unit_timer: Option<u64>,
    /// The clan's enemy list, for the script actions.
    pub enemies: Vec<Enemy>,
    /// The counters.
    pub stats: MilitaryStats,
    own: BTreeMap<u32, Known>,
    seen_enemies: BTreeSet<u32>,
    observed: bool,
    orders: BTreeMap<u32, [f32; 2]>,
}

fn distance_sq(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

fn unit_of(entity: &SeenEntity) -> Option<u32> {
    entity
        .unit
        .filter(|u| matches!(u.category, 1 | 2))
        .map(|u| u.id)
}

/// The seat's free figures: its living NPC and RTS figures that are no workers and in no group
/// (port stand-in for the engine's test of the figure's kind word, `src: 0x00A6D3D0 [decomp]`).
#[must_use]
pub fn pool(view: &dyn ClanView, clan: &Clan) -> Vec<PoolFigure> {
    let grouped: BTreeSet<u32> = clan
        .groups
        .groups()
        .flat_map(|(_, g)| g.members.iter().map(|id| id.0))
        .collect();
    view.own_entities(&clan.player)
        .iter()
        .filter(|e| e.class == EntityClass::Figure && !grouped.contains(&e.id.0))
        .filter_map(|e| {
            unit_of(e)
                .filter(|u| !sf2_game::goods::is_worker(*u))
                .map(|unit| PoolFigure { id: e.id, unit })
        })
        .collect()
}

/// The entities hostile to the seat, living, as the seat sees them.
fn hostiles(view: &dyn ClanView, player: &str) -> Vec<SeenEntity> {
    view.entities()
        .into_iter()
        .filter(|e| {
            e.alive
                && matches!(e.class, EntityClass::Figure | EntityClass::Building)
                && e.owner.as_deref().is_some_and(|o| o != player)
                && view.visible(player, e.id)
                && view.hostile(player, e.id)
        })
        .collect()
}

fn centre_of(extent: [f32; 2], cells: (u32, u32), cell: (u32, u32)) -> [f32; 2] {
    [
        (cell.0 as f32 + 0.5) * extent[0] / cells.0.max(1) as f32,
        (cell.1 as f32 + 0.5) * extent[1] / cells.1.max(1) as f32,
    ]
}

/// Whether a worker of the clan was attacked in the cell of `at`: the area danger of that one
/// cell is ten for such a mark plus a tenth of its threat (`src: 0x00A3A3A0 [decomp]`).
fn worker_fought(influence: &dyn InfluenceView, at: [f32; 2]) -> bool {
    influence.threat_in_area(at, at) - 0.1 * f32::from(influence.threat_at(at)) >= 5.0
}

/// One cell of the maps that holds enemy presence.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    /// Its centre.
    pub at: [f32; 2],
    /// Enemy army standing there (hostile layer 0).
    pub army: u16,
    /// Enemy workers and buildings there (hostile layer 2).
    pub economy: u16,
}

/// Every cell of the maps with enemy presence.
#[must_use]
pub fn spots(influence: &dyn InfluenceView, extent: [f32; 2]) -> Vec<Spot> {
    let cells = influence.cells();
    let mut out = Vec::new();
    for x in 0..cells.0 {
        for z in 0..cells.1 {
            let at = centre_of(extent, cells, (x, z));
            let army = influence.enemy_army_at(at);
            let economy = influence.enemy_economy_at(at);
            if army > 0 || economy > 0 {
                out.push(Spot { at, army, economy });
            }
        }
    }
    out
}

/// Mark an enemy as seen fighting: a list entry becomes 2 and flag 0 stands
/// (`src: 0x00A3AB30 [decomp]`).
fn engaged(state: &mut BrainState, enemy: Option<EntityId>) {
    if let Some(id) = enemy {
        if let Some(entry) = state.military.enemies.iter_mut().find(|e| e.id == id) {
            entry.state = 2;
        }
    }
    state.set_flag(FLAG_ATTACKED, 1);
}

/// What the engine's listeners tell a clan, read as the differences between two decisions
/// (`SF2-AI-FLAGS`). A place is the clan's own where the spread of its economy is above zero.
fn observe(book: &TechBook, state: &mut BrainState, clan: &mut Clan, view: &dyn ClanView) {
    let p9 = clan.params.parameter(ClanParameter::AttackGate);
    let mut own = BTreeMap::new();
    for entity in view.own_entities(&clan.player) {
        let building = entity.class == EntityClass::Building;
        if !building && entity.class != EntityClass::Figure {
            continue;
        }
        own.insert(
            entity.id.0,
            Known {
                at: entity.position,
                worker: unit_of(&entity).is_some_and(sf2_game::goods::is_worker),
                building,
                health: view.health(entity.id),
            },
        );
    }
    let before = std::mem::take(&mut state.military.own);
    for (id, was) in &before {
        match own.get(id) {
            // Lost: a worker, a building or a fighting figure (`src: 0x00A39FE0`, `0x00A3AAA0`).
            None => {
                if was.worker {
                    // The attacked worker is marked on the clan's map (`src: 0x00A39FE0`).
                    clan.influence.mark_worker_fight(was.at);
                    let flag = if clan.influence.own_base_at(was.at) > 0 {
                        FLAG_WORKER_THREATENED
                    } else {
                        FLAG_WORKER_LOST_AWAY
                    };
                    state.set_flag(flag, 1);
                } else if clan.influence.own_base_at(was.at) > 0 {
                    state.set_flag(FLAG_LOST, 1);
                }
            }
            Some(is) => {
                let hurt = matches!((was.health, is.health), (Some(a), Some(b)) if b < a);
                let fights = !is.building && view.fighting(EntityId(*id));
                // A combat state change of an own thing (`src: 0x00A3A370`, `0x00A3AD80`).
                if (hurt || fights) && p9 == 0 {
                    engaged(state, None);
                }
                // An own thing is hit where the clan is (`src: 0x00A3AC10`, `0x00A3ACB0`).
                if hurt && clan.influence.own_base_at(is.at) > 0 {
                    state.set_flag(FLAG_WORKER_THREATENED, 1);
                }
            }
        }
    }
    state.military.own = own;

    // New enemies and their traits (`src: 0x00A3DC40`, `0x00A6BFA0`).
    for enemy in hostiles(view, &clan.player) {
        if !state.military.seen_enemies.insert(enemy.id.0) {
            continue;
        }
        if state.military.observed && clan.influence.own_base_at(enemy.position) > 0 {
            state.set_flag(FLAG_LOST, 1);
            engaged(state, Some(enemy.id));
        }
        match enemy.class {
            EntityClass::Figure => {
                let Some(unit) = unit_of(&enemy) else {
                    continue;
                };
                if book.airborne.contains(&unit) {
                    state.set_flag(FLAG_AIRBORNE_SEEN, 1);
                }
                if book.in_category("Mage", unit) {
                    state.set_flag(FLAG_NINE, 1);
                }
                if Race::of(&[], &[unit]).is_some_and(|r| r.code == PACT) {
                    state.set_flag(FLAG_TEN, 1);
                }
            }
            EntityClass::Building => {
                let kind = u16::try_from(enemy.kind).unwrap_or(0);
                if Race::of(&[kind], &[]).is_some_and(|r| r.code == PACT) {
                    state.set_flag(FLAG_TEN, 1);
                }
            }
            _ => {}
        }
    }
    state.military.observed = true;
}

/// Drop dead members; a group with none left is gone (`src: 0x00A45C40 [decomp]`).
fn prune(state: &mut BrainState, clan: &mut Clan, view: &dyn ClanView) {
    let living: BTreeSet<u32> = view
        .own_entities(&clan.player)
        .iter()
        .map(|e| e.id.0)
        .collect();
    let ids: Vec<u32> = clan.groups.groups().map(|(id, _)| id).collect();
    for id in ids {
        let empty = clan.groups.get_mut(id).is_none_or(|group| {
            group.members.retain(|m| living.contains(&m.0));
            group.members.is_empty()
        });
        if empty {
            clan.groups.remove(id);
        }
    }
    state
        .military
        .raids
        .retain(|id, _| clan.groups.get(*id).is_some());
    state.military.orders.retain(|id, _| living.contains(id));
}

/// Which cells the flags let a defend group go to (`src: 0x00A7B560 [decomp]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefendFilter {
    /// Flag 1 or 2: cells where the clan's own economy spreads.
    Home,
    /// Flag 6 alone: cells with enemy army and an attacked worker.
    Army,
    /// No flag: every cell.
    Any,
}

/// The spot of a defend group: the cell with the most enemy army and economy per squared
/// distance from home among those the filter lets through (`src: 0x00A7B560 [decomp]`).
#[must_use]
pub fn defend_spot(
    influence: &dyn InfluenceView,
    extent: [f32; 2],
    home: [f32; 2],
    restricted: bool,
    filter: DefendFilter,
) -> Option<[f32; 2]> {
    let mut best: Option<(f32, [f32; 2])> = None;
    for spot in spots(influence, extent) {
        let passes = match filter {
            DefendFilter::Home => influence.own_base_at(spot.at) > 0,
            DefendFilter::Army => spot.army > 0 && worker_fought(influence, spot.at),
            DefendFilter::Any => true,
        };
        let d = distance_sq(spot.at, home);
        if !passes || (restricted && d > DEFEND_RANGE_SQ) {
            continue;
        }
        let value = (f32::from(spot.army) + f32::from(spot.economy)) / d.max(1.0);
        if value > 0.0 && best.is_none_or(|(top, _)| value > top) {
            best = Some((value, spot.at));
        }
    }
    best.map(|(_, at)| at)
}

/// The attack spot: among the cells with enemy presence, nearest home first (cells that hold a
/// deposit a hundred times nearer), a random one of the first six (`src: 0x00A7C8C0 [decomp]`).
#[must_use]
pub fn attack_spot(
    influence: &dyn InfluenceView,
    extent: [f32; 2],
    deposits: &[[f32; 2]],
    home: [f32; 2],
    rng: &mut Rng,
) -> Option<[f32; 2]> {
    let cells = influence.cells();
    let cell_of = |at: [f32; 2]| {
        let axis = |v: f32, size: f32, n: u32| (v * n as f32 / size.max(1.0)).abs() as u32;
        (
            axis(at[0], extent[0], cells.0),
            axis(at[1], extent[1], cells.1),
        )
    };
    let held: BTreeSet<(u32, u32)> = deposits.iter().map(|at| cell_of(*at)).collect();
    let mut found: Vec<(f32, [f32; 2])> = spots(influence, extent)
        .into_iter()
        .map(|spot| {
            let mut d = distance_sq(spot.at, home);
            if held.contains(&cell_of(spot.at)) {
                d *= DEPOSIT_PRIORITY;
            }
            (d, spot.at)
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let count = u32::try_from(found.len()).unwrap_or(u32::MAX);
    if count == 0 {
        return None;
    }
    let last = u16::try_from((count - 1).min(SPOT_CHOICE - 1)).unwrap_or(0);
    let index = usize::from(rng.draw(last)).min(found.len() - 1);
    found.get(index).map(|c| c.1)
}

/// A new attack target: the first listed enemy still alive, else a spot of the maps; no spot at
/// all sets flags 4 and 5 (`src: 0x00A5CF30`, `0x00A7C8C0 [decomp]`).
fn attack_target(
    state: &mut BrainState,
    view: &dyn ClanView,
    influence: &dyn InfluenceView,
    home: [f32; 2],
) -> Option<Target> {
    let living: BTreeSet<u32> = view
        .entities()
        .iter()
        .filter(|e| e.alive)
        .map(|e| e.id.0)
        .collect();
    for entry in &mut state.military.enemies {
        if entry.state <= 1 {
            continue;
        }
        if living.contains(&entry.id.0) {
            return Some(Target::Entity(entry.id));
        }
        entry.state = 1;
    }
    let deposits: Vec<[f32; 2]> = view
        .deposits()
        .iter()
        .filter(|d| d.remaining > 0)
        .map(|d| d.at)
        .collect();
    let mut rng = state.rng;
    let spot = attack_spot(influence, view.extent(), &deposits, home, &mut rng);
    state.rng = rng;
    if spot.is_none() {
        state.set_flag(FLAG_NO_TARGET, 1);
        state.set_flag(FLAG_NO_TARGET_TOO, 1);
    }
    spot.map(Target::Spot)
}

/// A spot is a cell: walk at the nearest enemy thing within 20 of it, if there is one (the
/// engine's chooser takes cells with one and then looks for a reachable point,
/// `src: 0x00A7C8C0 [decomp]`).
fn aim(enemies: &[SeenEntity], at: [f32; 2]) -> [f32; 2] {
    enemies
        .iter()
        .map(|e| (distance_sq(e.position, at), e.position))
        .filter(|(d, _)| *d <= SPOT_RADIUS * SPOT_RADIUS)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(at, |(_, p)| p)
}

/// Every group's activity: choose a target when it has none or reached it, then order its
/// members (`SF2-AI-GROUPS-ACT`).
fn act(
    state: &mut BrainState,
    clan: &mut Clan,
    view: &dyn ClanView,
    influence: &dyn InfluenceView,
    facts: &Facts,
) -> Vec<Command> {
    let enemies: Vec<SeenEntity> = hostiles(view, &clan.player)
        .into_iter()
        .filter(|e| view.targetable(e.id))
        .collect();
    let positions: BTreeMap<u32, [f32; 2]> = view
        .entities()
        .iter()
        .filter(|e| e.alive)
        .map(|e| (e.id.0, e.position))
        .collect();
    let mut commands = Vec::new();
    let ids: Vec<u32> = state.military.raids.keys().copied().collect();
    for id in ids {
        let Some(members) = clan.groups.get(id).map(|g| g.members.clone()) else {
            continue;
        };
        let Some(mut raid) = state.military.raids.get(&id).copied() else {
            continue;
        };
        let spot_of = |target: Option<Target>| match target {
            Some(Target::Spot(at)) => Some(at),
            Some(Target::Entity(e)) => positions.get(&e.0).copied(),
            None => None,
        };
        let done = spot_of(raid.target).is_none_or(|at| {
            let at = aim(&enemies, at);
            let stand = view.walkable_near(at);
            let there = members.iter().all(|m| {
                positions
                    .get(&m.0)
                    .is_some_and(|p| distance_sq(*p, stand) <= ARRIVED * ARRIVED)
            });
            there
                && !enemies
                    .iter()
                    .any(|e| distance_sq(e.position, at) <= SPOT_RADIUS * SPOT_RADIUS)
        });
        if done {
            raid.target = match raid.kind {
                RaidKind::Attack => attack_target(state, view, influence, facts.home),
                // Port stand-in: the strongest enemy cell, else any enemy spot.
                RaidKind::Special => {
                    let mut rng = state.rng;
                    let spot = influence
                        .strongest_enemy_cell()
                        .map(|c| c.centre)
                        .or_else(|| {
                            attack_spot(influence, view.extent(), &[], facts.home, &mut rng)
                        });
                    state.rng = rng;
                    spot.map(Target::Spot)
                }
                RaidKind::Defend { restricted } => {
                    let filter =
                        if state.flag(FLAG_LOST) != 0 || state.flag(FLAG_WORKER_THREATENED) != 0 {
                            DefendFilter::Home
                        } else if state.flag(FLAG_WORKER_LOST_AWAY) != 0 {
                            DefendFilter::Army
                        } else {
                            DefendFilter::Any
                        };
                    let spot =
                        defend_spot(influence, view.extent(), facts.home, restricted, filter);
                    if spot.is_none() {
                        // Nothing left to defend against (`src: 0x00A7B560 [decomp]`).
                        for flag in [FLAG_LOST, FLAG_WORKER_THREATENED, FLAG_WORKER_LOST_AWAY] {
                            state.set_flag(flag, 0);
                        }
                    }
                    spot.map(Target::Spot)
                }
            };
        }
        let aimed = match raid.target {
            Some(Target::Spot(at)) => Some(aim(&enemies, at)),
            other => spot_of(other),
        };
        let Some(goal) = aimed.map(|at| view.walkable_near(at)) else {
            // Port stand-in: a group without a target is disbanded.
            clan.groups.remove(id);
            state.military.raids.remove(&id);
            continue;
        };
        state.military.raids.insert(id, raid);
        for member in members {
            let Some(at) = positions.get(&member.0).copied() else {
                continue;
            };
            if view.fighting(member) {
                continue;
            }
            let near = enemies
                .iter()
                .filter(|e| distance_sq(e.position, at) <= SPOT_RADIUS * SPOT_RADIUS)
                .min_by(|a, b| {
                    // Figures first, then the nearest.
                    (a.class != EntityClass::Figure, distance_sq(a.position, at))
                        .partial_cmp(&(b.class != EntityClass::Figure, distance_sq(b.position, at)))
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            // A figure near comes first; without one the group's own target building, else the
            // nearest building: an enemy of the clan's list that is a building gets the building
            // activity (`src: 0x00A5C9E0 [decomp]`, categories 2 and 3 take `0x00A7A8B0`).
            let aimed_at = match raid.target {
                Some(Target::Entity(id)) => enemies.iter().find(|e| {
                    e.id == id && distance_sq(e.position, at) <= SPOT_RADIUS * SPOT_RADIUS
                }),
                _ => None,
            };
            let chosen = near
                .filter(|e| e.class == EntityClass::Figure)
                .or(aimed_at)
                .or(near);
            if let Some(enemy) = chosen {
                state.military.orders.remove(&member.0);
                commands.push(Command::Attack {
                    entity: member,
                    target: enemy.id,
                });
                continue;
            }
            if distance_sq(at, goal) <= ARRIVED * ARRIVED {
                continue;
            }
            // Order again only for a new goal or a figure that stopped short: a second order
            // would queue another path search behind the first.
            let resend =
                state.military.orders.get(&member.0) != Some(&goal) || !view.walking(member);
            state.military.orders.insert(member.0, goal);
            if resend {
                commands.push(Command::Goto {
                    entity: member,
                    target: goal,
                });
            }
        }
    }
    commands
}

/// Register a group with its activity.
fn raise(
    state: &mut BrainState,
    clan: &mut Clan,
    name: &str,
    kind: RaidKind,
    members: Vec<EntityId>,
    target: Option<Target>,
) {
    if members.is_empty() {
        return;
    }
    let id = clan.groups.add(name);
    if let Some(group) = clan.groups.get_mut(id) {
        group.members = members;
    }
    state.military.raids.insert(id, Raid { kind, target });
}

/// Top up from the pool, else compose `template`.
fn fill(
    book: &TechBook,
    state: &mut BrainState,
    pool: &mut Vec<PoolFigure>,
    template: &str,
    size: u32,
) -> Vec<EntityId> {
    let mut members = Vec::new();
    if !top_up(pool, &mut members, size) {
        compose_named(book, state, pool, &mut members, template, size);
    }
    members
}

fn compose_named(
    book: &TechBook,
    state: &mut BrainState,
    pool: &mut Vec<PoolFigure>,
    members: &mut Vec<EntityId>,
    name: &str,
    size: u32,
) -> bool {
    let Some(template) = book.groups.iter().find(|g| g.name == name) else {
        return false;
    };
    let mut rng = state.rng;
    let done = compose(template, &book.categories, pool, members, size, &mut rng);
    state.rng = rng;
    done
}

/// A defend group of up to `size` figures (`src: 0x00A5D7D0`, `0x00A5D950`, `0x00A5DB10`,
/// `0x00A61500 [decomp]`).
fn defend(
    book: &TechBook,
    state: &mut BrainState,
    clan: &mut Clan,
    pool: &mut Vec<PoolFigure>,
    size: u32,
    restricted: bool,
) {
    if pool.is_empty() {
        return;
    }
    let members = fill(book, state, pool, "Defend", size);
    if !members.is_empty() {
        state.military.stats.defends += 1;
    }
    raise(
        state,
        clan,
        "Defend",
        RaidKind::Defend { restricted },
        members,
        None,
    );
}

/// The flyer, rider or long-range group of one figure (`src: 0x00A5E1E0 [decomp]`).
fn special(book: &TechBook, state: &mut BrainState, clan: &mut Clan, pool: &mut Vec<PoolFigure>) {
    let mut members = Vec::new();
    for name in ["FlyerOnly", "RiderOnly", "LongRange"] {
        if compose_named(book, state, pool, &mut members, name, 1) {
            if !members.is_empty() {
                state.military.stats.specials += 1;
                raise(state, clan, name, RaidKind::Special, members, None);
            }
            return;
        }
    }
}

fn record_attack(state: &mut BrainState, now: u64) {
    let stats = &mut state.military.stats;
    stats.attacks += 1;
    stats.first_attack.get_or_insert(now);
    stats.attack_ticks.push(now);
    if stats.attack_ticks.len() > 64 {
        stats.attack_ticks.remove(0);
    }
}

fn special_alive(state: &BrainState) -> usize {
    state
        .military
        .raids
        .values()
        .filter(|r| r.kind == RaidKind::Special)
        .count()
}

/// The attack wave of the Standard and PvP steps: wait for `p0` minutes since the last one unless
/// the pool already holds `troop + threshold` figures (`src: 0x00A5E1E0 [decomp]`).
#[allow(clippy::too_many_arguments)]
fn wave(
    book: &TechBook,
    state: &mut BrainState,
    clan: &mut Clan,
    view: &dyn ClanView,
    influence: &dyn InfluenceView,
    facts: &Facts,
    pool: &mut Vec<PoolFigure>,
    troop: u32,
    threshold: u32,
) {
    if (pool.len() as u64) < u64::from(troop) + u64::from(threshold) {
        let Some(last) = state.military.last_attack else {
            state.military.last_attack = Some(facts.now);
            return;
        };
        let frequency = clan.params.parameter(ClanParameter::AttackFrequency);
        if facts.now.saturating_sub(last) < u64::from(frequency) * MINUTE {
            return;
        }
    }
    let Some(target) = attack_target(state, view, influence, facts.home) else {
        return;
    };
    state.military.last_attack = Some(facts.now);
    let members = fill(book, state, pool, "Standard", troop);
    if !members.is_empty() {
        record_attack(state, facts.now);
    }
    raise(
        state,
        clan,
        "Standard",
        RaidKind::Attack,
        members,
        Some(target),
    );
}

/// The Standard and PvP steps (`SF2-AI-MILITARY`, `SF2-AI-MILITARY-PVP`).
fn standard(
    book: &TechBook,
    state: &mut BrainState,
    clan: &mut Clan,
    view: &dyn ClanView,
    influence: &dyn InfluenceView,
    facts: &Facts,
    kind: Variant,
) {
    let pvp = kind == Variant::Pvp;
    let p = |id| clan.params.parameter(id);
    let elapsed = facts
        .now
        .saturating_sub(clan.activation_clock.unwrap_or(facts.now));
    let troop = troop_ramp(
        p(ClanParameter::TroupSizeAtActivation),
        p(ClanParameter::TroupSize),
        p(ClanParameter::RampMinutes),
        elapsed,
    );
    let mut rng = state.rng;
    let troop = jitter(troop, &mut rng);
    state.rng = rng;
    let threshold = group_threshold(p(ClanParameter::MilitaryOffensivePercent), troop);
    let gate = p(ClanParameter::AttackGate);
    let mut pool = pool(view, clan);
    let idle = |pool: &Vec<PoolFigure>| u32::try_from(pool.len()).unwrap_or(u32::MAX);

    if state.flag(FLAG_WORKER_THREATENED) != 0 {
        let size = idle(&pool).min(troop);
        let restricted = !pvp || !(size > 3 && idle(&pool) > size + 3);
        defend(book, state, clan, &mut pool, size, restricted);
    }
    for (flag, away) in [(FLAG_LOST, false), (FLAG_WORKER_LOST_AWAY, true)] {
        if state.flag(flag) == 0 || (pvp && away && idle(&pool) <= threshold + 2) {
            continue;
        }
        if idle(&pool) >= threshold + 5 {
            let size = troop.min(idle(&pool) - threshold);
            defend(book, state, clan, &mut pool, size, true);
        } else if !pvp {
            // The Standard step ends here (`src: 0x00A5E1E0 [decomp]`).
            return;
        }
    }
    if gate == 0
        && state.flag(FLAG_ATTACKED) == 0
        && special_alive(state) < SPECIAL_CAP
        && state.flag(FLAG_NO_TARGET) == 0
        && state.flag(FLAG_NO_TARGET_TOO) == 0
        && idle(&pool) > threshold + 1
    {
        special(book, state, clan, &mut pool);
    }
    if (pvp || state.flag(FLAG_ATTACKED) != 0) && state.flag(FLAG_NO_TARGET) == 0 {
        wave(
            book, state, clan, view, influence, facts, &mut pool, troop, threshold,
        );
    }
    // The army flag (`src: 0x00A5E1E0 [decomp]`).
    if [FLAG_ATTACKED, FLAG_LOST, FLAG_WORKER_THREATENED]
        .iter()
        .any(|f| state.flag(*f) != 0)
    {
        state.set_flag(FLAG_ARMY, 1);
    } else if facts.population.queued + idle(&pool) > threshold + troop
        && special_alive(state) >= SPECIAL_CAP
    {
        state.set_flag(FLAG_ARMY, 0);
    }
}

/// The Clockwork step: a unit of the roster every `p6` seconds, a wave of `p1` figures every
/// `p0` minutes while `p2` is not zero (`SF2-AI-CLOCKWORK`, `src: 0x00A62060 [decomp]`).
fn clockwork(
    book: &TechBook,
    state: &mut BrainState,
    clan: &mut Clan,
    view: &dyn ClanView,
    influence: &dyn InfluenceView,
    facts: &Facts,
) -> Vec<Command> {
    let mut commands = Vec::new();
    let seconds = u64::from(clan.params.parameter(ClanParameter::UnitTimerSeconds));
    let timer = *state
        .military
        .unit_timer
        .get_or_insert(clan.activation_clock.unwrap_or(facts.now));
    // Ten clock units to the second; the timer must be strictly past.
    if facts.now.saturating_sub(timer) > seconds * 10 {
        let roster: Vec<u32> = facts
            .race
            .and_then(|r| book.roster(r.faction))
            .map(|r| {
                let mut ids: Vec<u32> = r.units.iter().map(|u| u32::from(u.id)).collect();
                ids.sort_unstable();
                ids.dedup();
                ids
            })
            .unwrap_or_default();
        if !roster.is_empty() {
            let mut rng = state.rng;
            let last = u16::try_from(roster.len() - 1).unwrap_or(0);
            let unit = roster
                .get(usize::from(rng.draw(last)).min(roster.len() - 1))
                .copied();
            if let Some(unit) = unit.filter(|u| !sf2_game::goods::is_worker(*u)) {
                let sites: Vec<EntityId> = facts
                    .finished()
                    .filter(|b| {
                        book.buildings
                            .get(&b.kind)
                            .is_some_and(|d| d.trains.contains(&unit))
                    })
                    .map(|b| b.id)
                    .collect();
                if !sites.is_empty() {
                    let last = u16::try_from(sites.len() - 1).unwrap_or(0);
                    if let Some(building) =
                        sites.get(usize::from(rng.draw(last)).min(sites.len() - 1))
                    {
                        // Port stand-in: the engine places the figure itself, free of cost.
                        commands.push(Command::Train {
                            building: *building,
                            unit,
                        });
                        state.military.stats.waves_ordered += 1;
                    }
                }
            }
            state.rng = rng;
            state.military.unit_timer = Some(facts.now);
        }
    }
    if clan
        .params
        .parameter(ClanParameter::MilitaryOffensivePercent)
        == 0
    {
        return commands;
    }
    let frequency = u64::from(clan.params.parameter(ClanParameter::AttackFrequency));
    if state
        .military
        .last_attack
        .is_some_and(|last| facts.now.saturating_sub(last) < frequency * MINUTE)
    {
        return commands;
    }
    let Some(target) = attack_target(state, view, influence, facts.home) else {
        return commands;
    };
    state.military.last_attack = Some(facts.now);
    let mut pool = pool(view, clan);
    let size = clan.params.parameter(ClanParameter::TroupSize) as usize;
    let mut members = Vec::new();
    let mut rng = state.rng;
    fill_random(&mut pool, &mut members, size, &mut rng);
    state.rng = rng;
    if !members.is_empty() {
        record_attack(state, facts.now);
    }
    raise(
        state,
        clan,
        "Standard",
        RaidKind::Attack,
        members,
        Some(target),
    );
    commands
}

/// One military decision of `clan`.
pub fn step(
    book: &TechBook,
    mode: GameMode,
    state: &mut BrainState,
    clan: &mut Clan,
    view: &dyn ClanView,
) -> Vec<Command> {
    let facts = Facts::gather(view, &clan.player);
    observe(book, state, clan, view);
    // A copy, so the steps may write the clan's groups while they read its maps.
    let maps = clan.influence.clone();
    let influence: &dyn InfluenceView = &maps;
    prune(state, clan, view);
    let mut commands = act(state, clan, view, influence, &facts);
    match variant(clan.params.parameter(ClanParameter::ActivationKind), mode) {
        Variant::Clockwork => {
            commands.extend(clockwork(book, state, clan, view, influence, &facts));
        }
        kind => standard(book, state, clan, view, influence, &facts, kind),
    }
    commands
}

// The save format's encodings (`SF2-SAVE-AI`), the military timers and counters included.
sf2_game::codec::codec_enum!(RaidKind {
    0 => Special {},
    1 => Attack {},
    2 => Defend { restricted: restricted },
});
sf2_game::codec::codec_enum!(Target {
    0 => Entity { 0: id },
    1 => Spot { 0: at },
});
sf2_game::codec::codec_struct!(Raid { kind, target });
sf2_game::codec::codec_struct!(Enemy { id, state });
sf2_game::codec::codec_struct!(MilitaryStats {
    attacks,
    defends,
    specials,
    waves_ordered,
    first_attack,
    attack_ticks
});
sf2_game::codec::codec_struct!(Known {
    at,
    worker,
    building,
    health
});
sf2_game::codec::codec_struct!(MilitaryState {
    raids,
    last_attack,
    unit_timer,
    enemies,
    stats,
    own,
    seen_enemies,
    observed,
    orders
});

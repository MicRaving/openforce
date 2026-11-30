// SPDX-License-Identifier: GPL-3.0-or-later
//! The economy (AI-02-06): workers, gathering, the build order, producers, units and the army
//! level, all from the seat's plan board and the game data.
//!
//! The **build order** is derived per race from the data, not written per race: the plan board
//! ([`Observation::plans`]) gives the buildings, 2029 their tiers and costs, the unit board and
//! 2028/2001 the units with their goods and required buildings, and the seat's data-derived
//! [`BuildingRoles`] say which building brings in which good. From that the seat builds, in order,
//! the gatherers of the goods its first buildings cost, the producer and gatherer of its first
//! unit's goods, a food source for the army level, the small headquarters, a second gatherer,
//! the buildings its stronger units need, a tower and the larger headquarters. The match's
//! style swaps equal-rank steps and picks among equal units, so openings vary.

use std::collections::{BTreeMap, BTreeSet};

use sf_game::rts::construction::Work;
use sf_game::rts::goods::good;
use sf_game::rts::monument::{ARMY_LEVEL_FOOD, MAX_QUEUE, WORKER_POWER};
use sf_game::rts::objects::Deposit;
use sf_game::rts::Resource;
use sf_game::Cell;

use super::{dist, toward, Brain, Dice};
use crate::building_roles::BuildingRoles;
use crate::command::Command;
use crate::observe::{Observation, Role, Structure, Unit};

/// How many productions the seat lets wait at its monument (ours).
const QUEUE_AHEAD: usize = 2;
/// How far from home the seat gathers and builds (ours).
pub(crate) const HOME_RANGE: u16 = 45;

/// One step of the build order: a building kind, how many of it, and the stage of the order it
/// belongs to (AI-02-06 r67: 1 wood and stone, 2 the mines, 3 the defences at the gorges, 4 the
/// forge for the first units, 5 the second tier, 6 the third).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub kind: u8,
    pub count: u8,
    pub stage: u8,
}

/// The stage that builds the second tier (it waits for some units).
pub const STAGE_TIER2: u8 = 5;
/// The stage that builds the third tier.
pub const STAGE_TIER3: u8 = 6;
/// The soldiers the seat fields before it builds its second tier, and its third (ours: the
/// owner's "then the forge and some units, then tier 2 ... units, tier 3").
const UNITS_BEFORE: [usize; 2] = [2, 5];
/// The latest a tier waits for those units (ticks after the earlier stages stand, ours): a seat
/// whose units do not come still climbs.
const TIER_WAIT: u64 = 3600;

/// The good a gathering work brings in.
fn resource_good(r: Resource) -> u8 {
    match r {
        Resource::Tree => good::WOOD,
        Resource::Stone => good::STONE,
        Resource::Iron => good::IRON,
    }
}

/// Which work brings a good in.
fn brings(work: Work, g: u8) -> bool {
    match work {
        Work::Gather(r) => resource_good(r) == g || (r == Resource::Iron && g == good::MOONSILVER),
        Work::Shrine => g == good::ARIA || g == good::LENYA,
        Work::Hunt | Work::Farm | Work::Fish | Work::Berries | Work::Corpses | Work::Breed => {
            g == good::FOOD
        }
        _ => false,
    }
}

fn is_food(work: Work) -> bool {
    matches!(
        work,
        Work::Hunt | Work::Farm | Work::Fish | Work::Berries | Work::Corpses | Work::Breed
    )
}

/// A food work that depends on what the map puts round it (prey, corpses): it comes after
/// the ones that only need their building (a farm's fields, the breeder's feeds, the bushes).
fn chancy_food(work: Work) -> bool {
    matches!(work, Work::Hunt | Work::Corpses)
}

/// The tier of a plan: 1 without a requirement, else one more than its requirement's.
fn tier(obs: &Observation, kind: u8) -> u8 {
    let Some(cat) = obs.catalog.as_ref() else {
        return 1;
    };
    let mut t = 1u8;
    let mut k = kind;
    for _ in 0..4 {
        match cat.buildings.get(&k).map(|d| d.requires) {
            Some(r) if r != 0 => {
                t += 1;
                k = u8::try_from(r).unwrap_or(0);
            }
            _ => break,
        }
    }
    t
}

fn cost_of(obs: &Observation, kind: u8) -> Vec<(u8, u16)> {
    obs.catalog
        .as_ref()
        .and_then(|c| c.buildings.get(&kind))
        .map(|d| d.cost.clone())
        .unwrap_or_default()
}

/// The units the seat may make within its tech, best first: (unit, cost, required kinds).
///
/// A race's profile may prefer units (AI-02-42, owner D6): a listed unit's weight ranks it
/// earlier among units of the same supply and tier, and an unlisted unit keeps weight 0, so a
/// profile that lists nothing (Automatic) leaves this order exactly as it was.
pub fn unit_menu(brain: &Brain, obs: &Observation) -> Vec<MenuUnit> {
    let Some(cat) = obs.catalog.as_ref() else {
        return Vec::new();
    };
    let taste = brain.style.as_ref().map_or(0, |s| s.unit_taste);
    let mut out: Vec<(u32, u8, u8, u64, MenuUnit)> = Vec::new();
    for unit in &obs.unit_plans {
        let Some(def) = cat.army.get(unit) else {
            continue;
        };
        let reqs: Vec<u8> = def
            .requires
            .iter()
            .filter_map(|r| u8::try_from(*r).ok())
            .collect();
        if reqs.iter().any(|k| !obs.plans.contains(k)) {
            continue;
        }
        let t = reqs.iter().map(|k| tier(obs, *k)).max().unwrap_or(0);
        if t > brain.params.tech {
            continue;
        }
        // The units whose scarcest good the seat holds most of first (a pile of Aria makes
        // the Aria units the army's), then the higher tier; among those the profile's weight
        // and the match's taste.
        let supply = def
            .cost
            .iter()
            .map(|(g, n)| {
                let held = obs.stock.get(usize::from(*g)).copied().unwrap_or(0);
                (held / u32::from((*n).max(1))).min(4)
            })
            .min()
            .unwrap_or(0);
        let weight = brain.profile.weight_of(*unit);
        let mix = (u64::from(*unit).wrapping_mul(0x9E37_79B9) ^ taste) % 1000;
        out.push((supply, t, weight, mix, (*unit, def.cost.clone(), reqs)));
    }
    out.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.cmp(&a.1))
            .then(b.2.cmp(&a.2))
            .then(b.3.cmp(&a.3))
    });
    out.into_iter().map(|(_, _, _, _, m)| m).collect()
}

/// A unit of the menu: its id, its goods and the buildings it needs.
pub type MenuUnit = (u16, Vec<(u8, u16)>, Vec<u8>);

/// The plan kinds that bring a good in, on the board within the tech, lowest tier first.
fn gatherers_of(obs: &Observation, tech: u8, g: u8) -> Vec<u8> {
    let mut v: Vec<u8> = obs
        .plans
        .iter()
        .copied()
        .filter(|k| tier(obs, *k) <= tech)
        .filter(|k| obs.roles.work(*k).is_some_and(|w| brings(w.work, g)))
        .collect();
    v.sort_by_key(|k| tier(obs, *k));
    v
}

fn producer_of(obs: &Observation, tech: u8, category: u8) -> Option<u8> {
    obs.plans
        .iter()
        .copied()
        .filter(|k| tier(obs, *k) <= tech)
        .find(|k| {
            obs.roles
                .work(*k)
                .is_some_and(|w| w.work == Work::Produce(category))
        })
}

/// The seat's build order (AI-02-06 r67, the owner's order; ours - the original's free-game
/// computer player builds nothing). Derived per race from its board, in stages:
///
/// 1. the woodcutter and the quarry (the goods the first tier costs that a hut brings in);
/// 2. a mine per ore the board uses;
/// 3. a tower at each gorge round home (one in front of the base when there is none);
/// 4. the forge: the producers and gatherers of the first units' goods, and a food source;
/// 5. the second tier (the small headquarters first), its gathering huts and food store, a
///    second woodcutter and quarry - once some units stand;
/// 6. the third tier (the medium headquarters first) and what the best units need.
///
/// A step's count is a ceiling: a stone, ore or spring hut is never built beyond the deposits
/// the seat knows (one hut per deposit, [`deposit_sites`]).
pub fn build_order(brain: &Brain, obs: &Observation) -> Vec<Step> {
    let tech = brain.params.tech;
    let key = brain.style.as_ref().map_or(0, |s| s.opening_key);
    let mut order: Vec<Step> = Vec::new();
    let push = |order: &mut Vec<Step>, kind: u8, count: u8, stage: u8| {
        if !obs.plans.contains(&kind) || tier(obs, kind) > tech {
            return;
        }
        // The building it needs (2029 `DependentBuildingID`) goes up first, and that one's.
        let mut chain: Vec<u8> = Vec::new();
        let mut k = kind;
        for _ in 0..4 {
            let req = obs
                .catalog
                .as_ref()
                .and_then(|c| c.buildings.get(&k))
                .map_or(0, |b| b.requires);
            let Ok(req) = u8::try_from(req) else { break };
            if req == 0 || !obs.plans.contains(&req) {
                break;
            }
            chain.push(req);
            k = req;
        }
        for req in chain.into_iter().rev() {
            if !order.iter().any(|s| s.kind == req) {
                order.push(Step {
                    kind: req,
                    count: 1,
                    stage,
                });
            }
        }
        // A later stage that wants more of a kind adds its own step (the second woodcutter
        // waits for the second tier); the same stage raises its own.
        if let Some(s) = order
            .iter_mut()
            .find(|s| s.kind == kind && s.stage == stage)
        {
            s.count = s.count.max(count);
        } else {
            let before = order
                .iter()
                .filter(|s| s.kind == kind)
                .map(|s| s.count)
                .max();
            if before.is_none_or(|b| count > b) {
                order.push(Step { kind, count, stage });
            }
        }
    };
    let first_hut = |g: u8| gatherers_of(obs, tech, g).first().copied();
    // 1. Wood and stone: the woodcutter and the quarry (only those the board's first tier
    //    costs; the dwarves and dark elves pay stone alone, the elves and trolls wood).
    let mut basic: Vec<(u32, u8)> = Vec::new();
    for k in obs.plans.iter().filter(|k| tier(obs, **k) == 1) {
        for (g, n) in cost_of(obs, *k) {
            let g = if g == good::LOG { good::WOOD } else { g };
            if let Some(e) = basic.iter_mut().find(|e| e.1 == g) {
                e.0 += u32::from(n);
            } else {
                basic.push((u32::from(n), g));
            }
        }
    }
    basic.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for g in [good::WOOD, good::STONE] {
        if basic.iter().any(|(_, b)| *b == g) {
            if let Some(k) = first_hut(g) {
                push(&mut order, k, 1, 1);
            }
        }
    }
    // 2. The mines: one hut per ore the board uses (iron, moonsilver), lowest tier first.
    for g in [good::IRON, good::MOONSILVER] {
        if !uses(brain, obs, g) {
            continue;
        }
        if let Some(k) = gatherers_of(obs, tech, g)
            .into_iter()
            .find(|k| obs.roles.deposits(*k).iter().any(|d| deposit_good(*d) == g))
        {
            let n = order
                .iter()
                .find(|s| s.kind == k)
                .map_or(1, |s| s.count + 1);
            push(&mut order, k, n, 2);
        }
    }
    // 3. The defences: the board's lowest-tier tower, one per gorge round home (at least one).
    //    The defence preset sets the cap (AI-02-37): Light and Choke keep the old three, Fortified
    //    a tower at every pass.
    if let Some(t) = obs
        .plans
        .iter()
        .copied()
        .filter(|k| obs.roles.tower_unit(*k).is_some())
        .filter(|k| tier(obs, *k) <= tech)
        .min_by_key(|k| {
            (
                tier(obs, *k),
                cost_of(obs, *k).iter().map(|(_, n)| *n).sum::<u16>(),
                *k,
            )
        })
    {
        let gorges = brain
            .gorges
            .as_ref()
            .map_or(0, |(_, g)| g.len().min(brain.params.defence.towers()));
        push(&mut order, t, u8::try_from(gorges.max(1)).unwrap_or(1), 3);
    }
    // 4. The forge: the producers and gatherers of the units that need no building, the
    //    cheapest first, and a food source.
    let menu = unit_menu(brain, obs);
    let mut first_units: Vec<&MenuUnit> = menu.iter().filter(|(_, _, r)| r.is_empty()).collect();
    first_units.sort_by_key(|(u, c, _)| (c.iter().map(|(_, n)| u32::from(*n)).sum::<u32>(), *u));
    let food = food_plan(obs, tech, key);
    for (_, cost, _) in first_units.iter().take(2) {
        for (g, _) in cost {
            if let Some(c) = obs.roles.producer_category(*g) {
                if let Some(k) = producer_of(obs, tech, c) {
                    push(&mut order, k, 1, 4);
                }
            }
            if *g != good::FOOD {
                if let Some(k) = first_hut(*g) {
                    let n = order.iter().find(|s| s.kind == k).map_or(1, |s| s.count);
                    push(&mut order, k, n, 4);
                }
            }
        }
    }
    if let Some(f) = food {
        push(&mut order, f, 1, 4);
    }
    // 5. The second tier: the small headquarters, the food store, the buildings and goods of
    //    the units it opens, a second woodcutter and quarry.
    let hq = obs.roles.headquarters();
    if let Some((small, _, _)) = hq {
        push(&mut order, small, 1, STAGE_TIER2);
    }
    // (the second tier's gathering first: its buildings cost twice the first's)
    for g in [good::WOOD, good::STONE] {
        if basic.iter().any(|(_, b)| *b == g) {
            if let Some(k) = first_hut(g) {
                push(&mut order, k, 2, STAGE_TIER2);
            }
        }
    }
    if food.is_some() {
        if let Some(store) = obs
            .plans
            .iter()
            .copied()
            .find(|k| obs.roles.is_food_store(*k))
        {
            push(&mut order, store, 1, STAGE_TIER2);
        }
    }
    let unit_needs = |order: &mut Vec<Step>, wanted_tier: u8, stage: u8| {
        for (_, cost, reqs) in menu.iter() {
            let t = reqs.iter().map(|k| tier(obs, *k)).max().unwrap_or(1);
            if t != wanted_tier {
                continue;
            }
            for k in reqs {
                push(order, *k, 1, stage);
            }
            for (g, _) in cost {
                if let Some(c) = obs.roles.producer_category(*g) {
                    if let Some(k) = producer_of(obs, tech, c) {
                        push(order, k, 1, stage);
                    }
                }
                if *g != good::FOOD {
                    if let Some(k) = first_hut(*g) {
                        let n = order.iter().find(|s| s.kind == k).map_or(1, |s| s.count);
                        push(order, k, n, stage);
                    }
                }
            }
        }
    };
    unit_needs(&mut order, 2, STAGE_TIER2);
    // 6. The third tier: the medium headquarters, the units it opens, a second food source.
    if let Some((_, medium, _)) = hq {
        push(&mut order, medium, 1, STAGE_TIER3);
    }
    unit_needs(&mut order, 3, STAGE_TIER3);
    if let Some(f) = food {
        push(&mut order, f, 2, STAGE_TIER3);
    }
    // A race's profile may put buildings first (AI-02-42, owner D6). A listed kind moves to the
    // front of the stage it already belongs to, together with the buildings it requires that
    // stand in the same stage; it never skips a tier, a stage or a requirement, and an unlisted
    // kind keeps its derived place after the listed ones. No list = this order as it was.
    prefer_by_profile(&mut order, brain.profile.build_order(), obs);
    order
}

/// Move the profile's preferred buildings to the front of their own stages (AI-02-42).
///
/// A building's stage comes from the derived order (stage 1 the first gatherers, 5 the second
/// tier, 6 the third); moving it inside that stage keeps every gate the derived order has: the
/// tier check, `stage_open` and the requirement chain [`build_order`]'s `push` inserted. A kind
/// the seat's board has not got is skipped silently (a mod's profile may be read by a build that
/// does not carry that race's data; the seat builds what it has).
fn prefer_by_profile(order: &mut Vec<Step>, preferred: &[u16], obs: &Observation) {
    let preferred: Vec<u8> = preferred
        .iter()
        .filter_map(|kind| u8::try_from(*kind).ok())
        .collect();
    if preferred.is_empty() || order.len() < 2 {
        return;
    }
    let requires = |kind: u8| -> u8 {
        obs.catalog
            .as_ref()
            .and_then(|c| c.buildings.get(&kind))
            .map_or(0, |b| b.requires)
            .try_into()
            .unwrap_or(0)
    };
    let mut stages: BTreeMap<u8, Vec<Step>> = BTreeMap::new();
    for step in order.iter() {
        stages.entry(step.stage).or_default().push(*step);
    }
    let mut out: Vec<Step> = Vec::with_capacity(order.len());
    for (_, steps) in stages {
        let mut reordered: Vec<Step> = Vec::with_capacity(steps.len());
        for kind in &preferred {
            // The requirement chain inside this stage, root first (the same walk `push` makes).
            let mut chain: Vec<u8> = Vec::new();
            let mut k = *kind;
            for _ in 0..4 {
                let req = requires(k);
                if req == 0 || !steps.iter().any(|s| s.kind == req) {
                    break;
                }
                chain.push(req);
                k = req;
            }
            for want in chain.into_iter().rev().chain(std::iter::once(*kind)) {
                if reordered.iter().any(|s| s.kind == want) {
                    continue;
                }
                if let Some(step) = steps.iter().find(|s| s.kind == want) {
                    reordered.push(*step);
                }
            }
        }
        for step in &steps {
            if !reordered.iter().any(|s| s.kind == step.kind) {
                reordered.push(*step);
            }
        }
        out.extend(reordered);
    }
    *order = out;
}

/// The known deposits of `kinds` the seat may put huts by, one per site: deposits within
/// [`SITE_SPREAD`] of each other are one site (ours: the owner's one quarry per deposit).
fn deposit_sites(brain: &Brain, obs: &Observation, kinds: &[Deposit]) -> Vec<Cell> {
    // (only the goods the board uses: a dark elf's shrine is for Aria, never Lenya)
    let kinds: Vec<Deposit> = kinds
        .iter()
        .copied()
        .filter(|d| uses(brain, obs, deposit_good(*d)))
        .collect();
    let mut sites: Vec<Cell> = Vec::new();
    for (_, c) in known_deposits(obs, &kinds, obs.home, REMOTE_RANGE) {
        if camp_by(obs, c) {
            continue;
        }
        if sites.iter().all(|s| dist(*s, c) > SITE_SPREAD) {
            sites.push(c);
        }
    }
    sites
}

/// Deposits this near are one site (cells, ours).
const SITE_SPREAD: u16 = 12;

/// How many huts of `kind` the step may have at most: its count, and for a hut whose deposits
/// are few (stone, ore, springs - not trees or bushes) no more than the sites the seat knows
/// (none known: none yet; the avatar explores for them, AI-02-07).
fn step_ceiling(brain: &Brain, obs: &Observation, step: &Step) -> usize {
    let kinds = obs.roles.deposits(step.kind);
    let few = kinds
        .iter()
        .any(|d| !matches!(d, Deposit::Tree | Deposit::BerryBush));
    let count = usize::from(step.count);
    if few {
        count.min(deposit_sites(brain, obs, kinds).len())
    } else {
        count
    }
}

/// Whether the seat can come by every good `kind` costs: held, or brought in by a hut it has, or
/// gathered by plain workers (wood, stone, ore). A step that waits for a good nobody brings in
/// yet (the trolls' first tower costs a good of their second-tier shrine) is passed over.
fn obtainable(obs: &Observation, kind: u8) -> bool {
    cost_of(obs, kind).iter().all(|(g, n)| {
        let held = obs.stock.get(usize::from(*g)).copied().unwrap_or(0);
        held >= u32::from(*n)
            || matches!(
                *g,
                good::WOOD | good::LOG | good::STONE | good::IRON | good::MOONSILVER
            )
            || obs
                .buildings
                .iter()
                .any(|b| b.complete && obs.roles.work(b.kind).is_some_and(|w| brings(w.work, *g)))
    })
}

/// Whether a stage of the order is open: the tiers wait for the stages before them to stand
/// and for some units (at most [`TIER_WAIT`] ticks). The units are the soldiers that **walk**
/// (`Observation::walking_soldiers`, AI-02-31/-33): a tower's archer and a production worker at its
/// bench are no soldiers of the field, and counting them opened the tier a soldier early.
pub fn stage_open(brain: &mut Brain, obs: &Observation, order: &[Step], stage: u8) -> bool {
    if stage < STAGE_TIER2 {
        return true;
    }
    let slot = usize::from(stage - STAGE_TIER2).min(1);
    let before_done = order.iter().filter(|s| s.stage < stage).all(|s| {
        live_huts(brain, obs, s.kind) >= step_ceiling(brain, obs, s)
            || !obtainable(obs, s.kind)
            || !obs.requirement_met(s.kind)
            || siteless(brain, obs, s.kind)
    });
    let Some(ready) = brain.tier_ready.get_mut(slot) else {
        return false;
    };
    if before_done && ready.is_none() {
        *ready = Some(obs.tick);
    }
    // (once the earlier stages stood, a hut of theirs that runs dry later does not close it)
    let Some(since) = *ready else {
        return false;
    };
    let units = UNITS_BEFORE.get(slot).copied().unwrap_or(0);
    obs.walking_soldiers().count() >= units || obs.tick >= since + TIER_WAIT
}

/// A plan that has found no site for [`SITELESS`] ticks (r68: the trolls' hunting lodge by
/// Ashvale's third seat looked for one for 25 minutes and held their second tier shut).
fn siteless(brain: &Brain, obs: &Observation, kind: u8) -> bool {
    brain
        .siteless_since
        .get(&kind)
        .is_some_and(|t| obs.tick >= t + SITELESS)
}

/// How long a plan may find no site before the next tier opens without it (ticks, ours).
const SITELESS: u64 = 1800;

/// The food building: the first of the board's food works the seat can run, in the style's
/// order (a hunting lodge needs prey in sight of home).
fn food_plan(obs: &Observation, tech: u8, key: u64) -> Option<u8> {
    let fishing_ok = !super::fishing::fish_shores(obs).is_empty();
    let mut v: Vec<u8> = obs
        .plans
        .iter()
        .copied()
        .filter(|k| tier(obs, *k) <= tech)
        .filter(|k| obs.roles.work(*k).is_some_and(|w| is_food(w.work)))
        .filter(|k| {
            // A fisher's hut needs a fish the seat has seen with a shore the engine's fisher
            // search finds by it (RTS-01-24).
            !obs.roles.work(*k).is_some_and(|w| w.work == Work::Fish) || fishing_ok
        })
        .collect();
    v.sort_by_key(|k| {
        (
            tier(obs, *k),
            obs.roles.work(*k).is_some_and(|w| chancy_food(w.work)),
            (u64::from(*k) ^ (key >> 8)) % 7,
        )
    });
    v.into_iter().next()
}

/// The race monument the seat produces at.
pub fn home_monument(obs: &Observation) -> Option<(u16, Cell, usize)> {
    obs.own_monuments()
        .filter(|m| m.race == Some(obs.race))
        .min_by_key(|m| (dist(m.cell, obs.home), m.object))
        .map(|m| (m.object, m.cell, m.queue))
}

/// The nearest known deposit a plain worker can take `resource` from: within the home range,
/// else (a seat whose stone or ore lies further out, its first quarry paid in stone) out to
/// [`REMOTE_RANGE`].
fn nearest_deposit(obs: &Observation, resource: Resource, from: Cell) -> Option<(u16, Cell)> {
    nearest_free_deposit(obs, resource, from, &BTreeSet::new())
}

/// [`nearest_deposit`] skipping the deposits in `bound` (the ones the seat's own workers walk to
/// or work, and the ones given out in this step): a gather order on an object reserves it even
/// when another worker holds it (`World::order_gather`), so two orders on one tree send both
/// workers to it - the owner's cluster of workers round one tree (r68).
fn nearest_free_deposit(
    obs: &Observation,
    resource: Resource,
    from: Cell,
    bound: &BTreeSet<u16>,
) -> Option<(u16, Cell)> {
    // A hut's own deposits (within the served distance of a hut of the good) are its workers':
    // a plain gatherer on them leaves the hut's workers idle and the hut counts as spent. They
    // are taken only when nothing else is known.
    let huts: Vec<Cell> = obs
        .buildings
        .iter()
        .filter(|b| {
            obs.roles
                .work(b.kind)
                .is_some_and(|w| w.work == Work::Gather(resource))
        })
        .map(|b| b.cell)
        .collect();
    let mut skip = bound.clone();
    skip.extend(
        obs.memory
            .deposits
            .values()
            .filter(|d| d.resource == Some(resource))
            .filter(|d| huts.iter().any(|h| dist(*h, d.cell) <= SITE_SPREAD + 2))
            .map(|d| d.id),
    );
    let within = |skip: &BTreeSet<u16>| {
        nearest_deposit_within(obs, resource, from, HOME_RANGE, skip)
            .or_else(|| nearest_deposit_within(obs, resource, from, REMOTE_RANGE, skip))
    };
    within(&skip).or_else(|| within(bound))
}

fn nearest_deposit_within(
    obs: &Observation,
    resource: Resource,
    from: Cell,
    range: u16,
    bound: &BTreeSet<u16>,
) -> Option<(u16, Cell)> {
    let sector = obs.sector_near(from);
    obs.memory
        .deposits
        .values()
        .filter(|d| d.resource == Some(resource) && d.amount >= 10 && !d.reserved)
        .filter(|d| !bound.contains(&d.id))
        .filter(|d| dist(d.cell, obs.home) <= range)
        .filter(|d| {
            // The deposit's own cell is blocked; one of its neighbours must be in the sector.
            [(1i32, 0i32), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, -1)]
                .iter()
                .any(|(dx, dy)| {
                    let x = i32::from(d.cell.x) + dx;
                    let y = i32::from(d.cell.y) + dy;
                    u16::try_from(x)
                        .ok()
                        .zip(u16::try_from(y).ok())
                        .is_some_and(|(x, y)| obs.sector(Cell::new(x, y)) == sector)
                })
        })
        .min_by_key(|d| (dist(d.cell, from), d.id))
        .map(|d| (d.id, d.cell))
}

/// How far from home a hut may stand by its deposit (ours: the multiplayer maps put a seat's
/// stone, ore or springs up to about 90 cells out, AI-02-06).
pub(crate) const REMOTE_RANGE: u16 = 100;

/// The deposit kinds the per-race opening check looks at.
const RAW_DEPOSITS: [Deposit; 6] = [
    Deposit::Tree,
    Deposit::Stone,
    Deposit::Iron,
    Deposit::Moonsilver,
    Deposit::AriaSpring,
    Deposit::LenyaHerb,
];

/// The deposits a hut's workers take, for a caller that has only an engine building id. The seat
/// itself reads [`Observation::roles`], which also carries the role onto copied ids (AI-02-36).
pub fn deposits_of_hut(kind: u8) -> &'static [Deposit] {
    BuildingRoles::engine_deposits(kind)
}

/// The good a deposit gives.
pub fn deposit_good(d: Deposit) -> u8 {
    match d {
        Deposit::Tree => good::WOOD,
        Deposit::Stone => good::STONE,
        Deposit::Iron => good::IRON,
        Deposit::Moonsilver => good::MOONSILVER,
        Deposit::AriaSpring => good::ARIA,
        Deposit::LenyaHerb => good::LENYA,
        _ => good::FOOD,
    }
}

/// How much the seat lacks of a good: what its unbuilt plans (within its tier) and its first
/// three units (four of each) cost beyond its stock.
pub fn need_of(brain: &Brain, obs: &Observation, g: u8) -> i64 {
    let tech = brain.params.tech;
    let mut want = 0i64;
    for k in obs.plans.iter().filter(|k| tier(obs, **k) <= tech) {
        if obs.buildings.iter().any(|b| b.kind == *k) {
            continue;
        }
        want += cost_of(obs, *k)
            .iter()
            .filter(|(cg, _)| *cg == g || (g == good::WOOD && *cg == good::LOG))
            .map(|(_, n)| i64::from(*n))
            .sum::<i64>();
    }
    for (_, cost, _) in unit_menu(brain, obs).iter().take(3) {
        want += cost
            .iter()
            .filter(|(cg, _)| *cg == g)
            .map(|(_, n)| i64::from(*n) * 4)
            .sum::<i64>();
    }
    let held = i64::from(obs.stock.get(usize::from(g)).copied().unwrap_or(0));
    (want - held).max(0)
}

/// A finished gatherer hut with no deposit left in its workers' search radius (the engine's
/// search skips an object with less than one take left, 0x006EF320): its workers stand idle for
/// good, so the seat counts it as no hut and puts its workers to other work (ours: the
/// engine's AI has no such rule written down; a player moves the workers and builds anew).
fn spent_hut(brain: &Brain, obs: &Observation, b: &Structure) -> bool {
    // Every hut whose workers search the ground round it for something that runs out: the
    // gatherers, the shrines, the berry pickers (r67: a picked-bare bush field kept its
    // workers), the hunters, the fishers and the corpse collectors. Fields, breeders,
    // producers and refineries never run dry.
    if !b.complete
        || !matches!(
            obs.roles.work(b.kind).map(|w| w.work),
            Some(
                Work::Gather(_)
                    | Work::Shrine
                    | Work::Berries
                    | Work::Hunt
                    | Work::Fish
                    | Work::Corpses
            )
        )
    {
        return false;
    }
    let kinds = obs.roles.deposits(b.kind);
    let reach = sf_game::rts::workers::SEARCH_RADIUS + 2;
    let nothing_left = !kinds.is_empty()
        && !obs.memory.deposits.values().any(|d| {
            kinds.contains(&d.deposit)
                && d.amount >= sf_game::rts::workers::TAKE
                && dist(d.cell, b.cell) <= reach
        });
    // Or everything left is chosen by others, so that every worker of the hut stands idle (the
    // search finds nothing to take): after a long wait the hut is as good as spent.
    let mine: Vec<&Unit> = obs.workers().filter(|w| w.building == b.index).collect();
    let stalled = !mine.is_empty()
        && mine.iter().all(|w| {
            waiting(obs, w)
                && brain
                    .idle_since
                    .get(&w.index)
                    .is_some_and(|t| obs.tick >= *t + STALL_TICKS)
        });
    nothing_left || stalled
}

/// How long all the workers of a hut stand idle before the hut counts as spent (ours).
const STALL_TICKS: u64 = 1200;

/// A worker that has nothing to do: idle, or a hut's worker in its search job (the chain's
/// first job, [`Observation::roles`]): a gatherer that finds nothing does not idle but searches again
/// every few seconds (the berry picker's 51 re-arms itself, `gatherer_search`, 0x006EABD0), so
/// a picked-bare bush field kept its workers searching for good (r67).
fn waiting(obs: &Observation, w: &Unit) -> bool {
    w.idle
        || (w.building != 0
            && obs.buildings.iter().any(|b| {
                b.index == w.building
                    && b.complete
                    && obs
                        .roles
                        .work(b.kind)
                        .is_some_and(|p| p.first_job.0 == w.job)
            }))
}

/// How many huts of `kind` the seat has that still have something to gather.
fn live_huts(brain: &Brain, obs: &Observation, kind: u8) -> usize {
    obs.buildings
        .iter()
        .filter(|b| b.kind == kind && !spent_hut(brain, obs, b))
        .count()
}

/// The good a gatherer hut brings in: its kind's deposit nearest to it (within 12).
fn hut_good(obs: &Observation, b: &Structure) -> Option<u8> {
    let kinds = obs.roles.deposits(b.kind);
    if kinds.is_empty() {
        return None;
    }
    obs.memory
        .deposits
        .values()
        .filter(|d| kinds.contains(&d.deposit) && dist(d.cell, b.cell) <= 12)
        .min_by_key(|d| (dist(d.cell, b.cell), d.id))
        .map(|d| deposit_good(d.deposit))
}

/// Whether the seat's board (its plans within its tier, its units) costs `g` anywhere.
fn uses(brain: &Brain, obs: &Observation, g: u8) -> bool {
    let tech = brain.params.tech;
    let wood = |c: u8| c == g || (g == good::WOOD && c == good::LOG);
    obs.plans
        .iter()
        .filter(|k| tier(obs, **k) <= tech)
        .any(|k| cost_of(obs, *k).iter().any(|(c, _)| wood(*c)))
        || unit_menu(brain, obs)
            .iter()
            .any(|(_, cost, _)| cost.iter().any(|(c, _)| *c == g))
}

/// The per-race opening check (AI-02-06): the goods the seat's board asks for that come from
/// deposits its huts can work, each with what it lacks and the distance from home of the
/// nearest known deposit (none: not seen yet).
pub fn opening_check(brain: &Brain, obs: &Observation) -> Vec<(u8, i64, Option<u16>)> {
    let mut out = Vec::new();
    for d in RAW_DEPOSITS {
        let g = deposit_good(d);
        let need = need_of(brain, obs, g);
        let hut = obs
            .plans
            .iter()
            .any(|k| obs.roles.deposits(*k).contains(&d) && tier(obs, *k) <= brain.params.tech);
        if !hut || need == 0 {
            continue;
        }
        let near = known_deposits(obs, &[d], obs.home, REMOTE_RANGE)
            .first()
            .map(|(_, c)| dist(*c, obs.home));
        out.push((g, need, near));
    }
    out
}

/// The good the seat's **first plan** needs from a deposit (ours, AI-02-39; owner A3 of
/// 2026-11-29). The first plan is the first step of the seat's build order whose planned count
/// still stands to build - its *count*, not its deposit-site ceiling: a quarry the seat plans and
/// knows no deposit for is exactly the plan whose good the avatar goes to look for. Its good is
/// the first of its costs that a gatherer hut brings in (a log is wood). `None` when every step
/// stands or the step costs no such good.
pub fn first_plan_good(brain: &Brain, obs: &Observation) -> Option<u8> {
    for step in build_order(brain, obs) {
        if live_huts(brain, obs, step.kind) >= usize::from(step.count) {
            continue;
        }
        return cost_of(obs, step.kind)
            .into_iter()
            .map(|(g, _)| if g == good::LOG { good::WOOD } else { g })
            .find(|g| RAW_DEPOSITS.iter().any(|d| deposit_good(*d) == *g));
    }
    None
}

/// Whether the seat knows a deposit that brings `good` within [`REMOTE_RANGE`] of its home (ours,
/// AI-02-39).
pub fn knows_good(obs: &Observation, good: u8) -> bool {
    RAW_DEPOSITS
        .iter()
        .filter(|d| deposit_good(**d) == good)
        .any(|d| !known_deposits(obs, &[*d], obs.home, REMOTE_RANGE).is_empty())
}

/// The known deposits of the kinds within `range` of home, beside the home sector, nearest to
/// `from` first.
fn known_deposits(
    obs: &Observation,
    kinds: &[Deposit],
    from: Cell,
    range: u16,
) -> Vec<(u16, Cell)> {
    let sector = obs.sector_near(obs.home);
    let mut v: Vec<(u16, u16, Cell)> = obs
        .memory
        .deposits
        .values()
        .filter(|d| kinds.contains(&d.deposit) && d.amount >= 10)
        .filter(|d| dist(d.cell, obs.home) <= range)
        .filter(|d| obs.sector_near(d.cell) == sector)
        .map(|d| (dist(d.cell, from), d.id, d.cell))
        .collect();
    v.sort_unstable();
    v.into_iter().map(|(_, id, c)| (id, c)).collect()
}

/// A stand of trees (or bushes) a hut goes to (ours, r68): at least [`STAND`] others within
/// [`STAND_RADIUS`] of the one the hut is placed by.
const STAND: usize = 6;
/// A deposit's rank for a new hut: served, beyond the home range, lone, distance, id.
type HutRank = (bool, bool, bool, u16, u16);
const STAND_RADIUS: u16 = 8;

/// A known monster camp by a cell.
fn camp_by(obs: &Observation, c: Cell) -> bool {
    obs.memory.creatures.iter().any(|m| dist(m.cell, c) <= 10)
}

/// The deposits a new hut of `kind` may go to, best first: of the kinds its workers take, the
/// good no hut of the kind brings yet, then the one the seat lacks most; a deposit near home
/// before one out to [`REMOTE_RANGE`]; one a hut of the same kind already serves (within 8)
/// last; none by a known monster camp.
fn hut_deposits(brain: &Brain, obs: &Observation, kind: u8) -> Vec<(u16, Cell)> {
    // Only deposits of goods the seat's board uses at all (a dark elf's shrine is for Aria,
    // never for the Lenya it has no use for), the one it lacks most first.
    let mut kinds: Vec<Deposit> = obs
        .roles
        .deposits(kind)
        .iter()
        .copied()
        .filter(|d| {
            let g = deposit_good(*d);
            g == good::FOOD || uses(brain, obs, g)
        })
        .collect();
    // A good no hut of this kind brings in yet first (a second mine goes to the other ore).
    let covered = |g: u8| {
        obs.buildings
            .iter()
            .any(|b| b.kind == kind && hut_good(obs, b) == Some(g))
    };
    kinds.sort_by_key(|d| {
        let g = deposit_good(*d);
        (covered(g), std::cmp::Reverse(need_of(brain, obs, g)))
    });
    // A deposit a live hut of the kind already works is served (r67: one quarry per deposit -
    // a stone, ore or spring hut never goes to a served one; trees and bushes are many).
    let served = |c: Cell| {
        obs.buildings.iter().any(|b| {
            b.kind == kind && dist(b.cell, c) <= SITE_SPREAD + 2 && !spent_hut(brain, obs, b)
        })
    };
    let mut out = Vec::new();
    for d in kinds {
        let few = !matches!(d, Deposit::Tree | Deposit::BerryBush);
        let found: Vec<(u16, Cell)> = known_deposits(obs, &[d], obs.home, REMOTE_RANGE)
            .into_iter()
            .filter(|(_, c)| !camp_by(obs, *c))
            .filter(|(_, c)| !few || !served(*c))
            .collect();
        // Trees and bushes stand in groups: a hut by a lone tree sends its workers out to the
        // search radius (30, 0x006EF320) for every take after the first. A tree in a stand of
        // at least STAND others within STAND_RADIUS ranks before a lone one (r68, ours).
        let group: Vec<Cell> = if few {
            Vec::new()
        } else {
            obs.memory
                .deposits
                .values()
                .filter(|v| v.deposit == d && v.amount >= 10)
                .map(|v| v.cell)
                .collect()
        };
        let mut keyed: Vec<(HutRank, (u16, Cell))> = found
            .into_iter()
            .map(|(id, c)| {
                let lone = few
                    || group
                        .iter()
                        .filter(|o| **o != c && dist(**o, c) <= STAND_RADIUS)
                        .count()
                        < STAND;
                let key = (
                    served(c),
                    dist(c, obs.home) > HOME_RANGE,
                    lone,
                    dist(c, obs.home),
                    id,
                );
                (key, (id, c))
            })
            .collect();
        keyed.sort_by_key(|(k, _)| *k);
        out.extend(keyed.into_iter().map(|(_, v)| v));
    }
    out
}

/// A monster camp that alone keeps the seat from a good it lacks (every known deposit of it
/// lies by a camp): the place the army clears (AI-02-08).
pub fn camp_on_wanted_deposit(brain: &Brain, obs: &Observation) -> Option<Cell> {
    for (g, need, _) in opening_check(brain, obs) {
        if need == 0 {
            continue;
        }
        let kinds: Vec<Deposit> = RAW_DEPOSITS
            .into_iter()
            .filter(|d| deposit_good(*d) == g)
            .collect();
        let known = known_deposits(obs, &kinds, obs.home, REMOTE_RANGE);
        if known.is_empty() || known.iter().any(|(_, c)| !camp_by(obs, *c)) {
            continue;
        }
        if let Some((_, c)) = known.first() {
            return obs
                .memory
                .creatures
                .iter()
                .map(|m| m.cell)
                .filter(|m| dist(*m, *c) <= 10)
                .min_by_key(|m| (dist(*m, *c), m.x, m.y));
        }
    }
    None
}

/// A free site for `kind` around `centre` between `lo` and `hi` rings, the cell nearest to
/// `prefer` among the first few found.
fn find_site(
    brain: &Brain,
    obs: &Observation,
    kind: u8,
    centre: Cell,
    rings: (u16, u16),
    prefer: Cell,
) -> Option<Cell> {
    find_site_where(brain, obs, kind, centre, rings, prefer, |_| true)
}

/// [`find_site`] with a further test of the site. No site is ever taken **off the seat's own
/// side**: nearer the seat's home than every enemy seat the lobby showed (`on_own_side`,
/// AI-02-27/AI-02-30). A seat whose own half has no room for a plan builds less; it never builds
/// in the player's base (pt-free5 F5-3: the medium headquarters stood 7 cells from the human
/// monument).
fn find_site_where(
    brain: &Brain,
    obs: &Observation,
    kind: u8,
    centre: Cell,
    rings: (u16, u16),
    prefer: Cell,
    ok: impl Fn(Cell) -> bool,
) -> Option<Cell> {
    let (lo, hi) = rings;
    let sector = obs.sector_near(obs.home);
    let mut found: Vec<Cell> = Vec::new();
    let table = sf_game::spells::spiral();
    let first = 4 * usize::from(lo) * (usize::from(lo) + 1);
    let last = 4 * usize::from(hi) * (usize::from(hi) + 1);
    let mut tested = 0usize;
    for &(dx, dy) in table.iter().take(last + 1).skip(first) {
        if found.len() >= 6 || tested > 1500 {
            break;
        }
        let x = i32::from(centre.x) + i32::from(dx);
        let y = i32::from(centre.y) + i32::from(dy);
        let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
            continue;
        };
        let cell = Cell::new(x, y);
        if obs.sector(cell) != sector {
            continue;
        }
        // The seat's home is its start point, not the monument it happens to build at: a cell
        // nearer the human's start than its own home is the player's ground (pt-free5 F5-3).
        if !super::on_own_side(cell, obs.home, &brain.targets) {
            continue;
        }
        tested += 1;
        if ok(cell) && obs.site_free(kind, cell) {
            found.push(cell);
        }
    }
    found
        .into_iter()
        .min_by_key(|c| (dist(*c, prefer), c.x, c.y))
}

/// The longest walk sent in one order when a long one found no way: inside the sim's
/// direct-search radius (`sf_game::world::NEAR_RADIUS`, 18).
pub(crate) const LEG: u16 = 16;

/// A builder whose walk found no way stands idle, still bound to its site: it is free.
fn stuck_builder(obs: &Observation, w: &Unit) -> bool {
    w.idle
        && w.building != 0
        && obs
            .buildings
            .iter()
            .any(|s| s.index == w.building && !s.complete)
}

/// The workers that may be taken for a job: the idle first, then plain gatherers, then the
/// gatherers of a hut that keeps two others (a player may take any worker; it leaves its
/// workplace, RTS-01-20).
fn spare_workers<'a>(obs: &'a Observation, near: Cell) -> Vec<&'a Unit> {
    let stuck = |w: &Unit| stuck_builder(obs, w);
    // (a hut of two gives one too: a seat whose every worker stood in a hut placed no plan for
    // ten minutes, r67)
    let hut_ok = |b: u16| {
        obs.buildings.iter().any(|s| {
            s.index == b
                && s.workers >= 2
                && obs
                    .roles
                    .work(s.kind)
                    .is_some_and(|w| matches!(w.work, Work::Gather(_)))
        })
    };
    let mut v: Vec<&Unit> = obs
        .workers()
        .filter(|w| {
            (w.building == 0 && (w.idle || w.gathering))
                || stuck(w)
                || (w.building != 0 && hut_ok(w.building))
        })
        .collect();
    v.sort_by_key(|w| {
        (
            w.building != 0 && !stuck(w),
            !w.idle,
            dist(w.cell, near),
            w.index,
        )
    });
    v
}

/// The seat's state for the reports (r67): the tier it has opened (1 + the headquarters that
/// stand) and the highest tier it built, the complete buildings per kind, the deposit sites
/// with the stone/ore/spring huts at each, the gorges and their towers, the explored share and
/// the avatar.
fn summary(brain: &Brain, obs: &Observation) -> String {
    let hq = obs.roles.headquarters();
    let opened = 1 + hq.map_or(0, |(s, m, _)| {
        u8::from(obs.has_complete(s)) + u8::from(obs.has_complete(m))
    });
    let built = obs
        .buildings
        .iter()
        .filter(|b| b.complete)
        .map(|b| tier(obs, b.kind))
        .max()
        .unwrap_or(0);
    let mut kinds: BTreeMap<u8, u32> = BTreeMap::new();
    for b in obs.buildings.iter().filter(|b| b.complete) {
        *kinds.entry(b.kind).or_insert(0) += 1;
    }
    let kinds: Vec<String> = kinds.iter().map(|(k, n)| format!("{k}x{n}")).collect();
    // Per hut kind of few deposits: how many of its huts stand at each known site.
    let mut per_site: Vec<String> = Vec::new();
    let mut hut_kinds: Vec<u8> = obs.buildings.iter().map(|b| b.kind).collect();
    hut_kinds.sort_unstable();
    hut_kinds.dedup();
    for k in hut_kinds {
        let ds = obs.roles.deposits(k);
        if ds.is_empty()
            || ds
                .iter()
                .all(|d| matches!(d, Deposit::Tree | Deposit::BerryBush))
        {
            continue;
        }
        let sites = deposit_sites(brain, obs, ds);
        // (each hut counts at the site nearest to it)
        let mut counts = vec![0usize; sites.len()];
        for b in obs.buildings.iter().filter(|b| b.kind == k) {
            if let Some((i, _)) = sites
                .iter()
                .enumerate()
                .min_by_key(|(i, s)| (dist(b.cell, **s), *i))
            {
                if let Some(n) = counts.get_mut(i) {
                    *n += 1;
                }
            }
        }
        per_site.push(format!("{k}:{counts:?}"));
    }
    let gorges: Vec<String> = brain
        .gorges
        .as_ref()
        .map(|(_, g)| {
            g.iter()
                .map(|g| {
                    let tower = towers(obs)
                        .filter(|t| t.complete)
                        .map(|t| dist(t.cell, g.cell))
                        .min();
                    format!("({},{})w{} tower {tower:?}", g.cell.x, g.cell.y, g.width)
                })
                .collect()
        })
        .unwrap_or_default();
    // The huts with nothing left to work and the workers still bound to them.
    let spent: Vec<String> = obs
        .buildings
        .iter()
        .filter(|b| spent_hut(brain, obs, b))
        .map(|b| format!("{}:{}", b.kind, b.workers))
        .collect();
    format!(
        "summary tier {opened} built t{built} kinds [{}] spent [{}] huts/site [{}] gorges [{}] towers {} explored {} cells avatar {}",
        kinds.join(" "),
        spent.join(" "),
        per_site.join(" "),
        gorges.join(" "),
        towers(obs).filter(|t| t.complete).count(),
        obs.explored_cells,
        obs.avatar()
            .map_or("dead".to_string(), |a| format!("alive {}%", a.life_pct()))
    )
}

/// How near a tower must stand to a gorge to guard it (cells, ours).
const GUARD_RANGE: u16 = 12;

/// The seat's towers (built or being built).
fn towers<'a>(obs: &'a Observation<'a>) -> impl Iterator<Item = &'a Structure> {
    obs.buildings
        .iter()
        .filter(|b| obs.roles.tower_unit(b.kind).is_some())
}

/// The nearest gorge round home that no tower of the seat guards yet - a pass on the seat's own
/// side only (AI-02-27): a pass that lies nearer an enemy seat the lobby showed than the seat's
/// own home is the enemy's approach, not a defence of ours, and a tower put there covers the
/// enemy's start (Coop_08_light: the pass at (259,247) lies 5 cells from the human's monument and
/// 15 from the elf seat's home, `Rust\target\playtest\pt-free3\FINDINGS.md` F3-2).
fn unguarded_gorge<'a>(brain: &'a Brain, obs: &Observation) -> Option<&'a super::gorges::Gorge> {
    let (_, gorges) = brain.gorges.as_ref()?;
    gorges
        .iter()
        .take(brain.params.defence.towers())
        .filter(|g| on_own_side(g, obs.home, &brain.targets))
        .find(|g| !towers(obs).any(|t| dist(t.cell, g.cell) <= GUARD_RANGE))
}

/// Whether a pass is on the seat's own side: nearer its home than every enemy seat.
fn on_own_side(g: &super::gorges::Gorge, home: Cell, enemy_seats: &[Cell]) -> bool {
    let ours = dist(g.cell, home);
    enemy_seats.iter().all(|e| ours < dist(g.cell, *e))
}

/// The first pass round home that is on the seat's own side (its inner cell): the rally point of
/// a seat that fights at the narrow place (AI-02-27).
pub(crate) fn own_side_pass(brain: &Brain, home: Cell) -> Option<Cell> {
    let (_, gorges) = brain.gorges.as_ref()?;
    gorges
        .iter()
        .take(RALLY_PASSES)
        .find(|g| on_own_side(g, home, &brain.targets))
        .map(|g| g.inner)
}

/// How many passes round home the army may rally at (ours, AI-02-27): the nearest ones. The
/// *tower* count is the defence preset's ([`crate::difficulty::Defence::towers`], AI-02-37).
const RALLY_PASSES: usize = 3;

/// The economy's commands of one step.
pub fn step(brain: &mut Brain, obs: &Observation, dice: &mut Dice, out: &mut Vec<Command>) {
    let Some((monument, mcell, queue)) = home_monument(obs) else {
        return;
    };
    let now = obs.tick;
    // The gorges round the home monument, once (the terrain is open knowledge, AI-02-15).
    if brain.gorges.as_ref().is_none_or(|(c, _)| *c != mcell) {
        let found = super::gorges::find(obs.grid(), mcell);
        let text: Vec<String> = found
            .iter()
            .map(|g| format!("({},{})w{}s{}", g.cell.x, g.cell.y, g.width, g.steps))
            .collect();
        brain.note(now, format!("gorges {}", text.join(" ")));
        brain.gorges = Some((mcell, found));
    }
    // Who has stood idle since when.
    brain
        .idle_since
        .retain(|i, _| obs.workers().any(|w| w.index == *i && waiting(obs, w)));
    for w in obs.workers().filter(|w| waiting(obs, w)) {
        brain.idle_since.entry(w.index).or_insert(now);
    }
    let order = build_order(brain, obs);
    if !brain.notes.iter().any(|(_, n)| n.starts_with("order")) {
        let text: Vec<String> = order
            .iter()
            .map(|s| format!("{}x{}s{}", s.kind, s.count, s.stage))
            .collect();
        brain.note(now, format!("order {}", text.join(" ")));
        let menu: Vec<String> = unit_menu(brain, obs)
            .iter()
            .map(|(u, c, r)| format!("{u}{c:?}{r:?}"))
            .collect();
        brain.note(now, format!("units {}", menu.join(" ")));
        let board: Vec<String> = obs
            .plans
            .iter()
            .map(|k| {
                let req = obs
                    .catalog
                    .as_ref()
                    .and_then(|c| c.buildings.get(k))
                    .map_or(0, |b| b.requires);
                format!(
                    "{k}:t{}r{req}{:?}{}{}",
                    tier(obs, *k),
                    cost_of(obs, *k),
                    obs.roles
                        .work(*k)
                        .map_or(String::new(), |w| format!("{:?}", w.work)),
                    if obs.roles.tower_unit(*k).is_some() {
                        "T"
                    } else {
                        ""
                    }
                )
            })
            .collect();
        brain.note(now, format!("board {}", board.join(" ")));
    }
    // A gatherer of the order whose deposit the seat has not seen sends the avatar looking.
    // The per-race opening check: a good the board asks for without a known deposit in reach
    // sends the avatar (and the scout) looking; one only a monster camp holds is cleared.
    let check = opening_check(brain, obs);
    brain.explore = check
        .iter()
        .any(|(_, need, near)| *need > 0 && near.is_none());
    brain.clear_camp = camp_on_wanted_deposit(brain, obs);
    let last = brain
        .notes
        .iter()
        .rev()
        .find(|(_, n)| n.starts_with("opening"))
        .map(|(t, _)| *t);
    if last.is_none_or(|t| now >= t + 3000) {
        let text: Vec<String> = check
            .iter()
            .map(|(g, need, near)| format!("g{g} need {need} at {near:?}"))
            .collect();
        let seen: Vec<String> = RAW_DEPOSITS
            .iter()
            .map(|d| {
                let all: Vec<&crate::observe::DepositView> = obs
                    .memory
                    .deposits
                    .values()
                    .filter(|v| v.deposit == *d)
                    .collect();
                let near = all.iter().map(|v| dist(v.cell, obs.home)).min();
                format!("{d:?} {} nearest {near:?}", all.len())
            })
            .collect();
        brain.note(
            now,
            format!(
                "opening check: {}; seen {}; explored {}%%; avatar {:?} explore {}",
                text.join(", "),
                seen.join(", "),
                obs.explored_permille() / 10,
                obs.avatar().map(|a| (a.cell.x, a.cell.y, a.job, a.idle)),
                brain.explore
            ),
        );
    }
    if now % 6000 < brain.params.period {
        let count = |r: Resource| {
            obs.memory
                .deposits
                .values()
                .filter(|d| d.resource == Some(r))
                .count()
        };
        brain.note(
            now,
            format!(
                "known deposits tree {} stone {} iron {}, explored {}%%, explore {}",
                count(Resource::Tree),
                count(Resource::Stone),
                count(Resource::Iron),
                obs.explored_permille() / 10,
                brain.explore
            ),
        );
    }
    if now % 3000 < brain.params.period {
        let have: Vec<String> = obs
            .buildings
            .iter()
            .map(|b| {
                if b.complete {
                    format!("{}w{}", b.kind, b.workers)
                } else {
                    format!("{}?{}/{}", b.kind, b.health, b.life_max)
                }
            })
            .collect();
        brain.note(
            now,
            format!(
                "buildings [{}] army {}/{} level {}/{} power {}",
                have.join(" "),
                obs.army_count,
                obs.army_cap,
                obs.army_level,
                obs.army_level_limit,
                obs.power
            ),
        );
    }
    if brain.summary_at.is_none_or(|t| now >= t + 3000) {
        brain.summary_at = Some(now);
        let summary = summary(brain, obs);
        brain.note(now, summary);
    }
    let mut taken: Vec<u16> = Vec::new();

    // ---- builders on unfinished sites ----
    for b in obs.buildings.iter().filter(|b| !b.complete) {
        let present = obs
            .workers()
            .filter(|w| w.building == b.index && !w.idle)
            .count();
        // A site whose progress stood still for a minute gets two other builders (its own may
        // be stuck on the way).
        let entry = brain
            .site_progress
            .entry(b.index)
            .or_insert((b.health, now));
        if entry.0 != b.health {
            *entry = (b.health, now);
        }
        let stalled = now.saturating_sub(entry.1) > 600;
        if stalled {
            entry.1 = now;
            brain.note(
                now,
                format!(
                    "site {} kind {} at ({}, {}) s{} stalled at {}; builders {:?}",
                    b.index,
                    b.kind,
                    b.cell.x,
                    b.cell.y,
                    obs.sector_near(b.cell),
                    b.health,
                    obs.workers()
                        .filter(|w| w.building == b.index)
                        .map(|w| (w.index, w.cell.x, w.cell.y, w.job, obs.sector(w.cell)))
                        .collect::<Vec<_>>()
                ),
            );
        }
        if present >= 2 && !stalled {
            continue;
        }
        let want = if stalled { 2 } else { 2 - present };
        let picked: Vec<&Unit> = spare_workers(obs, b.cell)
            .into_iter()
            .filter(|w| !taken.contains(&w.index))
            .take(want)
            .collect();
        taken.extend(picked.iter().map(|w| w.index));
        // A builder whose long walk found no way goes there in legs the direct search covers
        // (the walk beyond the near radius takes the coarse route, PATH-01-12); the build
        // order follows once it is near.
        let (far, near): (Vec<&Unit>, Vec<&Unit>) = picked
            .into_iter()
            .partition(|w| stuck_builder(obs, w) && dist(w.cell, b.cell) > LEG);
        for w in far {
            out.push(Command::Walk {
                figure: w.index,
                to: toward(w.cell, b.cell, LEG - 2, obs.map_size),
                run: true,
            });
        }
        let workers: Vec<u16> = near.iter().map(|w| w.index).collect();
        if !workers.is_empty() {
            out.push(Command::Build {
                workers,
                building: b.index,
            });
        }
    }

    // ---- the next plan ----
    let building_now = obs.buildings.iter().filter(|b| !b.complete).count();
    // Two sites at a time (r67: the woodcutter and the quarry go up in parallel).
    let concurrent = 2;
    let mut saving: Vec<(u8, u16)> = Vec::new();
    let open: Vec<bool> = (0..=STAGE_TIER3)
        .map(|s| stage_open(brain, obs, &order, s))
        .collect();
    // The first step of the order still to build: its stage open, below its ceiling, not
    // waiting on a site, its requirement standing and every good it costs to be had.
    let next = order
        .iter()
        .find(|s| {
            open.get(usize::from(s.stage)).copied().unwrap_or(false)
                && live_huts(brain, obs, s.kind) < step_ceiling(brain, obs, s)
                && brain.blocked.get(&s.kind).is_none_or(|t| *t <= now)
                && obs.requirement_met(s.kind)
                && obtainable(obs, s.kind)
        })
        .copied();
    if building_now < concurrent {
        if let Some(step) = next {
            if obs.can_afford_building(step.kind) {
                if let Some(cell) = site_for(brain, obs, step.kind, mcell) {
                    brain.siteless_since.remove(&step.kind);
                    let builders: Vec<u16> = spare_workers(obs, cell)
                        .into_iter()
                        .map(|w| w.index)
                        .filter(|i| !taken.contains(i))
                        .take(2)
                        .collect();
                    if !builders.is_empty() {
                        taken.extend(&builders);
                        out.push(Command::Place {
                            kind: step.kind,
                            cell,
                            builders,
                        });
                    }
                } else {
                    if obs
                        .roles
                        .work(step.kind)
                        .is_some_and(|w| matches!(w.work, Work::Gather(_)))
                    {
                        brain.explore = true;
                    }
                    // A known deposit whose ground is not seen enough for a site: the avatar
                    // goes to look at it.
                    brain.visit = obs
                        .roles
                        .deposits(step.kind)
                        .iter()
                        .flat_map(|d| known_deposits(obs, &[*d], obs.home, REMOTE_RANGE))
                        .map(|(_, c)| c)
                        .find(|c| !camp_by(obs, *c));
                    brain.blocked.insert(step.kind, now + 300);
                    brain.siteless_since.entry(step.kind).or_insert(now);
                    let known: Vec<String> = obs
                        .roles
                        .deposits(step.kind)
                        .iter()
                        .flat_map(|d| known_deposits(obs, &[*d], obs.home, REMOTE_RANGE))
                        .take(4)
                        .map(|(_, c)| {
                            format!(
                                "({},{}){}",
                                c.x,
                                c.y,
                                if camp_by(obs, c) { "camp" } else { "" }
                            )
                        })
                        .collect();
                    let why = obs
                        .roles
                        .deposits(step.kind)
                        .iter()
                        .flat_map(|d| known_deposits(obs, &[*d], obs.home, REMOTE_RANGE))
                        .next()
                        .map(|(_, c)| {
                            let (mut sec, mut exp, mut free) = (0, 0, 0);
                            let mut reasons: BTreeMap<&str, u32> = BTreeMap::new();
                            let home = obs.sector_near(obs.home);
                            for &(dx, dy) in sf_game::spells::spiral().iter().take(1369).skip(25) {
                                let x = i32::from(c.x) + i32::from(dx);
                                let y = i32::from(c.y) + i32::from(dy);
                                let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                                    continue;
                                };
                                let cell = Cell::new(x, y);
                                if obs.sector(cell) == home {
                                    sec += 1;
                                    if obs.explored(cell) {
                                        exp += 1;
                                        match obs.site_blocker(step.kind, cell) {
                                            None => free += 1,
                                            Some(r) => *reasons.entry(r).or_insert(0) += 1,
                                        }
                                    }
                                }
                            }
                            format!("sector {sec} explored {exp} free {free} {reasons:?}")
                        })
                        .unwrap_or_default();
                    brain.note(
                        now,
                        format!(
                            "no site for {}; deposits {} {why}",
                            step.kind,
                            known.join(" ")
                        ),
                    );
                }
            } else if brain.params.save_for_plans {
                saving = cost_of(obs, step.kind);
            }
            if now % 3000 < brain.params.period {
                brain.note(
                    now,
                    format!(
                        "next plan {} afford {} cost {:?}",
                        step.kind,
                        obs.can_afford_building(step.kind),
                        cost_of(obs, step.kind)
                    ),
                );
            }
        }
    }

    // ---- workers ----
    let places: u16 = order
        .iter()
        .filter_map(|s| obs.roles.work(s.kind).map(|w| (w, s.count)))
        .filter(|(w, _)| w.work != Work::Other)
        .map(|(w, n)| {
            let per = match w.work {
                Work::Produce(_) | Work::Refine | Work::Breed => 1,
                _ => 3,
            };
            per * u16::from(n)
        })
        .sum();
    // A good the board costs that no hut of the board brings in (the orcs' stone) is the plain
    // workers' work: three more of them, kept out of the huts.
    let plain_goods = [good::WOOD, good::STONE, good::IRON]
        .into_iter()
        .filter(|g| {
            need_of(brain, obs, *g) > 0
                && !obs.plans.iter().any(|k| {
                    tier(obs, *k) <= brain.params.tech
                        && obs
                            .roles
                            .deposits(*k)
                            .iter()
                            .any(|d| deposit_good(*d) == *g)
                })
        })
        .count();
    let keep_plain: usize = if plain_goods > 0 { 3 } else { 0 };
    let target = (places + 3 + keep_plain as u16)
        .min(brain.params.workers + keep_plain as u16)
        .min(obs.worker_cap);
    if obs.worker_count < target
        && queue < QUEUE_AHEAD
        && u64::from(obs.power) >= u64::from(WORKER_POWER) * (queue as u64 + 1)
    {
        out.push(Command::QueueWorker { monument });
    }

    // ---- stranded workers ----
    // A worker sent to a far work place whose walk found no way stands idle, still bound to
    // it: it walks there in legs and is employed again once near.
    for w in obs.workers().filter(|w| w.idle && w.building != 0) {
        if taken.contains(&w.index) {
            continue;
        }
        let Some(b) = obs
            .buildings
            .iter()
            .find(|b| b.index == w.building && b.complete)
        else {
            continue;
        };
        if spent_hut(brain, obs, b) {
            continue;
        }
        taken.push(w.index);
        if dist(w.cell, b.cell) > LEG {
            out.push(Command::Walk {
                figure: w.index,
                to: toward(w.cell, b.cell, LEG - 2, obs.map_size),
                run: true,
            });
        } else if matches!(brain.last.get(&w.index), Some((Command::Walk { .. }, _))) {
            out.push(Command::Employ {
                worker: w.index,
                building: b.index,
            });
        }
    }

    // ---- employment ----
    let mut idle: Vec<&Unit> = obs
        .workers()
        .filter(|w| {
            // (a spent hut's workers are free even while they search on: r67)
            ((w.idle && (w.building == 0 || stuck_builder(obs, w)))
                || (waiting(obs, w)
                    && w.building != 0
                    && obs
                        .buildings
                        .iter()
                        .any(|b| b.index == w.building && spent_hut(brain, obs, b))))
                && !taken.contains(&w.index)
        })
        .collect();
    idle.sort_by_key(|w| w.index);
    let menu = unit_menu(brain, obs);
    let needed_categories: Vec<u8> = menu
        .iter()
        .flat_map(|(_, c, _)| {
            c.iter()
                .filter_map(|(g, _)| obs.roles.producer_category(*g))
        })
        .collect();
    // (five to a hut only for a seat with the workers for it: a Medium seat at the third tier
    // kept no plain gatherer and starved of the goods no hut of it brought in, r67)
    let gather_cap = if brain.params.tech >= 3 && brain.params.workers >= 22 {
        5
    } else {
        3
    };
    // The huts of the goods the seat lacks are staffed first and in full; a hut whose good
    // piles up unused keeps one worker.
    let mut staffed: Vec<(i64, &Structure)> = obs
        .buildings
        .iter()
        .filter(|b| b.complete)
        .map(|b| (hut_good(obs, b).map_or(0, |g| need_of(brain, obs, g)), b))
        .collect();
    staffed.sort_by_key(|(n, b)| (std::cmp::Reverse(*n), b.index));
    for (need, b) in staffed {
        let Some(w) = obs.roles.work(b.kind) else {
            continue;
        };
        if spent_hut(brain, obs, b) {
            continue;
        }
        let piled = hut_good(obs, b).is_some_and(|g| {
            need == 0 && obs.stock.get(usize::from(g)).copied().unwrap_or(0) > 600
        });
        let want = match w.work {
            Work::Produce(c) => u8::from(needed_categories.contains(&c)),
            Work::Gather(_) | Work::Shrine if piled => 1,
            Work::Gather(_) | Work::Shrine | Work::Plant => gather_cap,
            Work::Hunt | Work::Farm | Work::Berries | Work::Corpses | Work::Breed => 2,
            Work::Refine => u8::from(obs.roles.is_food_store(b.kind)),
            _ => 0,
        }
        .min(b.max_workers);
        if b.workers >= want {
            continue;
        }
        let pick = (idle.len() > keep_plain).then_some(0);
        let worker = match pick {
            Some(p) => Some(idle.remove(p).index),
            // A producer, or the hut of a good the seat lacks, takes a plain gatherer (or one
            // of a full hut) when nobody is idle.
            None if matches!(w.work, Work::Produce(_)) || (need > 0 && keep_plain == 0) => {
                spare_workers(obs, b.cell)
                    .into_iter()
                    .map(|u| u.index)
                    .find(|i| !taken.contains(i))
            }
            None => None,
        };
        if let Some(worker) = worker {
            taken.push(worker);
            out.push(Command::Employ {
                worker,
                building: b.index,
            });
        }
    }

    // ---- plain gathering for the rest ----
    // The plain gatherers are shared out over wood, stone and ore by what the order lacks (r67:
    // the owner's "wood until the woodcutter, in parallel stone until the quarry").
    let short = shortfalls(obs, &order, next, &saving, &menu);
    let plain: Vec<&Unit> = obs
        .workers()
        .filter(|w| w.building == 0 && w.gathering && !taken.contains(&w.index))
        .collect();
    let mut on = [0usize; 3];
    for w in &plain {
        if let Some(r) = w.gathers {
            if let Some(n) = on.get_mut(resource_index(r)) {
                *n += 1;
            }
        }
    }
    let fallback = least_held(obs);
    // The deposits the seat's workers hold; each order below adds its own. A plain gatherer
    // carries to the home monument, so it takes the free deposit nearest that (r68: the nearest
    // to the worker drifted the gatherers outwards, one far tree after another).
    let mut bound: BTreeSet<u16> = obs
        .workers()
        .map(|w| w.deposit)
        .filter(|d| *d != 0)
        .collect();
    for w in idle {
        let pick = (0..3usize)
            .filter(|i| short.get(*i).copied().unwrap_or(0) > 0)
            .filter(|i| nearest_free_deposit(obs, resource_by_index(*i), mcell, &bound).is_some())
            .max_by_key(|i| {
                let s = short.get(*i).copied().unwrap_or(0);
                let n = on.get(*i).copied().unwrap_or(0) as i64;
                (s * 1000 / (n + 1), std::cmp::Reverse(*i))
            });
        let mut resource = pick.map_or(fallback, resource_by_index);
        // Spread the idle gatherers a little (the style's dice).
        if pick.is_none() && dice.chance(250) {
            resource = resource_by_index(usize::try_from(dice.below(3)).unwrap_or(0));
        }
        let found = nearest_free_deposit(obs, resource, mcell, &bound)
            .or_else(|| nearest_free_deposit(obs, Resource::Tree, mcell, &bound));
        if let Some((object, _)) = found {
            if let Some(n) = on.get_mut(resource_index(resource)) {
                *n += 1;
            }
            bound.insert(object);
            out.push(Command::Gather {
                worker: w.index,
                object,
            });
        }
    }
    // The plain gatherers follow the need: a good whose share of them is short of its share of
    // the need by more than one takes up to three from the good with the most to spare (a
    // player re-clicks them on the deposit).
    let total_short: i64 = short.iter().sum();
    if total_short > 0 && plain.len() >= 2 {
        let wanted = |i: usize| -> i64 {
            short.get(i).copied().unwrap_or(0) * plain.len() as i64 / total_short
        };
        let lacking = (0..3usize)
            .filter(|i| nearest_deposit(obs, resource_by_index(*i), obs.home).is_some())
            .max_by_key(|i| {
                (
                    wanted(*i) - on.get(*i).copied().unwrap_or(0) as i64,
                    std::cmp::Reverse(*i),
                )
            });
        if let Some(to) = lacking {
            let gap = wanted(to) - on.get(to).copied().unwrap_or(0) as i64;
            if gap >= 2 {
                let spare = (0..3usize)
                    .filter(|i| *i != to)
                    .max_by_key(|i| (on.get(*i).copied().unwrap_or(0) as i64 - wanted(*i), *i));
                if let Some(from) = spare {
                    let mut switch: Vec<&&Unit> = plain
                        .iter()
                        .filter(|w| w.gathers.map(resource_index) == Some(from))
                        .collect();
                    switch.sort_by_key(|w| w.index);
                    let room = on.get(from).copied().unwrap_or(0) as i64 - wanted(from);
                    let n = usize::try_from(gap.min(room).clamp(0, 3)).unwrap_or(0);
                    for w in switch.into_iter().take(n) {
                        if let Some((object, _)) =
                            nearest_free_deposit(obs, resource_by_index(to), mcell, &bound)
                        {
                            bound.insert(object);
                            out.push(Command::Gather {
                                worker: w.index,
                                object,
                            });
                        }
                    }
                }
            }
        }
    }

    // ---- units ----
    let reserve = |g: u8, n: u16| -> bool {
        // Paying `n` of `g` leaves what the next plan needs (when the seat saves for it).
        let held = obs.stock.get(usize::from(g)).copied().unwrap_or(0);
        let kept = saving
            .iter()
            .filter(|(sg, _)| *sg == g)
            .map(|(_, sn)| u32::from(*sn))
            .sum::<u32>();
        held >= u32::from(n) + kept
    };
    let army_small = obs.walking_soldiers().count() < 3;
    // The army the seat fields: the difficulty's share of the cap (AI-02-05, ours), but never
    // below the pool the free game's script needs before its raid arm can start (`MinimalHomePointCrew`
    // 5 + `ScoutGroupSize` 2 = 7, AI-02-26) nor below the figure count its own first attack asks
    // for (its style's `first_attack`, AI-02-05): a seat that fields fewer than its own attack
    // waits for would never attack either. At 40 % of the starting cap of 10 an Easy seat stopped
    // at four soldiers - it never formed the pool of seven, so its raid arm could not run and the
    // seat never attacked at all (live pt-free6: four idle rangers from t~4000 to t18100 with
    // 1870 wood in stock). A difficulty's temperament may make a seat attack later and with fewer
    // figures; it may not keep the seat below what that attack itself needs.
    let style_first = brain.style.as_ref().map_or(0, |s| s.first_attack);
    let fielded = ((f32::from(obs.army_cap) * brain.params.army_share).ceil() as u16)
        .max(u16::try_from(brain.params.first_pool()).unwrap_or(7))
        .max(style_first)
        .min(obs.army_cap);
    if obs.army_count < fielded.max(3) && queue < QUEUE_AHEAD.min(MAX_QUEUE) {
        let complete = |k: u8| obs.has_complete(k);
        let staffed = |c: u8| obs.producers.get(usize::from(c)).is_some_and(|n| *n > 0);
        let candidates: Vec<&MenuUnit> = menu
            .iter()
            .filter(|(_, cost, reqs)| {
                reqs.iter().all(|k| complete(*k))
                    && cost.iter().all(|(g, n)| {
                        obs.roles.producer_category(*g).is_none_or(staffed)
                            && if army_small {
                                obs.stock.get(usize::from(*g)).copied().unwrap_or(0)
                                    >= u32::from(*n)
                            } else {
                                reserve(*g, *n)
                            }
                    })
            })
            .collect();
        // The best affordable unit, sometimes the second (a mixed army).
        let pick = if candidates.len() > 1 && dice.chance(350) {
            candidates.get(1)
        } else {
            candidates.first()
        };
        if let Some((unit, _, _)) = pick {
            out.push(Command::QueueUnit {
                monument,
                unit: *unit,
            });
        }
    }

    // ---- the army level ----
    if obs.army_count + 1 >= obs.army_cap && obs.army_level < obs.army_level_limit {
        let next = obs.army_level + 1;
        if let Some(cost) = ARMY_LEVEL_FOOD.get(usize::from(next)) {
            if obs.stock.get(usize::from(good::FOOD)).copied().unwrap_or(0) >= u32::from(*cost) {
                out.push(Command::BuyArmyLevel { level: next });
            }
        }
    }
    let _ = Role::Worker;
}

/// What the order lacks of wood, stone and ore (0, 1, 2): the goods saved for, the next step,
/// every step of the first stage still to build (the woodcutter and the quarry are paid for in
/// parallel), and the first unit of the menu.
fn shortfalls(
    obs: &Observation,
    order: &[Step],
    next: Option<Step>,
    saving: &[(u8, u16)],
    menu: &[MenuUnit],
) -> [i64; 3] {
    let mut want = [0i64; 3];
    let mut add = |costs: &[(u8, u16)]| {
        for (g, n) in costs {
            let idx = match *g {
                good::WOOD | good::LOG => 0,
                good::STONE => 1,
                good::IRON | good::MOONSILVER => 2,
                _ => continue,
            };
            if let Some(s) = want.get_mut(idx) {
                *s += i64::from(*n);
            }
        }
    };
    add(saving);
    if let Some(s) = next {
        add(&cost_of(obs, s.kind));
    }
    for s in order.iter().filter(|s| s.stage == 1) {
        if Some(*s) != next && !obs.buildings.iter().any(|b| b.kind == s.kind) {
            add(&cost_of(obs, s.kind));
        }
    }
    if let Some((_, c, _)) = menu.first() {
        add(c);
    }
    let held = |i: usize| -> i64 {
        let goods: &[u8] = match i {
            0 => &[good::WOOD],
            1 => &[good::STONE],
            _ => &[good::IRON],
        };
        goods
            .iter()
            .map(|g| i64::from(obs.stock.get(usize::from(*g)).copied().unwrap_or(0)))
            .sum()
    };
    let mut short = [0i64; 3];
    for (i, s) in short.iter_mut().enumerate() {
        *s = (want.get(i).copied().unwrap_or(0) - held(i)).max(0);
    }
    short
}

/// The good the seat holds least of (when nothing is short).
fn least_held(obs: &Observation) -> Resource {
    let held = [good::WOOD, good::STONE, good::IRON]
        .map(|g| obs.stock.get(usize::from(g)).copied().unwrap_or(0));
    let low = held
        .iter()
        .enumerate()
        .min_by_key(|(i, n)| (**n, *i))
        .map_or(0, |(i, _)| i);
    resource_by_index(low)
}

/// Wood, stone, iron as 0, 1, 2.
fn resource_index(r: Resource) -> usize {
    match r {
        Resource::Tree => 0,
        Resource::Stone => 1,
        Resource::Iron => 2,
    }
}

/// Wood, stone, iron by 0, 1, 2 (iron beyond).
fn resource_by_index(i: usize) -> Resource {
    match i {
        0 => Resource::Tree,
        1 => Resource::Stone,
        _ => Resource::Iron,
    }
}

/// Where a plan goes: a gatherer by the nearest known deposit of its good, a hunting lodge by
/// prey, a tower in front of the base, anything else around the monument.
fn site_for(brain: &Brain, obs: &Observation, kind: u8, monument: Cell) -> Option<Cell> {
    let work = obs.roles.work(kind).map(|w| w.work);
    match work {
        Some(Work::Gather(_) | Work::Shrine | Work::Berries) => {
            // The first of the ranked deposits (a deposit apart from the others, 8 cells or
            // more) with a free site by it.
            let mut tried: Vec<Cell> = Vec::new();
            hut_deposits(brain, obs, kind)
                .into_iter()
                .filter(|(_, c)| {
                    let fresh = tried.iter().all(|t| dist(*t, *c) >= 8);
                    if fresh {
                        tried.push(*c);
                    }
                    fresh
                })
                .take(6)
                .find_map(|(_, deposit)| {
                    find_site(brain, obs, kind, deposit, (2, 9), deposit)
                        .or_else(|| find_site(brain, obs, kind, deposit, (10, 14), deposit))
                })
        }
        Some(Work::Fish) => super::fishing::fish_shores(obs)
            .into_iter()
            .take(4)
            .find_map(|(fish, shore)| {
                find_site(brain, obs, kind, shore, (2, 12), shore)
                    .filter(|site| super::fishing::reaches(*site, fish))
            }),
        Some(Work::Hunt) => {
            let prey = obs
                .others
                .iter()
                .filter(|u| u.owner == 0)
                .filter(|u| {
                    obs.catalog
                        .as_ref()
                        .is_some_and(|c| c.prey_races.contains(&u.race))
                })
                .map(|u| u.cell)
                .filter(|c| dist(*c, monument) <= 40)
                .min_by_key(|c| dist(*c, monument));
            let at = prey.map_or(monument, |p| toward(monument, p, 12, obs.map_size));
            // (the plain buildings' window when none fits near: r68, the trolls' lodge)
            find_site(brain, obs, kind, at, (2, 12), monument)
                .or_else(|| find_site(brain, obs, kind, monument, (4, 26), monument))
        }
        _ if obs.roles.tower_unit(kind).is_some() => {
            // A gorge round home without a tower of the seat's yet: the tower goes on its home
            // side, never into its throat (r67, AI-02-15).
            if let Some(g) = unguarded_gorge(brain, obs) {
                let throat = &g.throat;
                if let Some(site) =
                    find_site_where(brain, obs, kind, g.inner, (0, 7), g.inner, |c| {
                        throat.iter().all(|t| dist(*t, c) > 3)
                    })
                {
                    return Some(site);
                }
            }
            // No pass of the seat's own (or no room by it): a tower in front of its own base,
            // never toward the enemy's start (AI-02-27).
            find_site(brain, obs, kind, monument, (2, 12), monument)
        }
        _ => find_site(brain, obs, kind, monument, (4, 26), monument),
    }
}

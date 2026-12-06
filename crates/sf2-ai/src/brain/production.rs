// SPDX-License-Identifier: GPL-3.0-or-later
//! Training: the worker floor and the worker roll, the roster pick, and the gates an order
//! passes (`SF2-AI-WORKERS`, `SF2-AI-TRAIN`).

use std::collections::{BTreeMap, BTreeSet};

use sf2_game::goods::is_titan;
use sf2_game::{Command, EntityId, Rng};

use super::tech::{needs_met, TechBook};
use super::{BrainState, Facts, GameMode, FLAG_AIRBORNE_SEEN, FLAG_ARMY, FLAG_WORKER_THREATENED};

/// The most workers a player fields (`src: 0x007E5BA0 [decomp]`, `SF2-RTS-POP`).
pub const WORKER_CAP: u32 = 60;

/// The most entries a building's queue holds (`src: 0x00838F70 [decomp]`).
pub const QUEUE_FULL: usize = 10;

/// The workers the clan insists on (`SF2-AI-WORKERS`, `src: 0x00A73150 [decomp]`): an even
/// number, at least `max(4, 2 * goods kinds on the map)`.
#[must_use]
pub fn worker_floor_met(workers: u32, goods_kinds: u32) -> bool {
    workers.is_multiple_of(2) && workers >= (2 * goods_kinds).max(4)
}

/// How much the clan wants another worker beyond the floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerWant {
    /// No more.
    None,
    /// Rolled with the lower chance.
    Normal,
    /// Rolled with the higher chance.
    Urgent,
}

/// The worker want (`src: 0x00A734C0 [decomp]`): `spots` is the wanted gathering places, `halls`
/// the delivering buildings, `cap` the player's worker cap.
#[must_use]
pub fn worker_want(workers: u32, spots: u32, halls: u32, cap: u32) -> WorkerWant {
    let wanted = spots.min(halls.saturating_mul(4));
    let mut stretch = (wanted.saturating_mul(4) / 3).min(cap);
    stretch += stretch % 2;
    let even = wanted + wanted % 2;
    let urgent_below = even.min(16);
    if workers < urgent_below {
        WorkerWant::Urgent
    } else if workers >= stretch && workers >= even {
        WorkerWant::None
    } else {
        WorkerWant::Normal
    }
}

/// The roll's two percentages `(urgent, normal)` (`src: 0x00A74380 [decomp]`).
#[must_use]
pub fn worker_chances(
    mode: GameMode,
    trainable: usize,
    population_used: u32,
    threatened_worker: bool,
) -> (u16, u16) {
    let mut urgent = 50;
    let mut normal = 20;
    if trainable > 1 && population_used < 10 {
        urgent = 40;
    }
    if mode == GameMode::Campaign {
        urgent -= 5;
        normal = 15;
    }
    if threatened_worker {
        urgent = 10;
        normal = 0;
    }
    (urgent, normal)
}

/// A unit order the clan holds until the building can take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitOrder {
    /// The unit.
    pub unit: u32,
    /// The producing building.
    pub building: EntityId,
}

/// One unit the clan can train, and the building that would train it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trainable {
    /// The unit.
    pub unit: u32,
    /// The building.
    pub building: EntityId,
}

/// What the clan's finished buildings can train (`src: 0x00A52300 [decomp]`): every unit a
/// building row lists whose requirements are met, with the building that has the shortest queue.
#[must_use]
pub fn trainable(book: &TechBook, facts: &Facts) -> BTreeMap<u32, Trainable> {
    let mut out: BTreeMap<u32, (usize, Trainable)> = BTreeMap::new();
    for building in facts.finished() {
        let Some(def) = book.buildings.get(&building.kind) else {
            continue;
        };
        let queue = facts.queue(building.id);
        for unit in &def.trains {
            let Some(row) = book.units.get(unit) else {
                continue;
            };
            if !needs_met(&row.needs, &facts.finished_kinds, &facts.upgrades) {
                continue;
            }
            let entry = Trainable {
                unit: *unit,
                building: building.id,
            };
            match out.get(unit) {
                Some((best, _)) if *best <= queue => {}
                _ => {
                    out.insert(*unit, (queue, entry));
                }
            }
        }
    }
    out.into_iter().map(|(unit, (_, t))| (unit, t)).collect()
}

/// The inputs of one roster pick.
#[derive(Debug)]
pub struct Pick<'a> {
    /// The rows and rosters.
    pub book: &'a TechBook,
    /// What the clan holds.
    pub facts: &'a Facts,
    /// Goods the construction side has set aside.
    pub reserved: &'a BTreeMap<u8, i64>,
    /// What can be trained.
    pub trainable: &'a BTreeMap<u32, Trainable>,
    /// Clan flag 7.
    pub airborne_seen: bool,
}

/// The roster pick (`SF2-AI-TRAIN`, `src: 0x00A74380 [decomp]`): the trainable unit whose share
/// of the roster is furthest above its share of the army; titans win when affordable.
#[must_use]
pub fn roster_pick(pick: &Pick<'_>) -> Option<Trainable> {
    let facts = pick.facts;
    let roster = facts.race.and_then(|race| pick.book.roster(race.faction))?;
    let total_weight: u32 = roster.units.iter().map(|u| u32::from(u.weight)).sum();
    let total_units: u32 = roster
        .units
        .iter()
        .map(|u| facts.count(u32::from(u.id)))
        .sum();
    let available = |kind: u8| facts.stock(kind) - pick.reserved.get(&kind).copied().unwrap_or(0);
    let titan_taken = facts.titan_present();
    let mut best: Option<(f32, Trainable)> = None;
    for candidate in pick.trainable.values() {
        let unit = candidate.unit;
        if sf2_data::ai::is_worker(u16::try_from(unit).unwrap_or(0)) {
            continue;
        }
        let titan = is_titan(unit);
        if titan && titan_taken {
            continue;
        }
        let Some(row) = pick.book.units.get(&unit) else {
            continue;
        };
        // The population gate (`0x008370A0`) and the goods gate (`0x00A74380`: a kind the clan
        // has none of left drops the unit).
        if facts.population.used + facts.population.queued + u32::from(row.pop)
            > facts.population.limit
            || row.costs.iter().any(|(kind, _)| available(*kind) <= 0)
        {
            continue;
        }
        if facts.queue(candidate.building) >= QUEUE_FULL {
            continue;
        }
        let weight = roster
            .units
            .iter()
            .find(|u| u32::from(u.id) == unit)
            .map_or(1, |u| u32::from(u.weight));
        let mut score = if total_units == 0 || total_weight == 0 {
            0.0
        } else {
            as_f32(weight) / as_f32(total_weight) * 100.0
                - as_f32(facts.count(unit)) * 100.0 / as_f32(total_units)
        };
        let airborne = pick.book.airborne.contains(&unit);
        let ranged = pick.book.ranged.contains(&unit);
        if airborne && !ranged && !pick.airborne_seen {
            continue;
        }
        if pick.airborne_seen && (airborne || ranged) {
            score *= 0.75;
        }
        if titan {
            let covered = sf2_game::goods::totals(&row.costs)
                .iter()
                .all(|(kind, amount)| available(*kind) >= *amount);
            score = if covered { 1e6 } else { 0.0 };
        }
        if best.is_none_or(|(top, _)| score > top) {
            best = Some((score, *candidate));
        }
    }
    best.map(|(_, t)| t)
}

fn as_f32(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

/// The order to train a worker, when the headquarters can take it and the cap allows it
/// (`src: 0x00A73650 [decomp]`).
fn worker_order(book: &TechBook, facts: &Facts) -> Option<UnitOrder> {
    let race = facts.race?;
    let pop = book.units.get(&race.worker).map_or(1, |u| u32::from(u.pop));
    if facts.population.workers + facts.population.queued_workers + pop > WORKER_CAP {
        return None;
    }
    let hall = facts.finished().find(|b| b.kind == race.headquarters)?;
    Some(UnitOrder {
        unit: race.worker,
        building: hall.id,
    })
}

/// The unit side of one construction decision: pick an order when none is held, then try it.
pub(super) fn step(
    book: &TechBook,
    mode: GameMode,
    state: &mut BrainState,
    facts: &Facts,
    reserved: &BTreeMap<u8, i64>,
    rng: &mut Rng,
) -> Vec<Command> {
    let Some(race) = facts.race else {
        return Vec::new();
    };
    let can = trainable(book, facts);
    let workers = facts.population.workers + facts.population.queued_workers;
    let kinds: BTreeSet<u8> = facts
        .deposits
        .iter()
        .filter(|d| d.remaining > 0 && matches!(d.goods, 1 | 4 | 5))
        .map(|d| d.goods)
        .collect();
    let kinds = u32::try_from(kinds.len()).unwrap_or(0);
    if !worker_floor_met(workers, kinds) {
        // The floor replaces whatever order was held.
        state.unit_order = worker_order(book, facts);
    } else if state.unit_order.is_none() {
        let halls = facts
            .finished()
            .filter(|b| {
                b.kind == race.headquarters || race.goods.iter().any(|(_, g)| *g == Some(b.kind))
            })
            .count();
        let halls = u32::try_from(halls).unwrap_or(0);
        let want = worker_want(workers, 4 * kinds, halls, WORKER_CAP);
        let (urgent, normal) = worker_chances(
            mode,
            can.len(),
            facts.population.used,
            state.flag(FLAG_WORKER_THREATENED) != 0,
        );
        let roll = rng.draw(100);
        let chance = match want {
            WorkerWant::Urgent => urgent,
            WorkerWant::Normal => normal,
            WorkerWant::None => 0,
        };
        if roll < chance {
            state.unit_order = worker_order(book, facts);
        } else if let Some(choice) = roster_pick(&Pick {
            book,
            facts,
            reserved,
            trainable: &can,
            airborne_seen: state.flag(FLAG_AIRBORNE_SEEN) != 0,
        }) {
            // Titans are ordered always, the others only while the clan builds an army.
            if is_titan(choice.unit) || state.flag(FLAG_ARMY) != 0 {
                state.unit_order = Some(UnitOrder {
                    unit: choice.unit,
                    building: choice.building,
                });
            }
        }
    }
    issue(book, state, facts, reserved)
}

/// Try the held order: drop it when its building is gone or its requirement broke, keep it while
/// the queue, the population or the goods refuse, else train.
fn issue(
    book: &TechBook,
    state: &mut BrainState,
    facts: &Facts,
    reserved: &BTreeMap<u8, i64>,
) -> Vec<Command> {
    let Some(order) = state.unit_order else {
        return Vec::new();
    };
    let Some(row) = book.units.get(&order.unit) else {
        state.unit_order = None;
        return Vec::new();
    };
    let worker = sf2_data::ai::is_worker(u16::try_from(order.unit).unwrap_or(0));
    if !facts.finished().any(|b| b.id == order.building)
        || (!worker && !needs_met(&row.needs, &facts.finished_kinds, &facts.upgrades))
    {
        state.unit_order = None;
        return Vec::new();
    }
    let affordable = sf2_game::goods::totals(&row.costs)
        .iter()
        .all(|(kind, amount)| {
            facts.stock(*kind) - reserved.get(kind).copied().unwrap_or(0) >= *amount
        });
    let room = worker
        || facts.population.used + facts.population.queued + u32::from(row.pop)
            <= facts.population.limit;
    if facts.queue(order.building) >= QUEUE_FULL || !affordable || !room {
        return Vec::new();
    }
    state.unit_order = None;
    state.stats.trained_orders += 1;
    vec![Command::Train {
        building: order.building,
        unit: order.unit,
    }]
}

// The save format's encoding (`SF2-SAVE-AI`).
sf2_game::codec::codec_struct!(UnitOrder { unit, building });

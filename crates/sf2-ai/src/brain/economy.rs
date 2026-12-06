// SPDX-License-Identifier: GPL-3.0-or-later
//! The resource side of the construction decision and the clan's workers (`SF2-AI-RESOURCE`,
//! `SF2-AI-HANDS`): the house when the population limit runs out, a building per goods kind on
//! the map, and who builds and who gathers.

use std::collections::BTreeMap;

use sf2_game::{Command, EntityId};

use super::tech::{needs_met, TechBook};
use super::{distance, BrainState, Facts, GameMode, Plan};

/// A house is asked for while `used + queued` is above this share of the limit
/// (`src: 0x00A65AF0 [decomp]`).
pub const HOUSE_PRESSURE: f32 = 0.6;

/// The limit above which no more houses are asked for (`src: 0x00A65AF0 [decomp]`).
pub const HOUSE_LIMIT_STOP: u32 = 100;

/// Ticks an unbound build job is kept before the worker is free again (stand-in).
const BIND_TICKS: u64 = 300;

/// Ticks a gathering worker may stand still before it is sent again (stand-in).
const STUCK_TICKS: u64 = 300;

/// Ticks a site may gain no work before its builder gives up on it (stand-in).
const SITE_STUCK_TICKS: u64 = 600;

/// The houses a clan keeps at most (`src: 0x00A65AF0 [decomp]`): five, six in co-op and
/// skirmish.
#[must_use]
pub fn house_cap(mode: GameMode) -> usize {
    if mode == GameMode::Campaign {
        5
    } else {
        6
    }
}

/// Is a house wanted by population pressure?
#[must_use]
pub fn house_pressure(used: u32, queued: u32, limit: u32) -> bool {
    if limit == 0 {
        return true;
    }
    let share = f64::from(used + queued) / f64::from(limit);
    share > f64::from(HOUSE_PRESSURE) && limit < HOUSE_LIMIT_STOP
}

/// The resource proposal (`SF2-AI-RESOURCE`): the house first, then the first goods kind with
/// deposits that has no building.
pub(super) fn proposal(
    book: &TechBook,
    mode: GameMode,
    state: &BrainState,
    facts: &Facts,
) -> Option<Plan> {
    let race = facts.race?;
    let ready = |id: u16| {
        !state.is_blocked(id, facts.now)
            && book
                .buildings
                .get(&id)
                .is_some_and(|d| needs_met(&d.needs, &facts.finished_kinds, &facts.upgrades))
    };
    let pop = facts.population;
    if house_pressure(pop.used, pop.queued, pop.limit)
        && facts.present(race.house) < house_cap(mode)
        && !facts.unfinished(race.house)
        && ready(race.house)
    {
        return Some(Plan::Building(race.house));
    }
    for kind in [1u8, 4, 5] {
        if !facts
            .deposits
            .iter()
            .any(|d| d.goods == kind && d.remaining > 0)
        {
            continue;
        }
        let Some(building) = race.goods_building(kind) else {
            continue;
        };
        if facts.present(building) == 0 && ready(building) {
            return Some(Plan::Building(building));
        }
    }
    None
}

/// What a worker is doing for the clan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Job {
    /// Gathers from a deposit.
    Gather {
        /// The deposit.
        deposit: usize,
        /// Where the worker was last seen.
        seen: [f32; 2],
        /// Since when it has not moved.
        still_since: u64,
    },
    /// Builds a building of `kind`, once the site is seen.
    Build {
        /// The building row id.
        kind: u16,
        /// The site.
        site: Option<EntityId>,
        /// When the job started or the site last gained work.
        since: u64,
        /// The work the site had then.
        progress: u32,
    },
}

/// Drop the jobs that ended and bind new sites to their builders.
pub(super) fn update(state: &mut BrainState, facts: &Facts) {
    let now = facts.now;
    state.jobs.retain(|id, _| facts.workers.contains_key(id));
    let mut bound: Vec<EntityId> = state
        .jobs
        .values()
        .filter_map(|job| match job {
            Job::Build { site, .. } => *site,
            Job::Gather { .. } => None,
        })
        .collect();
    state.abandoned.retain(|_, until| now < *until);
    let mut drop = Vec::new();
    let mut given_up = Vec::new();
    for (worker, job) in &mut state.jobs {
        match job {
            Job::Build {
                kind,
                site,
                since,
                progress,
            } => {
                if site.is_none() {
                    *site = facts
                        .buildings
                        .iter()
                        .find(|b| !b.complete && b.kind == *kind && !bound.contains(&b.id))
                        .map(|b| b.id);
                    if let Some(found) = *site {
                        bound.push(found);
                    }
                }
                match site {
                    Some(site) => match facts.buildings.iter().find(|b| b.id == *site) {
                        Some(b) if !b.complete => {
                            if b.progress > *progress {
                                *progress = b.progress;
                                *since = now;
                            } else if now.saturating_sub(*since) > SITE_STUCK_TICKS {
                                given_up.push(*site);
                                drop.push(*worker);
                            }
                        }
                        _ => drop.push(*worker),
                    },
                    None => {
                        if now.saturating_sub(*since) > BIND_TICKS {
                            drop.push(*worker);
                        }
                    }
                }
            }
            Job::Gather {
                deposit,
                seen,
                still_since,
            } => {
                let Some(at) = facts.workers.get(worker) else {
                    continue;
                };
                if distance(*at, *seen) > 0.1 {
                    *seen = *at;
                    *still_since = now;
                }
                if facts
                    .deposits
                    .get(*deposit)
                    .is_none_or(|d| d.remaining == 0)
                    || now.saturating_sub(*still_since) > STUCK_TICKS
                {
                    drop.push(*worker);
                }
            }
        }
    }
    for worker in drop {
        state.jobs.remove(&worker);
    }
    for site in given_up {
        state.abandoned.insert(site.0, now + super::RETRY_TICKS);
    }
}

/// The worker to send to build at `at`: an idle one first, else a gatherer, the nearest of each.
pub(super) fn builder(state: &BrainState, facts: &Facts, at: [f32; 2]) -> Option<EntityId> {
    facts
        .workers
        .iter()
        .filter(|(id, _)| !matches!(state.jobs.get(id), Some(Job::Build { .. })))
        .min_by(|(a, pa), (b, pb)| {
            let busy = |id: &u32| u8::from(state.jobs.contains_key(id));
            busy(a)
                .cmp(&busy(b))
                .then(distance(**pa, at).total_cmp(&distance(**pb, at)))
        })
        .map(|(id, _)| EntityId(*id))
}

/// Put every unbuilt site on a builder and every idle worker on a deposit.
pub(super) fn hands(state: &mut BrainState, facts: &Facts) -> Vec<Command> {
    let mut commands = Vec::new();
    let pending: Vec<(EntityId, u16, [f32; 2])> = facts
        .buildings
        .iter()
        .filter(|b| !b.complete)
        .map(|b| (b.id, b.kind, b.at))
        .collect();
    for (site, kind, at) in pending {
        if state.abandoned.contains_key(&site.0) {
            continue;
        }
        let taken = state.jobs.values().any(|job| match job {
            Job::Build {
                site: bound,
                kind: k,
                ..
            } => *bound == Some(site) || (bound.is_none() && *k == kind),
            Job::Gather { .. } => false,
        });
        if taken {
            continue;
        }
        if let Some(worker) = builder(state, facts, at) {
            state.jobs.insert(
                worker.0,
                Job::Build {
                    kind,
                    site: Some(site),
                    since: facts.now,
                    progress: 0,
                },
            );
            commands.push(Command::Build { worker, site });
        }
    }
    let idle: Vec<(u32, [f32; 2])> = facts
        .workers
        .iter()
        .filter(|(id, _)| !state.jobs.contains_key(id))
        .map(|(id, at)| (*id, *at))
        .collect();
    for (worker, at) in idle {
        let Some(deposit) = choose_deposit(state, facts) else {
            break;
        };
        state.jobs.insert(
            worker,
            Job::Gather {
                deposit,
                seen: at,
                still_since: facts.now,
            },
        );
        commands.push(Command::Gather {
            worker: EntityId(worker),
            deposit,
        });
    }
    commands
}

/// The deposit for the next idle worker (stand-in): the goods kind with the fewest gatherers
/// (the smaller stock on a tie), then the deposit of it nearest home with the fewest gatherers.
fn choose_deposit(state: &BrainState, facts: &Facts) -> Option<usize> {
    let mut gatherers: BTreeMap<usize, usize> = BTreeMap::new();
    for job in state.jobs.values() {
        if let Job::Gather { deposit, .. } = job {
            *gatherers.entry(*deposit).or_default() += 1;
        }
    }
    let usable = |i: &usize| {
        facts
            .deposits
            .get(*i)
            .is_some_and(|d| d.remaining > 0 && matches!(d.goods, 1 | 4 | 5))
    };
    let of_kind = |kind: u8| -> usize {
        gatherers
            .iter()
            .filter(|(i, _)| facts.deposits.get(**i).is_some_and(|d| d.goods == kind))
            .map(|(_, n)| *n)
            .sum()
    };
    let kind = (0..facts.deposits.len())
        .filter(usable)
        .filter_map(|i| facts.deposits.get(i).map(|d| d.goods))
        .min_by_key(|kind| (of_kind(*kind), facts.stock(*kind), *kind))?;
    (0..facts.deposits.len())
        .filter(usable)
        .filter(|i| facts.deposits.get(*i).is_some_and(|d| d.goods == kind))
        .min_by(|a, b| {
            let weigh = |i: &usize| {
                let at = facts.deposits.get(*i).map_or([0.0, 0.0], |d| d.at);
                let crowd = gatherers.get(i).copied().unwrap_or(0);
                distance(at, facts.home) + 20.0 * f32::from(u16::try_from(crowd).unwrap_or(0))
            };
            weigh(a).total_cmp(&weigh(b))
        })
}

// The save format's encoding (`SF2-SAVE-AI`).
sf2_game::codec::codec_enum!(Job {
    0 => Gather { deposit: deposit, seen: seen, still_since: still_since },
    1 => Build { kind: kind, site: site, since: since, progress: progress },
});

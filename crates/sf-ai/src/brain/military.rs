// SPDX-License-Identifier: GPL-3.0-or-later
//! The army (AI-02-08): it musters at a rally point (the narrow place in front of the base for
//! the seats that use terrain), defends the base, attacks when it is strong enough against what
//! it knows of the enemy, focuses its fire, pulls its hurt units back, lets its ranged units
//! step away from melee, falls back from a losing fight, regroups and sends part of the army
//! round the side. And the scout that explores the map.

use sf_game::Cell;

use super::{centroid, clamp_cell, dist, toward, ArmyMode, Brain, Dice};
use crate::command::Command;
use crate::observe::{Knowledge, Observation, Role, Unit};

/// The 8 x 8 tile an army with no known enemy place goes to: the engine's **influence peak**
/// (`0x0077AD60`, the attack target map's last entry, weight 5000). The engine keeps a
/// `CGdInfluenceMap`: one byte per 8 x 8 tile per clan, raised when one of the clan's figures
/// stands in the tile (`Eng_figure_Inc_1_Clan_i_TileX_i_TileY_i`, `0x0071AE80`) and lowered when
/// it leaves (`0x0071A850`); the peak is the tile of the highest value on the whole map, entered
/// only when it lies in the group's walk sector (`0x0071ACE0` read, the sector table `+0x1118C`).
/// **So the layer holds figures, nothing else**: an enemy's monuments and buildings are the two
/// arms before it in the target map (`0x0077AE60` / `0x0077AB20`), and a remembered ruin must not
/// stand in for a figure here (AI-02-11 round 9). The engine sends a wave to the tile where the
/// enemy's figures are densest - a lone worker or an idle avatar left on the map is such a tile.
///
/// Two views, the owner's setting `Game.AiKnowledge` ([`crate::Knowledge`]):
/// - **fair** (default): the seat's own knowledge, never more than its fog - the enemy figures it
///   sees now, the remembered sightings and the sighting trail (a sighting in a place re-seen
///   without its owner is dropped, [`crate::observe::Memory`]);
/// - **faithful**: the engine's own source, the enemy players' whole presence in the sector,
///   through the fog (AI-01-17b, `Observation::presence`).
///
/// `None` when neither knows of an enemy figure in the sector. (The engine, with every tile at 0,
/// inserts the corner tile its scan stopped on - a quirk of seeding the maximum with 0; ours names
/// no place.)
fn influence_peak(obs: &Observation, sector: u16) -> Option<Cell> {
    let cells: Vec<Cell> = match obs.knowledge {
        Knowledge::Fair => obs
            .enemies
            .iter()
            .filter(|e| e.owner != 0)
            .map(|e| e.cell)
            .chain(obs.memory.enemy_seen.values().map(|(c, _)| *c))
            .chain(obs.memory.enemy_trail.iter().map(|(_, c, _)| *c))
            .filter(|c| obs.sector(*c) == sector)
            .collect(),
        Knowledge::Faithful => obs
            .presence
            .iter()
            .copied()
            .filter(|c| obs.sector(*c) == sector)
            .collect(),
    };
    peak_tile(cells.into_iter())
}

/// The 8 x 8 tile holding the most of `cells`, as its centre cell; ties go to the lower tile.
fn peak_tile(cells: impl Iterator<Item = Cell>) -> Option<Cell> {
    let mut count: std::collections::BTreeMap<(u16, u16), u32> = std::collections::BTreeMap::new();
    for c in cells {
        *count.entry((c.x / 8, c.y / 8)).or_default() += 1;
    }
    count
        .into_iter()
        .max_by_key(|((x, y), n)| (*n, std::cmp::Reverse((*x, *y))))
        .map(|((x, y), _)| Cell::new(x * 8 + 4, y * 8 + 4))
}

/// How close to the base an enemy counts as an attack on it (ours).
const BASE_ALERT: u16 = 24;
/// How close to the army an enemy is part of its fight (ours).
const ENGAGE: u16 = 14;
/// How long a fall back lasts (ours).
const RETREAT_TICKS: u64 = 200;

// The free game's raid arm: `script/AiFreeGame.lua` as the multiplayer Agressive goal reads it
// (AI-01-10, AI-01-36; the row AI-02-26). The file gives the crews and the scout group; the
// goal's ctor values give the times and the wave size (all ticks, the Lua seconds x10). The home
// crew and the first raid's clock are the difficulty's parameters now (`Params::home_crew`,
// `Params::first_raid_wait`), because a race's profile may shift them by a bounded amount
// (AI-02-41) and a mod's `AiFreeGame.lua` changes them (AI-04, `Params::raid`).
//
// The readiness formula's denominator and the gap it counts down are the script's
// (`MaximalHomePointCrew`, `AttackFrequency`) as `InitByScript` 0x00775D70 reads them; the
// ctor's values (0x00775AD0: 1 and 3000 ticks) are the goal's defaults, and the seat's baseline
// is the shipped file's ([`sf_game::ai::FreeGameRaid`]). The times are Lua seconds x10 there, and
// `AttackGroupSize` 0 means the whole pool above the home crew
// ([`crate::difficulty::Params::wave_size`]).

fn strength<'a>(units: impl Iterator<Item = &'a Unit>) -> u32 {
    units.map(Unit::strength).sum()
}

/// The next place to attack: the nearest known enemy building or held monument, else where
/// enemies were seen, else the nearest map seat not yet found empty.
fn attack_target(brain: &Brain, obs: &Observation, from: Cell) -> Option<Cell> {
    let me = obs.owner;
    let known = obs
        .memory
        .buildings
        .values()
        .filter(|b| obs.enemy_clan(b.owner))
        .map(|b| b.cell)
        .chain(
            obs.memory
                .monuments
                .values()
                .filter(|m| obs.enemy_clan(m.owner))
                .map(|m| m.cell),
        )
        // (a place the army gave up on lately, no way there, waits a while)
        .filter(|c| {
            !brain
                .cleared
                .iter()
                .any(|(p, at)| dist(*p, *c) <= 12 && obs.tick.saturating_sub(*at) < 3000)
        })
        .min_by_key(|c| (dist(*c, from), c.x, c.y));
    let trail = |max_age: u64| {
        obs.memory
            .enemy_trail
            .iter()
            .rev()
            .filter(|(o, _, t)| *o != me && obs.tick.saturating_sub(*t) <= max_age)
            .find(|(_, c, t)| {
                !brain
                    .cleared
                    .iter()
                    .any(|(p, at)| dist(*p, *c) <= 12 && *at >= *t)
            })
            .map(|(_, c, _)| *c)
    };
    // Then where the enemy's presence is densest in the sector (the engine's influence peak,
    // 0x0077AD60), then where enemies were seen in the last ten minutes, then the enemy seats not
    // yet found empty (a base is where a player is), then any sighting not since found empty.
    known
        .or_else(|| influence_peak(obs, obs.sector(from)))
        .or_else(|| trail(6000))
        // (a seat the army or the scout found empty lately waits like any cleared place - but it
        // stays in the seat list: the lobby shows every seat to every player, and that list is what
        // "the seat's own side" is measured against, AI-02-29)
        .or_else(|| {
            brain
                .targets
                .iter()
                .copied()
                .filter(|c| {
                    !brain
                        .cleared
                        .iter()
                        .any(|(p, at)| dist(*p, *c) <= 12 && obs.tick.saturating_sub(*at) < 3000)
                })
                .min_by_key(|c| dist(*c, from))
        })
        .or_else(|| {
            obs.memory
                .enemy_seen
                .iter()
                .filter(|(o, _)| **o != me)
                .filter(|(_, (c, t))| {
                    !brain
                        .cleared
                        .iter()
                        .any(|(p, at)| dist(*p, *c) <= 12 && *at >= *t)
                })
                .map(|(_, (c, _))| *c)
                .min_by_key(|c| dist(*c, from))
        })
        // The hunt: where other players' figures were seen, the latest first, unless the army
        // has been there since and found nobody (their last workers, their avatar).
        .or_else(|| trail(u64::MAX))
}

/// The enemy the army fights first: the one the most of the army can reach soon, preferring
/// the weak, the ranged and the heroes (a kill sooner is fewer blows taken).
fn pick_focus(obs: &Observation, army: &[&Unit], centre: Cell) -> Option<u16> {
    obs.enemies
        .iter()
        .filter(|e| dist(e.cell, centre) <= ENGAGE + 4)
        .min_by_key(|e| {
            let d = u32::from(dist(e.cell, centre));
            let life = u32::try_from(e.life.max(0)).unwrap_or(0);
            let bonus = match e.role {
                Role::Avatar | Role::Hero => 60,
                _ if e.ranged => 40,
                Role::Worker => 0,
                _ => 20,
            };
            let near = army.iter().filter(|a| dist(a.cell, e.cell) <= 6).count() as u32;
            (life + d * 20).saturating_sub(bonus + near * 15)
        })
        .map(|e| e.index)
}

/// How near the seat's home a raider is answered by the home guard (ours, AI-02-38).
const RAID_ALERT: u16 = 30;

/// The home guard answers a raid on the base (ours, AI-02-37; owner D8 of 2026-11-29). The
/// difficulty's defence preset keeps [`crate::difficulty::Defence::guard`] soldiers for the alarm:
/// the ones nearest the raider walk at the nearest armed enemy of another player inside
/// [`RAID_ALERT`] of the seat's home, and only they - the rest of the army keeps mustering, so
/// this is not the whole-army march the engine never had (AI-02-29). A worker is no raider, and a
/// raider across a cliff (another walk sector) is left to the towers.
///
/// Returns whether a guard was sent; the figures are left in [`Brain::guard`] for the report.
fn home_guard(
    brain: &mut Brain,
    obs: &Observation,
    army: &[&Unit],
    home: Cell,
    out: &mut Vec<Command>,
) -> bool {
    let size = brain.params.defence.guard();
    let was = std::mem::take(&mut brain.guard);
    if size == 0 || army.is_empty() {
        return false;
    }
    let sector = obs.sector_near(home);
    let Some(raid) = obs
        .enemies
        .iter()
        .filter(|e| e.owner != 0 && e.role != Role::Worker && e.damage > 0)
        .filter(|e| dist(e.cell, home) <= RAID_ALERT && obs.sector(e.cell) == sector)
        // A figure on the enemy's side is no raid on ours: the half-line is the lobby's seats
        // (AI-02-27/-29). On Coop_08_light the player's own start lies 12 cells from the seat's
        // monument, and an army that answered a hero standing at his own start was pt-free4 F4-5.
        .filter(|e| super::on_own_side(e.cell, obs.home, &brain.targets))
        .min_by_key(|e| (dist(e.cell, home), e.index))
    else {
        return false;
    };
    let mut guard: Vec<&Unit> = army
        .iter()
        .copied()
        .filter(|u| obs.sector(u.cell) == sector)
        .collect();
    guard.sort_by_key(|u| (dist(u.cell, raid.cell), u.index));
    guard.truncate(size);
    for u in &guard {
        out.push(Command::Attack {
            figure: u.index,
            target: raid.index,
        });
        brain.guard.push(u.index);
    }
    if was.is_empty() && !brain.guard.is_empty() {
        brain.note(
            obs.tick,
            format!(
                "home guard: {} at #{} ({}, {}) {} from home",
                guard.len(),
                raid.index,
                raid.cell.x,
                raid.cell.y,
                dist(raid.cell, home)
            ),
        );
    }
    true
}

pub fn step(brain: &mut Brain, obs: &Observation, dice: &mut Dice, out: &mut Vec<Command>) {
    let now = obs.tick;
    let p = brain.params;
    let scout = brain.scout.map(|(f, _)| f);
    // The clan's **pool**: every walking soldier. A figure that walked off to scout is still one
    // of the clan's figures, and the script's first pool (`MinimalHomePointCrew` 5 +
    // `ScoutGroupSize` 2 = 7) counts it - the scouts are the two the pool arms, AI-02-26. The
    // muster and a wave leave the scout out of their orders (it is away), but at Medium the pool
    // read the marchers only, so a seat fielding exactly seven had six in its pool and its clock
    // never started (measured: army 7/10, `first_pool` None, no wave in 20000 ticks).
    let walkers: Vec<&Unit> = obs.walking_soldiers().collect();
    let pool = walkers.len() as u16;
    let army: Vec<&Unit> = walkers
        .iter()
        .copied()
        .filter(|u| Some(u.index) != scout)
        .collect();
    let home = super::economy::home_monument(obs).map_or(obs.home, |(_, c, _)| c);
    // Where another player was seen last (the fair sweep searches outwards from it).
    if let Some(e) = obs
        .enemies
        .iter()
        .filter(|e| e.owner != 0)
        .min_by_key(|e| e.index)
    {
        brain.last_enemy = Some((e.cell, now));
    } else if let Some(b) = obs
        .memory
        .buildings
        .values()
        .filter(|b| obs.enemy_clan(b.owner))
        .min_by_key(|b| b.index)
    {
        brain.last_enemy = Some((b.cell, now));
    }
    // ---- the rally point ----
    // The free game's home point (`AiFreeGame.lua`: "this is the point where scouts return to
    // alarm the clan, this should also be the point where most of the clan members are, and where
    // the HomePointCrew will be"): the seat's own base (AI-02-26). A seat that fights at the
    // narrow place takes a pass on its own side of the base; it never parks the army towards the
    // enemy's start.
    let mut rally = if p.defence.pass_rally() {
        super::economy::own_side_pass(brain, obs.home).unwrap_or(home)
    } else {
        home
    };
    // A rally point by a camp of monsters is no rally point: close to home instead.
    if obs
        .enemies
        .iter()
        .chain(obs.memory.creatures.iter())
        .any(|e| dist(e.cell, rally) <= 16)
    {
        rally = home;
    }
    // The army stands clear of the base: soldiers on a site's ring leave its builders no free
    // spot to walk to (their walk ends at once and the site stalls). The free spot is looked for
    // round the base, not towards the enemy: eight integer directions, the diagonals at the same
    // step (no float: a sim crate uses no inexact function, MP-01 determinism).
    let crowded = |c: Cell| obs.buildings.iter().any(|b| dist(b.cell, c) <= 6);
    if crowded(rally) {
        const DIRECTIONS: [(i32, i32); 8] = [
            (1, 0),
            (1, 1),
            (0, 1),
            (-1, 1),
            (-1, 0),
            (-1, -1),
            (0, -1),
            (1, -1),
        ];
        let sector = obs.sector_near(home);
        let hi = i32::from(obs.map_size.saturating_sub(2).max(1));
        let mut d = 4i32;
        'found: while d <= 20 {
            for (dx, dy) in DIRECTIONS {
                let x = (i32::from(home.x) + dx * d).clamp(1, hi);
                let y = (i32::from(home.y) + dy * d).clamp(1, hi);
                let next = Cell::new(u16::try_from(x).unwrap_or(1), u16::try_from(y).unwrap_or(1));
                // The rally stays on the seat's own side: a free cell toward the enemy's start is
                // no muster point (pt-free4 F4-5: the army parked 2 cells from the player's hero;
                // pt-free5 F5-3: it mustered 7 cells from the player's monument). "Own side" is
                // measured from the seat's **home**, not from its monument: the monument stands
                // nearer the enemy on this map, and its crowd search walked out past the
                // halfway line.
                if !super::on_own_side(next, obs.home, &brain.targets) {
                    continue;
                }
                if obs.sector(next) == sector && obs.grid().passable(next) && !crowded(next) {
                    rally = next;
                    break 'found;
                }
            }
            d += 2;
        }
    }
    brain.rally = Some(rally);
    brain.army_seen.clear();
    if army.is_empty() {
        brain.mode = ArmyMode::Muster;
        return;
    }
    // The body of the army: the largest group (the unit with the most others within 15, and
    // those within 25 of it). Stragglers (a survivor left at the enemy's, a unit stuck behind a
    // cliff) fight what is next to them, else walk back to the body in legs; the body alone
    // fights, marches and musters.
    let anchor = army
        .iter()
        .max_by_key(|u| {
            (
                army.iter().filter(|o| dist(o.cell, u.cell) <= 15).count(),
                std::cmp::Reverse(u.index),
            )
        })
        .map_or(rally, |u| u.cell);
    let (body, stragglers): (Vec<&Unit>, Vec<&Unit>) = army
        .iter()
        .copied()
        .partition(|u| dist(u.cell, anchor) <= 25);
    for s in &stragglers {
        if let Some(e) = obs
            .enemies
            .iter()
            .filter(|e| dist(e.cell, s.cell) <= ENGAGE && obs.sector(e.cell) == obs.sector(s.cell))
            .min_by_key(|e| (dist(e.cell, s.cell), e.index))
        {
            out.push(Command::Attack {
                figure: s.index,
                target: e.index,
            });
        } else if s.idle {
            out.push(Command::Walk {
                figure: s.index,
                to: anchor,
                run: true,
            });
        }
    }
    let army = body;
    brain.army_seen = army.iter().map(|u| (u.index, u.cell)).collect();
    let centre = centroid(army.iter().map(|u| u.cell)).unwrap_or(rally);
    if now % 3000 < p.period {
        brain.note(
            now,
            format!(
                "army {} at ({}, {}) mode {:?} rally ({}, {}) first {} idle {} enemies {} known {}",
                army.len(),
                centre.x,
                centre.y,
                brain.mode,
                rally.x,
                rally.y,
                brain.style.as_ref().map_or(0, |s| s.first_attack),
                army.iter().filter(|u| u.idle).count(),
                obs.enemies.len(),
                obs.memory.enemy_strength(now)
            ),
        );
    }
    // ---- the base under attack ----
    // The original has no whole-army defence march: the home crew (AiFreeGame.lua's
    // `MinimalHomePointCrew`) and every figure's own battle check defend the base - a figure
    // fights what stands in its reach, a tower shoots what comes near it (AI-01-10's goal has no
    // "raiders near home" arm). Ours walked the **whole army** at any enemy figure within
    // `BASE_ALERT` (24) cells of a building, so on Coop_08_light - where the human's start is 12
    // cells from the elf seat's monument - the elf army parked at the player's start and killed his
    // workers there from the first minutes (pt-free4 F4-5, F4-2's trickle). The army musters at
    // the home point and fights what comes to it.
    // ---- the fight in front of the army ----
    // (the place the army fights at counts too: the avatar's claim needs every figure within
    // 13 of the monument gone, workers standing by it beyond the army's reach included)
    let fought_at = match &brain.mode {
        ArmyMode::Attack { target } if dist(centre, *target) <= 8 => Some(*target),
        _ => brain.hold.map(|(c, _)| c),
    };
    let near: Vec<&Unit> = obs
        .enemies
        .iter()
        .filter(|e| {
            // A mustering army answers only what stands beside it (the figure's own battle
            // check is the engine's defence); the wide pick belongs to a wave at its target. The
            // 14-cell pick at home made the elf seat's army walk at the human's hero standing at
            // *his* start (pt-free4 F4-5, F4-2).
            let reach = if matches!(brain.mode, ArmyMode::Attack { .. }) {
                ENGAGE
            } else {
                5
            };
            army.iter().any(|a| {
                dist(a.cell, e.cell) <= reach
                    && (obs.sector(e.cell) == obs.sector(a.cell)
                        || (a.ranged && dist(a.cell, e.cell) <= u16::from(a.reach)))
            }) || (e.owner != 0
                && fought_at.is_some_and(|c| dist(c, e.cell) <= 16)
                && army
                    .iter()
                    .any(|a| obs.sector(e.cell) == obs.sector(a.cell)))
        })
        .collect();
    if now % 3000 < p.period && !near.is_empty() {
        let list: Vec<String> = near
            .iter()
            .take(6)
            .map(|e| {
                format!(
                    "#{} o{} u{} ({},{}) s{} life {} {:?}",
                    e.index,
                    e.owner,
                    e.unit_id,
                    e.cell.x,
                    e.cell.y,
                    obs.sector(e.cell),
                    e.life,
                    e.role
                )
            })
            .collect();
        brain.note(
            now,
            format!(
                "near (army sector {}): {}",
                obs.sector(centre),
                list.join("; ")
            ),
        );
    }
    if let ArmyMode::Retreat { until } = brain.mode {
        if now >= until {
            brain.mode = ArmyMode::Muster;
        }
    }
    // ---- the home guard: a raid on the base (ours, AI-02-37/-38; owner D8) ----
    // The engine's free-game goal has no "raiders near home" arm (AI-01-10, AI-02-29): the home
    // crew and each figure's own battle check defend. A lone enemy hero that walks round the
    // muster kills the workers at their deposits, which stand outside the army's 5-cell pick (the
    // mustering pick that replaced the retired whole-army march). A seat whose difficulty keeps a
    // guard answers the raid: the [`Defence::guard`] soldiers nearest the raider walk at it, and
    // only they; the rest of the army stays at its home point. A wave already in the field is
    // never recalled - its own fight is the wave's (AI-02-29).
    //
    // The guard answers **before** the mustering pick (round 26, AI-02-44): the two arms are both
    // the seat's own step, and the engine runs that step in stage 1 of a tick, before the figure
    // jobs' battle checks in stage 4 (CORE-01-06). A soldier's own check walks at an enemy inside
    // its vision and 40-cell leash (0x0075BB20, kinds 9..=12 may move, COMBAT-01-40 item 1) on its
    // next check - 5 to 6 ticks for an idle figure - so by the seat's step (every `period` +
    // jitter, 20 to 30 at Medium) a soldier is often already within 5 cells of the raider. Below
    // the pick, that masked the guard on most phases; above it, the guard names its two, and the
    // pick still fights what stands beside the army when the seat keeps no guard (Light) or the
    // enemy is no raider (a worker).
    if matches!(brain.mode, ArmyMode::Attack { .. }) {
        brain.guard.clear();
    } else if home_guard(brain, obs, &army, home, out) {
        return;
    }
    if !near.is_empty() {
        // What fights back: the soldiers, heroes and avatar (and monsters), not the workers.
        let theirs = strength(near.iter().copied().filter(|e| e.role != Role::Worker));
        let ours = strength(army.iter().copied())
            + obs
                .avatar()
                .filter(|a| dist(a.cell, centre) <= ENGAGE)
                .map_or(0, Unit::strength);
        // Never fall back from a fight at home: there is nowhere to go.
        let at_home = dist(centre, home) <= BASE_ALERT + 6;
        if p.retreat_ratio > 0.0 && !at_home && (ours as f32) < theirs as f32 * p.retreat_ratio {
            let entering = !matches!(brain.mode, ArmyMode::Retreat { .. });
            if entering {
                brain.note(now, format!("retreat: ours {ours} theirs {theirs}"));
                // The next wave goes only when it outweighs what threw this one back.
                brain.beaten_by = brain.beaten_by.max(theirs);
            }
            brain.mode = ArmyMode::Retreat {
                until: now + RETREAT_TICKS,
            };
            // Back to the base, where the towers and the workers help; once ordered, only the
            // ones that stopped are sent again.
            let back = toward(home, rally, 3, obs.map_size);
            for u in army.iter().filter(|u| entering || u.idle) {
                out.push(Command::Walk {
                    figure: u.index,
                    to: back,
                    run: true,
                });
            }
            return;
        }
        // At an enemy monument the figures by it go first, workers too: the claim needs it
        // clear of enemies (RTS-01-04: none within 13).
        let monument = obs
            .memory
            .monuments
            .values()
            .filter(|m| obs.enemy_clan(m.owner) && dist(m.cell, centre) <= 20)
            .min_by_key(|m| (dist(m.cell, centre), m.object))
            .map(|m| m.cell);
        // The army fights at an enemy monument: its guards go first, then the stone itself.
        if let Some(m) = monument {
            if brain.hold.is_none_or(|(c, _)| dist(c, m) > 12) {
                brain.hold = Some((m, now));
            }
        }
        let by_monument = monument.and_then(|m| {
            near.iter()
                .filter(|e| e.owner != 0 && dist(e.cell, m) <= 14)
                .min_by_key(|e| (dist(e.cell, centre), e.index))
                .map(|e| e.index)
        });
        let focus = if p.focus_fire || by_monument.is_some() {
            by_monument.or_else(|| {
                brain
                    .focus
                    .filter(|f| near.iter().any(|e| e.index == *f))
                    .or_else(|| pick_focus(obs, &army, centre))
            })
        } else {
            None
        };
        brain.focus = focus;
        for u in &army {
            // A hurt unit steps out of the fight.
            if p.pull_back_hurt > 0 && u.life_pct() < p.pull_back_hurt {
                if dist(u.cell, rally) > 3 {
                    out.push(Command::Walk {
                        figure: u.index,
                        to: rally,
                        run: true,
                    });
                }
                continue;
            }
            // A ranged unit steps away from a melee attacker next to it.
            // (only once it is being hit: a ranged unit that always backs off never shoots)
            if p.kite && u.ranged && u.life_pct() < 80 {
                if let Some(m) = near
                    .iter()
                    .find(|e| !e.ranged && e.role != Role::Worker && dist(e.cell, u.cell) <= 2)
                {
                    let away = toward(m.cell, u.cell, 5, obs.map_size);
                    let to = toward(u.cell, away, 5, obs.map_size);
                    let to = clamp_cell(
                        f32::from(to.x) * 2.0 - f32::from(m.cell.x),
                        f32::from(to.y) * 2.0 - f32::from(m.cell.y),
                        obs.map_size,
                    );
                    if obs.grid().passable(to) {
                        out.push(Command::Walk {
                            figure: u.index,
                            to,
                            run: true,
                        });
                        continue;
                    }
                }
            }
            let target = match focus {
                Some(f) => Some(f),
                // Without focus fire each unit takes the enemy nearest to it, and only an
                // idle unit gets an order (an easier seat leaves the fight to the figures).
                None if u.idle => near
                    .iter()
                    .min_by_key(|e| (dist(e.cell, u.cell), e.index))
                    .map(|e| e.index),
                None => None,
            };
            if let Some(t) = target {
                out.push(Command::Attack {
                    figure: u.index,
                    target: t,
                });
            }
        }
        return;
    }
    brain.focus = None;
    // ---- no fight: what next ----
    match brain.mode.clone() {
        // The engine has no whole-army defence march (see "the base under attack" above): no step
        // enters `Defend`, and the order that set it is gone. A save can still carry mode 3
        // (AI-02-29, `brain::save`); the first quiet step musters it.
        ArmyMode::Defend => {
            brain.mode = ArmyMode::Muster;
        }
        ArmyMode::Retreat { until } => {
            if now >= until {
                brain.mode = ArmyMode::Muster;
            }
            gather_at(&army, rally, out);
        }
        ArmyMode::Muster => {
            let size = pool;
            // A monster camp on a deposit the economy needs: cleared first.
            if let Some(camp) = brain.clear_camp {
                let guards: u32 = obs
                    .memory
                    .creatures
                    .iter()
                    .filter(|m| dist(m.cell, camp) <= 10)
                    .map(Unit::strength)
                    .sum();
                if size >= 4 && strength(army.iter().copied()) > guards + guards / 2 {
                    brain.note(now, format!("clear the camp at ({}, {})", camp.x, camp.y));
                    brain.mode = ArmyMode::Attack { target: camp };
                    return;
                }
            }
            let style = brain.style.clone();
            let first = style.as_ref().map_or(6, |s| s.first_attack);
            let aggression = style.as_ref().map_or(1.0, |s| s.aggression);
            // What the seat knows of the enemy's army: the most it saw at once lately.
            let known: u32 = obs.memory.enemy_strength(now);
            let ours = strength(army.iter().copied());
            // The pool's clock: the engine's first scout group needs the home crew and one scout
            // group, and the first wave waits `AttackWaitTime` after it (AI-02-26).
            if brain.first_pool.is_none() && size as usize >= p.first_pool() {
                brain.first_pool = Some(now);
            }
            let ready = if brain.waves == 0 {
                // The seat's own wave size (its difficulty's temperament) and the script's clock,
                // shifted only by a race's profile (AI-02-41).
                size >= first
                    && brain
                        .first_pool
                        .is_some_and(|t| now >= t.saturating_add(u64::from(p.first_raid_wait)))
            } else {
                // The engine's readiness (AI-01-10): the pool above the home crew, scaled by the
                // maximal crew, plus the time since the last wave over the attack frequency. Both
                // divisors are the script's (`Params::raid`, AI-04).
                let max_crew = u64::try_from(p.raid.max_home_crew).unwrap_or(1).max(1);
                let frequency = u64::from(p.raid.attack_frequency.max(1));
                let spare = u64::from(size.saturating_sub(u16::from(p.home_crew))) * 100 / max_crew;
                let waited = now.saturating_sub(brain.last_wave.unwrap_or(now)) * 100 / frequency;
                spare + waited >= 101
                    && size >= first.saturating_sub(2).max(3)
                    && ours as f32 * aggression >= known as f32 * p.attack_margin
                    && ours as f32 >= brain.beaten_by as f32 * p.attack_margin
            };
            if ready {
                if let Some(target) = attack_target(brain, obs, centre) {
                    brain.waves += 1;
                    brain.last_wave = Some(now);
                    // The wave is the pool above the home crew (`AttackGroupSize` 0, AI-01-36);
                    // the home crew holds the home point (AI-01-10).
                    brain.wave = army
                        .iter()
                        .take(p.wave_size(size as usize).max(1))
                        .map(|u| u.index)
                        .collect();
                    brain.mode = ArmyMode::Attack { target };
                    brain.flank = None;
                    brain.note(
                        now,
                        format!(
                            "attack {} with {} of {size}: ({}, {})",
                            brain.waves,
                            brain.wave.len(),
                            target.x,
                            target.y
                        ),
                    );
                    return;
                }
            }
            // Nothing of the enemy known and the game well on: the army looks for what is left
            // (the last workers and avatar of a beaten seat stand where nobody has been).
            if now >= SWEEP_AFTER && size >= 3 && attack_target(brain, obs, centre).is_none() {
                sweep(brain, obs, &army, centre, dice, out);
                return;
            }
            brain.sweep = None;
            gather_at(&army, rally, out);
        }
        ArmyMode::Attack { target } => {
            // The wave in force marches; the rest of the army holds the home point (AI-01-10).
            let wave: Vec<&Unit> = if brain.wave.is_empty() {
                army.clone()
            } else {
                army.iter()
                    .copied()
                    .filter(|u| brain.wave.contains(&u.index))
                    .collect()
            };
            if wave.is_empty() {
                brain.wave.clear();
                brain.mode = ArmyMode::Muster;
                gather_at(&army, rally, out);
                return;
            }
            let at = centroid(wave.iter().map(|u| u.cell)).unwrap_or(centre);
            march(brain, obs, &wave, at, target, dice, out);
        }
    }
}

/// Game time (ticks) from which an army with no known enemy place sweeps unexplored ground.
const SWEEP_AFTER: u64 = 9000;
/// How long an enemy place the sweep stood at is left alone before it is visited again (ours).
const REVISIT_AFTER: u64 = 3000;

/// The sweep (AI-02-11; r48): when the army knows no enemy monument or building, it walks in legs
/// the direct search covers to the enemy's **influence peak** (0x0077AD60, [`influence_peak`]) in
/// its own sector, revisiting a known enemy place it has stood at before. The earlier random
/// unexplored-ground goal was ours and is replaced: the engine's own ground exploration is the
/// scout's (AI-01-11), not the army's.
fn sweep(
    brain: &mut Brain,
    obs: &Observation,
    army: &[&Unit],
    centre: Cell,
    _dice: &mut Dice,
    out: &mut Vec<Command>,
) {
    // A leg that has stood still for a minute and a half has no way on: the goal is given up
    // (it stays marked, so the next one is another place).
    if brain.sweep.is_some() {
        if dist(centre, brain.march_still.0) > 4 {
            brain.march_still = (centre, obs.tick);
        } else if obs.tick.saturating_sub(brain.march_still.1) > 900 {
            brain.note(obs.tick, "sweep: no way on, goal given up".to_string());
            brain.sweep = None;
            brain.march_still = (centre, obs.tick);
        }
    }
    let reached = brain
        .sweep
        .is_none_or(|g| dist(centre, g) <= 8 || (!brain.sweep_revisit && obs.explored(g)));
    if reached {
        if let Some(g) = brain.sweep.filter(|_| brain.sweep_revisit) {
            brain.revisited.insert((g.x / 16, g.y / 16), obs.tick);
        }
        let sector = obs.sector(centre);
        // Every other goal: a place of the enemy visited again (a worker left without a base
        // walks back to the old one; ground seen once is not ground seen now).
        brain.sweep_turn += 1;
        brain.sweep_revisit = false;
        if !brain.sweep_turn.is_multiple_of(3) {
            let me = obs.owner;
            // Where the enemy was seen last first (a worker left without a base stays near),
            // then its buildings, the trail of sightings, and the map's seats.
            let seen = obs
                .memory
                .enemy_seen
                .iter()
                .filter(|(o, _)| **o != me)
                .map(|(_, (c, _))| (0u8, *c));
            let built = obs
                .memory
                .buildings
                .values()
                .filter(|b| b.owner != 0 && b.owner != me)
                .map(|b| (1u8, b.cell));
            let trail = obs
                .memory
                .enemy_trail
                .iter()
                .rev()
                .filter(|(o, _, _)| *o != me)
                .map(|(_, c, _)| (2u8, *c));
            let seats = brain.targets.iter().map(|c| (3u8, *c));
            let pick = seen
                .chain(built)
                .chain(trail)
                .chain(seats)
                .filter(|(_, c)| {
                    obs.grid().passable(*c)
                        && obs.sector(*c) == sector
                        && dist(*c, centre) >= 12
                        && brain
                            .revisited
                            .get(&(c.x / 16, c.y / 16))
                            .is_none_or(|t| obs.tick.saturating_sub(*t) > REVISIT_AFTER)
                })
                .min_by_key(|(k, c)| (*k, dist(*c, centre), c.x, c.y))
                .map(|(_, c)| c);
            if let Some(c) = pick {
                brain.sweep = Some(c);
                brain.sweep_revisit = true;
                brain.note(obs.tick, format!("sweep back to ({}, {})", c.x, c.y));
            }
        }
        if brain.sweep_revisit {
            // (goal chosen above)
        } else {
            // The engine's fallback with no known enemy monument or building is the influence
            // peak (0x0077AD60); with no known enemy presence in the sector the map is empty and
            // the army has no place to go.
            brain.sweep = influence_peak(obs, sector);
            if let Some(g) = brain.sweep {
                brain.note(obs.tick, format!("influence peak ({}, {})", g.x, g.y));
            } else if obs.knowledge == Knowledge::Fair {
                // Fair: a seat knows no more than its fog, so with no figure, building or
                // sighting left to go to, the army looks where it has not looked (ours: the
                // enemy's last buildings and workers stand beyond sight of the places it
                // visited, AI-02-11 round 10). The engine's own fallback needs the whole
                // map's influence layer, which is the faithful mode.
                brain.sweep = unexplored_goal(brain, obs, centre, sector);
                if let Some(g) = brain.sweep {
                    // (looked at by standing near it, explored or not)
                    brain.sweep_revisit = true;
                    brain.revisited.insert((g.x / 16, g.y / 16), obs.tick);
                    brain.note(
                        obs.tick,
                        format!("explore for the enemy ({}, {})", g.x, g.y),
                    );
                }
            }
        }
    }
    let Some(goal) = brain.sweep else {
        return;
    };
    let idle: Vec<u16> = army.iter().filter(|u| u.idle).map(|u| u.index).collect();
    if !idle.is_empty() {
        out.push(Command::GroupWalk {
            figures: idle,
            to: toward(centre, goal, super::STEP, obs.map_size),
        });
    }
}

/// The ground to look at next when nothing of the enemy is known (fair mode): the lattice cell
/// (eight cells apart) of the army's sector nearest to where another player was seen last - the
/// army's own place when none was - skipping the blocks it set out for lately. Ground never
/// explored comes first by a margin; explored ground is looked at again (a lone worker or
/// avatar stands on ground that was seen once and is not seen now).
fn unexplored_goal(brain: &Brain, obs: &Observation, centre: Cell, sector: u16) -> Option<Cell> {
    let side = obs.map_size.saturating_sub(2);
    let anchor = brain.last_enemy.map_or(centre, |(c, _)| c);
    let mut best: Option<(u16, Cell)> = None;
    for y in (4..side).step_by(8) {
        for x in (4..side).step_by(8) {
            let c = Cell::new(x, y);
            if !obs.grid().passable(c)
                || obs.sector(c) != sector
                || dist(c, centre) < 12
                || brain
                    .revisited
                    .get(&(c.x / 16, c.y / 16))
                    .is_some_and(|t| obs.tick.saturating_sub(*t) <= REVISIT_AFTER)
            {
                continue;
            }
            let d = dist(c, anchor).saturating_sub(if obs.explored(c) { 0 } else { 16 });
            if best.is_none_or(|(b, _)| d < b) {
                best = Some((d, c));
            }
        }
    }
    best.map(|(_, c)| c)
}

/// Bring the idle army to the rally point.
fn gather_at(army: &[&Unit], rally: Cell, out: &mut Vec<Command>) {
    let far: Vec<u16> = army
        .iter()
        .filter(|u| u.idle && dist(u.cell, rally) > 6)
        .map(|u| u.index)
        .collect();
    if !far.is_empty() {
        out.push(Command::GroupWalk {
            figures: far,
            to: rally,
        });
    }
}

fn march(
    brain: &mut Brain,
    obs: &Observation,
    army: &[&Unit],
    centre: Cell,
    target: Cell,
    dice: &mut Dice,
    out: &mut Vec<Command>,
) {
    let now = obs.tick;
    let p = brain.params;
    // A march that has stood still for a minute and a half has no way on: the target is
    // given up (as found empty) and the army musters for the next.
    if dist(centre, brain.march_still.0) > 4 {
        brain.march_still = (centre, now);
    } else if now.saturating_sub(brain.march_still.1) > 900 && dist(centre, target) > 8 {
        brain.note(now, format!("no way on to ({}, {})", target.x, target.y));
        // (the place is marked cleared for the army's next target pick; the seat itself stays in
        // `targets` - the lobby showed it, and the seat's own side is measured against it)
        brain.cleared.retain(|(c, _)| dist(*c, target) > 12);
        brain.cleared.push((target, now));
        brain.march_still = (centre, now);
        brain.mode = ArmyMode::Muster;
        return;
    }
    // At the target with nothing left to fight: buildings, then the next target.
    if dist(centre, target) <= 8 {
        let me = obs.owner;
        let building = obs
            .memory
            .buildings
            .values()
            .filter(|b| b.owner != 0 && b.owner != me && dist(b.cell, centre) <= 20)
            .min_by_key(|b| (dist(b.cell, centre), b.index));
        if let Some(b) = building {
            for u in army.iter().filter(|u| u.idle) {
                out.push(Command::AttackBuilding {
                    figure: u.index,
                    building: b.index,
                });
            }
            return;
        }
        // Nothing here: the seat's guess was empty (or the fight is won). The place is marked
        // cleared for the army's next pick; the seat itself stays in `targets` (AI-02-29: the
        // lobby shows every seat to every player, and the seat's own side is measured against it -
        // forgetting it moved the rally to the player's side at t13000, the first wave's arrival
        // being the moment the seat would have learnt the base was empty).
        brain.beaten_by = 0;
        brain.cleared.retain(|(c, _)| dist(*c, target) > 12);
        brain.cleared.push((target, now));
        // An enemy monument here: the army **attacks the stone** (the engine's target map puts
        // the enemy player's monuments in first, AI-01-17b; the AI has no claim - the claim
        // 0xFC9 is the UI's, RTS-01-50). The blows take the slot's current power off and an
        // emptied slot is nobody's (RTS-01-48). A guard by the stone goes first.
        let monument = obs
            .memory
            .monuments
            .values()
            .filter(|m| obs.enemy_clan(m.owner) && dist(m.cell, centre) <= 20)
            .min_by_key(|m| (dist(m.cell, centre), m.object));
        if let Some(m) = monument {
            let guarded = obs
                .enemies
                .iter()
                .any(|e| e.owner != 0 && dist(e.cell, m.cell) <= 14);
            if !guarded {
                for u in army.iter().filter(|u| u.idle) {
                    out.push(Command::AttackMonument {
                        figure: u.index,
                        object: m.object,
                    });
                }
                return;
            }
        }
        // An enemy monument here: the army holds the place while its guards are fought (a
        // minute and a half at most: then it goes on; the stone itself is attacked once no
        // guard stands by it, above).
        if obs
            .memory
            .monuments
            .values()
            .any(|m| m.owner != 0 && m.owner != me && dist(m.cell, target) <= 12)
        {
            let since = match brain.hold {
                Some((c, t)) if c == target => t,
                _ => {
                    brain.hold = Some((target, now));
                    now
                }
            };
            // (while the army still fights there it stays)
            let fighting = obs
                .enemies
                .iter()
                .any(|e| e.owner != 0 && dist(e.cell, target) <= 16);
            if fighting || now.saturating_sub(since) < 900 {
                return;
            }
            brain.hold = None;
        }
        match attack_target(brain, obs, centre) {
            Some(next) if dist(next, target) > 8 => {
                brain.mode = ArmyMode::Attack { target: next };
            }
            _ => {
                brain.mode = ArmyMode::Muster;
            }
        }
        return;
    }
    // Regroup: the front waits while the army is strung out.
    // The spread of the army without its stragglers (the farthest quarter: a unit stuck behind
    // a cliff must not hold the march for ever).
    let mut far: Vec<u16> = army.iter().map(|u| dist(u.cell, centre)).collect();
    far.sort_unstable();
    let spread = far.get(far.len() * 3 / 4).copied().unwrap_or(0);
    let step_to = if p.regroup && spread > 12 {
        centre
    } else {
        toward(centre, target, super::STEP, obs.map_size)
    };
    // Flank: a third of the army (the ranged first) walks round one side.
    if p.flank && army.len() >= 12 && dist(centre, target) <= 40 && brain.flank.is_none() {
        let left = brain.style.as_ref().is_none_or(|s| s.flank_left);
        let dx = f32::from(target.x) - f32::from(centre.x);
        let dy = f32::from(target.y) - f32::from(centre.y);
        let len = (dx * dx + dy * dy).sqrt().max(1.0);
        let side = if left { 1.0 } else { -1.0 };
        let off = 14.0 + dice.below(6) as f32;
        let wp = clamp_cell(
            f32::from(target.x) - dx / len * 10.0 - dy / len * off * side,
            f32::from(target.y) - dy / len * 10.0 + dx / len * off * side,
            obs.map_size,
        );
        if obs.grid().passable(wp) && obs.sector(wp) == obs.sector_near(centre) {
            let mut group: Vec<&Unit> = army.to_vec();
            group.sort_by_key(|u| (!u.ranged, u.index));
            let n = army.len() / 3;
            let members: Vec<u16> = group.iter().take(n).map(|u| u.index).collect();
            brain.note(now, format!("flank with {n} via ({}, {})", wp.x, wp.y));
            brain.flank = Some((members, wp));
        }
    }
    let flankers: Vec<u16> = brain
        .flank
        .as_ref()
        .map(|(m, _)| m.clone())
        .unwrap_or_default();
    if let Some((members, wp)) = brain.flank.clone() {
        let at: Vec<&&Unit> = army.iter().filter(|u| members.contains(&u.index)).collect();
        let arrived = at.iter().all(|u| dist(u.cell, wp) <= 5);
        if arrived {
            // The flank closes in on the target; the main body is there by now.
            let ids: Vec<u16> = at.iter().map(|u| u.index).collect();
            if !ids.is_empty() {
                out.push(Command::GroupWalk {
                    figures: ids,
                    to: target,
                });
            }
            brain.flank = Some((Vec::new(), wp));
        } else {
            let ids: Vec<u16> = at.iter().filter(|u| u.idle).map(|u| u.index).collect();
            if !ids.is_empty() {
                out.push(Command::GroupWalk {
                    figures: ids,
                    to: wp,
                });
            }
        }
    }
    let main: Vec<u16> = army
        .iter()
        .filter(|u| !flankers.contains(&u.index))
        .filter(|u| u.idle || dist(u.cell, step_to) > 10)
        .map(|u| u.index)
        .collect();
    // A march standing still for half a minute: the group walk finds no room (a narrow pass,
    // a bridge); each unit walks its own leg instead.
    let stuck = now.saturating_sub(brain.march_still.1) > 300;
    if stuck {
        for u in army.iter().filter(|u| main.contains(&u.index) && u.idle) {
            out.push(Command::Walk {
                figure: u.index,
                to: toward(u.cell, target, super::STEP, obs.map_size),
                run: true,
            });
        }
    } else if !main.is_empty() {
        out.push(Command::GroupWalk {
            figures: main,
            to: step_to,
        });
    }
}

/// The scout (AI-02-09): a cheap soldier walks to the map seats not yet seen and then to
/// unexplored ground, from the second minute on.
pub fn scout(brain: &mut Brain, obs: &Observation, dice: &mut Dice, out: &mut Vec<Command>) {
    if !brain.params.scout || obs.tick < 600 {
        return;
    }
    // Drop the seats the seat has seen empty.
    let me = obs.owner;
    let seen_empty: Vec<Cell> = brain
        .targets
        .iter()
        .copied()
        .filter(|t| obs.sees(*t))
        .filter(|t| {
            !obs.memory
                .buildings
                .values()
                .any(|b| b.owner != 0 && b.owner != me && dist(b.cell, *t) <= 20)
                && !obs
                    .memory
                    .monuments
                    .values()
                    .any(|m| m.owner != 0 && m.owner != me && dist(m.cell, *t) <= 20)
                && !obs
                    .enemies
                    .iter()
                    .any(|e| e.owner != 0 && dist(e.cell, *t) <= 20)
        })
        .collect();
    // A seat seen empty is marked cleared for the army's and the scout's own picks - the seat list
    // itself stays whole (the lobby's knowledge, AI-02-29).
    for t in &seen_empty {
        brain.cleared.retain(|(c, _)| dist(*c, *t) > 12);
        brain.cleared.push((*t, obs.tick));
    }
    let alive = brain.scout.and_then(|(f, _)| obs.own_unit(f)).is_some();
    if !alive {
        brain.scout = None;
        // The cheapest soldier, while the army has more than two - of the soldiers that **walk**
        // (a tower's archer and a production worker are no scouts, AI-02-31/-33).
        if obs.walking_soldiers().count() < 3 {
            return;
        }
        let pick = obs
            .walking_soldiers()
            .filter(|u| u.idle)
            .min_by_key(|u| (u.strength(), u.index));
        let Some(u) = pick else {
            return;
        };
        brain.scout = Some((u.index, u.cell));
    }
    let Some((figure, goal)) = brain.scout else {
        return;
    };
    let Some(me_unit) = obs.own_unit(figure) else {
        return;
    };
    let arrived = dist(me_unit.cell, goal) <= 6 || (me_unit.idle && obs.explored(goal));
    if !arrived && dist(me_unit.cell, goal) > 0 && !me_unit.idle {
        return;
    }
    // A new goal: an unseen seat, else unexplored ground near what is known.
    let next = brain
        .targets
        .iter()
        .copied()
        .filter(|t| !obs.explored(*t))
        .min_by_key(|t| dist(*t, me_unit.cell))
        .or_else(|| {
            (0..24).find_map(|_| {
                let x = u16::try_from(dice.below(u64::from(obs.map_size))).unwrap_or(0);
                let y = u16::try_from(dice.below(u64::from(obs.map_size))).unwrap_or(0);
                let c = Cell::new(x, y);
                (!obs.explored(c)
                    && obs.grid().passable(c)
                    && obs.sector(c) == obs.sector(me_unit.cell))
                .then_some(c)
            })
        });
    if let Some(n) = next {
        brain.scout = Some((figure, n));
        out.push(Command::Walk {
            figure,
            to: n,
            run: true,
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::peak_tile;
    use sf_game::Cell;

    /// The influence peak is the 8 x 8 tile holding the most of the seat's known enemy presence
    /// (0x0077AD60); a flat count with no presence has none.
    #[test]
    fn the_influence_peak_is_the_tile_with_the_most_enemy_presence() {
        // Three sightings in the tile around (20, 20) (tile 2, 2); one elsewhere.
        let cells = [
            Cell::new(20, 20),
            Cell::new(23, 18),
            Cell::new(18, 21),
            Cell::new(80, 80),
        ];
        assert_eq!(peak_tile(cells.into_iter()), Some(Cell::new(20, 20)));
        // Ties go to the lower tile (the engine's first-seen peak).
        let tie = [Cell::new(10, 10), Cell::new(30, 30)];
        assert_eq!(peak_tile(tie.into_iter()), Some(Cell::new(12, 12)));
        // No presence: no peak.
        assert_eq!(peak_tile(std::iter::empty()), None);
    }
}

/// The home guard (ours, AI-02-37/-38; owner D8 of 2026-11-29): the defence preset's soldiers
/// nearest a raider answer it, and a Light seat keeps none.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod guard_tests {
    use super::*;
    use crate::observe::{Knowledge, Unit};
    use crate::{Brain, Difficulty, Memory, Observation, SeatSight};
    use sf_game::job::JobTable;
    use sf_game::map::MapGrid;
    use sf_game::World;

    fn world() -> World {
        World::new(MapGrid::flat(64), JobTable::from_millis(&[]))
    }

    fn soldier(index: u16, at: Cell) -> Unit {
        Unit {
            index,
            cell: at,
            owner: 2,
            race: 1,
            unit_id: 0,
            level: 1,
            life: 100,
            life_max: 100,
            mana: 0,
            mana_max: 0,
            role: Role::Soldier,
            ranged: false,
            reach: 1,
            idle: true,
            job: 42,
            building: 0,
            gathering: false,
            gathers: None,
            deposit: 0,
            hostile: false,
            damage: 10,
        }
    }

    fn raider(index: u16, at: Cell, role: Role) -> Unit {
        Unit {
            owner: 1,
            role,
            damage: 40,
            ..soldier(index, at)
        }
    }

    /// `home_guard` over a flat world: three soldiers of owner 2 strung out from home, one raider.
    fn answer(
        difficulty: Difficulty,
        enemy_seats: Vec<Cell>,
        raider_cell: Cell,
        raider_role: Role,
    ) -> (bool, Vec<Command>, Brain) {
        let w = world();
        let home = Cell::new(20, 20);
        let mut sight = SeatSight::new(w.grid.size());
        let mut memory = Memory::default();
        let mut obs = Observation::build(&w, 2, 1, home, &mut sight, &mut memory, Knowledge::Fair);
        obs.enemies = vec![raider(90, raider_cell, raider_role)];
        obs.tick = 2000;
        let mut brain = Brain::new(difficulty, enemy_seats);
        let units = [
            soldier(5, Cell::new(22, 22)),
            soldier(6, Cell::new(24, 24)),
            soldier(7, Cell::new(26, 26)),
        ];
        let army: Vec<&Unit> = units.iter().collect();
        let mut out = Vec::new();
        let sent = home_guard(&mut brain, &obs, &army, home, &mut out);
        (sent, out, brain)
    }

    /// Choke points (Medium): the two soldiers nearest the raider go, the third stays.
    #[test]
    fn a_choke_seats_guard_is_the_two_nearest_soldiers() {
        let (sent, out, brain) = answer(
            Difficulty::Medium,
            Vec::new(),
            Cell::new(26, 18),
            Role::Avatar,
        );
        assert!(sent, "the guard answers a raider by the base");
        assert_eq!(out.len(), 2, "only the guard leaves the muster: {out:?}");
        for cmd in &out {
            assert!(matches!(cmd, Command::Attack { target: 90, .. }), "{cmd:?}");
        }
        assert_eq!(brain.guard.len(), 2);
        assert!(
            brain
                .notes
                .iter()
                .any(|(_, n)| n.starts_with("home guard: 2 at #90")),
            "the alarm is named: {:?}",
            brain.notes
        );
    }

    /// Light (Easy) is the seat before the presets: no figure is held for a raid.
    #[test]
    fn a_light_seat_keeps_no_guard() {
        let (sent, out, brain) = answer(
            Difficulty::Easy,
            Vec::new(),
            Cell::new(26, 18),
            Role::Avatar,
        );
        assert!(!sent && out.is_empty(), "{out:?}");
        assert!(brain.guard.is_empty());
        assert!(
            !brain.notes.iter().any(|(_, n)| n.starts_with("home guard")),
            "{:?}",
            brain.notes
        );
    }

    /// Fortified (Extreme): a larger guard, still only the soldiers nearest the raider.
    #[test]
    fn a_fortified_seats_guard_is_larger() {
        let (sent, out, brain) = answer(
            Difficulty::Extreme,
            Vec::new(),
            Cell::new(26, 18),
            Role::Avatar,
        );
        assert!(sent);
        assert_eq!(out.len(), 3, "every soldier within the alarm goes: {out:?}");
        assert_eq!(brain.guard.len(), 3);
    }

    /// A raider outside `RAID_ALERT`, a worker, and a figure on the enemy's own side are no raid
    /// on this base: the muster stays (AI-02-29: no whole-army march at the player's start).
    #[test]
    fn only_an_armed_raider_inside_the_alarm_on_our_side_is_answered() {
        let (sent, _, _) = answer(
            Difficulty::Medium,
            Vec::new(),
            Cell::new(55, 20),
            Role::Avatar,
        );
        assert!(!sent, "40 cells from home is no raid on the base");
        let (sent, _, _) = answer(
            Difficulty::Medium,
            Vec::new(),
            Cell::new(24, 20),
            Role::Worker,
        );
        assert!(!sent, "a worker is no raider");
        // The enemy's seat is nearer the raider than our home: his own side, not ours.
        let (sent, _, _) = answer(
            Difficulty::Medium,
            vec![Cell::new(26, 20)],
            Cell::new(24, 20),
            Role::Avatar,
        );
        assert!(!sent, "the guard never marches at the player's own start");
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The avatar (AI-02-07): it claims the seat's monuments, summons the rune heroes, fights with
//! its spells, falls back when hurt and takes the enemy's monuments once their guards are down.

use sf_game::rts::monument::CLAIM_RANGE;
use sf_game::Cell;

use super::{dist, Brain, Dice};
use crate::command::Command;
use crate::observe::{MonumentView, Observation, Unit};

/// How far the avatar looks for a fight (ours).
const FIGHT_RANGE: u16 = 10;

/// How near an armed hostile may come before the avatar walks away from it (ours, r67: the
/// owner's computer avatar explores and stays alive; it fights little or not at all).
const THREAT_RANGE: u16 = 12;

/// How far from its home monument the avatar stands with its base's defence (ours).
const HOME_GUARD: u16 = 16;

/// How far the avatar's exploring keeps from a known monster camp or hostile (ours).
const CAMP_BERTH: u16 = 14;

/// An armed hostile: a soldier, hero, avatar or monster (a worker does not hunt the avatar).
fn armed(u: &Unit) -> bool {
    u.hostile && u.role != crate::observe::Role::Worker && u.damage > 0
}

/// Whether the avatar may fight here (ours, r67): only beside its own soldiers that outnumber
/// the armed hostiles round it, or at home where its base is under attack. Otherwise it walks
/// away and lets the army fight. The friends are the soldiers that **walk** (AI-02-33): a tower's
/// archer or a production worker at its bench cannot help it.
fn may_fight(obs: &Observation, me: &Unit, home: Cell) -> bool {
    let threats = obs
        .enemies
        .iter()
        .filter(|e| armed(e) && dist(e.cell, me.cell) <= THREAT_RANGE)
        .count();
    let friends = obs
        .walking_soldiers()
        .filter(|s| dist(s.cell, me.cell) <= THREAT_RANGE)
        .count();
    threats == 0 || friends > threats || (dist(me.cell, home) <= HOME_GUARD && friends > 0)
}

/// Where the avatar goes to get away from the armed hostiles near it: home when home lies
/// away from them, else a leg straight away from the nearest one.
fn flee_goal(obs: &Observation, me: &Unit, home: Cell) -> Option<Cell> {
    let nearest = obs
        .enemies
        .iter()
        .filter(|e| armed(e) && dist(e.cell, me.cell) <= THREAT_RANGE)
        .min_by_key(|e| (dist(e.cell, me.cell), e.index))?;
    if dist(nearest.cell, home) > dist(me.cell, home) + 2 && dist(me.cell, home) > 4 {
        return Some(super::toward(
            me.cell,
            home,
            super::economy::LEG,
            obs.map_size,
        ));
    }
    let dx = i32::from(me.cell.x) - i32::from(nearest.cell.x);
    let dy = i32::from(me.cell.y) - i32::from(nearest.cell.y);
    let len = ((dx * dx + dy * dy) as f32).sqrt().max(1.0);
    let leg = f32::from(super::economy::LEG - 2);
    let away = super::clamp_cell(
        f32::from(me.cell.x) + dx as f32 / len * leg,
        f32::from(me.cell.y) + dy as f32 / len * leg,
        obs.map_size,
    );
    Some(obs.walkable_near(away))
}

/// A place the avatar's exploring keeps away from: a known monster camp or an armed hostile.
fn dangerous(obs: &Observation, c: Cell) -> bool {
    obs.memory
        .creatures
        .iter()
        .any(|m| dist(m.cell, c) <= CAMP_BERTH)
        || obs
            .enemies
            .iter()
            .any(|e| armed(e) && dist(e.cell, c) <= CAMP_BERTH)
}

/// Ticks from an avatar's death to its respawn (the engine's event-7 due, 0x00758E00).
pub const RESPAWN_DELAY: u64 = 200;

/// How far from its seat a player's race monument may stand (ours: the multiplayer maps put
/// it within about 110 cells, Iron Fields' second seat the farthest).
const RACE_MONUMENT_RANGE: u16 = 128;

/// One leg of the walk from `from` towards `goal`, set down on ground that can be stood on (a
/// straight leg that ends on a cliff or a tree is a walk that never starts).
fn explore_leg(obs: &Observation, from: Cell, goal: Cell) -> Cell {
    obs.walkable_near(super::toward(
        from,
        goal,
        super::economy::LEG - 2,
        obs.map_size,
    ))
}

/// Fractional bits of the ray table.
const RAY_BITS: u32 = 32;

/// `cos(k * 22.5 degrees)` for `k` in `0..16`, times `2^32`, rounded (MP-01: the explore rays used
/// the platform's `sin`/`cos`, whose last bit differs between libm implementations; the sixteen
/// values are the only ones ever asked for, so they are a table). The sine is the cosine a
/// quarter turn (four entries) earlier.
const RAY_COS: [i64; 16] = [
    4_294_967_296,
    3_968_032_378,
    3_037_000_500,
    1_643_612_827,
    0,
    -1_643_612_827,
    -3_037_000_500,
    -3_968_032_378,
    -4_294_967_296,
    -3_968_032_378,
    -3_037_000_500,
    -1_643_612_827,
    0,
    1_643_612_827,
    3_037_000_500,
    3_968_032_378,
];

/// The cell `r` cells from `from` along ray `ray` (of sixteen), clamped to the map exactly as
/// [`super::clamp_cell`] does: the offset is floored, so a ray reaches the same cells the float
/// version reached wherever its value was not decided by rounding noise (the test in this file
/// compares both over the whole domain).
pub(crate) fn ray_cell(from: Cell, ray: usize, r: u16, size: u16) -> Cell {
    let unit = |k: usize| RAY_COS.get(k % 16).copied().unwrap_or(0);
    let (cos, sin) = (unit(ray), unit(ray + 12));
    let hi = i64::from(size.saturating_sub(2).max(1));
    let at = |origin: u16, u: i64| {
        let v = i64::from(origin) + ((u * i64::from(r)) >> RAY_BITS);
        u16::try_from(v.clamp(1, hi)).unwrap_or(1)
    };
    Cell::new(at(from.x, cos), at(from.y, sin))
}

/// The next step of a walk into the unknown: of sixteen standing places a leg away (inside the
/// direct-search radius) in the figure's own sector, the one with the most unexplored ground
/// beyond it; `None` when everything round is explored.
pub(crate) fn frontier_step(
    brain: &Brain,
    obs: &Observation,
    from: Cell,
    reach: u16,
) -> Option<Cell> {
    let sector = obs.sector_near(from);
    let turn = brain.style.as_ref().map_or(0, |s| s.opening_key % 16) + brain.explore_turn;
    let leg = super::economy::LEG - 2;
    let mut best: Option<(u32, u64, Cell)> = None;
    for k in 0..16u64 {
        let ray = ((k + turn) % 16) as usize;
        let at = |r: u16| ray_cell(from, ray, r, obs.map_size);
        let c = obs.walkable_near(at(leg));
        if obs.sector(c) != sector
            || !obs.grid().passable(c)
            || c == from
            || dist(c, obs.home) > reach
            || brain.explore_avoid.iter().any(|a| dist(*a, c) <= 3)
            || dangerous(obs, c)
        {
            continue;
        }
        // Unexplored ground one can walk to (the walk sectors are open knowledge): ground
        // behind a cliff stays unexplored and must not draw the walk for ever.
        let unknown = (1..=6u16)
            .filter(|n| {
                let c = at(leg + 6 * *n);
                !obs.explored(c) && obs.sector(c) == sector
            })
            .count() as u32;
        if unknown == 0 {
            continue;
        }
        // The unknown nearest home first: the seat's own surroundings matter most.
        // (the closeness weighs as much as two unknown samples per ring of `leg` cells: a walk
        // that chased the fog's edge left the seat's own deposits unseen and its base empty)
        let score = unknown * 64 + u32::from(RACE_MONUMENT_RANGE - dist(c, obs.home).min(128)) * 8;
        if best.is_none_or(|(u, _, _)| score > u) {
            best = Some((score, k, c));
        }
    }
    best.map(|(_, _, c)| c).or_else(|| {
        // Every ray round the figure is explored or walled: on to the unexplored ground nearest
        // home that it can walk to, in legs.
        let goal = nearest_unexplored(brain, obs, from, sector, reach)?;
        Some(explore_leg(obs, from, goal))
    })
}

/// The unexplored ground nearest the seat's home in the figure's sector (a lattice of six
/// cells; ours).
fn nearest_unexplored(
    brain: &Brain,
    obs: &Observation,
    from: Cell,
    sector: u16,
    reach: u16,
) -> Option<Cell> {
    let r = reach;
    let (x0, y0) = (obs.home.x.saturating_sub(r), obs.home.y.saturating_sub(r));
    let (x1, y1) = (
        obs.home
            .x
            .saturating_add(r)
            .min(obs.map_size.saturating_sub(2)),
        obs.home
            .y
            .saturating_add(r)
            .min(obs.map_size.saturating_sub(2)),
    );
    let mut best: Option<(u16, u16, Cell)> = None;
    for y in (y0..=y1).step_by(6) {
        for x in (x0..=x1).step_by(6) {
            let c = Cell::new(x, y);
            if obs.explored(c)
                || !obs.grid().passable(c)
                || obs.sector(c) != sector
                || brain.explore_avoid.iter().any(|a| dist(*a, c) <= 3)
                || dangerous(obs, c)
            {
                continue;
            }
            let key = (dist(c, obs.home), dist(c, from));
            if !best.is_none_or(|(a, b, _)| key < (a, b)) {
                continue;
            }
            // (the leg towards it is the walk that gets stuck: a goal whose leg was given up is
            // not chosen again, or the same leg is walked for ever)
            let leg = explore_leg(obs, from, c);
            if brain.explore_avoid.iter().any(|a| dist(*a, leg) <= 3) {
                continue;
            }
            best = Some((key.0, key.1, c));
        }
    }
    best.map(|(_, _, c)| c)
}

/// How far round home the avatar looks early in the match (ours, r67).
const EARLY_LOOK: u16 = 40;
/// Until when the early look runs (ten game minutes, ours).
const EARLY_LOOK_UNTIL: u64 = 6000;

/// The radius of the avatar's exploring legs while its seat's first plan needs a good it has not
/// seen (ours, AI-02-39; owner A3 of 2026-11-29): the early look's radius. A walk to the fog's
/// edge reached 128 cells and left the seat's own stone - 34 to 39 cells out on Winterlight - for
/// the enemy's side of the map.
const GOOD_LOOK: u16 = EARLY_LOOK;

/// How far from home the avatar's exploring legs may end (ours, AI-02-39): round home while the
/// good the seat's first plan needs has no known deposit and the first ten game minutes have not
/// passed; the whole reach a race monument may stand in otherwise.
pub(crate) fn explore_reach(tick: u64, first_good_missing: bool) -> u16 {
    if tick < EARLY_LOOK_UNTIL && first_good_missing {
        GOOD_LOOK
    } else {
        RACE_MONUMENT_RANGE
    }
}

/// Share (per mille) of the passable ground of the home sector within [`EARLY_LOOK`] of home
/// that the seat has explored (a six-cell lattice).
fn home_explored_permille(obs: &Observation) -> u32 {
    let sector = obs.sector_near(obs.home);
    let r = EARLY_LOOK;
    let (mut all, mut seen) = (0u32, 0u32);
    for y in (obs.home.y.saturating_sub(r)..=obs.home.y.saturating_add(r)).step_by(6) {
        for x in (obs.home.x.saturating_sub(r)..=obs.home.x.saturating_add(r)).step_by(6) {
            let c = Cell::new(x, y);
            if x >= obs.map_size || y >= obs.map_size || dist(c, obs.home) > r {
                continue;
            }
            if !obs.grid().passable(c) || obs.sector(c) != sector {
                continue;
            }
            all += 1;
            if obs.explored(c) {
                seen += 1;
            }
        }
    }
    (seen * 1000).checked_div(all).unwrap_or(1000)
}

/// Whether the avatar should be exploring (r67, ours): the economy lacks a good with no known
/// deposit, or early in the match the ground round home is not yet seen.
pub(crate) fn wants_exploring(brain: &Brain, obs: &Observation) -> bool {
    brain.explore || (obs.tick < EARLY_LOOK_UNTIL && home_explored_permille(obs) < 750)
}

/// The monument the avatar should claim next, if any (nearest first by the seat's needs).
fn claim_wish<'a>(brain: &Brain, obs: &'a Observation, at: Cell) -> Option<&'a MonumentView> {
    let free = |m: &&MonumentView| m.owner == 0;
    // A stone on the enemy's side of the map is the enemy's start point (its seat's own bind
    // stone on Coop_08_light stands one cell from the player's start): claiming it walks the
    // avatar into the player's base and parks the army there (pt-free4 F4-5). The engine's
    // free-game AI has no avatar logic at all (AI-01-25), so ours keeps its hero home.
    let own = |m: &&MonumentView| super::on_own_side(m.cell, obs.home, &brain.targets);
    let mons = || obs.memory.monuments.values();
    // 1. The race monument by the seat (the economy starts there).
    let has_race = obs.own_monuments().any(|m| m.race == Some(obs.race));
    if !has_race {
        if let Some(m) = mons()
            .filter(free)
            .filter(|m| m.race == Some(obs.race))
            .filter(|m| own(m))
            .filter(|m| dist(m.cell, obs.home) <= RACE_MONUMENT_RANGE)
            .min_by_key(|m| (dist(m.cell, obs.home), m.object))
        {
            return Some(m);
        }
    }
    // 2. The bindstone by the seat (the respawn place; the defeat test counts it).
    if let Some(m) = mons()
        .filter(free)
        .filter(|m| m.bindstone && own(m) && dist(m.cell, obs.home) <= 20)
        .min_by_key(|m| dist(m.cell, obs.home))
    {
        return Some(m);
    }
    // 3. More: hero monuments and bindstones within reach (expanding seats) - once the seat
    //    knows where its goods lie (r67: the avatar explores for them first) and away from
    //    known camps (it does not fight its way to a monument).
    if brain.params.expand && !wants_exploring(brain, obs) {
        if let Some(m) = mons()
            .filter(free)
            .filter(|m| (m.hero || m.bindstone) && own(m) && dist(m.cell, obs.home) <= 90)
            .filter(|m| !dangerous(obs, m.cell))
            .min_by_key(|m| (dist(m.cell, at), m.object))
        {
            return Some(m);
        }
    }
    // A stone another player holds is not claimed: the engine's claim `0xFC9` is the UI's and the
    // AI never sends it (0x006B9D30 has one caller, the UI's handler; the AI goals carry no
    // claim). Its army attacks the stone instead (RTS-01-50, AI-02) and the emptied slot is
    // nobody's, so the free-stone wishes above can take it afterwards.
    None
}

/// The nearest hostile in reach, the weakest first among the close ones.
fn fight_target<'a>(obs: &'a Observation, me: &Unit, focus: Option<u16>) -> Option<&'a Unit> {
    if let Some(f) = focus {
        if let Some(u) = obs
            .enemies
            .iter()
            .find(|e| e.index == f && dist(e.cell, me.cell) <= FIGHT_RANGE + 4)
        {
            return Some(u);
        }
    }
    obs.enemies
        .iter()
        .filter(|e| {
            armed(e)
                && dist(e.cell, me.cell) <= FIGHT_RANGE
                && obs.sector(e.cell) == obs.sector(me.cell)
        })
        .min_by_key(|e| (dist(e.cell, me.cell) / 4, e.life, e.index))
}

/// Standing within a few cells for half a minute while exploring is stuck: the last step's place
/// is not tried again and the ray order turns. `true` when the avatar was told to stop (the
/// caller ends its turn). (Ours; the walk to the fog's edge for a deposit the economy needs got
/// stuck the same way as the walk for the race monument: AI-02-07, r52.)
fn unstick(brain: &mut Brain, me: &Unit, now: u64, out: &mut Vec<Command>) -> bool {
    if dist(me.cell, brain.avatar_still.0) > 3 {
        brain.avatar_still = (me.cell, now);
    } else if now.saturating_sub(brain.avatar_still.1) > 300 {
        brain.avatar_still.1 = now;
        brain.explore_turn += 5;
        if let Some((Command::Walk { to, .. }, _)) = brain.last.get(&me.index) {
            let to = *to;
            if brain.explore_avoid.len() < 64 {
                brain.explore_avoid.push(to);
            }
        }
        if !me.idle {
            out.push(Command::Stop { figure: me.index });
            return true;
        }
    }
    false
}

pub fn step(brain: &mut Brain, obs: &Observation, dice: &mut Dice, out: &mut Vec<Command>) {
    let Some(me) = obs.avatar().cloned() else {
        // Dead: back at a bindstone it holds once the engine's respawn event is due, 200 ticks
        // after the death (event 7, 0x00758E00 / 0x00759640; its notice 0x1F94 is received by
        // 0x00628630, which places the avatar at the bind point: no screen to close early for a
        // computer player).
        if obs.avatar_dead {
            let since = *brain.dead_since.get_or_insert(obs.tick);
            if obs.tick >= since + RESPAWN_DELAY && obs.own_monuments().any(|m| m.bindstone) {
                out.push(Command::Respawn);
            }
        }
        return;
    };
    let now = obs.tick;
    brain.dead_since = None;
    let threats: Vec<&Unit> = obs
        .enemies
        .iter()
        .filter(|e| dist(e.cell, me.cell) <= FIGHT_RANGE)
        .collect();
    let home = super::economy::home_monument(obs).map_or(obs.home, |(_, c, _)| c);
    // ---- staying alive (ours, r67) ----
    // Armed hostiles near and nobody to fight beside: the avatar walks away (home when home
    // lies away from them) and leaves the fight to the army. A hurt avatar does the same below.
    if !may_fight(obs, &me, home) {
        if let Some(to) = flee_goal(obs, &me, home) {
            out.push(Command::Walk {
                figure: me.index,
                to,
                run: true,
            });
            return;
        }
    }
    // ---- safety ----
    if me.life_pct() < brain.params.hero_retreat && !threats.is_empty() {
        if brain.params.hero_spells {
            if let Some(heal) = obs
                .spells_of(me.index)
                .into_iter()
                .find(|s| s.heal && obs.can_cast(me.index, s.spell, me.index))
            {
                out.push(Command::Cast {
                    figure: me.index,
                    spell: heal.spell,
                    target: me.index,
                });
                return;
            }
        }
        if dist(me.cell, home) > 4 {
            out.push(Command::Walk {
                figure: me.index,
                to: home,
                run: true,
            });
            return;
        }
    }
    // ---- the fight ----
    if let Some(target) = fight_target(obs, &me, brain.focus) {
        if brain.params.hero_spells {
            // A heal for a hurt friend, else the strongest offensive spell on the target.
            let spells = obs.spells_of(me.index);
            let hurt = obs
                .own
                .iter()
                .filter(|u| u.life_pct() < 50 && dist(u.cell, me.cell) <= 12)
                .min_by_key(|u| u.life_pct());
            if let Some(h) = hurt {
                if let Some(s) = spells
                    .iter()
                    .find(|s| s.heal && obs.can_cast(me.index, s.spell, h.index))
                {
                    out.push(Command::Cast {
                        figure: me.index,
                        spell: s.spell,
                        target: h.index,
                    });
                    return;
                }
            }
            let mut offensive: Vec<_> = spells
                .iter()
                .filter(|s| s.offensive && obs.can_cast(me.index, s.spell, target.index))
                .collect();
            // The SFSF twins' `ai.single` handlers rank their own spells (SFSF-COMPAT B
            // stage 3): a rank of 0 refuses the cast, the best rank comes first. Without a
            // ranker the brain's own order stands.
            if let Some(ranker) = &brain.ranker {
                offensive.retain(|s| {
                    ranker
                        .rank(0, me.index, s.spell, 0, target.index)
                        .is_none_or(|r| r != 0)
                });
                offensive.sort_by_key(|s| {
                    ranker
                        .rank(0, me.index, s.spell, 0, target.index)
                        .unwrap_or(0)
                });
                offensive.reverse();
            }
            // Vary which of equal spells comes first.
            if offensive.len() > 1 && dice.chance(300) {
                offensive.rotate_left(1);
            }
            if let Some(s) = offensive.first() {
                if s.position {
                    out.push(Command::CastAt {
                        figure: me.index,
                        spell: s.spell,
                        at: target.cell,
                    });
                } else {
                    out.push(Command::Cast {
                        figure: me.index,
                        spell: s.spell,
                        target: target.index,
                    });
                }
                return;
            }
        }
        // No spell to cast: the avatar leaves the blows to its soldiers (r67, ours); the
        // engine's idle job still strikes back at what attacks it.
        return;
    }
    // ---- heroes from the rune board ----
    if let Some(m) = obs.own_monuments().find(|m| m.hero && m.queue == 0) {
        if let Some(slot) = obs.hero_runes.first() {
            out.push(Command::SummonHero {
                monument: m.object,
                slot: *slot,
            });
        }
    }
    // ---- claims ----
    let wish = claim_wish(brain, obs, me.cell);
    if now % 6000 < brain.params.period {
        brain.note(
            now,
            format!(
                "avatar at ({}, {}) life {}% idle {} job {} wish {:?} last {:?}",
                me.cell.x,
                me.cell.y,
                me.life_pct(),
                me.idle,
                me.job,
                wish.map(|m| (m.object, m.kind, m.cell.x, m.cell.y)),
                brain.last.get(&me.index).map(|(c, t)| (c.name(), *t))
            ),
        );
    }
    if let Some(m) = wish {
        if dist(me.cell, m.cell) <= CLAIM_RANGE {
            out.push(Command::Claim { object: m.object });
            brain.note(now, format!("claim {} kind {:#x}", m.object, m.kind));
        } else if me.idle || dice.chance(150) {
            let spot = obs.claim_spot(me.index, m.object).unwrap_or(m.cell);
            out.push(Command::Walk {
                figure: me.index,
                to: spot,
                run: true,
            });
        }
        return;
    }
    // ---- looking for the seat's race monument ----
    // Not seen yet (the fog hides it): the avatar walks out round home, the nearest unexplored
    // ring first, in legs the direct search covers.
    let has_race = obs.own_monuments().any(|m| m.race == Some(obs.race));
    let known_race = obs.memory.monuments.values().any(|m| {
        m.owner == 0 && m.race == Some(obs.race) && dist(m.cell, obs.home) <= RACE_MONUMENT_RANGE
    });
    if !has_race && !known_race {
        if unstick(brain, &me, now, out) {
            return;
        }
        if me.idle {
            if let Some(g) = frontier_step(brain, obs, me.cell, RACE_MONUMENT_RANGE) {
                out.push(Command::Walk {
                    figure: me.index,
                    to: g,
                    run: true,
                });
            }
        }
        return;
    }
    // ---- with the army ----
    if !me.idle {
        return;
    }
    // ---- escorting a hut being built far from home ----
    // A remote site (beyond the home range) and its builders are easy prey: the avatar stands
    // by it while it goes up.
    let remote = obs
        .buildings
        .iter()
        .filter(|b| !b.complete && dist(b.cell, home) > super::economy::HOME_RANGE)
        .min_by_key(|b| (dist(b.cell, me.cell), b.index));
    if let Some(site) = remote.filter(|s| !dangerous(obs, s.cell)) {
        if dist(me.cell, site.cell) > 5 {
            out.push(Command::Walk {
                figure: me.index,
                to: super::toward(me.cell, site.cell, super::economy::LEG, obs.map_size),
                run: true,
            });
        }
        return;
    }
    // ---- looking at a remote deposit's ground ----
    if let Some(v) = brain.visit {
        if dist(me.cell, v) <= 6 {
            brain.visit = None;
            brain.blocked.clear();
        } else if dangerous(obs, v) {
            brain.visit = None;
        } else {
            out.push(Command::Walk {
                figure: me.index,
                to: super::toward(me.cell, v, super::economy::LEG, obs.map_size),
                run: true,
            });
            return;
        }
    }
    // ---- looking for a deposit the economy needs, and early round home (r67) ----
    if wants_exploring(brain, obs) {
        if unstick(brain, &me, now, out) {
            return;
        }
        // The good its first plan needs and the seat has not seen: the legs stay round home in
        // the first ten game minutes (ours, AI-02-39; owner A3 of 2026-11-29 - the seat's stone
        // lies 34..39 cells out, and a walk to the fog's edge at 128 never came past it).
        let reach = explore_reach(
            now,
            super::economy::first_plan_good(brain, obs)
                .is_some_and(|g| !super::economy::knows_good(obs, g)),
        );
        if let Some(c) = frontier_step(brain, obs, me.cell, reach) {
            out.push(Command::Walk {
                figure: me.index,
                to: c,
                run: true,
            });
            return;
        }
        brain.explore = false;
    }
    // ---- at home ----
    // The avatar stays by its home monument (r67, ours: it does not march with the army; the
    // army's rally point lies in front of the base, where a raid strikes first).
    if dist(home, me.cell) > 6 {
        out.push(Command::Walk {
            figure: me.index,
            to: home,
            run: false,
        });
    }
}

#[cfg(test)]
mod good_search_tests {
    //! AI-02-39 (owner A3 of 2026-11-29): while the seat's first plan needs a good it has not
    //! seen, the avatar's exploring legs stay round home in the first ten game minutes; after
    //! that (and once the good is known) they reach as far as a race monument may stand.
    use super::*;

    #[test]
    fn the_good_search_stays_round_home_for_the_first_ten_minutes() {
        assert_eq!(explore_reach(2_000, true), GOOD_LOOK);
        assert_eq!(explore_reach(5_999, true), GOOD_LOOK);
        // The search for a good is nearer home than the search for a race monument.
        assert!(explore_reach(2_000, true) < explore_reach(2_000, false));
        // Ten minutes: the early good search is over (the late game explores as it did).
        assert_eq!(explore_reach(EARLY_LOOK_UNTIL, true), RACE_MONUMENT_RANGE);
        // A good the seat knows changes nothing, early or late.
        assert_eq!(explore_reach(2_000, false), RACE_MONUMENT_RANGE);
        assert_eq!(explore_reach(30_000, false), RACE_MONUMENT_RANGE);
    }
}

#[cfg(test)]
mod ray_tests {
    //! MP-01: the explore rays moved from `sin`/`cos` to a table. The old float walk is kept here
    //! as the oracle and compared with the table over the whole domain: every origin cell
    //! coordinate, all sixteen rays, every reach from 0 to 64 cells (the walk asks 14 and
    //! 20, 26 .. 50), a spread of map sizes.
    use super::*;

    /// What `frontier_step` computed before: `f32` angle, `cos`/`sin`, float clamp.
    fn old_ray(from: Cell, ray: usize, r: f32, size: u16) -> Cell {
        let a = ray as f32 * std::f32::consts::TAU / 16.0;
        let (dx, dy) = (a.cos(), a.sin());
        super::super::clamp_cell(f32::from(from.x) + dx * r, f32::from(from.y) + dy * r, size)
    }

    /// The exact answer: floor of the real number, clamped.
    fn exact_axis(origin: u16, unit: f64, r: u16, size: u16) -> (i64, f64) {
        let real = f64::from(origin) + unit * f64::from(r);
        let hi = i64::from(size.saturating_sub(2).max(1));
        ((((real + 1e-9).floor()) as i64).clamp(1, hi), real)
    }

    #[test]
    fn the_ray_table_matches_the_float_walk_except_where_rounding_noise_decided() {
        let (mut cases, mut differ) = (0u64, Vec::new());
        for size in [16u16, 64, 96, 128, 192, 256, 384, 512, 768, 1024] {
            for origin in 0..=1100u16 {
                for ray in 0..16usize {
                    for r in 0..=64u16 {
                        let from = Cell::new(origin, origin);
                        let new = ray_cell(from, ray, r, size);
                        let old = old_ray(from, ray, f32::from(r), size);
                        // The table is right against the exact value, always.
                        let a = ray as f64 * std::f64::consts::TAU / 16.0;
                        let (ex, real_x) = exact_axis(origin, a.cos(), r, size);
                        let (ey, real_y) = exact_axis(origin, a.sin(), r, size);
                        assert_eq!(
                            (i64::from(new.x), i64::from(new.y)),
                            (ex, ey),
                            "size {size} origin {origin} ray {ray} r {r}"
                        );
                        cases += 1;
                        if new != old {
                            // The float walk differed: it must have been a value within rounding
                            // noise of a whole cell (`cos(pi/2)` is -4e-8 in `f32`, not 0).
                            for (n, o, real) in [(new.x, old.x, real_x), (new.y, old.y, real_y)] {
                                if n != o {
                                    let near = (real - real.round()).abs();
                                    assert!(
                                        near < 1e-3,
                                        "size {size} origin {origin} ray {ray} r {r}: \
                                         table {n}, float {o}, exact {real}"
                                    );
                                }
                            }
                            differ.push((size, origin, ray, r));
                        }
                    }
                }
            }
        }
        eprintln!(
            "explore rays: {cases} cases, {} differ from the float walk (all within 1e-3 of a whole cell)",
            differ.len()
        );
        // The reaches the walk really asks (14 and 14 + 6n) at origins a map offers (1..=1022):
        let asked = differ
            .iter()
            .filter(|(size, origin, _, r)| {
                [14u16, 20, 26, 32, 38, 44, 50].contains(r)
                    && (1..=1022).contains(origin)
                    && origin < size
            })
            .count();
        eprintln!("  of those, at the reaches the walk asks and origins on the map: {asked}");
        let axis = differ.iter().filter(|(_, _, ray, _)| ray % 4 == 0).count();
        eprintln!(
            "  on the four axis rays (exact 0/+-1 in the table, -4e-8 noise in f32): {axis}; \
             on the twelve others: {}",
            differ.len() - axis
        );
        // The axis rays' noise is the whole story but for a handful of near-integer products.
        assert!(
            axis * 10 >= differ.len() * 9,
            "most differences are axis rays"
        );
    }

    #[test]
    fn the_table_is_the_correctly_rounded_cosine() {
        for (k, v) in RAY_COS.iter().enumerate() {
            let want = ((k as f64 * std::f64::consts::TAU / 16.0).cos() * 4_294_967_296.0).round();
            // The four axis rays are exactly 0 and +-1 in the table.
            let want = if k % 4 == 0 && k % 8 != 0 { 0.0 } else { want };
            assert_eq!(*v as f64, want, "ray {k}");
        }
    }
}

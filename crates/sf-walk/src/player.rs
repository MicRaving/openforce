// SPDX-License-Identifier: GPL-3.0-or-later
//! The honest campaign player (H15): the walker's goals played through the player's real
//! commands and nothing else - walks, attacks, spells, loot, talks, claims and portals - with
//! every assist off. Health comes back by the sim's own regeneration (FIG-STAT-09) and by
//! falling back from a fight the avatar is losing; the RTS side of a map (economy, army and
//! rune-hero summons) is an [`sf_ai`] seat for the avatar's owner whose avatar the campaign
//! planner drives ([`sf_ai::SeatSetup::control_avatar`] false), so a seat never orders the
//! avatar the planner is walking.
//!
//! Nothing here writes the world directly: it orders the avatar exactly as a player's clicks do
//! (`World::order_walk`/`order_attack`/`try_order_cast`/...), and the one UI stand-in that
//! remains (taking a chest or a corpse whole) is the app's own take-all, marked as such in the
//! report. [`HeroTactics`] is the avatar's own tactics, usable on its own by the game app, whose
//! `sf-ai` seat lives in the game's own computer-player table.

use std::collections::BTreeMap;

use sf_ai::{Difficulty, SeatSetup, Skirmish};
use sf_game::figure::figure_flags;
use sf_game::spells::{is_position_spell, relation};
use sf_game::{Cell, World};

/// How far a hostile must stand for the avatar to spend a spell on it (ours).
const CAST_RANGE: u32 = 12;
/// How far from the avatar the player's own figures gather for the warband (ours: the campaign
/// player's select-all is limited to the group around the hero).
const WARBAND_RADIUS: u32 = 40;
/// How many of the player's own figures the warband orders at most (one selection group).
const WARBAND_UNITS: usize = 12;
/// The life share below which the avatar falls back from a fight it is in (ours; the free
/// game's `hero_retreat` for Hard is 0.7 of a fight's own measure - this is the campaign
/// player's own, a lone hero with no army yet).
const RETREAT_PCT: i32 = 35;
/// How far the avatar steps away from a threat when it falls back (ours).
const RETREAT_STEP: u16 = 8;

/// The campaign hero's own tactics (H15): cast a spell in a fight, heal itself when hurt, fall
/// back from a fight it is losing. Pure over the world: it issues the player's cast and walk
/// orders and writes nothing else. Shared by the headless honest walker and the game app.
#[derive(Default)]
pub struct HeroTactics {
    /// Ticks of the last cast per figure, so a decision step does not spam the bar.
    last_cast: BTreeMap<u16, u64>,
    /// Whether the avatar is falling back now (the planner holds its goal order while it does).
    retreating: bool,
    pub casts: u32,
    pub retreats: u32,
    pub heals: u32,
}

impl HeroTactics {
    pub fn new() -> HeroTactics {
        HeroTactics::default()
    }

    /// Whether the avatar is falling back: the planner leaves its goal order alone until it is
    /// over, so a retreat is not overwritten the next decision.
    pub fn retreating(&self) -> bool {
        self.retreating
    }

    /// The hero's own tactics for one planner decision: cast a spell at a hostile in reach,
    /// heal itself when hurt, fall back from a fight it is losing. Returns a note for the log
    /// when it acted. Nothing here moves the avatar except a retreat.
    pub fn hero_step(
        &mut self,
        world: &mut World,
        avatar: u16,
        active_target: Option<u16>,
    ) -> Option<String> {
        let me = world.figure(avatar).cloned()?;
        if me.has_flag(figure_flags::DEAD) {
            self.retreating = false;
            return None;
        }
        let pct = life_pct(&me);
        let nearest = self.nearest_hostile(world, avatar);
        // Fall back from a lost fight: the regeneration then brings the avatar back.
        if pct <= RETREAT_PCT {
            if let Some(enemy) = nearest {
                if let Some(to) = self.retreat_cell(world, avatar, enemy) {
                    world.order_walk(avatar, to, true);
                    self.retreating = true;
                    self.retreats += 1;
                    return Some(format!(
                        "retreat: life {pct}% at ({},{}), falling back to ({},{})",
                        me.cell.x, me.cell.y, to.x, to.y
                    ));
                }
            }
        }
        self.retreating = false;
        // A fight: the offensive spell the bar offers, else let the attack order stand.
        let target = active_target.or(nearest);
        let target = target?;
        if world
            .tick
            .saturating_sub(self.last_cast.get(&avatar).copied().unwrap_or(0))
            < 30
        {
            return None;
        }
        if let Some(spell) = self.pick_offensive(world, avatar, target) {
            if self.cast(world, avatar, spell, target) {
                self.last_cast.insert(avatar, world.tick);
                self.casts += 1;
                return Some(format!("cast spell {spell} at figure {target}"));
            }
        }
        // Hurt and alone: the healing spell first.
        if pct < 60 {
            if let Some(spell) = self.pick_heal(world, avatar) {
                if self.cast(world, avatar, spell, avatar) {
                    self.last_cast.insert(avatar, world.tick);
                    self.heals += 1;
                    return Some(format!("cast heal {spell} on itself (life {pct}%)"));
                }
            }
        }
        None
    }

    /// The nearest live hostile to `avatar` within [`CAST_RANGE`] in the avatar's walk sector.
    fn nearest_hostile(&self, world: &World, avatar: u16) -> Option<u16> {
        let me = world.figure(avatar)?;
        let sector = world.grid.sector(me.cell);
        world
            .figures()
            .filter(|(i, f)| {
                *i != avatar
                    && !f.is_free()
                    && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                    && world.enemies(me, f)
                    && world.grid.sector(f.cell) == sector
                    && sf_game::path::heuristic(me.cell, f.cell) <= CAST_RANGE
            })
            .min_by_key(|(i, f)| (sf_game::path::heuristic(me.cell, f.cell), *i))
            .map(|(i, _)| i)
    }

    /// A standing cell [`RETREAT_STEP`] cells away from `enemy`, preferring the direction of the
    /// avatar's own figures, else straight away from the enemy.
    fn retreat_cell(&self, world: &World, avatar: u16, enemy: u16) -> Option<Cell> {
        let me = world.figure(avatar)?;
        let enemy_cell = world.figure(enemy)?.cell;
        // Toward the nearest own non-avatar figure (an army is the safest cover), else away.
        let cover = world
            .figures()
            .filter(|(i, f)| {
                *i != avatar
                    && !f.is_free()
                    && f.owner == me.owner
                    && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
            })
            .min_by_key(|(i, f)| (sf_game::path::heuristic(me.cell, f.cell), *i))
            .map(|(_, f)| f.cell);
        let away = away_from(me.cell, enemy_cell, RETREAT_STEP);
        let want = cover.unwrap_or(away);
        world
            .free_standing_near(want, 0, RETREAT_STEP)
            .or_else(|| world.free_standing_near(away, 0, RETREAT_STEP))
    }

    /// The first offensive spell the bar can cast at `target` now.
    fn pick_offensive(&self, world: &World, caster: u16, target: u16) -> Option<u16> {
        world.combat_spells(caster).into_iter().find(|spell| {
            world
                .handlers
                .spells
                .row(*spell)
                .is_some_and(|row| row.relation == relation::ENEMY)
                && world.can_cast(caster, *spell, target).is_ok()
        })
    }

    /// The first healing spell the bar can cast on the caster now.
    fn pick_heal(&self, world: &World, caster: u16) -> Option<u16> {
        world.combat_spells(caster).into_iter().find(|spell| {
            world.handlers.spells.row(*spell).is_some_and(|row| {
                matches!(row.line, 2 | 45 | 144 | 166)
                    && world.can_cast(caster, *spell, caster).is_ok()
            })
        })
    }

    fn cast(&self, world: &mut World, caster: u16, spell: u16, target: u16) -> bool {
        let position = world
            .handlers
            .spells
            .row(spell)
            .is_some_and(is_position_spell);
        if position {
            let Some(cell) = world.figure(target).map(|f| f.cell) else {
                return false;
            };
            world.try_order_cast_at(caster, spell, cell).is_ok()
        } else {
            world.try_order_cast(caster, spell, target).is_ok()
        }
    }
}

/// The campaign player's RTS seat and its hero tactics.
pub struct HonestPlayer {
    owner: u16,
    /// The economy/army/hero-summon seat (its avatar commands are dropped, AI-02-07).
    seat: Skirmish,
    tactics: HeroTactics,
    /// Orders given to the player's own figures near the avatar (the warband).
    warband_orders: u32,
    /// Times the hero's level-up points were spent (the report).
    point_spends: u32,
}

impl HonestPlayer {
    /// Build the player for `owner` at `home`: the plan board (so the seat can build) and an
    /// `sf-ai` seat that runs the economy, the army and the hero summons but not the avatar.
    pub fn new(
        world: &mut World,
        owner: u16,
        home: Cell,
        plan_kit: Option<&sf_game::rts::PlanKit>,
        rune_kit: &[(sf_game::heroes::BoardSlot, u16)],
    ) -> HonestPlayer {
        let race = sf_ai::home_race(world, home).unwrap_or(1);
        if let Some(kit) = plan_kit {
            world.apply_plan_kit(owner, kit);
        }
        // The campaign starter kit's rune board (HERO-01-02): the rune heroes the seat summons.
        if !rune_kit.is_empty() {
            world.start_rune_board(owner, rune_kit);
        }
        let mut seat = Skirmish::new(1);
        seat.add_seat(
            world,
            SeatSetup {
                owner,
                race,
                home,
                difficulty: Difficulty::Hard,
                control_avatar: false,
            },
            Vec::new(),
        );
        // The world keeps a fog grid for the seat (what it may see), without touching the sim's
        // stream (a campaign's stream is the engine's, CORE-01-11).
        seat.watch(world);
        HonestPlayer {
            owner,
            seat,
            tactics: HeroTactics::new(),
            warband_orders: 0,
            point_spends: 0,
        }
    }

    pub fn owner(&self) -> u16 {
        self.owner
    }

    /// The tick boundary: the RTS seat (economy, army, hero summons) acts before the sim steps.
    pub fn before_tick(&mut self, world: &mut World) {
        self.seat.before_tick(world);
    }

    /// Whether the avatar is falling back (the planner holds its goal order while it does).
    pub fn retreating(&self) -> bool {
        self.tactics.retreating()
    }

    /// The hero's own tactics for one planner decision (see [`HeroTactics::hero_step`]).
    pub fn hero_step(
        &mut self,
        world: &mut World,
        avatar: u16,
        target: Option<u16>,
    ) -> Option<String> {
        self.tactics.hero_step(world, avatar, target)
    }

    /// The spells cast, retreats made and heals cast, for the report.
    pub fn casts(&self) -> u32 {
        self.tactics.casts
    }

    pub fn retreats(&self) -> u32 {
        self.tactics.retreats
    }

    pub fn heals(&self) -> u32 {
        self.tactics.heals
    }

    /// Orders given to the warband (the player's own figures near the avatar).
    pub fn warband_orders(&self) -> u32 {
        self.warband_orders
    }

    /// Spend the hero's level-up points on a fixed plan: the default hero is a black mage
    /// (`AvatarChoice::default`), so its main attributes are Charisma and Wisdom, taken in turn;
    /// ability points raise the first known spell line the engine allows (the hero then casts
    /// what it learned through [`HeroTactics`]). What a player does on the character sheet, and
    /// nothing the world would not accept (`World::spend_stat_point`/`spend_ability_point`).
    pub fn spend_points(&mut self, world: &mut World, avatar: u16) -> Option<String> {
        let owner = world.figure(avatar)?.owner;
        let progress = world.xp.hero(owner)?;
        let mut notes = Vec::new();
        let mut stat_points = progress.stat_points;
        while stat_points > 0 {
            // Charisma first, then Wisdom, and so on: the black mage's two main attributes.
            let id = if stat_points % 2 == 0 {
                sf_game::AttributeId::Charisma
            } else {
                sf_game::AttributeId::Wisdom
            };
            if !world.spend_stat_point(owner, id) {
                break;
            }
            notes.push(format!("stat point -> {id:?}"));
            stat_points -= 1;
        }
        let mut ability_points = world.xp.hero(owner).map_or(0, |p| p.ability_points);
        while ability_points > 0 {
            let slots = world.xp.abilities(owner).map(<[[u8; 3]]>::to_vec);
            let Some(slots) = slots else {
                break;
            };
            let mut raised = false;
            for slot in 0..slots.len() {
                if world.ability_raise(owner, slot).is_some_and(|r| r.allowed)
                    && world.spend_ability_point(owner, slot)
                {
                    let entry = slots.get(slot).copied().unwrap_or([0; 3]);
                    notes.push(format!(
                        "ability point -> school {} line {} to {}",
                        entry[0],
                        entry[1],
                        entry[2].saturating_add(1)
                    ));
                    raised = true;
                    break;
                }
            }
            if !raised {
                break;
            }
            ability_points -= 1;
        }
        if notes.is_empty() {
            None
        } else {
            self.point_spends += 1;
            Some(format!("hero points spent: {}", notes.join(", ")))
        }
    }

    /// How many times the hero's level-up points were spent (the report).
    pub fn point_spends(&self) -> u32 {
        self.point_spends
    }

    /// The RTS seat's counts, for the report.
    pub fn seat_stats(&self) -> serde_json::Value {
        let seat = self.seat.seat(self.owner);
        serde_json::json!({
            "commands": seat.map(|s| s.stats.commands).unwrap_or(0),
            "refused": seat.map(|s| s.stats.refused).unwrap_or(0),
            "by_kind": seat.map(|s| s.stats.by_kind.clone()).unwrap_or_default(),
        })
    }

    /// Orders the player's own figures near the avatar (the map's `ChangeOwner` troops and the
    /// seat's summoned rune heroes) as a player's select-all does: attack the goal's target, or
    /// march with the avatar to its goal. This is the honest player's army, not an assist: every
    /// order is the same `World::order_*` a click sends. Returns how many figures were given an
    /// order. Only figures in the avatar's walk sector and within [`WARBAND_RADIUS`] take part.
    pub fn warband_step(
        &mut self,
        world: &mut World,
        avatar: u16,
        target: Option<u16>,
        goal: Option<Cell>,
    ) -> u32 {
        let Some(me) = world.figure(avatar).cloned() else {
            return 0;
        };
        if me.has_flag(figure_flags::DEAD) {
            return 0;
        }
        let sector = world.grid.sector(me.cell);
        let units: Vec<u16> = world
            .figures()
            .filter(|(i, f)| {
                *i != avatar
                    && !f.is_free()
                    && f.owner == me.owner
                    && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                    && world.grid.sector(f.cell) == sector
                    && sf_game::path::heuristic(f.cell, me.cell) <= WARBAND_RADIUS
            })
            .map(|(i, _)| i)
            .take(WARBAND_UNITS)
            .collect();
        let mut ordered = 0;
        for unit in units {
            if let Some(target) = target {
                let already = world.figure(unit).is_some_and(|f| {
                    (f.job.target.kind == 1 && f.job.target.index == target)
                        || (f.next_job.target.kind == 1 && f.next_job.target.index == target)
                });
                if !already {
                    world.order_attack(unit, target);
                    ordered += 1;
                }
            } else if let Some(cell) = goal {
                if let Some(to) = world.standing_place_near(unit, cell, 6) {
                    let already = world
                        .figure(unit)
                        .is_some_and(|f| f.destination == to || f.cell == to);
                    if !already {
                        world.order_walk(unit, to, true);
                        ordered += 1;
                    }
                }
            }
        }
        self.warband_orders += ordered;
        ordered
    }
}

/// Life in percent of the maximum.
fn life_pct(f: &sf_game::Figure) -> i32 {
    let max = i32::from(f.stats.life.max().max(1));
    (f.stats.life.current().clamp(0, max) * 100) / max
}

/// The cell `d` cells from `from` along the direction away from `threat`, clamped to the grid.
fn away_from(from: Cell, threat: Cell, d: u16) -> Cell {
    let dx = f32::from(from.x) - f32::from(threat.x);
    let dy = f32::from(from.y) - f32::from(threat.y);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return from;
    }
    let step = f32::from(d).min(len);
    let x = (f32::from(from.x) + dx / len * step).round();
    let y = (f32::from(from.y) + dy / len * step).round();
    Cell::new(
        x.clamp(1.0, 1022.0).max(0.0) as u16,
        y.clamp(1.0, 1022.0).max(0.0) as u16,
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A retreat step goes straight away from the threat, its length capped by the gap.
    #[test]
    fn a_retreat_steps_away_from_the_threat() {
        // Enemy to the west: the step goes east by 8.
        assert_eq!(
            away_from(Cell::new(50, 50), Cell::new(40, 50), 8),
            Cell::new(58, 50)
        );
        // Diagonal: 8 cells along the unit direction (5.66, 5.66 -> 6, 6).
        let d = away_from(Cell::new(50, 50), Cell::new(40, 40), 8);
        assert_eq!(d, Cell::new(56, 56));
        // A threat on the same cell: no direction, stay put.
        assert_eq!(
            away_from(Cell::new(50, 50), Cell::new(50, 50), 8),
            Cell::new(50, 50)
        );
    }

    /// Life percent clamps to 0..100.
    #[test]
    fn life_percent_is_bounded() {
        let mut f = sf_game::Figure::default();
        f.stats.life.base = 100;
        f.stats.life.used = 0;
        assert_eq!(life_pct(&f), 100);
        f.stats.life.used = 250;
        assert_eq!(life_pct(&f), 0);
    }
}

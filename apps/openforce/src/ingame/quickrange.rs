// SPDX-License-Identifier: GPL-3.0-or-later
//! How far the quick spell bar's target lies outside each spell's range, and whether the caster
//! can see the target cell at all (round 64, hud2; QUICKSPELL-01-02b).
//!
//! The engine's list builder (0x00965071) stores, per listed spell, the distance outside the
//! spell's `[min, max]` range between the column's caster and the target (the engine's octagonal
//! distance `long + short * 13 / 32`, 0x00699EB0); the painter (0x009F0DD0) shrinks the icon and
//! greys it far out of range ([`sf_ui::hud::quick_reach_look`]). Every listed spell carries its
//! distance, an enemy spell too (tips213: both relation arms of 0x00965071 store it).
//! The same lists hold each character's weapon attack on a selected enemy (QUICKSPELL-01-10).
//!
//! The same builder casts a **fresh look** for every arm before it writes the entry's display
//! bits (QUICKSPELL-01-02b): unless the player record's mask-4 byte skips the look, a sight field
//! is cast from the column's caster at the spell row's min and max range with the figure's eye
//! 0xAF (0x00750C25 through 0x00750B96, AI-01-23) and the entry takes `0x100000` when the target
//! cell is not in it. The painter reads that bit (its flags' `0x10`) as a fourth blocked state:
//! like 0x40000 and 0x80000 it dims the cell, and it carries the hint string **0x202** - but only
//! in the column of the avatar steered in the shoulder view (camera mode `+0x76F8` == 2, its
//! figure at `+0x76FC`).

use sf_game::ai::EYE;
use sf_game::{Cell, World};
use sf_ui::hud::{QuickAttack, QUICK_SPELL_COLUMNS};

use super::GameUi;

/// The excess of `distance` over the `[min, max]` range: how far outside it is, 0 inside.
pub fn range_excess(distance: u32, min: u16, max: u16) -> u16 {
    let excess = if distance < u32::from(min) {
        u32::from(min) - distance
    } else if distance > u32::from(max) {
        distance - u32::from(max)
    } else {
        0
    };
    u16::try_from(excess).unwrap_or(u16::MAX)
}

/// What an attack cell of the bar strikes: the one selected enemy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttackTarget {
    Figure(u16),
    Building(u16),
    /// A monument or bindstone (map object id; the attack `0xFB8`, QUICKSPELL-01-10).
    Monument(u16),
}

/// The figure cannot start an attack now (0x006E0770): it runs one of the jobs 7, 0x2B, 0x67 or
/// 0x8A, or job 0x27 for a spell.
fn cannot_act(f: &sf_game::Figure) -> bool {
    match f.job.id.0 {
        7 | 0x2B | 0x67 | 0x8A => true,
        0x27 => f.job.action_type != 0 && f.job.action_type < 10_000,
        _ => false,
    }
}

/// The excess of a character's attack cell on a target `distance` away (0x00965071): the blow's
/// and the shot's ranges are both tested and the nearer one stays, the shot when equal. A blow
/// more than 100 cells out of reach is not listed (0x009E3140); a character without a weapon
/// has no cell.
fn attack_excess(f: &sf_game::Figure, distance: u32) -> Option<(u16, sf_game::figure::Weapon)> {
    let excess = |w: &sf_game::figure::Weapon| range_excess(distance, w.min_range, w.max_range);
    let blow = f.has_blow_action().then(|| (excess(&f.melee), f.melee));
    let shot = f.shoots.then(|| (excess(&f.ranged), f.ranged));
    match (blow, shot) {
        (Some(b), Some(s)) if b.0 >= s.0 => Some(s),
        (Some(b), _) => (b.0 <= 100).then_some(b),
        (None, shot) => shot,
    }
}

impl GameUi {
    /// Work out the attack cell of every quick-bar column for `target` (`None`: no enemy is the
    /// bar's target). A column gains or loses its cell with the next listing of the bar, which
    /// this asks for.
    pub fn set_quick_attack(&mut self, world: &World, hero: u16, target: Option<AttackTarget>) {
        let mut cells: [Option<(QuickAttack, bool)>; QUICK_SPELL_COLUMNS] = Default::default();
        let at = target.and_then(|t| match t {
            AttackTarget::Figure(t) => world
                .figure(t)
                .filter(|f| !f.has_flag(sf_game::figure::figure_flags::UNKILLABLE))
                .map(|f| f.cell),
            AttackTarget::Building(b) => world
                .rts
                .records
                .get(&b)
                .filter(|r| r.health > 0)
                .map(|r| r.cell),
            AttackTarget::Monument(object) => world.rts.monuments.get(&object).map(|m| m.cell),
        });
        if let Some(at) = at {
            self.sight_target(at);
            let bar = world.local_quick_bar();
            for (column, cell) in cells.iter_mut().enumerate() {
                let figure = if column == 0 {
                    Some(hero)
                } else {
                    bar.get(column)
                        .and_then(Option::as_ref)
                        .and_then(|c| c.figure)
                };
                let Some(f) = figure.and_then(|i| world.figure(i)) else {
                    continue;
                };
                let distance = sf_game::path::heuristic(f.cell, at);
                let Some((excess, weapon)) = attack_excess(f, distance) else {
                    continue;
                };
                let seen = self.sees_from(world, f.cell, weapon.min_range, weapon.max_range, at);
                let attack = QuickAttack {
                    row: 0,
                    excess,
                    ready: !cannot_act(f),
                };
                *cell = Some((attack, seen));
            }
        }
        if cells.map(|c| c.is_some()) != self.quick_attack.map(|c| c.is_some()) {
            self.quick_seen = None;
        }
        self.quick_attack = cells;
    }

    /// Whether quick-bar column `column` lists the attack cell.
    pub(super) fn attack_listed(&self, column: usize) -> bool {
        self.quick_attack.get(column).is_some_and(Option::is_some)
    }

    /// Whether quick-bar cell `(column, row)` is the column's attack cell.
    pub fn is_attack_cell(&self, column: usize, row: usize) -> bool {
        self.hud.quick_attack(column).is_some_and(|a| a.row == row)
    }

    /// The attack cell of the avatar's column for the scenario probes.
    pub fn quick_attack_first(&self) -> Option<QuickAttack> {
        self.hud.quick_attack(0)
    }

    /// Whether column `column`'s attack cell takes a click.
    pub fn quick_attack_ready(&self, column: usize) -> bool {
        self.hud.quick_attack_ready(column)
    }

    /// The first cell of the avatar column's distance outside its spell's range (`None`: the
    /// cell is empty), for the scenario probes.
    pub fn quick_reach_first(&self) -> Option<u16> {
        self.hud.quick_reach(0).first().copied().flatten()
    }

    /// The first cell of the avatar column's out-of-sight marker (`Some(false)`: the caster does
    /// not see the target cell, the engine's 0x100000), for the scenario probes.
    pub fn quick_sight_first(&self) -> Option<bool> {
        self.hud.quick_sight(0).first().copied().flatten()
    }

    /// Refresh the quick bar's per-cell range distances and sight markers for `target` (the bar's
    /// target figure in target mode, `None` otherwise: no cell carries either).
    ///
    /// A sight field is expensive (a horizon sweep the size of the spell's range), so the fields
    /// are cached by the caster's cell and the row's `[min, max]`: a standing caster between two
    /// frames re-uses them. The cache is ours (a cost, not a rule) and is dropped whenever the
    /// target changes or it grows past [`SIGHT_CACHE_CAP`].
    ///
    /// `direct`: the avatar is steered in the shoulder view, which blocks its cells out of range
    /// and out of sight. The attack cells ([`GameUi::set_quick_attack`]) go under the spells the
    /// bar lists now.
    pub fn set_quick_ranges(
        &mut self,
        world: &World,
        hero: u16,
        target: Option<u16>,
        direct: bool,
    ) {
        let mut reach: [Vec<Option<u16>>; sf_ui::hud::QUICK_SPELL_COLUMNS] = Default::default();
        let mut sight: [Vec<Option<bool>>; sf_ui::hud::QUICK_SPELL_COLUMNS] = Default::default();
        let target_cell = target.and_then(|t| world.figure(t)).map(|f| f.cell);
        if let Some(target_cell) = target_cell {
            self.sight_target(target_cell);
            let bar = world.local_quick_bar();
            for (column, (cells, seen)) in reach.iter_mut().zip(sight.iter_mut()).enumerate() {
                let (caster, items): (Option<u16>, Vec<u16>) = if column == 0 {
                    (
                        Some(hero),
                        world.spell_memory(sf_game::avatar::HERO_OWNER, 0).to_vec(),
                    )
                } else {
                    match bar.get(column).and_then(Option::as_ref) {
                        Some(c) => (c.figure, c.items.clone()),
                        None => (None, Vec::new()),
                    }
                };
                let Some(caster_cell) = caster.and_then(|c| world.figure(c)).map(|f| f.cell) else {
                    continue;
                };
                let distance = sf_game::path::heuristic(caster_cell, target_cell);
                let listed = self.quick_map.get(column).map_or(0, Vec::len);
                for row in 0..listed {
                    let item = items.get(self.quick_source(column, row)).copied();
                    let spell_row = item
                        .and_then(|i| world.handlers.spells.spell_of_item(i))
                        .and_then(|s| world.handlers.spells.row(s));
                    cells.push(spell_row.map(|r| range_excess(distance, r.min_range, r.max_range)));
                    // The sight leg is cast for every arm, whatever the spell's relation: the bit
                    // is the entry test's, not the distance flag's (QUICKSPELL-01-02b).
                    seen.push(spell_row.map(|r| {
                        self.sees_from(world, caster_cell, r.min_range, r.max_range, target_cell)
                    }));
                }
            }
        }
        let mut attack: [Option<QuickAttack>; QUICK_SPELL_COLUMNS] = Default::default();
        for (column, cell) in attack.iter_mut().enumerate() {
            let Some((state, sees)) = self.quick_attack.get(column).copied().flatten() else {
                continue;
            };
            let row = self.quick_map.get(column).map_or(0, Vec::len);
            *cell = Some(QuickAttack { row, ..state });
            if let Some(seen) = sight.get_mut(column) {
                seen.resize(row, None);
                seen.push(Some(sees));
            }
        }
        if self.hud.set_quick_reach(reach)
            | self.hud.set_quick_sight(sight)
            | self.hud.set_quick_attack(attack)
            | self.hud.set_quick_direct(direct)
        {
            // The reach marks sit on the quick bar's columns and the spell row: the panel's
            // boxes, not the picture (O5-43).
            self.invalidate_panel();
        }
    }

    /// The bar's target stands on `cell`: another cell than before drops the kept sight fields.
    fn sight_target(&mut self, cell: Cell) {
        if self.quick_sight_target != Some(cell) {
            self.quick_sight_cache.clear();
            self.quick_sight_target = Some(cell);
        }
    }

    /// Whether a look cast from `at` over the row's `[min, max]` range sees `cell` (the mask-4
    /// skip of the player record is not modelled: our player record keeps no such byte).
    fn sees_from(&mut self, world: &World, at: Cell, min: u16, max: u16, cell: Cell) -> bool {
        let key = (at.x, at.y, min, max);
        if !self.quick_sight_cache.contains_key(&key) {
            if self.quick_sight_cache.len() >= SIGHT_CACHE_CAP {
                self.quick_sight_cache.clear();
            }
            let field = world.sight_field(at, max.max(1), min, EYE);
            self.quick_sight_cache.insert(key, field);
        }
        self.quick_sight_cache
            .get(&key)
            .is_none_or(|field| field.sees(cell))
    }
}

/// How many sight fields the bar keeps (ours: a cost bound, the engine re-casts every update).
const SIGHT_CACHE_CAP: usize = 48;

#[cfg(test)]
mod tests {
    use super::{attack_excess, cannot_act, range_excess};
    use sf_game::ai::EYE;
    use sf_game::map::{cell_flags, MapGrid};
    use sf_game::{Cell, JobTable, World};

    /// The arm's look: a field from `at` at the row's max radius and min distance, eye 0xAF
    /// (0x00750C25), asked whether it holds `cell`.
    fn sees(world: &World, at: Cell, min: u16, max: u16, cell: Cell) -> bool {
        world.sight_field(at, max.max(1), min, EYE).sees(cell)
    }

    #[test]
    fn the_excess_is_the_distance_outside_the_range() {
        // A spell with range 2..15: inside it nothing, short of it the shortfall, past it the rest.
        assert_eq!(range_excess(8, 2, 15), 0);
        assert_eq!(range_excess(1, 2, 15), 1);
        assert_eq!(range_excess(20, 2, 15), 5);
        assert_eq!(range_excess(2, 2, 15), 0);
        assert_eq!(range_excess(15, 2, 15), 0);
    }

    /// QUICKSPELL-01-10: which weapon's distance the attack cell shows, and who has a cell.
    #[test]
    fn the_attack_cell_takes_the_weapon_that_is_nearer_to_reach() {
        let weapon = |min_range, max_range| sf_game::figure::Weapon {
            min_damage: 1,
            max_damage: 2,
            min_range,
            max_range,
            ..Default::default()
        };
        let mut f = sf_game::Figure::default();
        assert_eq!(attack_excess(&f, 5), None, "unarmed");
        f.melee = weapon(1, 2);
        assert_eq!(attack_excess(&f, 2).map(|e| e.0), Some(0));
        assert_eq!(attack_excess(&f, 102).map(|e| e.0), Some(100));
        assert_eq!(attack_excess(&f, 103), None, "a far blow is not listed");
        f.ranged = weapon(3, 20);
        f.shoots = true;
        assert_eq!(attack_excess(&f, 15).map(|e| e.0), Some(0));
        assert_eq!(attack_excess(&f, 1).map(|e| e.0), Some(0), "the blow");
        assert_eq!(attack_excess(&f, 150).map(|e| e.0), Some(130), "the shot");
        assert!(!cannot_act(&f));
        f.job.id = sf_game::job::JobId(0x2B);
        assert!(cannot_act(&f));
    }

    /// QUICKSPELL-01-02b: the look reaches the spell's range and no further, and a raised blocked
    /// cell hides what stands behind it (0x00750C25's horizon sweep).
    #[test]
    fn the_look_sees_within_the_range_and_not_through_a_wall() {
        let world = World::new(MapGrid::flat(48), JobTable::from_millis(&[]));
        let from = Cell::new(8, 8);
        assert!(sees(&world, from, 2, 15, Cell::new(12, 8)));
        assert!(sees(&world, from, 2, 15, from), "its own cell");
        assert!(
            !sees(&world, from, 2, 15, Cell::new(30, 30)),
            "past the look's radius: the target cell is not in the field"
        );
        // A building's blocked cell between them: its top is raised by 500 (0x0075083D) and the
        // cell behind it sits below the horizon.
        let mut walled = World::new(MapGrid::flat(48), JobTable::from_millis(&[]));
        assert!(walled.grid.set_dynamic(
            Cell::new(10, 8),
            cell_flags::BLOCKED | cell_flags::BUILDING,
            0,
            0
        ));
        assert!(
            sees(&walled, from, 0, 15, Cell::new(9, 8)),
            "before the wall"
        );
        assert!(
            !sees(&walled, from, 0, 15, Cell::new(12, 8)),
            "the wall hides the cell behind it"
        );
        // The arm's minimum range is the look's own: a cell nearer than the spell's minimum is
        // not in the field either, so a spell with a minimum range marks a close target unseen.
        assert!(!sees(&walled, from, 2, 15, Cell::new(9, 8)));
    }
}

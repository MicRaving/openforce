// SPDX-License-Identifier: GPL-3.0-or-later
//! The bindstone's bullet (WORLD-01-6): a bindstone hostile to a player shoots that player's
//! avatar and rune heroes when they stand inside its ring.
//!
//! Every 16th tick, while the world clock is below the first midnight (`0x27D9`) **and** the
//! state block's option word is set, the engine's figure trigger (0x0070116A) walks each player's
//! six figure slots - the avatar (0x006793D0) and the five rune heroes (0x00679210) - against
//! every map special of kind `0x301` (0x006FEB80) that is hostile to the figure (0x0069B5E0). A
//! hostile bindstone with a slot record (0x00755060) whose nearest slot cell (0x006BBC60, set per
//! 0x006FED60) is within 61 cells (0x00699EB0) fires one shot: a share of the figure's **current**
//! life and mana by the distance band - under 45 cells 20 %, 49 16 %, 52 12 %, 55 8 %, 61 4 %, each
//! `(current * 100 + 50) * share / 10000`, kept one below the current value - faded after tick
//! `0x1518` by `(0x27D8 - tick) / 0x12C0`.
//!
//! The shot is effect record `0x21` (33, `kGdEffectMonumentBullet`, 0x006DC880) with the amounts in
//! its package (0x006DDB30, keys `0x1E` life and `0x21` mana), length 15 ticks. The effects stage
//! (0x006DE330) lands it on the first tick with `start + length < now` through 0x006DCBA0's
//! single-target arm (`0x33 = 1`): a ranged blow with **no attacker** - `deal_damage(0, target,
//! life, is_spell 0, is_ranged 1, 0)` - then effect `0x22` (34, `kGdEffectMonumentHitFigure`) on
//! the figure for 20 ticks and the mana drained through the mana-used thunk 0x006B5B60.
//!
//! **The option word.** 0x006FEBA0 reads `+0x14` of the clock/state block (CORE-01-05), not a map
//! option: the block's constructor 0x006AC6B0 starts it at 0, the save carries it (writer
//! 0x006AD350, reader 0x006ACF50) and its only runtime setter 0x006AD540 is called once by
//! `CAppSession::StartPlatform` 0x005BB650 with 0 when the net layer's mode (0x005F9650/0x005F8ED0
//! on the session's `CNetMain`) is 1 - the single-player loopback client - and 1 for every other
//! mode. So a single-player game never fires the pass (trace T-001: the word stayed 0 for 11,511
//! ticks); a LAN or THQNO game does. [`World::set_monument_bullets`] is that word: the session
//! hands it in, and the default is the single player's 0.

use crate::buildings::engine_distance;
use crate::campaign::BINDSTONE_OBJECT;
use crate::effects::EffectAt;
use crate::figure::{figure_flags, Cell, Figure, KIND_AVATAR};
use crate::rts::Monument;
use crate::spells::Blow;
use crate::world::World;

/// The first midnight: `tick < 0x27D9` gates the pass (WORLD-01-5's day clock, 0x006ACEB0).
pub const PASS_UNTIL: u64 = 0x27D9;

/// Ticks between two pulses: `tick % 0x10 == 0`.
pub const PULSE: u64 = 16;

/// The tick the share starts fading (`0x1518 < tick`, the decompiled guard).
pub const FADE_FROM: u64 = 0x1518;

/// The tick the fade reaches zero (`0x27D8`).
pub const FADE_ZERO: u64 = 0x27D8;

/// The fade's divisor (`0x12C0`).
pub const FADE_SPAN: u64 = 0x12C0;

/// A shot longer than this many ticks lands: effect 0x21's length `0xF`; the effects stage lands
/// it on the first tick with `start + length < now`.
pub const FLIGHT: u64 = 0xF;

/// The landing's follow-up record's length (`0x22` with `0x14`).
pub const HIT_LENGTH: u32 = 20;

/// One shot in flight: the effects stage's record of kind `0x21`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shot {
    /// The last tick before the landing: the effects stage lands it on the first tick with
    /// `start + FLIGHT < tick`, and it is stored as `start + FLIGHT`.
    pub due: u64,
    /// The bindstone it came from (the record's source entity; our cell stand-in).
    pub from: Cell,
    /// The figure it flies at (key `0x1A`).
    pub target: u16,
    /// The life amount (key `0x1E`), spent as a ranged blow at the landing.
    pub life: u16,
    /// The mana amount (key `0x21`), added to the figure's mana-used word at the landing.
    pub mana: u16,
}

/// The share, in percent, of the figure's current life and mana a shot at `distance` cells carries
/// (0x0070116A's band ladder): 20 under 45 cells, 16 under 49, 12 under 52, 8 under 55, 4 under
/// 61, and 0 at 61 or more (the pass's own `distance < 0x3D` gate).
pub fn band_share(distance: u16) -> u32 {
    match distance {
        0x00..=0x2C => 20,
        0x2D..=0x30 => 16,
        0x31..=0x33 => 12,
        0x34..=0x36 => 8,
        0x37..=0x3C => 4,
        _ => 0,
    }
}

/// The amount a band carries: `(current * 100 + 50) * share / 10000`, truncated to a word as the
/// engine's 16-bit store is.
pub fn band_amount(current: u16, share: u32) -> u16 {
    let amount = (u64::from(current) * 100 + 50) * u64::from(share) / 10_000;
    u16::try_from(amount).unwrap_or(u16::MAX)
}

/// The amount kept below the current value (`if current <= amount { amount -= 1 }`): a shot can
/// neither kill a figure nor empty its mana.
pub fn below_current(amount: u16, current: u16) -> u16 {
    if amount != 0 && current <= amount {
        amount - 1
    } else {
        amount
    }
}

/// The amount as the clock fades it: unchanged up to `0x1518`, then
/// `amount * (0x27D8 - tick) / 0x12C0`.
pub fn faded(amount: u16, tick: u64) -> u16 {
    if tick <= FADE_FROM {
        return amount;
    }
    let left = FADE_ZERO.saturating_sub(tick);
    let scaled = u64::from(amount) * left / FADE_SPAN;
    u16::try_from(scaled).unwrap_or(u16::MAX)
}

impl World {
    /// The state block's option word (0x006FEBA0, `+0x14`; CORE-01-05) that gates the bindstone's
    /// bullets. `false` is the single player's value, which `CAppSession::StartPlatform`
    /// (0x005BB650 -> 0x006AD540) writes for the loopback net mode 1.
    pub fn monument_bullets(&self) -> bool {
        self.monument_bullets_on
    }

    /// Set the option word: a networked session (LAN or THQNO) hands in `true`, a single-player
    /// one `false` (0x005BB650's branch).
    pub fn set_monument_bullets(&mut self, on: bool) {
        self.monument_bullets_on = on;
    }

    /// The bindstone's bullet pass (0x0070116A's second extra block), run at the end of
    /// [`World::regen_pass`]: the trigger's pulse first, then the effects stage's landing - the
    /// engine's order inside one tick, so a pulse on a tick that also lands an older shot reads
    /// the life and mana the landing has not touched yet.
    pub(crate) fn monument_bullet_pass(&mut self) {
        self.monument_bullet_pulse();
        self.land_monument_bullets();
    }

    /// The 16-tick pulse: every hostile bindstone in range of an avatar or hero spawns one shot
    /// (0x0070116A's `tick % 0x10 == 0`, `tick < 0x27D9`, the option word).
    fn monument_bullet_pulse(&mut self) {
        if !self.monument_bullets_on {
            return;
        }
        let tick = self.tick;
        if tick >= PASS_UNTIL || !tick.is_multiple_of(PULSE) {
            return;
        }
        let mut shots: Vec<Shot> = Vec::new();
        for index in self.bullet_checkers() {
            let Some(figure) = self.figure(index).cloned() else {
                continue;
            };
            if figure.is_free() || figure.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
            {
                continue;
            }
            let Some(current_life) = current_life(&figure) else {
                continue;
            };
            let current_mana = current_mana(&figure);
            let objects: Vec<u16> = self
                .rts
                .monuments
                .iter()
                .filter(|(_, m)| m.kind == BINDSTONE_OBJECT)
                .map(|(id, _)| *id)
                .collect();
            for object in objects {
                let Some(monument) = self.rts.monuments.get(&object) else {
                    continue;
                };
                if !self.monument_hostile(&figure, monument) {
                    continue;
                }
                let Some(cell) = self.bullet_slot(object, monument, index, figure.cell) else {
                    continue;
                };
                let share = band_share(engine_distance(figure.cell, cell));
                if share == 0 {
                    continue;
                }
                let life = faded(
                    below_current(band_amount(current_life, share), current_life),
                    tick,
                );
                let mana = faded(
                    below_current(band_amount(current_mana, share), current_mana),
                    tick,
                );
                shots.push(Shot {
                    due: tick + FLIGHT,
                    from: monument.cell,
                    target: index,
                    life,
                    mana,
                });
            }
        }
        for shot in shots {
            // The engine's record: source the special, target the figure, length 15, key 0x33 = 1.
            self.add_visual_effect(
                crate::effects::kind::MONUMENT_BULLET,
                0,
                EffectAt::Cell(shot.from),
                EffectAt::Figure(shot.target),
                u32::try_from(FLIGHT).unwrap_or(u32::MAX),
            );
            self.monument_shots.push(shot);
        }
    }

    /// The figures the engine's six slots hold: each player's avatar (0x006793D0) and its five
    /// rune heroes (0x00679210), ascending by owner. The engine walks its player table and tests
    /// each record's in-use byte (0x006FE5E0); ours names the owners that actually have such a
    /// figure - the only ones whose slots can be non-empty - and reads the avatar and hero figures
    /// from the slots they fill.
    fn bullet_checkers(&self) -> Vec<u16> {
        let mut owners: Vec<u16> = self
            .figures()
            .filter(|(_, f)| {
                f.owner != 0
                    && !f.is_free()
                    && !f.has_flag(figure_flags::DEAD)
                    && f.job.task == KIND_AVATAR
            })
            .map(|(_, f)| f.owner)
            .collect();
        owners.extend(self.heroes.summoned.keys().map(|(player, _)| *player));
        owners.sort_unstable();
        owners.dedup();
        let mut out: Vec<u16> = Vec::new();
        for owner in owners {
            if let Some(avatar) = self.avatar_of(owner) {
                out.push(avatar);
            }
            for slot in 0..crate::heroes::HERO_SLOTS {
                let slot = u8::try_from(slot).unwrap_or(u8::MAX);
                if let Some(figure) = self.heroes.summoned.get(&(owner, slot)) {
                    out.push(*figure);
                }
            }
        }
        out
    }

    /// The hostility test of a special object (0x0069B5E0's kind-3 arm): when the figure has an
    /// owner and the object's slot owner is in another clan (0x00678D30 differs) it is hostile;
    /// otherwise the figure's relation race against race 0 (0x0069B230) decides - below 0 is
    /// hostile. The object must carry a slot record (0x00755060), which [`crate::rts::RtsState::
    /// monuments`] holds.
    fn monument_hostile(&self, figure: &Figure, monument: &Monument) -> bool {
        if figure.owner != 0 && self.clan_of(monument.owner) != self.clan_of(figure.owner) {
            return true;
        }
        self.battle
            .as_ref()
            .is_some_and(|rules| rules.relation(self.relation_race_of(figure), 0) < 0)
    }

    /// The bindstone's slot cell nearest the figure, in the figure's sector and free (0x006BBC60:
    /// the same query the claim's enemy test runs), skipping a cell two zero words stand for
    /// (0x006FED60). `None` when the special has no such slot.
    fn bullet_slot(
        &self,
        object: u16,
        monument: &Monument,
        figure: u16,
        figure_cell: Cell,
    ) -> Option<Cell> {
        let sector = self.grid.sector(figure_cell);
        self.monument_slots(monument)
            .into_iter()
            .filter(|&c| c != Cell::new(0, 0))
            .filter(|&c| self.grid.sector(c) == sector)
            .filter(|&c| !self.slot_held_by_other(c, object, figure))
            .min_by_key(|&c| engine_distance(c, figure_cell))
    }

    /// The effects stage's landing for the bindstone's shots (0x006DCBA0's single-target arm): a
    /// figure that is still alive takes the life amount as a ranged blow with no attacker, the
    /// hit record (`0x22`, 20 ticks) is shown on it, and - while it survived - the mana amount
    /// goes onto its mana-used word.
    fn land_monument_bullets(&mut self) {
        let tick = self.tick;
        let (due, later): (Vec<Shot>, Vec<Shot>) = std::mem::take(&mut self.monument_shots)
            .into_iter()
            .partition(|s| s.due < tick);
        self.monument_shots = later;
        for shot in due {
            let alive_now = |w: &World| {
                w.figure(shot.target).is_some_and(|f| {
                    !f.is_free() && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                })
            };
            if !alive_now(self) {
                continue;
            }
            if shot.life != 0 {
                self.deal_damage_as(0, shot.target, shot.life, false, Blow::Ranged);
            }
            self.add_visual_effect(
                crate::effects::kind::MONUMENT_HIT_FIGURE,
                0,
                EffectAt::Cell(shot.from),
                EffectAt::Figure(shot.target),
                HIT_LENGTH,
            );
            if shot.mana != 0 && alive_now(self) {
                if let Some(f) = self.figure_mut(shot.target) {
                    let used = f.stats.mana.used.saturating_add(shot.mana);
                    f.stats.mana.set_used(used);
                }
            }
        }
    }
}

/// The figure's current life (0x00679350), `None` for a figure whose life block reads empty (the
/// engine's `Life action > 0` eligibility of the regeneration trigger's own rule, FIG-STAT-09).
fn current_life(figure: &Figure) -> Option<u16> {
    let current = figure.stats.life.current();
    (current > 0).then(|| u16::try_from(current).unwrap_or(u16::MAX))
}

/// The figure's current mana (0x006B29C0).
fn current_mana(figure: &Figure) -> u16 {
    u16::try_from(figure.stats.mana.current().max(0)).unwrap_or(0)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::float_cmp
)]
mod tests {
    use super::*;
    use crate::job::JobTable;
    use crate::map::MapGrid;
    use crate::rts::{Monument, SpecialObject};
    use crate::world::GridPlanner;

    const STONE: Cell = Cell::new(30, 30);

    fn stone_world(owner: u16) -> World {
        let mut w = World::new(MapGrid::flat(96), JobTable::from_millis(&[]));
        let special = SpecialObject {
            id: 7,
            kind: BINDSTONE_OBJECT,
            cell: STONE,
            angle: 0,
            capacity: 1,
        };
        let mut m = Monument::placed(&special);
        m.owner = owner;
        w.rts.monuments.insert(7, m);
        w.set_monument_bullets(true);
        w
    }

    /// A rune hero of `owner` on `cell`, with 200 life of 400 and 100 mana of 300 current.
    fn hero(_index: u16, owner: u16, cell: Cell) -> Figure {
        let mut f = Figure {
            owner,
            cell,
            ..Figure::default()
        };
        f.job.task = crate::figure::KIND_HERO;
        f.unit_id = 0x1234;
        f.stats.life.base = 400;
        f.stats.life.used = 200;
        f.stats.mana.base = 300;
        f.stats.mana.used = 200;
        f
    }

    /// Insert a hero and put it on its owner's first free hero slot (the player record's slot
    /// word the engine's pass reads, 0x00679210).
    fn put_hero(w: &mut World, index: u16, owner: u16, cell: Cell) {
        let slot = (0..crate::heroes::HERO_SLOTS)
            .find(|s| {
                let s = u8::try_from(*s).unwrap_or(0);
                !w.heroes.summoned.contains_key(&(owner, s))
            })
            .and_then(|s| u8::try_from(s).ok())
            .unwrap_or(0);
        w.heroes.summoned.insert((owner, slot), index);
        w.insert(index, hero(index, owner, cell));
    }

    /// A cell `dx` cells east of the stone's eastern slot cell (31, 30): the fallback slot ring of
    /// a stone without a footprint table, so the engine distance from (31, 30) is `dx`.
    fn hero_at(dx: u16, dy: u16) -> Cell {
        Cell::new(STONE.x + 1 + dx, STONE.y + dy)
    }

    /// Step the world `n` times and return the hero's `(life used, mana used)`.
    fn run(w: &mut World, index: u16, n: u32) -> (u16, u16) {
        let mut planner = GridPlanner;
        for _ in 0..n {
            w.step(&mut planner);
        }
        let f = w.figure(index).expect("the hero");
        (f.stats.life.used, f.stats.mana.used)
    }

    #[test]
    fn the_band_ladder_is_the_engines() {
        // The engine's own comparison ladder (0x0070116A): `< 0x2D` 20 %, `< 0x31` 16 %, `< 0x34`
        // 12 %, `< 0x37` 8 %, `< 0x3D` 4 %, else nothing.
        assert_eq!(band_share(0), 20);
        assert_eq!(band_share(44), 20);
        assert_eq!(band_share(45), 16);
        assert_eq!(band_share(48), 16);
        assert_eq!(band_share(49), 12);
        assert_eq!(band_share(51), 12);
        assert_eq!(band_share(52), 8);
        assert_eq!(band_share(54), 8);
        assert_eq!(band_share(55), 4);
        assert_eq!(band_share(60), 4);
        assert_eq!(band_share(61), 0);
        assert_eq!(band_share(62), 0);
    }

    #[test]
    fn the_amount_is_the_current_word_scaled_and_kept_below_it() {
        // (current * 100 + 50) * share / 10000.
        assert_eq!(band_amount(100, 20), 20);
        assert_eq!(band_amount(100, 16), 16);
        assert_eq!(band_amount(100, 4), 4);
        assert_eq!(band_amount(1, 20), 0);
        // The keep-below: a 4-life figure in the 20 % band carries 0 (0 stays 0), an amount equal
        // to the current drops by one.
        assert_eq!(below_current(4, 4), 3);
        assert_eq!(below_current(20, 20), 19);
        assert_eq!(below_current(3, 4), 3);
        assert_eq!(below_current(0, 1), 0);
    }

    #[test]
    fn the_fade_runs_from_0x1518_to_the_first_midnight() {
        assert_eq!(faded(20, 0x1518), 20);
        assert_eq!(
            faded(20, 0x1519),
            u16::try_from(20u64 * (0x27D8 - 0x1519) / 0x12C0).unwrap()
        );
        assert_eq!(faded(20, 0x27D8), 0);
        assert_eq!(faded(20, 0x27D9), 0);
    }

    #[test]
    fn a_hero_at_44_cells_loses_the_band_share_of_life_and_mana_and_one_at_62_nothing() {
        let mut w = stone_world(2);
        // engine distance 44 (44, 0): the 20 % band. The hero stands at 200 of 400 life and 100
        // of 300 mana.
        put_hero(&mut w, 5, 1, hero_at(44, 0));
        // engine distance 62: outside the pass.
        put_hero(&mut w, 6, 1, hero_at(62, 0));
        // The pulse needs tick % 16 == 0; the world's first step makes tick 1.
        w.tick = 15;
        let (life, mana) = run(&mut w, 5, 1);
        assert_eq!(
            (life, mana),
            (200, 200),
            "the pulse spawned a bullet, not damage"
        );
        assert_eq!(w.monument_shots.len(), 1, "one shot in flight");
        let shot = w.monument_shots[0];
        assert_eq!(shot.life, 40, "20 % of 200 current life");
        assert_eq!(shot.mana, 20, "20 % of 100 current mana");
        assert_eq!(shot.due, 16 + FLIGHT);
        assert!(w
            .visual_effects
            .iter()
            .any(|(_, r)| r.kind == crate::effects::kind::MONUMENT_BULLET
                && r.target == EffectAt::Figure(5)
                && r.length == FLIGHT as u32));
        // The landing is the first tick after start + 15: tick 32.
        let (life, _) = run(&mut w, 5, 14);
        assert_eq!(life, 200, "nothing lands before start + 16");
        let (life, mana) = run(&mut w, 5, 2);
        assert_eq!(life, 240, "the 40 life arrives at tick 32");
        assert_eq!(mana, 220, "and the 20 mana");
        // Tick 32 is a pulse too: a fresh shot left, computed from the life and mana before the
        // landing moved them (the trigger runs before the effects stage in the engine's tick).
        assert_eq!(w.monument_shots.len(), 1, "the tick-32 pulse fired again");
        assert_eq!(w.monument_shots[0].life, 40);
        assert_eq!(w.monument_shots[0].due, 32 + FLIGHT);
        assert!(w
            .visual_effects
            .iter()
            .any(|(_, r)| r.kind == crate::effects::kind::MONUMENT_HIT_FIGURE
                && r.target == EffectAt::Figure(5)
                && r.length == HIT_LENGTH));
        // The far hero took nothing.
        let f = w.figure(6).unwrap();
        assert_eq!(
            (f.stats.life.used, f.stats.mana.used),
            (200, 200),
            "62 cells is outside the ring"
        );
    }

    #[test]
    fn a_hero_beside_its_own_bindstone_takes_nothing() {
        let mut w = stone_world(1);
        put_hero(&mut w, 5, 1, hero_at(44, 0));
        w.tick = 15;
        let (life, mana) = run(&mut w, 5, 20);
        assert_eq!(
            (life, mana),
            (200, 200),
            "the same clan's stone is no shooter"
        );
        assert!(w.monument_shots.is_empty());
    }

    #[test]
    fn the_pass_needs_the_option_word() {
        let mut w = stone_world(2);
        w.set_monument_bullets(false);
        put_hero(&mut w, 5, 1, hero_at(44, 0));
        w.tick = 15;
        let (life, mana) = run(&mut w, 5, 40);
        assert_eq!((life, mana), (200, 200), "the single player's word is 0");
        assert!(w.monument_shots.is_empty());
    }

    #[test]
    fn no_pulse_at_or_after_the_first_midnight_and_none_off_the_16_tick_grid() {
        let mut w = stone_world(2);
        put_hero(&mut w, 5, 1, hero_at(44, 0));
        // Off the grid: tick 17 is no pulse.
        w.tick = 16;
        run(&mut w, 5, 1);
        assert!(w.monument_shots.is_empty(), "tick 17 % 16 != 0");
        // The first tick at or past the midnight (0x27D9) is not a pulse either, and the gate
        // holds past it.
        w.tick = PASS_UNTIL - 1;
        run(&mut w, 5, 1);
        assert!(w.monument_shots.is_empty(), "tick 0x27D9 is past the gate");
    }

    #[test]
    fn a_shot_never_kills_and_never_empties_the_mana() {
        let mut w = stone_world(2);
        // One life, one mana, at 20 %: the band amounts are 0, and even a figure at 1 point in a
        // band whose amount would equal it keeps one.
        put_hero(&mut w, 5, 1, hero_at(44, 0));
        let f = w.figure_mut(5).unwrap();
        f.stats.life.used = 399; // max 400 -> 1 left
        f.stats.mana.used = 299; // max 300 -> 1 left
        w.tick = 15;
        run(&mut w, 5, 20);
        let f = w.figure(5).unwrap();
        assert_eq!(f.stats.life.current(), 1, "the bullet never kills");
        assert_eq!(f.stats.mana.current(), 1, "nor empties the mana");
        assert!(!f.has_flag(figure_flags::DEAD));

        // A figure at 10 life in the 20 % band: amount 2, so it keeps 8.
        let mut w = stone_world(2);
        put_hero(&mut w, 5, 1, hero_at(44, 0));
        let f = w.figure_mut(5).unwrap();
        f.stats.life.used = 390;
        f.stats.mana.used = 290;
        w.tick = 15;
        run(&mut w, 5, 20);
        assert_eq!(w.figure(5).unwrap().stats.life.current(), 8);
        assert_eq!(w.figure(5).unwrap().stats.mana.current(), 8);
    }

    #[test]
    fn the_shot_landing_does_not_provoke_a_fight() {
        // A ranged blow with no attacker (0x006F4A57's source 0): no hate, no kill credit.
        let mut w = stone_world(2);
        put_hero(&mut w, 5, 1, hero_at(44, 0));
        w.tick = 15;
        run(&mut w, 5, 20);
        let f = w.figure(5).unwrap();
        assert_eq!(f.job.target.index, 0, "the hero took no attacker");
    }

    /// MP-01: the option word and the shots in flight decide future damage, so a world with the
    /// word on hashes them; the single player's word (0) adds nothing to the hash.
    #[test]
    fn the_option_word_enters_the_sync_hash_only_when_it_is_on() {
        let build = || World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let a = build();
        let mut b = build();
        assert_eq!(a.sync_hash(), b.sync_hash(), "two fresh worlds agree");
        b.set_monument_bullets(true);
        assert_ne!(
            a.sync_hash(),
            b.sync_hash(),
            "the word itself is part of the contract"
        );
    }
}

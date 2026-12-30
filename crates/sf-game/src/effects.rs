// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's visual effect records and the freeze condition (EFFECT-01-12..14).
//!
//! The engine keeps a table of effect records (CGdEffect, 2000 slots of 0x2C bytes: type,
//! source, target, position, start tick, stop tick, length, ...; SFSF `SF_GdEffect`). Spells and
//! the cast chain add records (0x006DDC70 and its callers, SPELL-01); the drawing side shows each
//! record with the effect object registered for its type and spell line. A record whose length
//! has run out is gone; a record whose source or target figure is gone (no owner, or released in
//! job 105) is stopped, and a stopped record fades out over [`FADE_TICKS`] (0x006DE230 stamps the
//! stop tick, 0x008AA3B0 fades by it).
//!
//! Here the records only carry what the drawing side reads; none of the sim's rules read them.

use crate::figure::Cell;
use crate::world::World;
use std::collections::BTreeMap;

mod persist;

/// Effect types (`kGdEffect*`, registered at 0x006905C5).
pub mod kind {
    pub const SPELL_CAST: u16 = 1;
    pub const SPELL_HIT_WORLD: u16 = 2;
    pub const SPELL_HIT_TARGET: u16 = 3;
    pub const SPELL_DOT_HIT_TARGET: u16 = 4;
    pub const SPELL_MISS_TARGET: u16 = 5;
    pub const SPELL_RESOLVE: u16 = 6;
    /// A produced worker or army unit comes out of the monument (0x006BEC60, the production
    /// pass's worker and army branches): the register's line-0 row is `MaterializeInMonument`
    /// with `spell_summon_worker` (EFFECT-02-08).
    pub const WORKER_APPEARS: u16 = 8;
    pub const SPELL_TARGET_RESISTED: u16 = 11;
    pub const SPELL_RESOLVE_SELF: u16 = 12;
    pub const METEOR_FALL: u16 = 13;
    pub const METEOR_HIT: u16 = 14;
    pub const BLIZZARD_FALL: u16 = 15;
    pub const BLIZZARD_HIT: u16 = 16;
    pub const STONE_FALL: u16 = 17;
    pub const STONE_HIT: u16 = 18;
    pub const PET_APPEARS: u16 = 19;
    /// A monument was claimed (0x006B9D30 -> 0x006DC880 with 0x15, `kGdEffectMonumentClaimed`):
    /// source and target the special itself, no length - the slot keeps the record's id (+0x10,
    /// 0x00755720) and the reset stops it (0x006BB6E0 -> 0x006BDBC0 -> 0x006DCAA0). The drawing
    /// side keys its row by the special's kind (EFFECT-02-07).
    pub const MONUMENT_CLAIMED: u16 = 21;
    /// `kGdEffectPlayerBind` (`0x1A` = 26): the bind 0x006BAFB0 starts on a bindstone whose
    /// slot carries no effect (+0x10 empty): a stone-to-stone record of length 0 (open-ended,
    /// kept in the slot's +0x10, reset stops it) and, when its byte argument is 0, a
    /// figure-to-stone record of length 20 ticks (the bind burst, `RtsEvent::BindstoneBound`).
    /// The register draws it as `MonumentBind` (EFFECT-02-07, RENDER-02-LIGHTING 10.4).
    pub const PLAYER_BIND: u16 = 26;
    pub const AURA_RESOLVE: u16 = 23;
    pub const PROJECTILE: u16 = 24;
    /// The mindbreaker's standing orb (0x006D8DE0, case building kind 0x67): the register's line-0
    /// row is `TowerMentalIdle`, open-ended (length 0) and kept in the building's x-data key 0x16
    /// (EFFECT-02-10).
    pub const TOWER_MENTAL_IDLE: u16 = 32;
    /// `kGdEffectMonumentBullet` (`0x21` = 33): a bindstone's shot at a player's avatar or hero,
    /// created by the figure trigger 0x0070116A with the life and mana amounts in its package and
    /// a length of 15 ticks (WORLD-01-6). The register's line-0 row is `BindstoneResolve`.
    pub const MONUMENT_BULLET: u16 = 33;
    /// `kGdEffectMonumentHitFigure` (`0x22` = 34): the shot landing on the figure, 20 ticks, made
    /// by the effects stage's 0x006DCBA0 (WORLD-01-6). The register's line-0 row is
    /// `BindstoneHit`.
    pub const MONUMENT_HIT_FIGURE: u16 = 34;
}

/// Ticks a stopped record takes to fade out (0x008AA3B0: `1 - (tick - stop) / 30`).
pub const FADE_TICKS: u64 = 30;

/// The chance, in percent, that a blow of `damage` staggers its target (0x00717E70, called by
/// `deal_damage` 0x006F4A57 before job 111 is entered): the damage is scaled to `damage *
/// 0x640000 / life_max` (a 16.16 fraction of the maximum life, in the engine's 32-bit arithmetic,
/// product and division signed as the original computes them) and read in three bands:
/// - above `0x9FFFF` (more than 10 % of the maximum life): always;
/// - `0x60000..=0x9FFFF` (6 %..10 %): `25 + (d - 0x60000) * 75 / 262144` percent;
/// - `0x20000..=0x5FFFF` (2 %..6 %): `(d - 0x20000) * 25 / 262144` percent;
/// - below `0x20000`: never.
///
/// The engine then staggers when `rand(100) <= chance`. `0` for a target without life (the
/// engine would divide by zero there; a live figure always has some).
pub fn stagger_chance(damage: u16, life_max: u16) -> u16 {
    if life_max == 0 {
        return 0;
    }
    let product = i32::from(damage as i16).wrapping_mul(0x0064_0000);
    let d = product / i32::from(life_max);
    let d = d as u32;
    if d > 0x9_FFFF {
        100
    } else if d > 0x5_FFFF {
        (((d - 0x6_0000) * 0x4B) >> 0x12) as u16 + 0x19
    } else if d > 0x1_FFFF {
        (((d - 0x2_0000) * 0x19) >> 0x12) as u16
    } else {
        0
    }
}

/// Whether a blow staggers, given the engine's one `rand(100)` draw (0x00717E70): a share below
/// the lowest band never does, whatever the draw (the engine returns false there, so a draw of 0
/// against a "chance of 0" below the bands is no stagger); inside a band it is `roll <= chance`.
pub fn staggers(damage: u16, life_max: u16, roll: u16) -> bool {
    if life_max == 0 {
        return false;
    }
    let share = (i32::from(damage as i16).wrapping_mul(0x0064_0000) / i32::from(life_max)) as u32;
    share > 0x1_FFFF && roll <= stagger_chance(damage, life_max)
}

/// Where an effect is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum EffectAt {
    #[default]
    Nothing,
    Figure(u16),
    Cell(Cell),
    /// A map object by its id: the record keeps the reference, as the engine's keeps the
    /// spawner's target block (0x00729B30; SPELL-01-51).
    Object(u16),
}

/// One effect record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisualEffect {
    /// [`kind`].
    pub kind: u16,
    /// The spell line the drawing side looks the effect up by (0 = the type's default).
    pub line: u16,
    /// The spell, when a spell made the record.
    pub spell: u16,
    /// The spell table slot that spawned the record (the engine's field 0x11, 0x00729B30;
    /// 0 = no slot): the slot's effect list at `+0x6E` holds exactly these, and the spell's end
    /// stops them all (0x0074B030, SPELL-01-46). Saved with the records (extras version 22).
    pub slot: u16,
    pub source: EffectAt,
    pub target: EffectAt,
    /// The tick the record began.
    pub start: u64,
    /// Its length in ticks (0: until it is stopped).
    pub length: u32,
    /// The tick it was stopped, when it was.
    pub stopped: Option<u64>,
}

impl VisualEffect {
    /// The tick its length runs out (`start` for a record without a length).
    pub fn end(&self) -> u64 {
        self.start + u64::from(self.length)
    }

    /// How much of it shows at `tick` (with the frame's fraction): 1 until it is stopped, then
    /// falling to 0 over [`FADE_TICKS`].
    pub fn alpha(&self, tick: f64) -> f32 {
        match self.stopped {
            None => 1.0,
            Some(at) => {
                let since = (tick - at as f64).max(0.0);
                (1.0 - since / FADE_TICKS as f64).clamp(0.0, 1.0) as f32
            }
        }
    }
}

/// The effect records, by the number each was given (ascending = the order they were added).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VisualEffects {
    records: BTreeMap<u32, VisualEffect>,
    next: u32,
}

impl VisualEffects {
    /// Add a record; returns its number.
    pub fn add(&mut self, effect: VisualEffect) -> u32 {
        self.next = self.next.wrapping_add(1);
        self.records.insert(self.next, effect);
        self.next
    }

    /// The live records in the order they were added.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &VisualEffect)> {
        self.records.iter().map(|(k, v)| (*k, v))
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Stop the record numbered `key` (0x006DCAA0, an aura's glow when the aura ends).
    pub fn stop(&mut self, key: u32, tick: u64) {
        if let Some(r) = self.records.get_mut(&key) {
            if r.stopped.is_none() {
                r.stopped = Some(tick);
            }
        }
    }

    /// Stop every running record on `figure` (as its source or target).
    pub fn stop_on(&mut self, figure: u16, tick: u64) {
        for r in self.records.values_mut() {
            let on = r.target == EffectAt::Figure(figure) || r.source == EffectAt::Figure(figure);
            if on && r.stopped.is_none() {
                r.stopped = Some(tick);
            }
        }
    }

    /// Stop the running cast effect on `figure` (0x006E4590 -> 0x006DCAA0: the record the pre-cast
    /// job made and the figure keeps in x-data 0xB).
    pub fn stop_cast_of(&mut self, figure: u16, tick: u64) {
        for r in self.records.values_mut() {
            if r.kind == kind::SPELL_CAST
                && r.source == EffectAt::Figure(figure)
                && r.stopped.is_none()
            {
                r.stopped = Some(tick);
            }
        }
    }

    /// Stop every running record at `cell` (as its source or target): a building's open-ended
    /// effect goes when the building does (the mindbreaker's orb, 0x006D8DE0 -> 0x006DACA0 0x16).
    pub fn stop_at_cell(&mut self, cell: Cell, tick: u64) {
        for r in self.records.values_mut() {
            let at = r.target == EffectAt::Cell(cell) || r.source == EffectAt::Cell(cell);
            if at && r.stopped.is_none() {
                r.stopped = Some(tick);
            }
        }
    }

    /// Stop the running records of `kind` at `cell` (as their source or target): the building's
    /// own effect record, which the fall stops through its x-data key 0x16 (0x006D85E0 ->
    /// 0x007549D0 -> 0x00754210 key 0x16, EFFECT-02-10; RTS-01-116). Narrower than
    /// [`VisualEffects::stop_at_cell`], which would also take a spell's record at the same cell.
    pub fn stop_kind_at_cell(&mut self, kind: u16, cell: Cell, tick: u64) {
        for r in self.records.values_mut() {
            let at = r.target == EffectAt::Cell(cell) || r.source == EffectAt::Cell(cell);
            if r.kind == kind && at && r.stopped.is_none() {
                r.stopped = Some(tick);
            }
        }
    }

    /// Stop every running record the spell slot `slot` spawned (0x0074B030: the walk of the slot's
    /// effect list at `+0x6E` at the spell's end, SPELL-01-46). The stop is a stop, not a removal:
    /// the record fades over [`FADE_TICKS`] and is retired by the effect pass.
    pub fn stop_slot(&mut self, slot: u16, tick: u64) {
        if slot == 0 {
            return;
        }
        for r in self.records.values_mut() {
            if r.slot == slot && r.stopped.is_none() {
                r.stopped = Some(tick);
            }
        }
    }
}

/// The first unit row whose shots are looked up by the unit itself (0x007E0AA0).
const FIRST_UNIT_WITH_ITS_OWN_SHOT: u16 = 0x4C8;

/// The line a weapon's shot is drawn by (0x007E0AA0, a kind-24 record without a spell whose source
/// is a figure; COMBAT-01-09 rule 4a): a hero's and the avatar's by the item in the left hand, a
/// unit's from row 0x4C8 on by the unit, any other unit's by its ranged weapon's type. The effect
/// library draws a line it has no row for as the plain arrow.
pub fn shot_line(shooter: &crate::Figure) -> u16 {
    use crate::figure::{KIND_AVATAR, KIND_HERO};
    if matches!(shooter.job.task, KIND_HERO | KIND_AVATAR) {
        shooter.equipment[crate::units::RANGED_SLOT]
    } else if shooter.unit_id >= FIRST_UNIT_WITH_ITS_OWN_SHOT {
        shooter.unit_id
    } else {
        shooter.ranged.kind
    }
}

impl World {
    /// The line a record is drawn by: its spell's, and for a weapon's shot the shooter's
    /// ([`shot_line`]). The record itself carries no line for a shot, as in the original: the
    /// drawing reads the shooter.
    pub fn drawn_line(&self, record: &VisualEffect) -> u16 {
        match record.source {
            EffectAt::Figure(shooter) if record.kind == kind::PROJECTILE && record.spell == 0 => {
                self.figure(shooter).map_or(0, shot_line)
            }
            _ => record.line,
        }
    }

    /// The cell an anchor is at now; `None` for no anchor and for a figure or object that is
    /// not there.
    pub fn effect_cell(&self, at: EffectAt) -> Option<Cell> {
        match at {
            EffectAt::Nothing => None,
            EffectAt::Figure(i) => self.figure(i).map(|f| f.cell),
            EffectAt::Cell(c) => Some(c),
            EffectAt::Object(id) => self.map_objects.object(id).map(|o| o.cell),
        }
    }

    /// Add an effect record of `kind` for `spell` from `source` on `target`, `length` ticks
    /// long, starting this tick.
    pub fn add_visual_effect(
        &mut self,
        kind: u16,
        spell: u16,
        source: EffectAt,
        target: EffectAt,
        length: u32,
    ) -> u32 {
        self.push_effect(0, kind, spell, source, target, length)
    }

    /// [`World::add_visual_effect`] for a record a **spell slot** spawns: the record carries the
    /// slot's index as its tag (the engine's field 0x11, 0x00729B30), so the spell's end stops it
    /// (0x0074B030, SPELL-01-46). The table's own add path is
    /// [`World::spawner_effect_at`](crate::spawner) and `spells::spell_effect`.
    pub fn add_slotted_effect(
        &mut self,
        slot: u16,
        kind: u16,
        spell: u16,
        source: EffectAt,
        target: EffectAt,
        length: u32,
    ) -> u32 {
        self.push_effect(slot, kind, spell, source, target, length)
    }

    fn push_effect(
        &mut self,
        slot: u16,
        kind: u16,
        spell: u16,
        source: EffectAt,
        target: EffectAt,
        length: u32,
    ) -> u32 {
        let line = self.handlers.spells.row(spell).map_or(0, |r| r.line);
        let start = self.tick;
        self.visual_effects.add(VisualEffect {
            kind,
            line,
            spell,
            slot,
            source,
            target,
            start,
            length,
            stopped: None,
        })
    }

    /// The effects stage's part for the records (CORE-01-06 stage 7): a record on a figure that
    /// is gone is stopped; a record past its length, or faded out after its stop, is removed.
    pub(crate) fn step_visual_effects(&mut self) {
        let tick = self.tick;
        let gone = |w: &World, at: EffectAt| match at {
            EffectAt::Figure(i) => w
                .figure(i)
                .is_none_or(|f| f.is_free() || World::is_released(f)),
            _ => false,
        };
        let stop: Vec<u32> = self
            .visual_effects
            .records
            .iter()
            .filter(|(_, r)| r.stopped.is_none() && (gone(self, r.source) || gone(self, r.target)))
            .map(|(k, _)| *k)
            .collect();
        for k in stop {
            if let Some(r) = self.visual_effects.records.get_mut(&k) {
                r.stopped = Some(tick);
            }
        }
        self.visual_effects.records.retain(|_, r| {
            let ran_out = r.length > 0 && tick >= r.end();
            let faded = r.stopped.is_some_and(|s| tick >= s + FADE_TICKS);
            !ran_out && !faded
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// Whose shot looks like what (0x007E0AA0): the hero's by the bow, an addon unit's by the
    /// unit, any other's by the type of its weapon; a spell's projectile keeps its spell's line.
    #[test]
    fn a_shot_is_drawn_by_its_shooter() {
        use crate::figure::{KIND_AVATAR, KIND_HERO, KIND_UNIT};
        let shooter = |task: u8, unit_id: u16, weapon: u16, item: u16| {
            let mut f = crate::Figure {
                unit_id,
                owner: 1,
                cell: Cell::new(5, 5),
                ..crate::Figure::default()
            };
            f.job.task = task;
            f.ranged.kind = weapon;
            f.equipment[3] = item;
            f
        };
        // The troll Hurler (584) throws; its upgrade (1285) throws its own stone.
        assert_eq!(shot_line(&shooter(KIND_UNIT, 584, 21, 2968)), 21);
        assert_eq!(shot_line(&shooter(KIND_UNIT, 1285, 21, 3273)), 1285);
        // The boundary, both sides.
        assert_eq!(shot_line(&shooter(KIND_UNIT, 0x4C7, 16, 9)), 16);
        assert_eq!(shot_line(&shooter(KIND_UNIT, 0x4C8, 16, 9)), 0x4C8);
        // The avatar and a rune hero: the Fire Bow, whatever their unit row says.
        assert_eq!(shot_line(&shooter(KIND_AVATAR, 0, 16, 3604)), 3604);
        assert_eq!(shot_line(&shooter(KIND_HERO, 1500, 16, 3604)), 3604);

        let mut w = World::new(crate::MapGrid::flat(32), crate::JobTable::from_millis(&[]));
        w.insert(1, shooter(KIND_UNIT, 1285, 21, 3273));
        let hash = w.sync_hash();
        let mut shot = VisualEffect {
            kind: kind::PROJECTILE,
            line: 0,
            spell: 0,
            slot: 0,
            source: EffectAt::Figure(1),
            target: EffectAt::Cell(Cell::new(9, 5)),
            start: 0,
            length: 4,
            stopped: None,
        };
        assert_eq!(w.drawn_line(&shot), 1285);
        assert_eq!(w.sync_hash(), hash, "asking changes nothing");
        shot.source = EffectAt::Figure(9);
        assert_eq!(w.drawn_line(&shot), 0, "no shooter: the plain arrow");
        (shot.source, shot.spell, shot.line) = (EffectAt::Figure(1), 77, 12);
        assert_eq!(
            w.drawn_line(&shot),
            12,
            "a spell's projectile is the spell's"
        );
        (shot.kind, shot.spell) = (kind::SPELL_HIT_TARGET, 0);
        assert_eq!(
            w.drawn_line(&shot),
            12,
            "another kind of record keeps its line"
        );
    }

    #[test]
    fn a_stopped_record_fades_over_thirty_ticks() {
        let e = VisualEffect {
            kind: kind::SPELL_HIT_TARGET,
            line: 18,
            spell: 14,
            slot: 0,
            source: EffectAt::Figure(1),
            target: EffectAt::Figure(2),
            start: 100,
            length: 25,
            stopped: Some(110),
        };
        assert_eq!(e.end(), 125);
        assert_eq!(e.alpha(110.0), 1.0);
        assert!((e.alpha(125.0) - 0.5).abs() < 1e-6);
        assert_eq!(e.alpha(140.0), 0.0);
    }

    #[test]
    fn records_keep_their_order_and_stop_on_a_figure() {
        let mut fx = VisualEffects::default();
        let base = VisualEffect {
            kind: 1,
            line: 0,
            spell: 0,
            slot: 0,
            source: EffectAt::Figure(3),
            target: EffectAt::Cell(Cell::new(5, 5)),
            start: 0,
            length: 10,
            stopped: None,
        };
        let a = fx.add(base);
        let b = fx.add(VisualEffect {
            source: EffectAt::Figure(4),
            ..base
        });
        assert!(a < b);
        fx.stop_on(3, 7);
        let v: Vec<_> = fx.iter().map(|(_, r)| r.stopped).collect();
        assert_eq!(v, vec![Some(7), None]);
        // A record at a cell stops with the cell (a building's open-ended effect, EFFECT-02-10).
        let cell = Cell::new(7, 7);
        let c = fx.add(VisualEffect {
            source: EffectAt::Cell(cell),
            target: EffectAt::Cell(cell),
            ..base
        });
        fx.stop_at_cell(cell, 9);
        assert_eq!(fx.records.get(&c).map(|r| r.stopped), Some(Some(9)));
        assert_eq!(fx.records.get(&b).map(|r| r.stopped), Some(None));
    }
    /// The engine's three bands (0x00717E70) at a 100-life target.
    #[test]
    fn the_stagger_chance_follows_the_life_share() {
        assert_eq!(stagger_chance(10, 100), 100, "10 % always staggers");
        assert_eq!(stagger_chance(20, 100), 100);
        // 9 %: 25 + (0x90000 - 0x60000) * 75 / 262144 = 25 + 56 = 81.
        assert_eq!(stagger_chance(9, 100), 81);
        assert_eq!(stagger_chance(6, 100), 25, "6 % is the band's floor");
        // 5 %: (0x50000 - 0x20000) * 25 / 262144 = 18.
        assert_eq!(stagger_chance(5, 100), 18);
        assert_eq!(stagger_chance(2, 100), 0, "2 % is the low band's floor");
        assert_eq!(stagger_chance(1, 100), 0);
        assert_eq!(stagger_chance(0, 100), 0);
        assert_eq!(stagger_chance(10, 0), 0, "no life: no rule");
        // A bigger target needs a bigger blow: 20 of 1000 life is 2 %.
        assert_eq!(stagger_chance(20, 1000), 0);
        assert_eq!(stagger_chance(100, 1000), 100);
        // Below the bands no draw staggers, not even 0; in a band the draw decides.
        assert!(!staggers(1, 100, 0));
        assert!(!staggers(10, 0, 0));
        assert!(staggers(5, 100, 18) && !staggers(5, 100, 19));
        assert!(staggers(20, 100, 99));
    }
}

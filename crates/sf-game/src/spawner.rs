// SPDX-License-Identifier: GPL-3.0-or-later
//! The spawner a lasting spell keeps for the effects that ride it (SPELL-01-45).
//!
//! In the engine a spell instance and its "spawner" are one 27-byte record (the same stride our
//! [`crate::spells::SpellSlot`] models, SPELL-01-08): the spell id at `+0x58`, the target block at
//! `+0x5E` (a kind byte, an index word and two cell words) and the head of the record's effect
//! list at `+0x6E`. Two functions use it:
//!
//! - `0x00729B30` (`GdSpell::AddEffect`) adds one effect record for the spell: it tags the new
//!   record with the spawner's slot (field `0x11`) and spell (field 9), places it at the spawner's
//!   target, and links it into the spawner's list so ending the spell ends its effects.
//! - `0x00729D80` resolves the spawner's position: a figure target (kind 1) is that figure's cell,
//!   a map object (kind 3) that object's row in the object manager (world +0x30, 19-byte rows, its
//!   position at +2/+4), and the fixed kinds (4 and 5) the two words the record stores; an
//!   override record (the effect's own target) widens the answer to the box that holds both
//!   corners.
//!
//! `0x00729B30` copies the spawner's target block into the new record as it is - kind, id and
//! cell words - so a record on a figure or a map object keeps the reference. Ours keeps that rule
//! here; the effect records themselves are [`crate::effects::VisualEffect`]s, and a record on
//! [`crate::effects::EffectAt::Figure`] or [`crate::effects::EffectAt::Object`] is resolved by the
//! drawing side every frame.

use crate::effects::{EffectAt, VisualEffect};
use crate::figure::Cell;
use crate::spells::SpellSlot;
use crate::world::World;

impl World {
    /// What a slot's effects ride on: the target figure (kind 1) or map object (kind 3) by
    /// reference (0x00729B30), the stored words for a map position (kinds 4 and 5) and for a
    /// target that is gone, and `Nothing` for a slot without a target.
    ///
    /// The map object's row is the object manager's (kind 3 reads `world + 0x30` at `id * 0x13`,
    /// position at +2/+4: 0x006B9C80, 0x0071E0B0, the 16,384-row table of 0x0071CF30), which is
    /// our [`crate::objects::MapObjectTable`] - the same table the map's chunk-0x1E records fill.
    pub fn spawner_position(&self, slot: &SpellSlot) -> EffectAt {
        match slot.target.kind {
            1 => self
                .figure(slot.target.figure)
                .filter(|f| !f.is_free())
                .map_or_else(
                    || Self::spawner_cell(slot),
                    |_| EffectAt::Figure(slot.target.figure),
                ),
            3 => self.map_objects.object(slot.target.figure).map_or_else(
                || Self::spawner_cell(slot),
                |_| EffectAt::Object(slot.target.figure),
            ),
            4 | 5 => Self::spawner_cell(slot),
            _ => EffectAt::Nothing,
        }
    }

    /// The record's own cell words (`+0x68`/`+0x6A`): used by the fixed kinds and as the fallback
    /// when the target's record is gone.
    fn spawner_cell(slot: &SpellSlot) -> EffectAt {
        let cell = Cell::new(slot.target.x, slot.target.y);
        if cell == Cell::default() {
            EffectAt::Nothing
        } else {
            EffectAt::Cell(cell)
        }
    }

    /// Add the effect a spell slot rides out (0x00729B30): a record of `kind`, `length` ticks long,
    /// tagged with the slot's spell and line and placed at the spawner's position. `source` is the
    /// slot's caster when it has one. Returns the record's number, `None` for a slot that has no
    /// position to place it at.
    ///
    /// The engine's own guard is not a refusal: when a figure target is missing or dead it copies
    /// the record's raw words instead of resolving them, so the effect is still added and the
    /// effect pass stops it because its target figure is gone.
    pub fn spawner_effect(
        &mut self,
        slot_index: u16,
        kind: u16,
        length: u32,
    ) -> Option<(u32, EffectAt)> {
        let slot = self.handlers.spell_table.get(slot_index)?.clone();
        self.spawner_effect_at(&slot, kind, length)
    }

    /// [`World::spawner_effect`] for a slot the caller already holds (the engine passes the
    /// record pointer itself).
    pub fn spawner_effect_at(
        &mut self,
        slot: &SpellSlot,
        kind: u16,
        length: u32,
    ) -> Option<(u32, EffectAt)> {
        let at = self.spawner_position(slot);
        if at == EffectAt::Nothing {
            return None;
        }
        let source = slot
            .source
            .figure_index()
            .map_or(EffectAt::Nothing, EffectAt::Figure);
        let key = self.add_slotted_effect(slot.index, kind, slot.spell, source, at, length);
        Some((key, at))
    }

    /// The record [`World::spawner_effect`] wrote, for a caller that wants to read it back (the
    /// slot's tag is the spell id the engine stores in field 9).
    pub fn spawner_record(&self, key: u32) -> Option<&VisualEffect> {
        self.visual_effects
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, r)| r)
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::figure::Figure;
    use crate::job::JobTable;
    use crate::map::MapGrid;
    use crate::spells::SpellTarget;

    fn world() -> World {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        w.insert(
            4,
            Figure {
                owner: 0,
                cell: Cell::new(12, 14),
                ..Figure::default()
            },
        );
        w
    }

    fn slot(kind: u8, figure: u16, x: u16, y: u16) -> SpellSlot {
        SpellSlot {
            spell: 1520,
            line: 143,
            source: SpellTarget::figure(4),
            target: SpellTarget { kind, figure, x, y },
            ..SpellSlot::default()
        }
    }

    /// Kind 3 is a map object: the object manager's 19-byte row at `world + 0x30` (+2/+4 the
    /// position, 0x006B9C80 / 0x0071E0B0, 16,384 rows of 0x0071CF30), which is our map-object
    /// table. The record keeps the reference (0x00729B30 copies the target block), so it is read
    /// where the object is **now**; this replaces the earlier test, which pinned a cell
    /// snapshotted when the record was made. A target whose row is gone falls back to the words.
    #[test]
    fn a_map_object_target_keeps_the_object_and_follows_it() {
        let mut w = world();
        assert!(w.map_objects.place_at(
            9,
            crate::objects::MapObject {
                id: 0,
                kind: 0x1E,
                cell: Cell::new(30, 31),
                angle: 0,
                script_id: 0,
                xdata: std::collections::BTreeMap::new(),
                dialog: false,
            }
        ));
        let at = w.spawner_position(&slot(3, 9, 0, 0));
        assert_eq!(at, EffectAt::Object(9));
        assert_eq!(w.effect_cell(at), Some(Cell::new(30, 31)));
        let moved = Cell::new(11, 12);
        let mut row = w.map_objects.object(9).cloned().expect("the object");
        w.map_objects.remove_row(9);
        assert_eq!(w.effect_cell(at), None, "a removed object is nowhere");
        row.cell = moved;
        assert!(w.map_objects.place_at(9, row));
        assert_eq!(w.effect_cell(at), Some(moved), "the record follows it");
        assert_eq!(
            w.spawner_position(&slot(3, 77, 4, 5)),
            EffectAt::Cell(Cell::new(4, 5)),
            "a gone object falls back to the stored words"
        );
        assert_eq!(w.spawner_position(&slot(3, 77, 0, 0)), EffectAt::Nothing);
    }

    /// A figure target is the figure's cell (0x00729D80, case 1) and the record follows it: the
    /// drawing side re-resolves `EffectAt::Figure` every frame.
    #[test]
    fn a_figure_target_rides_the_figures_cell() {
        let w = world();
        assert_eq!(w.spawner_position(&slot(1, 4, 0, 0)), EffectAt::Figure(4));
        let moved = w.figure(4).map(|f| f.cell);
        assert_eq!(moved, Some(Cell::new(12, 14)));
    }

    /// The fixed kinds (4 and 5) read the two words the record stores (0x00729D80: `+0x68`,
    /// `+0x6A`), so an area spell's record stands where it was cast.
    #[test]
    fn a_map_position_target_reads_the_stored_words() {
        let w = world();
        assert_eq!(
            w.spawner_position(&slot(4, 0, 20, 21)),
            EffectAt::Cell(Cell::new(20, 21))
        );
        assert_eq!(
            w.spawner_position(&slot(5, 0, 3, 9)),
            EffectAt::Cell(Cell::new(3, 9)),
            "kind 5 shares the arm"
        );
        assert_eq!(w.spawner_position(&slot(0, 0, 0, 0)), EffectAt::Nothing);
    }

    /// A target figure that is gone falls back to the record's own words, as the engine's add
    /// copies the raw target block when the figure's record is missing.
    #[test]
    fn a_gone_target_falls_back_to_the_records_own_words() {
        let w = world();
        assert_eq!(
            w.spawner_position(&slot(1, 77, 8, 9)),
            EffectAt::Cell(Cell::new(8, 9))
        );
        assert_eq!(w.spawner_position(&slot(1, 77, 0, 0)), EffectAt::Nothing);
    }

    /// 0x00729B30 writes one effect record, tagged with the slot's spell and placed at the
    /// spawner's position; the source is the slot's caster.
    #[test]
    fn the_effect_is_added_at_the_spawners_position() {
        let mut w = world();
        let (key, at) = w
            .spawner_effect_at(&slot(4, 0, 18, 19), 3, 25)
            .expect("a position");
        assert_eq!(at, EffectAt::Cell(Cell::new(18, 19)));
        let record = w.spawner_record(key).expect("the record");
        assert_eq!(
            (record.kind, record.spell, record.source, record.target),
            (
                3,
                1520,
                EffectAt::Figure(4),
                EffectAt::Cell(Cell::new(18, 19))
            )
        );
        assert_eq!(record.length, 25);
    }

    /// The record a slot spawns carries the slot's index as its tag (field 0x11, 0x00729B30;
    /// SPELL-01-46): the effect list at the slot record's `+0x10` (the object's `+0x6E` for slot 0)
    /// holds exactly these ids.
    #[test]
    fn the_effect_carries_the_slots_tag() {
        let mut w = world();
        let mut s = slot(4, 0, 18, 19);
        s.index = 3;
        let (key, _) = w.spawner_effect_at(&s, 3, 25).expect("a position");
        assert_eq!(w.spawner_record(key).map(|r| r.slot), Some(3));
    }

    /// SPELL-01-46: a lasting spell's effect ends **with the spell**. 0x0074B030 walks the slot's
    /// effect list at the spell's end (Eng_spell_EndSpell 0x0074B0A0's common tail) and stops every
    /// record it names; the stop is the fade the effect pass already models, not a removal.
    #[test]
    fn a_spell_s_effects_end_with_the_spell() {
        use crate::effects::FADE_TICKS;
        use crate::spells::{SpellSlot, SpellTarget};
        let mut w = world();
        // A slot with a lasting record: the spell row is not loaded in this fixture (line 0), and
        // job 0 is the engine's "no handler" slot (Kind::Inert), so the end runs only the tail.
        let s = SpellSlot {
            spell: 1520,
            line: 0,
            job: 0,
            source: SpellTarget::figure(4),
            target: SpellTarget::cell(Cell::new(20, 21)),
            ..SpellSlot::default()
        };
        w.handlers
            .spell_table
            .restore_slots(3, vec![(1, s)], vec![]);
        assert_eq!(
            w.handlers.spell_table.get(1).map(|s| s.index),
            Some(1),
            "the table writes the slot's index"
        );
        let (key, _) = w.spawner_effect(1, 3, 500).expect("a position");
        assert_eq!(w.spawner_record(key).map(|r| r.slot), Some(1));
        assert_eq!(
            w.spawner_record(key).map(|r| r.stopped),
            Some(None),
            "running before the spell ends"
        );
        w.end_spell(1);
        assert_eq!(
            w.spawner_record(key).map(|r| r.stopped),
            Some(Some(0)),
            "the spell's end stops the record it spawned"
        );
        // The record lives until its fade is over, then the effect pass retires it.
        w.tick = FADE_TICKS;
        w.step_visual_effects();
        assert!(w.spawner_record(key).is_none(), "faded out and retired");
    }

    /// SPELL-01-46: only the creation path's **accepted** effect enters the slot's list. A slot
    /// with no position to place an effect at (no target and the (0,0) words) adds no record, so
    /// there is no tag to stop later.
    #[test]
    fn a_refused_effect_is_not_tagged() {
        let mut w = world();
        let s = slot(0, 0, 0, 0);
        assert_eq!(w.spawner_position(&s), EffectAt::Nothing);
        assert!(w.spawner_effect_at(&s, 3, 25).is_none());
        assert!(w.visual_effects.is_empty(), "no record, no tag");
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! What a save needs from the spell table that its fields keep private (SAVE-01-R9): the figure
//! lists and the putting back of a table read from a save. A child of the table's module so the
//! fields stay private to the spell code; nothing here is a rule of the game.

use super::{SpellSlot, SpellTable, SPELL_CAPACITY};
use std::collections::BTreeMap;

impl SpellTable {
    /// Each figure's list of slots, oldest first, in figure order (the order a cast linked them).
    pub fn figure_lists(&self) -> impl Iterator<Item = (u16, &[u16])> {
        self.lists.iter().map(|(f, l)| (*f, l.as_slice()))
    }

    /// Replace the slots and the figure lists with a saved state. Everything the table keeps that
    /// is not saved (the notes, the pings, the deliveries a caller sets next) is left as it is.
    /// `max_used` is raised to the highest slot given; a slot above the table's size is refused.
    pub fn restore_slots(
        &mut self,
        max_used: u16,
        slots: Vec<(u16, SpellSlot)>,
        lists: Vec<(u16, Vec<u16>)>,
    ) {
        let mut table: BTreeMap<u16, SpellSlot> = BTreeMap::new();
        for (index, mut slot) in slots {
            if (1..=SPELL_CAPACITY).contains(&index) {
                // The tag an effect record carries is the slot's index (SPELL-01-46): a restored
                // slot takes it from the table's own key, so a reloaded spell still stops the
                // records it spawned before the save.
                slot.index = index;
                table.insert(index, slot);
            }
        }
        let highest = table.keys().next_back().copied().unwrap_or(0);
        self.max_used = max_used.max(highest);
        self.slots = table;
        // A list names only slots that exist: a corrupt save must not link a slot nobody holds.
        self.lists = lists
            .into_iter()
            .filter_map(|(figure, list)| {
                let list: Vec<u16> = list
                    .into_iter()
                    .filter(|s| self.slots.contains_key(s))
                    .collect();
                (!list.is_empty()).then_some((figure, list))
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restored_table_keeps_slots_and_lists_and_drops_what_is_not_there() {
        let mut table = SpellTable::default();
        let slot = |line| SpellSlot {
            spell: 1,
            line,
            ..SpellSlot::default()
        };
        table.restore_slots(
            5,
            vec![
                (2, slot(10)),
                (4, slot(11)),
                (0, slot(12)),
                (9999, slot(13)),
            ],
            vec![(7, vec![2, 4, 3]), (8, vec![3])],
        );
        assert_eq!(
            table.len(),
            2,
            "slot 0 and a slot past the table are refused"
        );
        assert_eq!(table.max_used(), 5);
        assert_eq!(
            table.on_figure(7),
            &[2, 4],
            "the list names only slots that exist"
        );
        assert!(table.on_figure(8).is_empty());
        assert_eq!(table.figure_lists().count(), 1);
    }
}

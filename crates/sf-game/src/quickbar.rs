// SPDX-License-Identifier: GPL-3.0-or-later
//! The quick bar's action lists (UI-01-69, owner findings D4 and D12).
//!
//! The bar is a 12 x 6 grid of buttons. The engine fills it from "slot pages", the same tables as
//! the inventory pages of the local player: page 10 (`0x00975800`, 10 entries) is the avatar's
//! spell memory and pages 11..=15 (3 entries each) are the spell memories of the five hero places.
//! The builder (`0x009E3550`) reads, per column, the avatar figure (player record `+0xB3`) or the
//! hero figure of place `c - 1` (player record `+0xC5 + 2 * place`); column 0 copies the ten
//! entries of page 10 (`0x009DF410`), a hero column finds the place of its figure and copies the
//! three entries of that place's page (`0x009DF300`, `0x00979B80`). An empty hero place gives an
//! empty column. The tables are rewritten whenever a spell is memorised (equip command `0x0062AB90`
//! sends message `0x1FA8`, handled at `0x009784C0`), so they equal the characters' spell memory.
//! The first reading of the builder as "five ability slots per figure with three ranks" was wrong:
//! `+0xC5` is the hero places of the player record, and "ability" slots are spell memory slots.
//!
//! This module derives the same lists from the world's spell memory: no new state.

use crate::avatar::HERO_OWNER;
use crate::heroes::HERO_SLOTS;
use crate::spellmemory::MEMORY_SLOTS;
use crate::World;

/// Entries of a hero column (the tables of pages 11..=15, `0x00975800`). Nothing adds a spell
/// behind them: the column's walk over the figure's 15 action slots (`0x00964E83`) finds only the
/// weapon actions on a rune hero, which is created as kind 9 (`0x006BA390`) and armed by
/// `0x006FF9F5` - the unit row's spells go to unit figures alone (`0x00700C45`, QUICKSPELL-01-11).
pub const HERO_QUICK_ENTRIES: usize = 3;

/// One column of the bar: the spell items (0 = empty) of a character's memory.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct QuickColumn {
    /// The hero figure the column belongs to; `None` for the avatar column.
    pub figure: Option<u16>,
    /// The spell items of the first memory slots (10 for the avatar, 3 for a hero).
    pub items: Vec<u16>,
}

impl World {
    /// The quick bar of `owner`: column 0 is the avatar's ten memory slots, columns 1..=5 the
    /// first three memory slots of the hero places (`None` while a place has no live hero).
    pub fn quick_bar(&self, owner: u16) -> [Option<QuickColumn>; 6] {
        let memory = self.spell_memory(owner, 0);
        let avatar = QuickColumn {
            figure: None,
            items: memory[..MEMORY_SLOTS].to_vec(),
        };
        let mut bar: [Option<QuickColumn>; 6] = Default::default();
        bar[0] = Some(avatar);
        for place in 0..HERO_SLOTS {
            let Ok(slot) = u8::try_from(place) else {
                continue;
            };
            let Some(figure) = self.summoned_hero(owner, slot) else {
                continue;
            };
            let memory = self.spell_memory(owner, slot + 1);
            if let Some(cell) = bar.get_mut(place + 1) {
                *cell = Some(QuickColumn {
                    figure: Some(figure),
                    items: memory[..HERO_QUICK_ENTRIES].to_vec(),
                });
            }
        }
        bar
    }

    /// The bar of the local player.
    pub fn local_quick_bar(&self) -> [Option<QuickColumn>; 6] {
        self.quick_bar(HERO_OWNER)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn the_avatar_column_is_the_memory_and_hero_columns_are_three_long() {
        let mut world = World::new(
            crate::map::MapGrid::flat(64),
            crate::job::JobTable::from_millis(&[]),
        );
        let mut memory = [0u16; MEMORY_SLOTS];
        memory[0] = 7;
        memory[9] = 9;
        world.set_spell_memory(HERO_OWNER, 0, None, memory);
        let mut hero = [0u16; MEMORY_SLOTS];
        hero[1] = 5;
        hero[5] = 6;
        world.set_spell_memory(HERO_OWNER, 2, None, hero);
        world.heroes.summoned.insert((HERO_OWNER, 1), 40);
        let bar = world.quick_bar(HERO_OWNER);
        let avatar = bar[0].clone().unwrap();
        assert_eq!(avatar.items.len(), 10);
        assert_eq!((avatar.items[0], avatar.items[9]), (7, 9));
        assert!(bar[1].is_none());
        let col = bar[2].clone().unwrap();
        assert_eq!(col.figure, Some(40));
        assert_eq!(col.items, vec![0, 5, 0]);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The goods a player holds (RTS-01-01).
//!
//! The player slot keeps two arrays of twenty `u32` amounts indexed by the good id (SFSF
//! `good_amount`, `good_remainder`; save chunk `0x15` writes them interleaved, 0x006A4720). Which
//! array a figure adds to depends on its race (0x006ACB70): the light races (1 human, 2 elf,
//! 3 dwarf) use the first, every other race the second. Adding saturates at `u32::MAX`
//! (0x006A2A80).

use std::collections::BTreeMap;

/// Good ids (chunk 2044 `goods`, texts 174.., SFSF `get_resource_id`).
pub mod good {
    pub const WOOD: u8 = 1;
    pub const STONE: u8 = 2;
    /// A cut log, carried from the tree to the store (delivered as wood).
    pub const LOG: u8 = 3;
    pub const MOONSILVER: u8 = 4;
    pub const FOOD: u8 = 5;
    /// Good 6 (text 141): what the elves' gatherer carries from a berry bush (0x006EAFF0).
    pub const FRUIT: u8 = 6;
    pub const IRON: u8 = 7;
    pub const GRAIN: u8 = 9;
    pub const FISH: u8 = 11;
    pub const MUSHROOM: u8 = 15;
    pub const MEAT: u8 = 16;
    pub const ARIA: u8 = 18;
    pub const LENYA: u8 = 19;
}

/// Goods per player slot.
pub const GOODS: usize = 20;

/// The seven goods of the HUD's resource bar, in its slot order (UI-01-22): wood, stone, iron,
/// moonsilver, aria, lenya, food.
pub const BAR_ORDER: [u8; 7] = [
    good::WOOD,
    good::STONE,
    good::IRON,
    good::MOONSILVER,
    good::ARIA,
    good::LENYA,
    good::FOOD,
];

/// Which of the two stock arrays a race uses (0x006ACB70): 0 for races 1, 2, 3, else 1.
pub fn side_of_race(race: u8) -> usize {
    if matches!(race, 1..=3) {
        0
    } else {
        1
    }
}

/// One player's stock: `[side][good]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stock {
    pub amounts: [[u32; GOODS]; 2],
}

impl Stock {
    pub fn amount(&self, side: usize, good: u8) -> u32 {
        self.amounts
            .get(side)
            .and_then(|a| a.get(usize::from(good)))
            .copied()
            .unwrap_or(0)
    }

    /// Add, saturating (0x006A2A80).
    pub fn add(&mut self, side: usize, good: u8, n: u32) {
        if let Some(v) = self
            .amounts
            .get_mut(side)
            .and_then(|a| a.get_mut(usize::from(good)))
        {
            *v = v.saturating_add(n);
        }
    }

    /// Whether every `(good, amount)` is held.
    pub fn affords(&self, side: usize, cost: &[(u8, u16)]) -> bool {
        cost.iter()
            .all(|&(g, n)| self.amount(side, g) >= u32::from(n))
    }

    /// Take up to `n` of a good; the amount actually taken (floors at 0).
    pub fn take(&mut self, side: usize, good: u8, n: u32) -> u32 {
        let Some(v) = self
            .amounts
            .get_mut(side)
            .and_then(|a| a.get_mut(usize::from(good)))
        else {
            return 0;
        };
        let taken = (*v).min(n);
        *v -= taken;
        taken
    }

    /// Take every `(good, amount)` (floors at 0).
    pub fn spend(&mut self, side: usize, cost: &[(u8, u16)]) {
        for &(g, n) in cost {
            if let Some(v) = self
                .amounts
                .get_mut(side)
                .and_then(|a| a.get_mut(usize::from(g)))
            {
                *v = v.saturating_sub(u32::from(n));
            }
        }
    }

    /// The seven amounts of the resource bar ([`BAR_ORDER`]) of one side.
    pub fn bar(&self, side: usize) -> [u32; 7] {
        BAR_ORDER.map(|g| self.amount(side, g))
    }
}

/// Every player's stock, by player slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stocks {
    pub players: BTreeMap<u16, Stock>,
}

impl Stocks {
    pub fn get(&self, player: u16) -> Stock {
        self.players.get(&player).cloned().unwrap_or_default()
    }

    pub fn get_mut(&mut self, player: u16) -> &mut Stock {
        self.players.entry(player).or_default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_stock_adds_spends_and_saturates() {
        let mut s = Stock::default();
        s.add(0, good::WOOD, 10);
        s.add(0, good::WOOD, 10);
        assert_eq!(s.amount(0, good::WOOD), 20);
        assert!(s.affords(0, &[(good::WOOD, 20)]));
        assert!(!s.affords(0, &[(good::WOOD, 20), (good::STONE, 1)]));
        s.spend(0, &[(good::WOOD, 15)]);
        assert_eq!(s.amount(0, good::WOOD), 5);
        s.add(1, good::IRON, u32::MAX);
        s.add(1, good::IRON, 5);
        assert_eq!(s.amount(1, good::IRON), u32::MAX);
        assert_eq!(s.bar(0), [5, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn light_races_use_the_first_array() {
        assert_eq!(side_of_race(1), 0);
        assert_eq!(side_of_race(3), 0);
        assert_eq!(side_of_race(4), 1);
        assert_eq!(side_of_race(0), 1);
    }
}

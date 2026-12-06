// SPDX-License-Identifier: GPL-3.0-or-later
//! The players' money (`SF2-SCRIPT-CMD-MONEY`): the cash an avatar gives and takes, kept apart
//! from the RTS goods stock.
//!
//! The engine has two number stores per player and the script commands split along them: the
//! goods commands go through the player object's own `+0x68` slot and land in the RTS stock
//! ([`crate::Inventory`], `SF2-RTS-GOODS`), while `AvatarGoldGive`/`AvatarGoldTake` and
//! `AvatarHasGold` reach a **separate purse** - `entity + 0x168`, its cash at `+4`
//! (`src: 0x007DD540 [decomp]` reads the purse, `0x007A4120 [decomp]` its `+4` word). The three
//! money commands are the only readers and writers of that field in the shipped scripts:
//!
//! - give: `ADD [purse + 4], amount` (`src: 0x007C8640 [decomp]`, through `0x00863980`);
//! - take: `if amount < cash { cash -= amount } else { cash = 0 }` (`src: 0x007C8800 [decomp]`,
//!   through `0x00863DA0`) - a take of everything or of more than everything leaves 0, never a
//!   negative balance;
//! - has: `cash >= amount`, an unsigned compare (`src: 0x00A12700 [decomp]`, the condition's
//!   Evaluate: `CMP cash, amount; SBB EDX,EDX; ADD EDX,1`).
//!
//! An amount the engine stores is an unsigned 32-bit word (`constructor (string, unsigned)` for
//! both actions, `0x00CFC320 [rtti]`), and the give wraps (`ADD` has no overflow guard) - the port
//! wraps the same way. A name no player carries answers 0, and both actions do nothing (the
//! handler resolves the name first, `src: 0x00863DA0/0x00863980 [decomp]`).

use std::collections::BTreeMap;

/// Every player's cash, ordered by name so iteration and the save encoding are deterministic.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Money {
    /// `player -> cash`. A player no script paid has no entry (and reads 0).
    amounts: BTreeMap<String, u32>,
}

impl Money {
    /// An empty store: every player has no cash.
    #[must_use]
    pub fn new() -> Money {
        Money::default()
    }

    /// `AvatarHasGold{Player, Amount}`: is the player's cash at least `amount`
    /// (`src: 0x00A12700 [decomp]`)? An unknown player reads 0.
    #[must_use]
    pub fn has(&self, player: &str, amount: u32) -> bool {
        self.amounts.get(player).copied().unwrap_or(0) >= amount
    }

    /// `AvatarGoldGive{Player, Amount}`: add to the purse (`src: 0x007C8640 [decomp]`, a plain
    /// `ADD`, so it wraps).
    pub fn give(&mut self, player: &str, amount: u32) {
        let cash = self.amounts.entry(player.to_string()).or_insert(0);
        *cash = cash.wrapping_add(amount);
    }

    /// `AvatarGoldTake{Player, Amount}`: take from the purse, floors at 0
    /// (`src: 0x007C8800 [decomp]`).
    pub fn take(&mut self, player: &str, amount: u32) {
        let Some(cash) = self.amounts.get_mut(player) else {
            return;
        };
        if amount < *cash {
            *cash -= amount;
        } else {
            *cash = 0;
        }
    }

    /// The purse's own number (`src: 0x007A4120 [decomp]`); 0 for a player no script paid.
    #[must_use]
    pub fn amount(&self, player: &str) -> u32 {
        self.amounts.get(player).copied().unwrap_or(0)
    }

    /// Every player the store holds, name order, with its cash.
    pub fn iter(&self) -> impl Iterator<Item = (&str, u32)> + '_ {
        self.amounts
            .iter()
            .map(|(player, cash)| (player.as_str(), *cash))
    }

    /// How many players the store holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.amounts.len()
    }

    /// Does the store hold no player at all?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.amounts.is_empty()
    }
}

// The save format's encoding (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Money { amounts });

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    /// Give adds and take subtracts, the two wrappers of the purse (`0x007C8640`, `0x007C8800`).
    #[test]
    fn give_adds_and_take_subtracts() {
        let mut money = Money::new();
        assert_eq!(money.amount("pl_Human"), 0);
        money.give("pl_Human", 50);
        assert_eq!(money.amount("pl_Human"), 50);
        money.take("pl_Human", 20);
        assert_eq!(money.amount("pl_Human"), 30);
    }

    /// A take floors at zero, exactly as the engine's branch does: taking everything or more
    /// leaves 0, never a negative balance.
    #[test]
    fn a_take_floors_at_zero() {
        let mut money = Money::new();
        money.give("pl_Human", 10);
        money.take("pl_Human", 10);
        assert_eq!(money.amount("pl_Human"), 0);
        money.give("pl_Human", 10);
        money.take("pl_Human", 11);
        assert_eq!(money.amount("pl_Human"), 0);
        // A player with no purse stays without one.
        money.take("pl_Orcs", 5);
        assert_eq!(money.amount("pl_Orcs"), 0);
        assert!(money.iter().all(|(player, _)| player != "pl_Orcs"));
    }

    /// `AvatarHasGold` is `cash >= amount` (`0x00A12700`): equal counts, one more does not.
    #[test]
    fn has_is_at_least() {
        let mut money = Money::new();
        money.give("pl_Human", 100);
        assert!(money.has("pl_Human", 100));
        assert!(money.has("pl_Human", 40));
        assert!(money.has("pl_Human", 0));
        assert!(!money.has("pl_Human", 101));
        assert!(!money.has("pl_Orcs", 1));
    }

    /// The give wraps, as the engine's plain `ADD` does.
    #[test]
    fn the_purse_wraps() {
        let mut money = Money::new();
        money.give("pl_Human", u32::MAX);
        money.give("pl_Human", 1);
        assert_eq!(money.amount("pl_Human"), 0);
    }

    #[test]
    fn the_store_round_trips() {
        let mut money = Money::new();
        money.give("pl_Human", 7);
        money.give("pl_Orcs", 9);
        let mut writer = crate::codec::Writer::new();
        writer.put(&money);
        let bytes = writer.finish();
        let mut reader = crate::codec::Reader::new(&bytes);
        assert_eq!(reader.get::<Money>().unwrap(), money);
    }
}

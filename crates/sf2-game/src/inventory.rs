// SPDX-License-Identifier: GPL-3.0-or-later
//! The players' items and goods (`SF2-SCRIPT-CMD-PLAYERGIVEITEM`, `-TRANSFERGOOD`).
//!
//! Two stores per player, because GDS keeps two number spaces:
//!
//! - **items**: `CScriptActionPlayerGiveItem(player, itemType, itemId, amount)` and
//!   `CScriptActionPlayerTakeItem(player, itemType, itemId, amount)`. `itemType` is one of the
//!   `kiItemType*` words - 1 equipment, 2 generic, 3 misc (`GdsparamsEnums.lua`) - and `itemId`
//!   is the id of a chunk-`9001` item record (`SF2-DB-ITEM`); the type decides which of the two
//!   item tables the engine resolves the id in. `CScriptConditionPlayerHasItem` reads the same
//!   pair; its two trailing search flags say whether the avatar's equipment and the heroes'
//!   equipment are searched (`ktSearchEquipmentParam`, `ktSearchHeroEquipmentParam`, both
//!   defaulting to true) and are not applied here, because this store has no equipment slots.
//! - **goods**: `CScriptActionPlayerTransferGood(player, resource, amount)` with a *signed*
//!   amount: the "Take" commands negate the user's number through `iModifyFactor = -1` before it
//!   reaches the engine (`ktNegativeAmountParam`), and the trace carries e.g.
//!   `CScriptActionPlayerTransferGood('pl_Human', 5, -1000)`. The resource word is one of the
//!   `kiResource*` words - 1 stone, 2 wood, 3 mithril, 4, 5 lenya (`GdsparamsEnums.lua`);
//!   `PlayerResourceSilverGive`/`Take` pass 4, which that enum names "Iron" while the action's
//!   description says "Silber" - the shipped data disagrees with itself, so the word is kept
//!   as-is.
//!
//! A take floors at zero and a give saturates, which is how the shipped GDS clears a counter:
//! `AvatarItemMiscTake{Player, ItemId, Amount = 999999}` "removes the acquire quest's items from
//! the inventory at map start" (`GdsMapQuestSystem.lua`). Whether the engine also floors a
//! resource at zero is not observable in the shipped scripts (**open**).

use std::collections::BTreeMap;

/// `tEnums.kiItemTypeEquipment` ... `kiItemTypeMisc` (`GdsparamsEnums.lua`).
pub mod item_type {
    /// `kiItemTypeEquipment`: an equipment item (1).
    pub const EQUIPMENT: i32 = 1;
    /// `kiItemTypeGeneric`: a generic item (2), the prefix/id/suffix kind.
    pub const GENERIC: i32 = 2;
    /// `kiItemTypeMisc`: a misc (quest) item (3).
    pub const MISC: i32 = 3;
}

/// `tEnums.kiResource*` (`GdsparamsEnums.lua`).
pub mod resource {
    /// `kiResourceStone` (1).
    pub const STONE: i32 = 1;
    /// `kiResourceWood` (2); no shipped action passes it (its commands are commented out).
    pub const WOOD: i32 = 2;
    /// `kiResourceMithril` (3); no shipped action passes it.
    pub const MITHRIL: i32 = 3;
    /// `kiResourceIron` (4), the word `PlayerResourceSilverGive`/`Take` pass.
    pub const IRON: i32 = 4;
    /// `kiResourceLenya` (5).
    pub const LENYA: i32 = 5;
}

/// One item stack's key: the type word and the database id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ItemKey {
    /// The `kiItemType*` word the action passed.
    pub kind: i32,
    /// The chunk-`9001` item id.
    pub id: i32,
}

impl ItemKey {
    /// A key from the two action arguments.
    #[must_use]
    pub const fn new(kind: i32, id: i32) -> ItemKey {
        ItemKey { kind, id }
    }
}

/// Every player's items and goods. Ordered per player and key, so iteration is deterministic.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    /// `player -> item key -> count`. A stack that reaches zero leaves the map.
    items: BTreeMap<String, BTreeMap<ItemKey, i64>>,
    /// `player -> resource word -> amount`. An amount that reaches zero leaves the map.
    goods: BTreeMap<String, BTreeMap<i32, i64>>,
}

impl Inventory {
    /// An empty inventory.
    #[must_use]
    pub fn new() -> Inventory {
        Inventory::default()
    }

    /// `CScriptActionPlayerGiveItem`: add `amount` items of `(kind, id)` to `player`. A
    /// non-positive amount adds nothing (`false`).
    pub fn give_item(&mut self, player: &str, kind: i32, id: i32, amount: i32) -> bool {
        if amount <= 0 {
            return false;
        }
        let key = ItemKey::new(kind, id);
        let stack = self
            .items
            .entry(player.to_string())
            .or_default()
            .entry(key)
            .or_insert(0);
        *stack = stack.saturating_add(i64::from(amount));
        true
    }

    /// `CScriptActionPlayerTakeItem`: remove up to `amount` items, floor 0, and report how many
    /// were actually there to remove (the shipped `999999` clears a stack).
    pub fn take_item(&mut self, player: &str, kind: i32, id: i32, amount: i32) -> i64 {
        if amount <= 0 {
            return 0;
        }
        let key = ItemKey::new(kind, id);
        let Some(stacks) = self.items.get_mut(player) else {
            return 0;
        };
        let Some(stack) = stacks.get_mut(&key) else {
            return 0;
        };
        let taken = (*stack).min(i64::from(amount));
        *stack = stack.saturating_sub(taken);
        if *stack <= 0 {
            stacks.remove(&key);
        }
        taken
    }

    /// Replace everything `player` holds (the data that travels with the player,
    /// `SF2-WORLD-TRAVEL`).
    pub fn replace_player(&mut self, player: &str, items: &[(ItemKey, i64)], goods: &[(i32, i64)]) {
        self.items.remove(player);
        self.goods.remove(player);
        if !items.is_empty() {
            self.items
                .insert(player.to_string(), items.iter().copied().collect());
        }
        if !goods.is_empty() {
            self.goods
                .insert(player.to_string(), goods.iter().copied().collect());
        }
    }

    /// How many items of `(kind, id)` `player` holds.
    #[must_use]
    pub fn item_count(&self, player: &str, kind: i32, id: i32) -> i64 {
        self.items
            .get(player)
            .and_then(|stacks| stacks.get(&ItemKey::new(kind, id)))
            .copied()
            .unwrap_or(0)
    }

    /// `CScriptConditionPlayerHasItem`: does `player` hold at least `amount`? An unknown player
    /// holds nothing, so the answer is `amount <= 0` - the same "no record is zero" rule the
    /// world's stores use (`SF2-SCRIPT-VARS`).
    #[must_use]
    pub fn has_item(&self, player: &str, kind: i32, id: i32, amount: i32) -> bool {
        self.item_count(player, kind, id) >= i64::from(amount)
    }

    /// `CScriptActionPlayerTransferGood`: add a signed `amount` of `resource`; the total floors
    /// at zero.
    pub fn transfer_good(&mut self, player: &str, resource: i32, amount: i32) {
        let goods = self.goods.entry(player.to_string()).or_default();
        let current = goods.get(&resource).copied().unwrap_or(0);
        let next = current.saturating_add(i64::from(amount)).max(0);
        if next == 0 {
            goods.remove(&resource);
        } else {
            goods.insert(resource, next);
        }
    }

    /// How much of `resource` `player` has.
    #[must_use]
    pub fn good(&self, player: &str, resource: i32) -> i64 {
        self.goods
            .get(player)
            .and_then(|goods| goods.get(&resource))
            .copied()
            .unwrap_or(0)
    }

    /// Every item stack of `player`, key order; empty for a player with no items.
    pub fn items_of<'a>(&'a self, player: &'a str) -> impl Iterator<Item = (ItemKey, i64)> + 'a {
        self.items
            .get(player)
            .into_iter()
            .flat_map(|stacks| stacks.iter().map(|(key, count)| (*key, *count)))
    }

    /// Every good of `player`, resource order; empty for a player with no goods.
    pub fn goods_of<'a>(&'a self, player: &'a str) -> impl Iterator<Item = (i32, i64)> + 'a {
        self.goods
            .get(player)
            .into_iter()
            .flat_map(|goods| goods.iter().map(|(resource, amount)| (*resource, *amount)))
    }

    /// Every item stack of every player, `(player, key, count)` in player and key order.
    pub fn items(&self) -> impl Iterator<Item = (&str, ItemKey, i64)> + '_ {
        self.items.iter().flat_map(|(player, stacks)| {
            stacks
                .iter()
                .map(move |(key, count)| (player.as_str(), *key, *count))
        })
    }

    /// Every good of every player, `(player, resource, amount)` in player and resource order.
    pub fn goods(&self) -> impl Iterator<Item = (&str, i32, i64)> + '_ {
        self.goods.iter().flat_map(|(player, goods)| {
            goods
                .iter()
                .map(move |(resource, amount)| (player.as_str(), *resource, *amount))
        })
    }

    /// How many stacks and goods the inventory holds, all players together.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.values().map(BTreeMap::len).sum::<usize>()
            + self.goods.values().map(BTreeMap::len).sum::<usize>()
    }

    /// Does nobody hold an item or a good?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.values().all(BTreeMap::is_empty) && self.goods.values().all(BTreeMap::is_empty)
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(ItemKey { kind, id });
crate::codec::codec_struct!(Inventory { items, goods });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_give_adds_and_a_take_floors_at_zero() {
        let mut inventory = Inventory::new();
        assert!(inventory.give_item("pl_Human", item_type::MISC, 46, 1));
        assert!(inventory.give_item("pl_Human", item_type::MISC, 46, 2));
        assert_eq!(inventory.item_count("pl_Human", item_type::MISC, 46), 3);
        assert_eq!(inventory.take_item("pl_Human", item_type::MISC, 46, 1), 1);
        assert_eq!(inventory.item_count("pl_Human", item_type::MISC, 46), 2);
        // The quest system's "clear" idiom: take a number larger than the stack.
        assert_eq!(
            inventory.take_item("pl_Human", item_type::MISC, 46, 999_999),
            2
        );
        assert_eq!(inventory.item_count("pl_Human", item_type::MISC, 46), 0);
        assert_eq!(inventory.take_item("pl_Human", item_type::MISC, 46, 5), 0);
    }

    #[test]
    fn an_item_type_and_id_pair_is_the_key() {
        let mut inventory = Inventory::new();
        inventory.give_item("pl_Human", item_type::EQUIPMENT, 258, 1);
        inventory.give_item("pl_Human", item_type::MISC, 258, 1);
        assert_eq!(
            inventory.item_count("pl_Human", item_type::EQUIPMENT, 258),
            1
        );
        assert_eq!(inventory.item_count("pl_Human", item_type::MISC, 258), 1);
        assert_eq!(inventory.items_of("pl_Human").count(), 2);
    }

    #[test]
    fn has_item_is_a_minimum_and_a_missing_player_holds_nothing() {
        let mut inventory = Inventory::new();
        assert!(inventory.give_item("pl_Human", item_type::MISC, 46, 2));
        assert!(inventory.has_item("pl_Human", item_type::MISC, 46, 2));
        assert!(!inventory.has_item("pl_Human", item_type::MISC, 46, 3));
        assert!(inventory.has_item("pl_Human", item_type::MISC, 46, 0));
        assert!(inventory.has_item("pl_Untote", item_type::MISC, 46, 0));
        assert!(!inventory.has_item("pl_Untote", item_type::MISC, 46, 1));
    }

    #[test]
    fn a_signed_transfer_adds_and_takes_and_floors_at_zero() {
        let mut inventory = Inventory::new();
        inventory.transfer_good("pl_Human", resource::LENYA, 300);
        assert_eq!(inventory.good("pl_Human", resource::LENYA), 300);
        inventory.transfer_good("pl_Human", resource::LENYA, -1000);
        assert_eq!(inventory.good("pl_Human", resource::LENYA), 0);
        inventory.transfer_good("pl_Human", resource::STONE, 200);
        inventory.transfer_good("pl_DarkElves", resource::LENYA, 1200);
        assert_eq!(inventory.good("pl_DarkElves", resource::LENYA), 1200);
        assert_eq!(inventory.good("pl_Human", resource::STONE), 200);
        assert_eq!(inventory.goods_of("pl_Human").count(), 1);
    }
}

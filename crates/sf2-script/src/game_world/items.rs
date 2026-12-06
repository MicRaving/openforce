// SPDX-License-Identifier: GPL-3.0-or-later
//! The item conditions (`SF2-HEROES-A-EQUIP`, `SF2-SCRIPT-CMD-PLAYERGIVEITEM`): where the engine
//! looks for an item the player is asked to hold or wear.
//!
//! Three GDS conditions share one question and differ in where they look:
//!
//! - `AvatarHasItemEquipment{ItemId, Amount}` builds `CScriptConditionPlayerHasItem(player,
//!   1, id, amount, searchEquipment = 1, searchHeroEquipment = 1)`
//!   (`gds\gds\definitions\gdsconditionsamount.lua`), whose test is `src: 0x00864CF0 [decomp]`.
//!   It asks the player's item store first, then - each source alone, never summed - the avatar's
//!   worn equipment and every party position's worn equipment, each for the **whole** amount.
//! - `AvatarHasItemEquipped{ItemId}` builds `CScriptConditionTutorialAvatarHasItemEquipped`, test
//!   `src: 0x00A0A460 [decomp]` -> `0x00983BF0 [decomp]`: the avatar's worn equipment only.
//! - `PlayerHeroHasItemEquipped{Tag, ItemId}` builds `CScriptConditionHeroHasItemEquipped`, test
//!   `src: 0x00864C10 [decomp]`: that hero's worn equipment only; a tag that is no rostered hero
//!   answers from the avatar's sheet, which is the engine's fallback.
//!
//! An item is an `(itemType, itemId)` pair and `itemType` 1 is an equipment item; the worn search
//! only ever matches an equipment item (the descriptor's kind is compared with the worn entry's).

use sf2_game::inventory::item_type;
use sf2_game::{Who, PARTY_SLOTS};

use super::{resolve_player, GameWorld};
use crate::arg::Arg;

impl GameWorld {
    /// The hero of this name (the record's template string, or the figure's tag) in the player's
    /// roster.
    fn hero_position(&self, player: &str, name: &str) -> Option<u8> {
        let roster = self.world.player_rpg(player)?;
        roster.position_of(name).or_else(|| {
            let bare = name.strip_prefix(player)?;
            roster.position_of(bare)
        })
    }
}

impl GameWorld {
    /// `PlayerHasItem{Player, ItemType, ItemId, Amount, SearchEquipment, SearchHeroEquipment}`
    /// (`CScriptConditionPlayerHasItem`, `src: 0x00864CF0 [decomp]`): the player holds at least
    /// `Amount` items of that `(type, id)`. The player's item store is always searched; the two
    /// search flags add the avatar's and the party heroes' worn equipment
    /// (`SF2-HEROES-A-EQUIP`). Each source must hold the whole amount by itself - the engine asks
    /// every container for the full amount and answers true when one of them has nothing left to
    /// find, so a store of one plus a worn one does **not** satisfy `Amount = 2`. An amount of 0
    /// is met by definition; a player the map does not have reads false.
    pub(super) fn player_has_item(&self, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str) else {
            return false;
        };
        let kind = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        let id = args.get(2).and_then(Arg::as_int).unwrap_or(0);
        let amount = args.get(3).and_then(Arg::as_int).unwrap_or(1);
        if !self.has_known_player(player) {
            return false;
        }
        if amount <= 0 {
            return true;
        }
        let player = resolve_player(player);
        if self.world.inventory().item_count(player, kind, id).max(0) >= i64::from(amount) {
            return true;
        }
        if kind != item_type::EQUIPMENT {
            return false;
        }
        let Some(item) = u32::try_from(id).ok() else {
            return false;
        };
        let flag = |at: usize| args.get(at).and_then(Arg::as_int).unwrap_or(1) != 0;
        let worn_at_least = |sheet: &sf2_game::Sheet| {
            i64::try_from(sheet.equipment.count_of(item)).unwrap_or(i64::MAX) >= i64::from(amount)
        };
        if flag(4)
            && self
                .world
                .sheet(player, Who::Avatar)
                .is_some_and(worn_at_least)
        {
            return true;
        }
        if flag(5) {
            // The engine walks the five party positions only (`0..5`) and asks each hero alone.
            for at in PARTY_SLOTS {
                if self
                    .world
                    .sheet(player, Who::Hero(at))
                    .is_some_and(worn_at_least)
                {
                    return true;
                }
            }
        }
        false
    }

    /// `PlayerHeroHasItemEquipped{Player, Tag, ItemId}` (`CScriptConditionHeroHasItemEquipped`,
    /// `src: 0x00864C10 [decomp]`): that figure wears the equipment item. A tag that names no
    /// rostered hero is answered from the avatar's sheet - the engine's own fallback when the
    /// roster lookup misses.
    pub(super) fn hero_has_item(&self, args: &[Arg]) -> bool {
        let (Some(player), Some(name)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_str),
        ) else {
            return false;
        };
        let player = resolve_player(player);
        let Some(item) = args
            .get(2)
            .and_then(Arg::as_int)
            .and_then(|id| u32::try_from(id).ok())
        else {
            return false;
        };
        let sheet = match self.hero_position(player, name) {
            Some(at) => self.world.sheet(player, Who::Hero(at)),
            None => self.world.sheet(player, Who::Avatar),
        };
        sheet.is_some_and(|sheet| sheet.equipment.count_of(item) > 0)
    }

    /// `AvatarHasItemEquipped{Player, ItemId}` (`CScriptConditionTutorialAvatarHasItemEquipped`,
    /// `src: 0x00A0A460 [decomp]` -> `0x00983BF0 [decomp]`): the avatar wears the equipment item.
    /// Only the worn set answers: an item lying in the store is not "equipped".
    pub(super) fn avatar_has_item(&self, args: &[Arg]) -> bool {
        let (Some(player), Some(item)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return false;
        };
        let Some(item) = u32::try_from(item).ok() else {
            return false;
        };
        self.world
            .sheet(resolve_player(player), Who::Avatar)
            .is_some_and(|sheet| sheet.equipment.count_of(item) > 0)
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The money commands (`SF2-SCRIPT-CMD-MONEY`): `AvatarGoldTake` and `AvatarHasGold`, plus the
//! `AvatarGoldGive` the shared purse already answered.
//!
//! `AvatarGoldTake{Player, Gold}` builds `CScriptActionPlayerSubMoney(string, unsigned)`
//! (`0x00CFC320 [rtti]`); Execute `0x00A1C5D0 [decomp]` hands the name and the amount to
//! `0x00863DA0 [decomp]`, which resolves the name and, for a player (kind 7) or clan (kind `0xB`),
//! takes the amount from the purse at `entity + 0x168` with a floor at zero
//! (`0x007C8800 [decomp]`); a name no player carries changes nothing.
//!
//! `AvatarHasGold{Player, Amount}` builds `CScriptConditionPlayerHasMoney(string, unsigned)`
//! (`0x00CDAFF0 [rtti]`); Evaluate `0x00A12700 [decomp]` resolves the name the same way and
//! answers `cash >= amount` (an unsigned compare); an unknown name is false.
//!
//! `AvatarSilverTake`/`AvatarHasSilver` are the same two classes with the word "Silver" in their
//! description ("Silber gibts ja nicht mehr!"), so they answer here as well.

use crate::arg::Arg;

use super::{resolve_player, GameWorld};

impl GameWorld {
    /// `AvatarGoldTake{Player, Gold}` (`CScriptActionPlayerSubMoney`, Execute `0x00A1C5D0`).
    ///
    /// The amount is an unsigned word (`0x00CFC320 [rtti]`); a negative script number reaches the
    /// store as 0 rather than as a huge unsigned value. A player the map does not have is left
    /// alone, as the handler's resolve step does.
    pub(crate) fn player_sub_money(&mut self, args: &[Arg]) {
        let (Some(player), Some(amount)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return;
        };
        let player = resolve_player(player);
        if player.is_empty() || !self.has_known_player(player) {
            return;
        }
        self.world
            .take_money(player, u32::try_from(amount).unwrap_or(0));
    }

    /// `AvatarHasGold{Player, Amount}` (`CScriptConditionPlayerHasMoney`, Evaluate `0x00A12700`):
    /// the purse holds at least the amount. An unknown player answers false.
    pub(crate) fn player_has_money(&mut self, args: &[Arg]) -> bool {
        let (Some(player), Some(amount)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return false;
        };
        let player = resolve_player(player);
        if player.is_empty() || !self.has_known_player(player) {
            return false;
        }
        self.world
            .has_money(player, u32::try_from(amount).unwrap_or(0))
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-unit kill counters (`SF2-SCRIPT-CMD-KILLCOUNT`): `PlayerNPCKillCountIncrease` and
//! `PlayerRTSKillCountIncrease`.
//!
//! Both build `CScriptActionPlayerKillCountInc(string player, unsigned unit, unsigned type)`
//! (`0x00CF3800 [rtti]`), with `ktUnitTypeNpcConstant` (1) and `ktUnitTypeRtsConstant` (2) as the
//! third word (`gdsactionshealthmanaitemsmoneyresourcesxp.lua`). Execute `0x00A20EF0 [decomp]`
//! passes only the player name and the unit id to `0x00863D10 [decomp]` - the type word is stored
//! but never read - which resolves the name, walks every player (kind 7) and clan (kind `0xB`) the
//! name reaches and adds one to that player's counter for the unit (`0x007CAA20 [decomp]`, inside
//! the purse at `entity + 0x168`): the count is the 16-bit word at `+0x1a`, guarded by the row's
//! maximum at `+0x18`, and the increment notifies the purse's observers, which is what a quest's
//! kill condition listens to.
//!
//! A name no player carries changes nothing.

use crate::arg::Arg;

use super::{resolve_player, GameWorld};

impl GameWorld {
    /// `PlayerNPCKillCountIncrease{Player, UnitId}` / `PlayerRTSKillCountIncrease`
    /// (`CScriptActionPlayerKillCountInc`, Execute `0x00A20EF0`): one kill for that unit.
    ///
    /// The unit id is unsigned (`0x00CF3800 [rtti]`); the type word is not read by the handler and
    /// is not kept. The count lives in the world (`sf2_game::KillCounts`), so a later quest
    /// condition can read it.
    pub(crate) fn player_kill_count_inc(&mut self, args: &[Arg]) {
        let (Some(player), Some(unit)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return;
        };
        let player = resolve_player(player);
        if player.is_empty() || !self.has_known_player(player) {
            return;
        }
        let unit = u32::try_from(unit).unwrap_or(0);
        self.world.kills_mut().increment(player, unit);
    }
}

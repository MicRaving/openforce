// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell-memory condition (`SF2-SPELLS-MEM-D-CONDITION`).

use sf2_game::Who;

use super::{resolve_player, GameWorld};
use crate::arg::Arg;

impl GameWorld {
    /// `PlayerSpellIsMemorized{Player, Hero, Spell}` (`CScriptConditionTutorialSpellMemorized`,
    /// `src: 0x00A0C680`, `0x00A0A7B0 [decomp]`): the spell is in the bar of that character.
    /// `Hero` is 0 for the avatar and 1.. for a party position. The engine asks its tutorial
    /// manager, which reads the client's memorized list; the world's bar is that list.
    pub(super) fn spell_is_memorized(&self, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return false;
        };
        let who = match args.get(1).and_then(Arg::as_int).unwrap_or(0) {
            0 => Who::Avatar,
            n => match u8::try_from(n - 1) {
                Ok(at) => Who::Hero(at),
                Err(_) => return false,
            },
        };
        let Some(spell) = args
            .get(2)
            .and_then(Arg::as_int)
            .and_then(|v| u32::try_from(v).ok())
        else {
            return false;
        };
        self.world
            .spell_stores(player, who)
            .is_some_and(|stores| stores.bar.contains(spell))
    }
}

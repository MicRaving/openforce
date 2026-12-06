// SPDX-License-Identifier: GPL-3.0-or-later
//! `PlayerTeamTransfer{Player, Team}` (`SF2-SCRIPT-CMD-PLAYERTEAMTRANSFER`): a whole player joins
//! another team.
//!
//! The definition (`gdsactionsai.lua`, bind site `0x009B2F6A [surface]`) builds
//! `CScriptActionPlayerChangeTeam(string player, string team)`; Execute `0x00A20700 [decomp]` hands
//! both strings to `0x008655C0 [decomp]`. That handler resolves the team name to the clan table's
//! kind byte (0 for an unknown name), resolves the player by name, refuses everything but a player
//! object, sets the player's team, and then walks the player's figures and buildings twice
//! (figure list, then building list) putting each of them into the new team and telling the AI.
//!
//! The world keeps a player's team as the clan table's link plus the script's own override
//! (`sf2_game::World::set_player_team`), which is saved and hashed with the world.

use crate::arg::Arg;

use super::{resolve_player, GameWorld};

impl GameWorld {
    /// `PlayerTeamTransfer{Player, Team}` (`CScriptActionPlayerChangeTeam`, Execute `0x00A20700` →
    /// `0x008655C0 [decomp]`): the player and every figure and building it owns join the team the
    /// clan table names. An unknown player or team name changes nothing.
    pub(crate) fn player_change_team(&mut self, args: &[Arg]) {
        let (Some(player), Some(team)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_str),
        ) else {
            return;
        };
        let player = resolve_player(player);
        if player.is_empty() {
            return;
        }
        let Some(kind) = self
            .world
            .teams()
            .iter()
            .find(|entry| entry.name == team)
            .map(|entry| entry.kind)
        else {
            return;
        };
        self.world.set_player_team(player, kind);
    }
}

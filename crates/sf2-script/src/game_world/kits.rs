// SPDX-License-Identifier: GPL-3.0-or-later
//! The two player-kit classes (`SF2-RTS-KITTRANSFER`, `SF2-SKIRMISH-KIT`): the transfer that hands
//! a player a map's kit, and the spawn that puts a unit **into** a kit before it is handed over.
//!
//! `CScriptActionTransferPlayerkit{Player, PlayerKit}` is the engine's `PlayerKitTransfer` command
//! (`GdsActionsAi.lua`: "Übergibt einem Player ein Playerkit"). Its execute
//! (`src: 0x00A20560 [decomp]` -> `0x00863FC0` -> `0x007E4A20 [decomp]`) hands the player every
//! building and figure whose type-13 text names the kit, spawns each such building's type-14
//! starting workers (`src: 0x00853D10 [decomp]`), pays the kit record's items into the player's
//! stock (`0x007DDFF0 [decomp]`, the player's add-good slot) and destroys the kit record. The
//! rule and its numbers are `SF2-WORLD-ECONOMY` and `SF2-SKIRMISH-KIT`; the store is
//! [`crate::game_world::GameWorld`]'s world ([`sf2_game::World::kits`], which `sf2-game/src/kits.rs`
//! reads from chunks 1004/1006/1007).
//!
//! `FigureRtsKitSpawn` (`CScriptActionSpawnRTS` with a kit argument) spawns a unit into a kit that
//! nobody owns yet; the later transfer is what gives it a player (`gds/questrewards.lua`:
//! `PlayerKit = "the kit into which the units are spawned and handed over immediately"`). The
//! spawn itself stays in `game_world.rs` (it shares the RTS spawn's argument forms); this module
//! only records the result on the kit.

use std::rc::Rc;

use sf2_game::EntityId;

use crate::arg::Arg;

use super::{resolve_player, GameWorld};

impl GameWorld {
    /// `CScriptActionTransferPlayerkit(player, kit)`: hand the player the kit's entities and goods.
    ///
    /// The player name resolves like every other script player word (`default` is the human, see
    /// [`resolve_player`]); a player the map does not know is dropped, as the engine's lookup
    /// (`src: 0x007E7210 [decomp]`) returns nothing. A kit the map does not carry, and a kit an
    /// earlier transfer destroyed, change nothing.
    pub(crate) fn transfer_kit(&mut self, args: &[Arg]) {
        let (Some(player), Some(kit)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_str),
        ) else {
            return;
        };
        let player = resolve_player(player);
        if !self.has_known_player(player) {
            return;
        }
        let stack = self.stack.as_ref().map(Rc::clone);
        let Some(transfer) = self.world.transfer_kit(stack.as_deref(), player, kit) else {
            // The map does not carry the kit, or an earlier transfer destroyed it: nothing to do,
            // and nothing counted (the class is modelled; an absent kit is not a missing rule).
            return;
        };
        // A kit with the activation word set switches on a computer player that is not active
        // (`SF2-AI-SKIRMISH`, `src: 0x007E4A20 [decomp]`).
        if !self.world.human_players().contains(&player) {
            self.world.activate_by_kit(player, &transfer);
        }
        // The grant stays in the flag store in call order, for the front end and a save's audit
        // trail (an accepted transfer only: a refused one changes nothing at all).
        self.world.script_flags_mut().give_kit(player, kit);
    }

    /// Register a figure an RTS spawn created **into** `kit` (`FigureRtsKitSpawn`): its owner is
    /// the kit until a transfer hands both over. The world keeps it until that transfer
    /// (`World::attach_to_kit`), so a kit spawned into before its transfer still hands the unit
    /// over.
    pub(crate) fn spawn_into_kit(&mut self, kit: &str, figure: EntityId) {
        self.world.attach_to_kit(kit, figure);
    }
}

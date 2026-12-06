// SPDX-License-Identifier: GPL-3.0-or-later
//! The players' tech tree: the buildings and building upgrades a script unlocks
//! (`SF2-SCRIPT-CMD-PLAYERADDBUILDING`).
//!
//! `PlayerBuildingAdd{Player, BuildingId}` and `PlayerBuildingUpgradeAdd{Player, UpgradeId}` do
//! **not** place a building: the engine adds the id to the player's build menu
//! (`gdsactionshealthmanaitemsmoneyresourcesxp.lua`: "Fügt das Gebäude dem Techtree des Spielers
//! hinzu"). The world keeps that set per player so the RTS menu lane reads what a script unlocked;
//! nothing consumes it yet (the economy's `train`/`upgrade` orders check the placed buildings, not
//! this set).
//!
//! `src: 0x00863900` / `0x00863940 [decomp]` - the two adders, each resolving the player object
//! (class 7 or 0xb) and handing the id to the player's build list (`0x007dd540` / `0x007c85e0`).

use std::collections::{BTreeMap, BTreeSet};

/// One player's unlocked building and upgrade ids.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayerTech {
    /// Chunk-9008 building ids a script added.
    pub buildings: BTreeSet<u16>,
    /// Chunk-9008 upgrade ids a script added.
    pub upgrades: BTreeSet<u16>,
}

/// Every player's unlocked ids, by player name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tech {
    players: BTreeMap<String, PlayerTech>,
}

impl Tech {
    /// An empty tree.
    #[must_use]
    pub fn new() -> Tech {
        Tech::default()
    }

    /// `PlayerBuildingAdd`: add one building id to that player's build list.
    pub fn add_building(&mut self, player: &str, id: u16) {
        self.players
            .entry(player.to_string())
            .or_default()
            .buildings
            .insert(id);
    }

    /// `PlayerBuildingUpgradeAdd`: add one upgrade id to that player's build list.
    pub fn add_upgrade(&mut self, player: &str, id: u16) {
        self.players
            .entry(player.to_string())
            .or_default()
            .upgrades
            .insert(id);
    }

    /// Does the player's build list hold this building?
    #[must_use]
    pub fn has_building(&self, player: &str, id: u16) -> bool {
        self.players
            .get(player)
            .is_some_and(|tech| tech.buildings.contains(&id))
    }

    /// Does the player's build list hold this upgrade?
    #[must_use]
    pub fn has_upgrade(&self, player: &str, id: u16) -> bool {
        self.players
            .get(player)
            .is_some_and(|tech| tech.upgrades.contains(&id))
    }

    /// One player's unlocked ids, `None` when no script wrote any.
    #[must_use]
    pub fn player(&self, player: &str) -> Option<&PlayerTech> {
        self.players.get(player)
    }

    /// Every player a script unlocked something for, in name order.
    pub fn players(&self) -> impl Iterator<Item = (&str, &PlayerTech)> + '_ {
        self.players
            .iter()
            .map(|(player, tech)| (player.as_str(), tech))
    }
}

crate::codec::codec_struct!(PlayerTech {
    buildings,
    upgrades
});
crate::codec::codec_struct!(Tech { players });

impl crate::world::World {
    /// The players' unlocked buildings and upgrades (`SF2-SCRIPT-CMD-PLAYERADDBUILDING`).
    #[must_use]
    pub fn tech(&self) -> &Tech {
        &self.tech
    }

    /// The tech tree, for a script action to write.
    pub fn tech_mut(&mut self) -> &mut Tech {
        &mut self.tech
    }
}

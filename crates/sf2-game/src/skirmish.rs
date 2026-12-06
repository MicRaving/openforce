// SPDX-License-Identifier: GPL-3.0-or-later
//! The world's side of a skirmish start (`SF2-AI-SKIRMISH`): the map places one placeholder hall
//! per player slot (building 184, `LANPlaceHolderHQ`), the session start turns the hall that
//! carries a slot's kit into the slot race's headquarters, and the hall of a closed slot is
//! removed.
//!
//! The session itself - the lobby slots, the clan of a computer seat - is the caller's
//! (`sf2_save::skirmish`). A campaign's first map runs the same start for its human entry
//! (`SF2-SKIRMISH-CAMPAIGNSTART`, [`crate::campaign::World::start_campaign`]).

use sf2_data::layers::LayerStack;

use crate::kits::KitTransfer;
use crate::world::{EntityClass, EntityId, World};

/// The building every player-against-player map places for each player slot
/// (`src: 0x007A7090 [decomp]` tests the id 184).
pub const PLACEHOLDER_HALL: u16 = 184;

/// What the session start did for one player (`src: 0x007A72E0 [decomp]`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionStart {
    /// The placeholder hall that became the player's headquarters, when the kit named one and a
    /// headquarters was given (`src: 0x007A7090 [decomp]`).
    pub headquarters: Option<EntityId>,
    /// The team-link kit's transfer (`src: 0x007E4A20 [decomp]`).
    pub team: Option<KitTransfer>,
    /// The second start kit's transfer ([`crate::kits::second_start_kit`], `src: 0x007C97B0`).
    pub second: Option<KitTransfer>,
}

impl World {
    /// The living buildings `kit` names, in load order.
    fn kit_buildings(&self, kit: &str) -> Vec<EntityId> {
        self.kits().kit(kit).map_or_else(Vec::new, |kit| {
            kit.members()
                .iter()
                .map(|member| member.id())
                .filter(|id| {
                    self.entity(*id)
                        .is_some_and(|e| e.alive && e.class == EntityClass::Building)
                })
                .collect()
        })
    }

    /// The kit the map's team table links with `player` (`SF2-SKIRMISH-MAPDATA`), `None` without a
    /// link or when the link carries the placeholder word `None` a few maps store.
    #[must_use]
    pub fn team_kit(&self, player: &str) -> Option<&str> {
        self.teams()
            .iter()
            .flat_map(|team| team.links.iter())
            .find(|link| link.player == player)
            .map(|link| link.kit.as_str())
            .filter(|kit| !kit.is_empty() && *kit != "None")
    }

    /// The session start's work for one player (`src: 0x007A72E0 [decomp]`), in the engine's order:
    /// the placeholder hall that names `kit` becomes the player's headquarters
    /// ([`Self::place_start_hall`], `src: 0x007A7090`) when a headquarters is given, then the
    /// team-link kit `kit` is transferred (`src: 0x007E4A20`), then the second start kit
    /// ([`crate::kits::second_start_kit`], `src: 0x007C97B0`). A kit the map does not carry, or one
    /// a transfer already destroyed, changes nothing (a kit is one-shot).
    ///
    /// `headquarters` is the race's hall: the session start takes the slot's race, and a campaign
    /// map can force one (a value other than 0 and 4 replaces the slot's, `src: 0x007A72E0`). No
    /// shipped campaign map names a placeholder hall in its human kit and the human has no player
    /// record of its own, so a campaign passes `None` and no hall is placed (`SF2-SKIRMISH-CAMPAIGNSTART`).
    ///
    /// `avatar_name` is the character name the second kit's name carries; a headless run passes
    /// `""` ([`crate::kits::second_start_kit`]).
    pub fn start_slot(
        &mut self,
        stack: Option<&LayerStack>,
        player: &str,
        kit: &str,
        headquarters: Option<u16>,
        avatar_name: &str,
    ) -> SessionStart {
        let hall = headquarters.and_then(|id| self.place_start_hall(player, kit, id));
        let team = self.transfer_kit(stack, player, kit);
        let second = self.transfer_kit(stack, player, &crate::kits::second_start_kit(avatar_name));
        SessionStart {
            headquarters: hall,
            team,
            second,
        }
    }

    /// Turn the placeholder hall that carries `kit` into `player`'s headquarters
    /// (`src: 0x007A7090 [decomp]`): the first of the kit's buildings with id
    /// [`PLACEHOLDER_HALL`] becomes `headquarters` at the same place and turn, owned by the
    /// player, still naming the kit and carrying its starting workers. `None` when the kit holds
    /// no placeholder.
    ///
    /// The engine destroys the placeholder and creates a new building; the port retypes the
    /// entity, which keeps its place in the kit.
    pub fn place_start_hall(
        &mut self,
        player: &str,
        kit: &str,
        headquarters: u16,
    ) -> Option<EntityId> {
        let id = self.kit_buildings(kit).into_iter().find(|id| {
            self.entity(*id)
                .is_some_and(|e| e.kind == u32::from(PLACEHOLDER_HALL))
        })?;
        let team = self.player_team(player);
        let hall = self.entity_mut(id)?;
        hall.kind = u32::from(headquarters);
        hall.owner = Some(player.to_owned());
        hall.team = team.or(hall.team);
        Some(id)
    }

    /// A closed slot (`src: 0x007A6D60 [decomp]`): the buildings that name its kit leave the
    /// world. Answers how many.
    pub fn close_start_slot(&mut self, kit: &str) -> usize {
        self.kit_buildings(kit)
            .into_iter()
            .filter(|id| self.remove_entity(*id))
            .count()
    }

    /// The activation half of a kit transfer (`src: 0x007E4A20 [decomp]`): a receiver that is not
    /// active is switched on when the kit's activation word is set. For a computer player that is
    /// its clan's activation; a clan that was deactivated is past that and stays off. The caller
    /// passes computer players only (a human player has no clan). Answers whether the clan was
    /// activated now.
    pub fn activate_by_kit(&mut self, player: &str, transfer: &KitTransfer) -> bool {
        let inactive = self
            .clan_state(player)
            .is_none_or(|clan| clan.state() == crate::clan::ActivationState::Inactive);
        transfer.activates && inactive && self.activate_clan(player).is_some()
    }
}

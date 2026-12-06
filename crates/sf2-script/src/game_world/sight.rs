// SPDX-License-Identifier: GPL-3.0-or-later
//! What a script changes about the player's picture of the map: the shared team sight
//! (`SF2-SCRIPT-CMD-COMMONSIGHT`), the minimap alert marker (`SF2-SCRIPT-CMD-MINIMAPALERT`) and an
//! atmosphere zone's day/night set (`SF2-SCRIPT-CMD-ATMOZONE`).
//!
//! None of the three changes a figure: the fog flag and the zone sets are world state
//! (`SF2-WORLD-COMMONSIGHT`, `SF2-WORLD-ATMOZONE`), the minimap marker is a request for the screen
//! and lands in [`crate::Staging`] like a sound or an effect.

use crate::arg::Arg;

use super::{number, GameWorld};

/// One `CScriptActionMinimapAlert` call: where the marker goes and the type word the engine hands
/// its minimap (`src: 0x00A219E0 [decomp]` -> `0x00984B70`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinimapAlert {
    /// The point, `[x, z]` in world units.
    pub at: [f32; 2],
    /// `ktTypeParam` as the engine's byte. The five marker classes the GUI registers
    /// (`CGUIMiniMapAlertMarker{Default,Quest,QuickSelect,Dead,Outcry}`, `[rtti]`) are not mapped to
    /// the numbers yet (**open**): the number is kept as written.
    pub kind: u8,
}

impl GameWorld {
    /// `FogOfWarTeamAdd{Team}` / `FogOfWarTeamRemove{Team}`
    /// (`CScriptActionTeamSetCommonSight`, `src: 0x00A211D0` -> `0x00862220 [decomp]`): the team's
    /// sight is shared with the player, or no longer. A name the map's teams do not carry, and the
    /// team byte 0, change nothing.
    pub(crate) fn common_sight(&mut self, args: &[Arg]) {
        let (Some(team), Some(shared)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return;
        };
        let Some(kind) = self
            .world
            .teams()
            .iter()
            .find(|entry| entry.name == team)
            .map(|entry| entry.kind)
        else {
            return;
        };
        self.world.set_common_sight(kind, shared != 0);
    }

    /// `MinimapAlertSet{X, Y, Type}` / `MinimapAlertSetToEntity{Tag, Type}`
    /// (`CScriptActionMinimapAlert`, `src: 0x00A219E0 [decomp]` -> `0x00984B70`): a marker on the
    /// minimap at the point, or at the first living entity carrying the tag. The picture draws it
    /// from [`crate::Staging::alerts`].
    pub(crate) fn minimap_alert(&mut self, args: &[Arg]) {
        let (at, kind) = match args.first() {
            Some(Arg::Str(tag)) => {
                let Some(entity) = self.world.living_tagged(tag).next() else {
                    return;
                };
                (
                    [entity.position[0], entity.position[2]],
                    args.get(1).and_then(Arg::as_int).unwrap_or(0),
                )
            }
            _ => (
                [number(args, 0), number(args, 1)],
                args.get(2).and_then(Arg::as_int).unwrap_or(0),
            ),
        };
        if !at[0].is_finite() || !at[1].is_finite() {
            return;
        }
        self.staging.alerts.push(MinimapAlert {
            at,
            kind: u8::try_from(kind.clamp(0, 255)).unwrap_or(0),
        });
    }

    /// `AtmoZoneChange{Tag, AtmoDay, AtmoNight}`
    /// (`CScriptActionAtmoZoneChangeType`, `src: 0x00A212F0` -> `0x00862340 [decomp]`): the zone
    /// carrying the tag plays those two sets; a tag the map's chunk `1010` does not carry as a zone
    /// changes nothing.
    pub(crate) fn atmo_zone_change(&mut self, args: &[Arg]) {
        let (Some(tag), Some(day), Some(night)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_str),
            args.get(2).and_then(Arg::as_str),
        ) else {
            return;
        };
        self.world.set_atmo_zone(tag, day, night);
    }
}

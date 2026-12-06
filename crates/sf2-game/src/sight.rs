// SPDX-License-Identifier: GPL-3.0-or-later
//! Team common sight (`SF2-WORLD-COMMONSIGHT`): `FogOfWarTeamAdd{Team}` makes a team's discoveries
//! reveal the player's fog of war as well, `FogOfWarTeamRemove{Team}` stops it.
//!
//! `src: 0x00A211D0 [decomp]` (the execute) hands the team name and the value word to
//! `0x00862220 [decomp]`, which resolves the team record by its name and sets or clears the flag on
//! it. The GDS definitions are `gdsactionsfx.lua`'s `FogOfWarTeamAdd` (`ktTeamParam`,
//! `ktValueTrueConstant`) and `FogOfWarTeamRemove` (`ktValueFalseConstant`): "the fog of war is
//! additionally revealed by the named team".
//!
//! The fog the port keeps is the script's own reveal record (`sf2_game::ScriptFlags::add_reveal`,
//! `SF2-SCRIPT-CMD-FOWDISCOVER`); the teams sharing it are this flag, so a fog renderer reads both
//! and the tutorial/HUD lanes can ask [`World::common_sight`]. The engine measures sight per fog
//! layer; the port has no visibility pass yet, so the flag is kept per team byte and nothing
//! reveals by itself (**open**, `SF2-WORLD-FOG`).

use std::collections::BTreeSet;

/// The team bytes whose sight is shared with the player, in byte order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommonSight {
    teams: BTreeSet<u8>,
}

impl CommonSight {
    /// Set or clear one team's flag; `true` when the set changed.
    pub fn set(&mut self, team: u8, shared: bool) -> bool {
        if shared {
            self.teams.insert(team)
        } else {
            self.teams.remove(&team)
        }
    }

    /// Does the team share its sight?
    #[must_use]
    pub fn contains(&self, team: u8) -> bool {
        self.teams.contains(&team)
    }

    /// The teams that share their sight, in byte order.
    pub fn iter(&self) -> impl Iterator<Item = u8> + '_ {
        self.teams.iter().copied()
    }

    /// How many teams share their sight.
    #[must_use]
    pub fn len(&self) -> usize {
        self.teams.len()
    }

    /// Does no team share its sight?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.teams.is_empty()
    }
}

impl crate::world::World {
    /// `FogOfWarTeamAdd` / `FogOfWarTeamRemove`: the team byte's sight is (no longer) shared.
    /// `false` for the team byte 0, which is no team (the adapter drops a name it cannot resolve
    /// to a kind, as `FigureTeamTransfer` does).
    pub fn set_common_sight(&mut self, team: u8, shared: bool) -> bool {
        if team == 0 {
            return false;
        }
        self.sight.set(team, shared)
    }

    /// Does that team share its sight with the player?
    #[must_use]
    pub fn common_sight(&self, team: u8) -> bool {
        team != 0 && self.sight.contains(team)
    }

    /// Every team that shares its sight, in byte order.
    #[must_use]
    pub fn common_sight_teams(&self) -> &CommonSight {
        &self.sight
    }
}

// The save format's encodings (`SF2-SAVE-WORLD`).
crate::codec::codec_struct!(CommonSight { teams });

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::codec::{Codec, Reader, Writer};

    use super::*;

    #[test]
    fn sight_is_shared_per_team_and_round_trips() {
        let mut sight = CommonSight::default();
        assert!(sight.is_empty());
        assert!(sight.set(3, true));
        assert!(!sight.set(3, true), "the second add changes nothing");
        assert!(sight.set(5, true));
        assert!(sight.contains(3) && sight.contains(5));
        assert!(!sight.contains(4));
        assert_eq!(sight.iter().collect::<Vec<_>>(), vec![3, 5]);
        assert!(sight.set(3, false));
        assert!(!sight.contains(3));
        assert_eq!(sight.len(), 1);

        let mut writer = Writer::new();
        writer.put(&sight);
        let bytes = writer.finish();
        let mut reader = Reader::new(&bytes);
        let back = CommonSight::get(&mut reader).expect("the flag reads back");
        assert_eq!(back, sight);
        assert_eq!(reader.remaining(), 0);
    }
}

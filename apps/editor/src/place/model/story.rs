// SPDX-License-Identifier: GPL-3.0-or-later
//! A placed unit as a story character: its NPC id and its side (EDITOR-CAMPAIGN 3a).
//!
//! The NPC id is the unit record's `+8` word: the number the platform's scripts name the figure
//! by (`n<id>.lua`, `FigureDead{NpcId}`, `docs/FORMATS.md` Wave AF); 0 is the avatar and means "no
//! story character". The side is the record's clan byte, an id of the map's clan list (chunk
//! `0x2E`): 0 is neutral wildlife, which the battle rules never make hostile, 1..=27 the AI clans
//! (`SetClan` 0x006CCB20, AI-01-03). The same refusals as `campaign::link`'s map-file writers;
//! these edit the open records instead, one undo step each.

use super::{Family, PlaceState, Selection};
use crate::terrain::map::OpenMap;

/// The first id the free-id search tries (EDITOR-CAMPAIGN 3a: far above the shipped platforms'
/// script numbers).
pub const FIRST_FREE_NPC: u16 = 62000;

impl PlaceState {
    /// The NPC id of a unit record (0: none).
    pub fn unit_npc(&self, index: usize) -> Option<u16> {
        self.units.get(index).map(|r| r.word8)
    }

    /// The clan byte of a unit record.
    pub fn unit_clan(&self, index: usize) -> Option<u8> {
        self.units.get(index).map(|r| r.owner_clan)
    }

    /// The first id from [`FIRST_FREE_NPC`] that no unit's NPC id and no object's script id of
    /// the map uses.
    pub fn free_npc_id(&self) -> Option<u16> {
        let used: std::collections::BTreeSet<u32> = self
            .units
            .iter()
            .map(|r| u32::from(r.word8))
            .chain(self.objects.iter().filter_map(|o| o.dword8))
            .collect();
        (FIRST_FREE_NPC..=u16::MAX).find(|id| !used.contains(&u32::from(*id)))
    }

    /// Give a unit record an NPC id (0 clears it). Refuses an id another unit of the map has.
    pub fn set_unit_npc(
        &mut self,
        map: &mut OpenMap,
        index: usize,
        npc: u16,
    ) -> Result<bool, String> {
        if npc != 0
            && self
                .units
                .iter()
                .enumerate()
                .any(|(i, r)| i != index && r.word8 == npc)
        {
            return Err(format!("NPC id {npc} is another unit's on this map"));
        }
        if self.units.get(index).is_none_or(|r| r.word8 == npc) {
            return Ok(false);
        }
        let changed = self.edit(map, |state, _| match state.units.get_mut(index) {
            Some(record) => {
                record.word8 = npc;
                true
            }
            None => false,
        });
        if changed {
            self.pending.insert(Family::Unit);
            self.status = Some(if npc == 0 {
                "the unit is no story character any more".to_string()
            } else {
                format!("the unit is story character {npc}")
            });
            self.sync(map);
        }
        Ok(changed)
    }

    /// Put a unit record on a side: 0 (neutral wildlife) or an AI clan 1..=27.
    pub fn set_unit_clan(
        &mut self,
        map: &mut OpenMap,
        index: usize,
        clan: u8,
    ) -> Result<bool, String> {
        if clan > 27 {
            return Err(format!(
                "clan {clan} is not an AI clan (1..=27) or neutral (0)"
            ));
        }
        if self.units.get(index).is_none_or(|r| r.owner_clan == clan) {
            return Ok(false);
        }
        let changed = self.edit(map, |state, _| match state.units.get_mut(index) {
            Some(record) => {
                record.owner_clan = clan;
                true
            }
            None => false,
        });
        if changed {
            self.epoch = self.epoch.saturating_add(1);
            self.pending.insert(Family::Unit);
            self.sync(map);
        }
        Ok(changed)
    }

    /// The sides a unit can be put on: neutral, then the map's own clan list (chunk `0x2E`), then
    /// the clans other units of the map already use, the AI clans only.
    pub fn sides(&self, map: &OpenMap) -> Vec<u8> {
        let mut out = vec![0u8];
        if let Some(list) = map.document().views.clan_ids.as_ref() {
            out.extend(list.bytes.iter().copied().filter(|c| (1..=27).contains(c)));
        }
        out.extend(
            self.units
                .iter()
                .map(|r| r.owner_clan)
                .filter(|c| (1..=27).contains(c)),
        );
        let mut seen = std::collections::BTreeSet::new();
        out.retain(|c| seen.insert(*c));
        out
    }

    /// Whether the selection is one unit (the story fields' panel).
    pub fn selected_unit(&self) -> Option<usize> {
        match self.selection {
            Selection::Unit(index) => Some(index),
            _ => None,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::Pick;
    use super::*;

    #[test]
    fn a_unit_gets_a_free_npc_id_and_a_side_with_undo() {
        let dir = std::env::temp_dir().join("openforce-place-story");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("story.map");
        std::fs::write(&path, super::super::tests_support::sample_map()).expect("write");
        let mut map = OpenMap::open(&path).expect("opens");
        let mut place = PlaceState::new();
        place.load(&map);
        assert!(place.place_pick(&mut map, &Pick::new(Family::Unit, 300, "a"), (1, 1)));
        assert!(place.place_pick(&mut map, &Pick::new(Family::Unit, 300, "b"), (2, 2)));
        let id = place.free_npc_id().unwrap();
        assert_eq!(id, FIRST_FREE_NPC);
        assert!(place.set_unit_npc(&mut map, 0, id).unwrap());
        assert_eq!(place.free_npc_id(), Some(FIRST_FREE_NPC + 1));
        assert!(
            place.set_unit_npc(&mut map, 1, id).is_err(),
            "ids are one per map"
        );
        assert!(place.set_unit_clan(&mut map, 0, 7).unwrap());
        assert!(place.set_unit_clan(&mut map, 0, 28).is_err());
        assert_eq!((place.unit_npc(0), place.unit_clan(0)), (Some(id), Some(7)));
        // The written chunk carries both (what `campaign::link::npcs_of` reads back).
        assert_eq!(
            map.document()
                .views
                .objects
                .first()
                .map(|p| (p.w4, p.owner_clan())),
            Some((id, Some(7)))
        );
        assert!(place.undo(&mut map));
        assert_eq!(place.unit_clan(0), Some(0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a placement may stand (EDITOR-PLACE-03, `docs/spec/EDITOR-PLACE.md`).
//!
//! A placement never silently covers what the map already holds. The verdict reads the engine's
//! own rules, never a guess:
//!
//! * **a figure** (a unit, and a start point, where the avatar is put) needs a cell the engine
//!   calls passable: MAP-01-08 (0x00723800) over the current, painted tiles - not closed by the
//!   map's list or a patch, not deep water, not void, not an impassable ground
//!   ([`crate::terrain::passability`]) - and a cell no other unit record holds;
//! * **a building** needs its whole footprint (MAP-01-07, chunk 2030 rasterised at its angle,
//!   `sf_game::footprint`) inside the map's rim, passable, dry, and free of the other buildings'
//!   footprints and of units - the ground part of the engine's own site test (0x006D7D30,
//!   `sf_game::World::site_terrain_blocker`);
//! * **an object, a monument or a portal** may not take a cell another object, monument or portal
//!   holds (the engine's object table keeps one object per anchor cell, 0x006C0260, so the second
//!   would vanish in play; **Allow overlap** does not lift it); in water it is placed with a
//!   warning, unless it is a fish deposit (`Deposit::of_type`, 0x700..=0x77F), which belongs
//!   there. Neighbouring cells are never checked: pieces may overlap freely (EDITOR-PLACE-06).
//!
//! **Allow overlap** (EDITOR-PLACE-06) lifts a building's two overlap checks (another building's
//! footprint, a unit's cell); the ground checks stay.
//!
//! A map without a tile table (a synthetic test map) cannot be judged: every cell is accepted.

use sf_game::footprint::{special_placed, world_object_placed};
use std::hash::{Hash, Hasher};

use super::{Family, PlaceState, Selection};
use crate::terrain::map::OpenMap;
use crate::terrain::passability::PassabilityGrid;

/// What the placement rule says about a type at a cell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Verdict {
    /// It may stand there.
    #[default]
    Ok,
    /// It may stand there, but the author should know why it looks odd.
    Warn(String),
    /// It may not: the reason.
    Invalid(String),
}

impl Verdict {
    /// Whether the placement is refused.
    pub fn is_invalid(&self) -> bool {
        matches!(self, Verdict::Invalid(_))
    }

    /// The reason, for a warning or a refusal.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Verdict::Ok => None,
            Verdict::Warn(why) | Verdict::Invalid(why) => Some(why),
        }
    }
}

/// A hash of the tile layer: the passability is rebuilt when a paint stroke changes it.
fn tiles_key(map: &OpenMap) -> u64 {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    map.tiles().tiles().hash(&mut hash);
    map.side().hash(&mut hash);
    hash.finish()
}

impl PlaceState {
    /// The engine's passability of the current tiles, built when the tiles changed. `None` when
    /// the map cannot be judged (no tile table).
    fn passability(&mut self, map: &OpenMap) -> Option<&PassabilityGrid> {
        let key = tiles_key(map);
        if self.passability.as_ref().is_none_or(|(k, _)| *k != key) {
            let grid = PassabilityGrid::analyse(map.document(), Some(map.tiles().tiles())).ok()?;
            self.passability = Some((key, grid));
        }
        self.passability.as_ref().map(|(_, grid)| grid)
    }

    /// The footprints of the loaded database (read once).
    pub(super) fn footprint_catalog(&mut self) -> Option<&sf_game::footprint::FootprintCatalog> {
        if self.footprints.is_none() {
            let db = self.database.as_ref()?;
            self.footprints = Some(sf_game::footprint::FootprintCatalog::from_database(db));
        }
        self.footprints.as_ref()
    }

    /// The cells a building of `kind` at `angle` covers around `anchor` (solid and field cells,
    /// MAP-01-07); the anchor alone when the database has no outline for it.
    fn building_cells(&mut self, kind: u16, angle: u16, anchor: (u16, u16)) -> Vec<(i32, i32)> {
        use sf_game::footprint::mask_bits;
        let shape = u8::try_from(kind).ok().and_then(|kind| {
            self.footprint_catalog()
                .and_then(|c| c.buildings.get(&kind))
                .filter(|s| s.valid)
                .cloned()
        });
        let (ax, ay) = (i32::from(anchor.0), i32::from(anchor.1));
        match shape {
            Some(shape) => shape
                .mask(angle)
                .cells()
                .filter(|(_, _, bits)| *bits & (mask_bits::SOLID | mask_bits::FIELD) != 0)
                .map(|(dx, dy, _)| (ax + dx, ay + dy))
                .collect(),
            None => vec![(ax, ay)],
        }
    }

    /// The placement rule's verdict for `family`'s type `id` at `angle` on `cell`. `ignore` lists
    /// records that do not block (the group being moved).
    pub fn verdict_for(
        &mut self,
        map: &OpenMap,
        family: Family,
        id: u16,
        angle: u16,
        cell: (u16, u16),
        ignore: &[Selection],
    ) -> Verdict {
        let side = map.side();
        if cell.0 >= side || cell.1 >= side {
            return Verdict::Invalid(format!("outside the {side}² map"));
        }
        let unit_at = |state: &PlaceState, at: (i32, i32)| {
            state.unit_records().iter().enumerate().any(|(i, r)| {
                !ignore.contains(&Selection::Unit(i)) && (i32::from(r.x), i32::from(r.y)) == at
            })
        };
        match family {
            Family::Unit | Family::StartPoint => {
                if let Some(grid) = self.passability(map) {
                    let reason = grid.reason(cell.0, cell.1);
                    if !reason.is_open() {
                        return Verdict::Invalid(format!(
                            "a figure cannot stand here ({})",
                            reason.label().to_lowercase()
                        ));
                    }
                }
                if family == Family::Unit && unit_at(self, (i32::from(cell.0), i32::from(cell.1))) {
                    return Verdict::Invalid("another unit stands on this cell".to_string());
                }
                Verdict::Ok
            }
            Family::Building => {
                let cells = self.building_cells(id, angle, cell);
                let mut taken = std::collections::BTreeSet::new();
                let others: Vec<(u16, u16, (u16, u16))> = map
                    .start_buildings()
                    .records()
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !ignore.contains(&Selection::Building(*i)))
                    .map(|(_, b)| (u16::from(b.building_type), b.angle, (b.x, b.y)))
                    .collect();
                for (kind, angle, at) in others {
                    taken.extend(self.building_cells(kind, angle, at));
                }
                let side = i32::from(side);
                let grid = self.passability(map).cloned();
                let mut overlaps = false;
                for (x, y) in cells {
                    if x <= 0 || y <= 0 || x >= side - 1 || y >= side - 1 {
                        return Verdict::Invalid(
                            "the building would reach past the map's rim".into(),
                        );
                    }
                    let (ux, uy) = (u16::try_from(x).unwrap_or(0), u16::try_from(y).unwrap_or(0));
                    if let Some(grid) = grid.as_ref() {
                        if grid.under_water(ux, uy) {
                            return Verdict::Invalid("the building would stand in water".into());
                        }
                        let reason = grid.reason(ux, uy);
                        if !reason.is_open() {
                            return Verdict::Invalid(format!(
                                "the footprint covers ground nothing can stand on ({})",
                                reason.label().to_lowercase()
                            ));
                        }
                    }
                    let over_building = taken.contains(&(x, y));
                    let over_unit = unit_at(self, (x, y));
                    if (over_building || over_unit) && !self.allow_overlap {
                        return Verdict::Invalid(if over_building {
                            "it would overlap another building (Allow overlap lifts this)".into()
                        } else {
                            "a unit stands on its footprint (Allow overlap lifts this)".into()
                        });
                    }
                    overlaps |= over_building || over_unit;
                }
                if overlaps {
                    return Verdict::Warn(
                        "overlaps another building or a unit: allowed (Allow overlap is on)".into(),
                    );
                }
                Verdict::Ok
            }
            Family::Object | Family::Monument | Family::Portal => {
                // The engine's object table holds one object per anchor cell, across the three
                // families (0x006C0260 ignores the second): a record there would vanish in play,
                // so Allow overlap does not lift this. A record whose type the map loader never
                // places is not an occupant (the same predicates as `footprint::place_from_map`).
                let holds = |other: Family| match other {
                    Family::Object => self.objects.iter().enumerate().any(|(i, record)| {
                        world_object_placed(record.object)
                            && !ignore.contains(&Selection::Object(i))
                            && (record.x, record.y) == cell
                    }),
                    Family::Monument => self.monuments.iter().enumerate().any(|(i, record)| {
                        special_placed(record.object)
                            && !ignore.contains(&Selection::Monument(i))
                            && (record.x, record.y) == cell
                    }),
                    Family::Portal => self.portals.iter().enumerate().any(|(i, record)| {
                        !ignore.contains(&Selection::Portal(i)) && (record.x, record.y) == cell
                    }),
                    _ => false,
                };
                let held_by = [Family::Object, Family::Monument, Family::Portal]
                    .into_iter()
                    .find(|other| holds(*other));
                if let Some(other) = held_by {
                    return Verdict::Invalid(format!(
                        "another {} holds this cell: the game keeps one object per cell, so a \
                         second one would not appear (build the shape on neighbouring cells)",
                        other.label().to_lowercase()
                    ));
                }
                let fish = family == Family::Object
                    && sf_game::rts::objects::Deposit::of_type(id)
                        == Some(sf_game::rts::objects::Deposit::Fish);
                let wet = self
                    .passability(map)
                    .is_some_and(|grid| grid.under_water(cell.0, cell.1));
                if wet && !fish {
                    return Verdict::Warn("it stands in the water".to_string());
                }
                Verdict::Ok
            }
        }
    }

    /// The verdict for the held pick at the hover cell, kept in [`PlaceState::verdict`] for the
    /// ghost and the cursor label.
    pub fn refresh_verdict(&mut self, map: &OpenMap) {
        self.verdict = match (self.held.clone(), self.hover) {
            (Some(pick), Some(cell)) => {
                self.verdict_for(map, pick.family, pick.id, pick.angle, cell, &[])
            }
            _ => Verdict::Ok,
        };
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::Pick;
    use super::*;

    #[test]
    fn a_second_unit_on_a_taken_cell_is_refused_and_the_first_stays() {
        let dir = std::env::temp_dir().join("openforce-place-valid-units");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("valid.map");
        std::fs::write(&path, super::super::tests_support::sample_map()).expect("write");
        let mut map = OpenMap::open(&path).expect("opens");
        let mut place = PlaceState::new();
        place.load(&map);
        assert!(place.place_pick(&mut map, &Pick::new(Family::Unit, 300, "a"), (2, 2)));
        assert!(!place.place_pick(&mut map, &Pick::new(Family::Unit, 301, "b"), (2, 2)));
        assert!(place
            .status
            .as_deref()
            .unwrap_or("")
            .contains("another unit"));
        assert_eq!(place.count(Family::Unit), 1);
        // The held pick's verdict feeds the ghost.
        place.held = Some(Pick::new(Family::Unit, 301, "b"));
        place.hover = Some((2, 2));
        place.refresh_verdict(&map);
        assert!(place.verdict.is_invalid());
        place.hover = Some((3, 2));
        place.refresh_verdict(&map);
        assert_eq!(place.verdict, Verdict::Ok);
        // Objects: one per cell as well.
        assert!(place.place_pick(&mut map, &Pick::new(Family::Object, 0x180, "rock"), (4, 4)));
        assert!(!place.place_pick(&mut map, &Pick::new(Family::Object, 0x181, "rock"), (4, 4)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn records_the_game_never_places_do_not_hold_an_object_anchor() {
        let dir = std::env::temp_dir().join(format!(
            "openforce-place-valid-unplaced-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("valid.map");
        let mut payload = Vec::new();
        for (x, y, kind) in [(3u16, 3u16, 0u16), (4, 4, 0x10)] {
            for word in [x, y, kind, 0] {
                payload.extend_from_slice(&word.to_le_bytes());
            }
        }
        std::fs::write(
            &path,
            super::super::tests_support::sample_map_with(&[(0x1D, 3, payload)]),
        )
        .expect("write");
        let map = OpenMap::open(&path).expect("opens");
        let mut place = PlaceState::new();
        place.load(&map);
        assert_eq!(place.count(Family::Object), 2);
        assert!(!world_object_placed(0));
        assert!(!world_object_placed(0x10));
        for cell in [(3, 3), (4, 4)] {
            assert_eq!(
                place.verdict_for(&map, Family::Object, 0x180, 0, cell, &[]),
                Verdict::Ok,
                "the loader-ignored record at {cell:?} is not an occupant"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On a real map: a unit on deep water is refused with the passability reason, a unit on
    /// open ground is accepted (corpus-skipped).
    #[test]
    fn corpus_a_unit_in_deep_water_is_refused() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let path = std::path::PathBuf::from(corpus)
            .join("map")
            .join("lan")
            .join("Ashvale.map");
        if !path.is_file() {
            eprintln!("skipped: Ashvale absent");
            return;
        }
        let map = OpenMap::open(&path).expect("opens");
        let mut place = PlaceState::new();
        place.load(&map);
        let grid = PassabilityGrid::analyse(map.document(), None).expect("judged");
        let side = map.side();
        let wet = (0..side)
            .flat_map(|y| (0..side).map(move |x| (x, y)))
            .find(|(x, y)| grid.under_water(*x, *y) && !grid.reason(*x, *y).is_open());
        let open = (0..side)
            .flat_map(|y| (0..side).map(move |x| (x, y)))
            .find(|(x, y)| {
                grid.reason(*x, *y).is_open()
                    && !place.unit_records().iter().any(|r| (r.x, r.y) == (*x, *y))
            })
            .expect("Ashvale has open ground");
        if let Some(cell) = wet {
            let verdict = place.verdict_for(&map, Family::Unit, 1, 0, cell, &[]);
            assert!(verdict.is_invalid(), "{verdict:?} at {cell:?}");
        }
        assert_eq!(
            place.verdict_for(&map, Family::Unit, 1, 0, open, &[]),
            Verdict::Ok
        );
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The selector's multi-selection: Shift+click toggles a record, a box drag selects every record
//! inside it, and a move or a delete takes the whole group (EDITOR-PLACE-01).

use super::{Family, PlaceState, Selection};
use crate::terrain::map::OpenMap;

/// A record and the cell a group move takes it to.
pub(crate) type Target = (Selection, (u16, u16));

impl PlaceState {
    /// Every selected record, the primary first.
    pub fn selected(&self) -> Vec<Selection> {
        let mut out = Vec::with_capacity(1 + self.group.len());
        if self.selection != Selection::None {
            out.push(self.selection);
        }
        for record in &self.group {
            if *record != Selection::None && !out.contains(record) {
                out.push(*record);
            }
        }
        out
    }

    /// Whether a record is part of the selection.
    pub fn is_selected(&self, record: Selection) -> bool {
        record != Selection::None && (self.selection == record || self.group.contains(&record))
    }

    /// Select nothing.
    pub fn clear_selection(&mut self) {
        self.selection = Selection::None;
        self.group.clear();
    }

    /// Shift+click: add the record under a cell to the selection, or take it out when it is in.
    /// Returns the record the click named.
    pub fn toggle_at(&mut self, map: &OpenMap, cell: (u16, u16)) -> Selection {
        let picked = self.pick(map, cell, 1);
        if picked == Selection::None {
            return picked;
        }
        if self.selection == picked {
            // The primary goes; the next of the group takes its place.
            self.selection = if self.group.is_empty() {
                Selection::None
            } else {
                self.group.remove(0)
            };
        } else if let Some(at) = self.group.iter().position(|s| *s == picked) {
            self.group.remove(at);
        } else {
            if self.selection != Selection::None {
                self.group.push(self.selection);
            }
            self.selection = picked;
        }
        picked
    }

    /// Every record whose cell lies in the rectangle spanned by two cells (inclusive).
    pub fn records_in(&self, map: &OpenMap, a: (u16, u16), b: (u16, u16)) -> Vec<Selection> {
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        let inside = |(x, y): (u16, u16)| (x0..=x1).contains(&x) && (y0..=y1).contains(&y);
        let mut out = Vec::new();
        for family in Family::ALL {
            for index in 0..self.count_on(map, family) {
                let record = Selection::at(family, index);
                if self.cell_of(map, record).is_some_and(inside) {
                    out.push(record);
                }
            }
        }
        out
    }

    /// A family's record count, the buildings from the map's list.
    fn count_on(&self, map: &OpenMap, family: Family) -> usize {
        match family {
            Family::Building => map.start_buildings().records().len(),
            other => self.count(other),
        }
    }

    /// Select every record in the box between two cells; `additive` keeps the current selection.
    /// Returns how many records the box held.
    pub fn select_box(
        &mut self,
        map: &OpenMap,
        a: (u16, u16),
        b: (u16, u16),
        additive: bool,
    ) -> usize {
        let inside = self.records_in(map, a, b);
        let mut all = if additive {
            self.selected()
        } else {
            Vec::new()
        };
        for record in &inside {
            if !all.contains(record) {
                all.push(*record);
            }
        }
        self.selection = all.first().copied().unwrap_or(Selection::None);
        self.group = all.into_iter().skip(1).collect();
        inside.len()
    }

    /// Where every selected record goes when the group moves by `delta` cells, or why it cannot:
    /// a record would leave the map or stand where the game cannot hold it (the placement rule,
    /// [`super::valid`]). The group's own records do not block each other.
    pub(crate) fn group_targets(
        &mut self,
        map: &OpenMap,
        delta: (i32, i32),
    ) -> Result<Vec<Target>, String> {
        let records = self.selected();
        let side = i32::from(map.side());
        let mut out = Vec::with_capacity(records.len());
        for record in &records {
            let Some((x, y)) = self.cell_of(map, *record) else {
                continue;
            };
            let (nx, ny) = (i32::from(x) + delta.0, i32::from(y) + delta.1);
            if nx < 0 || ny < 0 || nx >= side || ny >= side {
                return Err(format!(
                    "the move would put a record outside the {side}² map"
                ));
            }
            let cell = (
                u16::try_from(nx).unwrap_or(0),
                u16::try_from(ny).unwrap_or(0),
            );
            if delta != (0, 0) {
                if let (Some(family), Some(id)) = (record.family(), self.type_of(map, *record)) {
                    let angle = self.angle_of(map, *record).unwrap_or(0);
                    if let super::valid::Verdict::Invalid(why) =
                        self.verdict_for(map, family, id, angle, cell, &records)
                    {
                        return Err(format!("cannot move there: {why}"));
                    }
                }
            }
            out.push((*record, cell));
        }
        Ok(out)
    }

    /// The type a record names for the placement rule: its table row, 0 for a start point or a
    /// portal (their rule does not read a type).
    pub(crate) fn type_of(&self, map: &OpenMap, record: Selection) -> Option<u16> {
        match record {
            Selection::None => None,
            Selection::StartPoint(_) | Selection::Portal(_) => Some(0),
            other => self.kind_of(map, other),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::{Pick, PlaceState};
    use super::*;

    fn opened(name: &str) -> (std::path::PathBuf, OpenMap) {
        let dir = std::env::temp_dir().join(format!("openforce-place-group-{name}"));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("group.map");
        std::fs::write(&path, super::super::tests_support::sample_map()).expect("write");
        (dir, OpenMap::open(&path).expect("opens"))
    }

    fn three_units(place: &mut PlaceState, map: &mut OpenMap) {
        for (i, cell) in [(1, 1), (2, 2), (6, 6)].into_iter().enumerate() {
            assert!(place.place_pick(map, &Pick::new(Family::Unit, 300 + i as u16, "unit"), cell));
        }
        place.clear_selection();
    }

    #[test]
    fn shift_click_adds_and_removes_records() {
        let (dir, mut map) = opened("toggle");
        let mut place = PlaceState::new();
        place.load(&map);
        three_units(&mut place, &mut map);
        place.toggle_at(&map, (1, 1));
        place.toggle_at(&map, (2, 2));
        assert_eq!(
            place.selected(),
            vec![Selection::Unit(1), Selection::Unit(0)]
        );
        place.toggle_at(&map, (1, 1));
        assert_eq!(place.selected(), vec![Selection::Unit(1)]);
        place.toggle_at(&map, (2, 2));
        assert!(place.selected().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_box_selects_what_it_spans_and_the_group_moves_and_deletes_together() {
        let (dir, mut map) = opened("box");
        let mut place = PlaceState::new();
        place.load(&map);
        three_units(&mut place, &mut map);
        assert_eq!(place.select_box(&map, (3, 3), (0, 0), false), 2);
        assert_eq!(place.selected().len(), 2);
        // Dragging the primary by (+1, +2) carries the other one along.
        let primary = place.selection;
        let from = place.cell_of(&map, primary).unwrap();
        assert!(place.move_selected(&mut map, (from.0 + 1, from.1 + 2)));
        assert_eq!(place.cell_of(&map, Selection::Unit(0)), Some((2, 3)));
        assert_eq!(place.cell_of(&map, Selection::Unit(1)), Some((3, 4)));
        assert_eq!(
            place.cell_of(&map, Selection::Unit(2)),
            Some((6, 6)),
            "not boxed"
        );
        // A move that would push one record off the map moves none.
        assert!(!place.move_selected(&mut map, (from.0 + 7, from.1)));
        assert_eq!(place.cell_of(&map, Selection::Unit(0)), Some((2, 3)));
        // One delete takes both, one undo brings both back.
        assert!(place.delete_selected(&mut map));
        assert_eq!(place.count(Family::Unit), 1);
        assert!(place.undo(&mut map));
        assert_eq!(place.count(Family::Unit), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

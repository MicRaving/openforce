// SPDX-License-Identifier: GPL-3.0-or-later
//! The rule between terrain and placed things (owner, 2026-11-18: "ground and water can override
//! object placement").
//!
//! Placed things (objects, units, buildings, portals, start points) are stored as a cell plus
//! their own data; their height comes from the ground under them. So:
//!
//! 1. **Height edits** (raise, lower, smooth, flatten) never delete or move a placed thing. It
//!    follows the new ground (the viewport lays it on the ground again when the stroke ends).
//! 2. **Ground painting** never erases the ground under a placed thing: a paint step that would
//!    turn a cell under one into the void (tile 0) leaves that cell as it was, and the panel says
//!    how many cells it kept.
//! 3. **Water**: a body cannot be seeded on a placed thing (the game drops it, MAP-01-10), and a
//!    level change that would flood a *building*, portal or start point is refused with the cells
//!    named. Objects and units standing in water are only counted ([`covered`]), because the game
//!    lets them stand in shallow water.
//!
//! The rule is a pure function of the placed cells, so the tests need no map file.

use std::collections::{BTreeSet, HashSet};

use sf_map::MapDocument;

use super::map::OpenMap;
use super::paint::TileChange;
use super::water::{self, FloodedBody, WaterList};

/// The cells of the placed things, split by how strictly water keeps away from them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Anchors {
    /// Buildings (chunk `0xB`), portals (`0x23`) and start points (`0x37`): water never covers
    /// them.
    pub fixed: HashSet<(u16, u16)>,
    /// Objects and units (chunk `0xC`): water may cover them, the panel counts them.
    pub loose: HashSet<(u16, u16)>,
}

impl Anchors {
    /// The placed cells of an open map: the starting buildings (chunk 0xB, the editor's own
    /// list), the document's placements and its monuments and world objects.
    pub fn from_map(map: &OpenMap) -> Anchors {
        let mut anchors = Anchors::from_document(map.document());
        anchors
            .fixed
            .extend(map.start_buildings().records().iter().map(|b| (b.x, b.y)));
        anchors
    }

    /// The placed cells of a parsed map.
    pub fn from_document(doc: &MapDocument) -> Anchors {
        let v = &doc.views;
        let mut fixed: HashSet<(u16, u16)> = HashSet::new();
        fixed.extend(v.creos.iter().map(|c| c.cell()));
        fixed.extend(v.portals.iter().map(|p| (p.cell.x(), p.cell.y())));
        fixed.extend(v.start_points.iter().map(|s| (s.w0, s.w1)));
        fixed.extend(v.specials.iter().map(|s| (s.id_low, s.id_high)));
        let mut loose: HashSet<(u16, u16)> = v.objects.iter().map(|o| (o.w0, o.w1)).collect();
        loose.extend(v.world_objects.iter().map(|o| (o.id_low, o.id_high)));
        Anchors { fixed, loose }
    }

    /// Whether anything stands on the cell.
    pub fn any_on(&self, cell: (u16, u16)) -> bool {
        self.fixed.contains(&cell) || self.loose.contains(&cell)
    }
}

/// What a paint step kept: the changes that stay, and the cells it refused to turn into void.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaintSplit {
    /// The changes to keep.
    pub kept: Vec<TileChange>,
    /// The changes to take back, because a placed thing stands on the cell.
    pub refused: Vec<TileChange>,
}

/// Split one paint step: a change to the void (tile 0) under a placed thing is refused.
pub fn split_void_paint(changes: Vec<TileChange>, anchors: &Anchors) -> PaintSplit {
    let mut split = PaintSplit::default();
    for change in changes {
        if change.after == 0 && anchors.any_on((change.x, change.y)) {
            split.refused.push(change);
        } else {
            split.kept.push(change);
        }
    }
    split
}

/// The placed things a flooded body covers: `(fixed, loose)` counts.
pub fn covered(body: &FloodedBody, anchors: &Anchors) -> (usize, usize) {
    let fixed = anchors
        .fixed
        .iter()
        .filter(|c| body.cells.contains(c))
        .count();
    let loose = anchors
        .loose
        .iter()
        .filter(|c| body.cells.contains(c))
        .count();
    (fixed, loose)
}

/// The fixed things (buildings, portals, start points) a body would flood at `depth` that its
/// present level leaves dry: empty means the change is allowed.
pub fn depth_blockers(
    list: &WaterList,
    index: usize,
    depth: u16,
    side: u16,
    heights: &[u16],
    anchors: &Anchors,
) -> Vec<(u16, u16)> {
    let mut changed = list.clone();
    if changed.set_depth(index, depth).is_err() {
        return Vec::new();
    }
    let before: BTreeSet<(u16, u16)> = water::flood(list, side, heights)
        .into_iter()
        .nth(index)
        .flatten()
        .map(|b| b.cells)
        .unwrap_or_default();
    let Some(after) = water::flood(&changed, side, heights)
        .into_iter()
        .nth(index)
        .flatten()
    else {
        return Vec::new();
    };
    let mut hit: Vec<(u16, u16)> = anchors
        .fixed
        .iter()
        .copied()
        .filter(|c| after.cells.contains(c) && !before.contains(c))
        .collect();
    hit.sort_unstable();
    hit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(x: u16, y: u16, after: u8) -> TileChange {
        TileChange {
            x,
            y,
            before: 5,
            after,
        }
    }

    fn anchors() -> Anchors {
        let mut a = Anchors::default();
        a.loose.insert((3, 3));
        a.fixed.insert((8, 8));
        a
    }

    #[test]
    fn void_paint_under_a_placed_thing_is_refused_other_cells_stay() {
        let split = split_void_paint(
            vec![
                change(3, 3, 0),
                change(4, 4, 0),
                change(8, 8, 7),
                change(8, 8, 0),
            ],
            &anchors(),
        );
        assert_eq!(split.refused.len(), 2);
        assert!(split.refused.iter().all(|c| c.after == 0));
        assert_eq!(split.kept.len(), 2);
        assert!(split.kept.iter().any(|c| (c.x, c.y, c.after) == (8, 8, 7)));
    }

    /// A 32x32 plain at 200 with a basin of 100 around (16, 16).
    fn bowl() -> Vec<u16> {
        let side = 32usize;
        let mut h = vec![200u16; side * side];
        for y in 14..19 {
            for x in 14..19 {
                h[y * side + x] = 100;
            }
        }
        h
    }

    #[test]
    fn a_deeper_body_that_would_flood_a_building_is_refused_with_its_cell() {
        let heights = bowl();
        let mut list = WaterList::default();
        list.add(16, 16, 20, 0, 32).unwrap();
        let mut a = Anchors::default();
        a.fixed.insert((14, 14));
        a.loose.insert((15, 15));
        // 100 + 20 stays inside the basin (ground 100): the corner building is covered either way
        // or not; what matters is the *newly* flooded fixed cells.
        let none = depth_blockers(&list, 0, 20, 32, &heights, &a);
        assert!(none.is_empty(), "no change, nothing newly flooded");
        // A building outside the basin that a level above the rim would flood.
        let mut high = Anchors::default();
        high.fixed.insert((8, 8));
        let blockers = depth_blockers(&list, 0, 150, 32, &heights, &high);
        assert_eq!(blockers, vec![(8, 8)]);
    }

    #[test]
    fn covered_counts_fixed_and_loose_separately() {
        let body = FloodedBody {
            level: 10,
            cells: [(3, 3), (8, 8), (9, 9)].into_iter().collect(),
        };
        assert_eq!(covered(&body, &anchors()), (1, 1));
    }
}

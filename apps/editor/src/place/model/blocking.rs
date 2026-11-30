// SPDX-License-Identifier: GPL-3.0-or-later
//! The merged blocking footprint of the placements (EDITOR-PLACE-06, `docs/spec/EDITOR-PLACE.md`).
//!
//! Kitbashing puts several pieces on neighbouring cells so their models and outlines run into each
//! other. The game stamps every piece's footprint onto the map's cell flags with an OR (MAP-01-07,
//! `sf_game::footprint::add_object`), so the blocked ground is the **union** of the pieces; this
//! module computes that union with the same masks, so the designer sees what will be walkable.
//!
//! A cell maps to how many pieces block it; two or more is a merged cell.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

use sf_game::footprint::{mask_bits, FootprintCatalog};

use super::PlaceState;
use crate::terrain::map::OpenMap;

/// How many pieces block each cell, by `(x, y)`.
pub type Cells = BTreeMap<(i32, i32), u8>;

/// The reach of a footprint mask around its anchor (`MASK_SIDE` 61, centred: 30 cells).
const MASK_REACH: i32 = 30;

/// One thing that blocks ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Piece {
    /// A chunk-2050 object type (an object, a monument or a portal).
    Object(u16),
    /// A chunk-2029 building type.
    Building(u8),
}

/// Add one piece's blocked cells to `out`, one count per piece: the anchor for a type that blocks
/// by anchor, the outline's solid cells otherwise (the same choice `add_object` makes).
pub fn stamp(
    catalog: &FootprintCatalog,
    piece: Piece,
    anchor: (i32, i32),
    angle: u16,
    out: &mut Cells,
) {
    let mut bump = |at: (i32, i32)| {
        let slot = out.entry(at).or_insert(0);
        *slot = slot.saturating_add(1);
    };
    match piece {
        Piece::Object(kind) => {
            let Some(shape) = catalog.objects.get(&kind).filter(|_| kind != 0) else {
                return;
            };
            if shape.blocks_anchor() {
                bump(anchor);
            } else if shape.outline_count != 0 {
                for (dx, dy, bits) in shape.mask(angle).cells() {
                    if bits & mask_bits::SOLID != 0 {
                        bump((anchor.0 + dx, anchor.1 + dy));
                    }
                }
            }
        }
        Piece::Building(kind) => {
            let Some(shape) = catalog.buildings.get(&kind).filter(|s| s.valid) else {
                return;
            };
            for (dx, dy, bits) in shape.mask(angle).cells() {
                if bits & mask_bits::SOLID != 0 {
                    bump((anchor.0 + dx, anchor.1 + dy));
                }
            }
        }
    }
}

/// How many of `cells` are merged (blocked by two or more pieces).
pub fn merged(cells: &Cells) -> usize {
    cells.values().filter(|n| **n > 1).count()
}

impl PlaceState {
    /// The pieces whose footprint can reach the square of `radius` cells around `focus`, in the
    /// game's load order (objects, portals, monuments, resource objects, then buildings), with the
    /// engine's rule that an anchor cell keeps its first object only (0x006C0260). The renderer's
    /// placement list is the shared loader: it applies `world_object_placed` / `special_placed` and
    /// reads chunk `0x14`, so the hint neither invents occupants nor drops resource objects.
    fn pieces_near(
        &self,
        map: &OpenMap,
        focus: (u16, u16),
        radius: i32,
    ) -> Vec<(Piece, (i32, i32), u16)> {
        let reach = radius + MASK_REACH;
        let near = |x: u16, y: u16| {
            (i32::from(x) - i32::from(focus.0)).abs() <= reach
                && (i32::from(y) - i32::from(focus.1)).abs() <= reach
        };
        let mut out: Vec<_> = sf_render::objects::map_placements(map.document())
            .into_iter()
            .filter_map(|placement| {
                let (x, y) = (placement.cell.x, placement.cell.y);
                if !near(x, y) {
                    return None;
                }
                let sf_render::objects::PlacedKind::Object(kind) = placement.kind else {
                    return None;
                };
                Some((
                    Piece::Object(kind),
                    (i32::from(x), i32::from(y)),
                    placement.angle,
                ))
            })
            .collect();
        // Buildings live in the map's editable list, not the document's stale `0xB` payload.
        for building in map.start_buildings().records() {
            if near(building.x, building.y) {
                out.push((
                    Piece::Building(building.building_type),
                    (i32::from(building.x), i32::from(building.y)),
                    building.angle,
                ));
            }
        }
        out
    }

    /// The merged blocking cells of the placements near `focus` (a `radius`-cell square), cached
    /// until a piece in reach changes. `None` when no database is loaded (no outlines to read).
    pub fn blocking_near(
        &mut self,
        map: &OpenMap,
        focus: (u16, u16),
        radius: i32,
    ) -> Option<&Cells> {
        let pieces = self.pieces_near(map, focus, radius);
        let key = {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            (focus, radius).hash(&mut hash);
            pieces.hash(&mut hash);
            hash.finish()
        };
        if self.blocking_cache.as_ref().is_none_or(|(k, _)| *k != key) {
            let catalog = self.footprint_catalog()?;
            let mut cells = Cells::new();
            for (piece, anchor, angle) in &pieces {
                stamp(catalog, *piece, *anchor, *angle, &mut cells);
            }
            self.blocking_cache = Some((key, cells));
        }
        self.blocking_cache.as_ref().map(|(_, cells)| cells)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use sf_game::footprint::ObjectShape;

    /// A type that blocks its anchor cell (chunk 2050 `Flags` bit 0).
    fn anchor_blocker() -> ObjectShape {
        ObjectShape {
            flags: 1,
            ..ObjectShape::default()
        }
    }

    #[test]
    fn pieces_on_neighbouring_cells_make_a_union_and_a_merged_cell_counts_both() {
        let mut catalog = FootprintCatalog::default();
        catalog.objects.insert(7, anchor_blocker());
        let mut cells = Cells::new();
        stamp(&catalog, Piece::Object(7), (10, 10), 0, &mut cells);
        stamp(&catalog, Piece::Object(7), (11, 10), 90, &mut cells);
        // A third piece on the first one's cell (what a rotated piece of another type does).
        stamp(&catalog, Piece::Object(7), (10, 10), 45, &mut cells);
        assert_eq!(cells.len(), 2, "the blocked ground is the union");
        assert_eq!(cells.get(&(10, 10)), Some(&2));
        assert_eq!(cells.get(&(11, 10)), Some(&1));
        assert_eq!(merged(&cells), 1);
    }

    #[test]
    fn resource_objects_from_chunk_0x14_are_in_the_blocking_union() {
        use crate::terrain::map::OpenMap;

        let dir = std::env::temp_dir().join(format!(
            "openforce-blocking-resource-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("resource.map");
        let mut payload = Vec::new();
        for word in [4u16, 4, 0x500, 0, 0] {
            payload.extend_from_slice(&word.to_le_bytes());
        }
        std::fs::write(
            &path,
            super::super::tests_support::sample_map_with(&[(0x14, 1, payload)]),
        )
        .expect("write map");
        let map = OpenMap::open(&path).expect("opens");
        let mut place = PlaceState::new();
        place.load(&map);
        let mut catalog = FootprintCatalog::default();
        catalog.objects.insert(0x500, anchor_blocker());
        place.footprints = Some(catalog);

        let cells = place
            .blocking_near(&map, (4, 4), 2)
            .expect("the synthetic footprint catalogue");
        assert_eq!(
            cells.get(&(4, 4)),
            Some(&1),
            "the resource blocks its anchor"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Greyfell with the install's footprints: two big wall pieces and a rock on neighbouring
    /// cells block the union of their outlines, and some cells are blocked by more than one piece
    /// (corpus-skipped).
    #[test]
    fn corpus_neighbouring_wall_pieces_merge_their_blocked_cells() {
        use super::super::{Family, Pick};
        let (Some(corpus), Some(install)) = (
            std::env::var_os("SPELLFORCE_CORPUS"),
            std::env::var_os("SPELLFORCE_INSTALL"),
        ) else {
            eprintln!("skipped: corpus or install absent");
            return;
        };
        let path = std::path::PathBuf::from(corpus)
            .join("map")
            .join("campaign")
            .join("000_Greyfell.map");
        if !path.is_file() {
            eprintln!("skipped: Greyfell absent");
            return;
        }
        let mut map = OpenMap::open(&path).expect("opens");
        let mut place = PlaceState::new();
        place.set_install(Some(std::path::Path::new(&install)), None);
        place.load(&map);
        let kit = [
            (785_u16, (186_u16, 303_u16), 0_u16),
            (785, (187, 303), 30),
            (852, (188, 304), 200),
        ];
        for (id, cell, angle) in kit {
            let pick = Pick::with_angle(Family::Object, id, "piece", angle);
            assert!(
                place.place_pick(&mut map, &pick, cell),
                "{cell:?}: {:?}",
                place.status
            );
        }
        let cells = place
            .blocking_near(&map, (187, 303), 12)
            .expect("a database")
            .clone();
        let ours: Cells = cells
            .iter()
            .filter(|((x, y), _)| (180..196).contains(x) && (298..310).contains(y))
            .map(|(k, v)| (*k, *v))
            .collect();
        eprintln!(
            "blocked near the kit: {} cells, {} merged",
            ours.len(),
            merged(&ours)
        );
        assert!(!ours.is_empty(), "the pieces block ground");
        assert!(
            merged(&ours) > 0,
            "neighbouring outlines overlap, so cells merge"
        );
    }

    /// The game's own reading of a saved kit (corpus-skipped): the map loads, the game's object
    /// table and the renderer's placement list keep **every** piece at its cell and angle (nothing
    /// is merged, moved or dropped), and the footprint stamp the game applies blocks the union of
    /// the pieces' cells, which is what [`PlaceState::blocking_near`] shows.
    #[test]
    fn corpus_the_game_loads_and_draws_every_piece_of_a_saved_kit() {
        use super::super::{Family, Pick};
        let (Some(corpus), Some(install)) = (
            std::env::var_os("SPELLFORCE_CORPUS"),
            std::env::var_os("SPELLFORCE_INSTALL"),
        ) else {
            eprintln!("skipped: corpus or install absent");
            return;
        };
        let path = std::path::PathBuf::from(corpus)
            .join("map")
            .join("campaign")
            .join("000_Greyfell.map");
        if !path.is_file() {
            eprintln!("skipped: Greyfell absent");
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "openforce-kitbash-game-load-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut map = OpenMap::open(&path).expect("opens");
        let mut place = PlaceState::new();
        place.set_install(Some(std::path::Path::new(&install)), None);
        place.load(&map);
        place.allow_overlap = true;
        // Four walls and a rock on neighbouring cells at their own angles (open ground of Greyfell).
        let kit = [
            (785_u16, (185_u16, 300_u16), 0_u16),
            (785, (186, 300), 8),
            (785, (187, 300), 352),
            (785, (188, 300), 6),
            (852, (186, 299), 123),
        ];
        for (id, cell, angle) in kit {
            let pick = Pick::with_angle(Family::Object, id, "piece", angle);
            assert!(
                place.place_pick(&mut map, &pick, cell),
                "{cell:?}: {:?}",
                place.status
            );
        }
        let ours = place
            .blocking_near(&map, (187, 300), 12)
            .expect("a database")
            .clone();
        let out = dir.join("kit.map");
        map.save_to(&out).expect("saves");
        let doc = sf_map::MapDocument::load(&out).expect("the saved kit loads");
        // The renderer's placement list (one object per anchor cell, as the game) holds all five.
        let drawn = sf_render::objects::map_placements(&doc);
        for (id, cell, angle) in kit {
            let found = drawn.iter().find(|p| {
                p.cell == sf_game::Cell::new(cell.0, cell.1)
                    && p.kind == sf_render::objects::PlacedKind::Object(id)
            });
            assert_eq!(
                found.map(|p| p.angle),
                Some(angle),
                "{cell:?} drawn at its angle"
            );
        }
        // The game's object table too.
        let table = sf_game::objects::MapObjectTable::from_map(&doc);
        for (id, cell, angle) in kit {
            let object = table.at(sf_game::Cell::new(cell.0, cell.1)).expect("kept");
            assert_eq!((object.kind, object.angle), (id, angle));
        }
        // The game's footprint loader is `MapGrid::from_map_with`: it runs the same
        // `footprint::place_from_map` as a real world load. Compare its complete blocked-cell set
        // in the kit's window with the editor hint, not merely the five anchor cells.
        let catalog = place.footprint_catalog().expect("a database").clone();
        let window = |x: i32, y: i32| (180..196).contains(&x) && (298..310).contains(&y);
        let baseline = sf_game::MapGrid::from_map(&doc).expect("the map's ground grid");
        let loaded =
            sf_game::MapGrid::from_map_with(&doc, Some(&catalog)).expect("the map's loaded grid");
        let blocked = |grid: &sf_game::MapGrid| {
            (0..i32::from(grid.size()))
                .flat_map(|y| (0..i32::from(grid.size())).map(move |x| (x, y)))
                .filter(|(x, y)| window(*x, *y))
                .filter(|(x, y)| {
                    grid.flags(sf_game::Cell::new(
                        u16::try_from(*x).expect("window x"),
                        u16::try_from(*y).expect("window y"),
                    )) & sf_game::map::cell_flags::BLOCKED
                        != 0
                })
                .collect::<std::collections::BTreeSet<_>>()
        };
        assert!(
            blocked(&baseline).is_empty(),
            "the comparison window must be open ground before the kit"
        );
        let game_cells = blocked(&loaded);
        let hint_cells = ours
            .keys()
            .copied()
            .filter(|(x, y)| window(*x, *y))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            hint_cells, game_cells,
            "the editor hint must match every cell the game's footprint loader blocks"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_type_without_footprint_data_blocks_nothing() {
        let catalog = FootprintCatalog::default();
        let mut cells = Cells::new();
        stamp(&catalog, Piece::Object(9), (3, 3), 0, &mut cells);
        stamp(&catalog, Piece::Building(2), (3, 3), 0, &mut cells);
        assert!(cells.is_empty());
    }
}

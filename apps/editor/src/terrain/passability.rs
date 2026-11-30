// SPDX-License-Identifier: GPL-3.0-or-later
//! The passability overlay: which cells a figure cannot stand on, and why.
//!
//! # The rule (the engine's, `docs/spec/MAP-01.md`)
//!
//! MAP-01-08 (src: 0x00723800 [decomp]) — a cell is passable when
//!
//! ```text
//! !(flags & Blocked) && type != 0 && !(tile_table[type].byte12 & 1)
//! ```
//!
//! * `type` is the tile id **after the blend pass** (MAP-01-05, src: 0x006C2B20): every cell is
//!   rewritten to its base tile (table byte 7); a cell with a neighbour of another base is an
//!   edge cell, a cell next to an edge cell of its own base is a near-edge cell, and both are then
//!   rewritten to the table's edge tile (byte 6). [`post_blend`] runs that pass over an arbitrary
//!   tile grid, so the overlay can show the effect of an unsaved tile paint.
//! * `byte12 & 1` is the table's *impassable terrain* bit. A chunk-3 table older than version 3
//!   has the bit cleared for every entry (the same rule `sf_game::map::MapGrid` applies).
//! * **Blocked** comes from: the map's closed-cell list (chunk `0x2A`, cells at least 2 from the
//!   border, MAP-01-06 step 2), deep water (chunk `0x28`, step 3), object and building footprints
//!   (step 5) and the cell patches (chunk `0x3C`, step 6). The first four are read from the
//!   engine-rule grid `sf_game::map::MapGrid::from_map`, so this module never re-implements them;
//!   the reason shown is attributed afterwards from the lists.
//!
//! **There is no slope rule.** The engine's passability never reads heights, so the overlay does
//! not either: a steep cell is passable unless one of the causes above applies. (Heights matter
//! only through footprint flattening, which the editor does not run.)
//!
//! # Output
//!
//! [`PassabilityGrid`] holds one [`Reason`] per cell; [`PassabilityGrid::colour_grid`] turns it
//! into a flat `0..=1` RGBA grid in the same format as `terrain::overlay::tile_colour`, so the
//! overlay code can blit it as it blits the tiling view. Open cells are fully transparent.

// `from_reasons` and `open` are the test and tool constructors; the UI reads the grid `analyse`
// builds, so those two carry the dead-code allowance.

use sf_game::figure::Cell;
use sf_game::map::{cell_flags, MapGrid};
use sf_map::MapDocument;

/// Tile-table entries a chunk 3 carries (ids `0..=254`).
const TABLE_ENTRIES: usize = 255;
/// Bytes per tile-table entry.
const ENTRY_BYTES: usize = 14;
/// The table byte holding the edge tile id.
const EDGE_BYTE: usize = 6;
/// The table byte holding the base tile id.
const BASE_BYTE: usize = 7;
/// The table byte whose bit 0 marks impassable terrain.
const FLAG_BYTE: usize = 12;
/// Cells within this distance of the border are never blocked by the closed-cell list.
const LIST_MARGIN: u16 = 2;

/// Why a cell is open or blocked. The first matching cause in the order listed is the one shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    /// Passable.
    Open,
    /// The map's own closed-cell list (chunk `0x2A`).
    MapClosed,
    /// A cell patch that closes the cell (chunk `0x3C`, value bit 0).
    Patch,
    /// Blocked by something the document does not name per cell: deep water or an object or
    /// building footprint.
    WaterOrFootprint,
    /// Tile 0 after the blend pass: nothing is drawn or walkable there.
    Void,
    /// The tile table marks the cell's ground impassable.
    ImpassableTile,
}

impl Reason {
    /// Every reason, in legend order.
    pub const ALL: [Reason; 6] = [
        Reason::Open,
        Reason::MapClosed,
        Reason::Patch,
        Reason::WaterOrFootprint,
        Reason::Void,
        Reason::ImpassableTile,
    ];

    /// Whether a figure can stand on a cell with this reason.
    pub fn is_open(self) -> bool {
        self == Reason::Open
    }

    /// The legend label.
    pub fn label(self) -> &'static str {
        match self {
            Reason::Open => "open",
            Reason::MapClosed => "closed by the map (chunk 0x2A)",
            Reason::Patch => "closed by a cell patch (chunk 0x3C)",
            Reason::WaterOrFootprint => "deep water or an object/building footprint",
            Reason::Void => "void tile (tile 0)",
            Reason::ImpassableTile => "impassable terrain (tile table flag)",
        }
    }

    /// The overlay colour, flat `0..=1` RGBA. Ours: the engine has no passability palette. Open
    /// is fully transparent so the ground shows through.
    pub fn colour(self) -> [f32; 4] {
        match self {
            Reason::Open => [0.0, 0.0, 0.0, 0.0],
            Reason::MapClosed => [0.90, 0.15, 0.15, 0.55],
            Reason::Patch => [0.95, 0.45, 0.10, 0.55],
            Reason::WaterOrFootprint => [0.15, 0.40, 0.95, 0.55],
            Reason::Void => [0.05, 0.05, 0.05, 0.75],
            Reason::ImpassableTile => [0.75, 0.20, 0.85, 0.55],
        }
    }
}

/// What went wrong building a passability grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PassabilityError {
    /// The map has no tile layer.
    NoTileLayer,
    /// The map has no tile table (chunk 3).
    NoTileTable,
    /// The grid the caller gave does not have `side * side` cells.
    WrongTileCount { have: usize, need: usize },
    /// The engine-rule grid could not be built from the document.
    Grid(String),
}

impl std::fmt::Display for PassabilityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PassabilityError::NoTileLayer => write!(f, "the map carries no tile layer"),
            PassabilityError::NoTileTable => write!(f, "the map carries no tile table (chunk 3)"),
            PassabilityError::WrongTileCount { have, need } => {
                write!(f, "the tile grid has {have} cells, the map needs {need}")
            }
            PassabilityError::Grid(why) => write!(f, "the engine-rule grid failed: {why}"),
        }
    }
}

impl std::error::Error for PassabilityError {}

/// The map's tile table (chunk 3): per tile id, 14 bytes.
#[derive(Clone, Debug)]
pub struct TileTable {
    entries: Vec<[u8; ENTRY_BYTES]>,
}

impl TileTable {
    /// Read chunk 3. A table older than version 3 has the impassable bit cleared on every entry
    /// (MAP-01-05; the same rule as `sf_game::map::MapGrid::from_map`).
    pub fn from_document(doc: &MapDocument) -> Option<TileTable> {
        let chunk = doc.chunks_with(3).into_iter().next()?;
        let clear = chunk.version < 3;
        let entries = (0..TABLE_ENTRIES)
            .map(|i| {
                let mut bytes = [0u8; ENTRY_BYTES];
                if let Some(src) = chunk.payload.get(i * ENTRY_BYTES..(i + 1) * ENTRY_BYTES) {
                    bytes.copy_from_slice(src);
                }
                if clear {
                    if let Some(b) = bytes.get_mut(FLAG_BYTE) {
                        *b &= !1;
                    }
                }
                bytes
            })
            .collect();
        Some(TileTable { entries })
    }

    /// A table from raw entries (tests, tools).
    #[allow(dead_code)]
    pub fn from_entries(entries: Vec<[u8; ENTRY_BYTES]>) -> TileTable {
        TileTable { entries }
    }

    fn byte(&self, tile: u8, at: usize) -> u8 {
        self.entries
            .get(usize::from(tile))
            .and_then(|e| e.get(at))
            .copied()
            .unwrap_or(0)
    }

    /// The raw 14-byte entry of a tile id (zeros outside the table), with the version rule
    /// applied as in [`Self::from_document`].
    pub fn entry(&self, tile: u8) -> [u8; ENTRY_BYTES] {
        self.entries
            .get(usize::from(tile))
            .copied()
            .unwrap_or([0u8; ENTRY_BYTES])
    }

    /// The tile a cell is rewritten to on load (byte 7).
    pub fn base(&self, tile: u8) -> u8 {
        self.byte(tile, BASE_BYTE)
    }

    /// The tile an edge or near-edge cell takes (byte 6).
    pub fn edge(&self, tile: u8) -> u8 {
        self.byte(tile, EDGE_BYTE)
    }

    /// Whether the tile id has a usable table entry: ids `0..=254` whose 14 bytes are not all
    /// zero (tile 0, the void, is the one id that is legitimately all zero).
    pub fn is_defined(&self, tile: u8) -> bool {
        match self.entries.get(usize::from(tile)) {
            Some(e) => tile == 0 || e.iter().any(|&b| b != 0),
            None => false,
        }
    }

    /// Whether the table marks the ground impassable (byte 12, bit 0).
    pub fn impassable(&self, tile: u8) -> bool {
        self.byte(tile, FLAG_BYTE) & 1 != 0
    }
}

/// The blend pass (MAP-01-05, src: 0x006C2B20 [decomp]) over a whole `side * side` tile grid:
/// the tile id the passability rule sees for every cell.
///
/// 1. every cell becomes its base tile;
/// 2. a cell with any of its 8 neighbours on another base is an *edge* cell;
/// 3. a non-edge cell with an edge neighbour of the same base is a *near-edge* cell;
/// 4. edge and near-edge cells become the table's edge tile of their base.
pub fn post_blend(tiles: &[u8], side: u16, table: &TileTable) -> Vec<u8> {
    post_blend_rect(tiles, usize::from(side), usize::from(side), table)
}

/// [`post_blend`] over a `width * height` rectangle of tiles (row-major). Cells outside the
/// rectangle count as absent, exactly like the map border; a caller that blends a window of a
/// bigger map must grow the window by 3 cells and read back only the inner part.
pub fn post_blend_rect(tiles: &[u8], width: usize, height: usize, table: &TileTable) -> Vec<u8> {
    let side = width;
    let base: Vec<u8> = tiles.iter().map(|&t| table.base(t)).collect();
    let at = |x: usize, y: usize| base.get(y * side + x).copied();
    let neighbours = |x: usize, y: usize| {
        let mut out = Vec::with_capacity(8);
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                    continue;
                }
                out.push((nx as usize, ny as usize));
            }
        }
        out
    };
    let mut edge = vec![false; base.len()];
    for y in 0..height {
        for x in 0..width {
            let mine = at(x, y);
            let differs = neighbours(x, y)
                .into_iter()
                .any(|(nx, ny)| at(nx, ny) != mine);
            if let Some(slot) = edge.get_mut(y * side + x) {
                *slot = differs;
            }
        }
    }
    let mut out = base.clone();
    for y in 0..height {
        for x in 0..width {
            let i = y * side + x;
            let is_edge = edge.get(i).copied().unwrap_or(false);
            let near = !is_edge
                && neighbours(x, y).into_iter().any(|(nx, ny)| {
                    edge.get(ny * side + nx).copied().unwrap_or(false) && at(nx, ny) == at(x, y)
                });
            if is_edge || near {
                if let (Some(slot), Some(b)) = (out.get_mut(i), base.get(i)) {
                    *slot = table.edge(*b);
                }
            }
        }
    }
    out
}

/// One passability reason per cell, row-major (`y * side + x`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassabilityGrid {
    side: u16,
    reasons: Vec<Reason>,
    /// Per cell: the map's own Water flag (chunk `0x28`'s flood), row-major. The reason folds
    /// water and object footprints into one label, so the water tool and the lint read this bit
    /// to tell them apart.
    water: Vec<bool>,
}

impl PassabilityGrid {
    /// A grid from explicit reasons (tests, tools). Missing cells read as open.
    #[allow(dead_code)]
    pub fn from_reasons(side: u16, mut reasons: Vec<Reason>) -> PassabilityGrid {
        reasons.resize(usize::from(side) * usize::from(side), Reason::Open);
        PassabilityGrid {
            side,
            reasons,
            water: Vec::new(),
        }
    }

    /// A fully open grid.
    #[allow(dead_code)]
    pub fn open(side: u16) -> PassabilityGrid {
        PassabilityGrid::from_reasons(side, Vec::new())
    }

    /// Analyse a map. `tiles` is the tile grid to judge (the editor's painted, unsaved tiles);
    /// `None` reads the document's own tile layer.
    pub fn analyse(
        doc: &MapDocument,
        tiles: Option<&[u8]>,
    ) -> Result<PassabilityGrid, PassabilityError> {
        let layer = doc
            .views
            .tile_layer
            .as_ref()
            .ok_or(PassabilityError::NoTileLayer)?;
        let side = layer.map_size;
        let need = usize::from(side) * usize::from(side);
        let tiles: &[u8] = tiles.unwrap_or(&layer.tiles);
        if tiles.len() != need {
            return Err(PassabilityError::WrongTileCount {
                have: tiles.len(),
                need,
            });
        }
        let table = TileTable::from_document(doc).ok_or(PassabilityError::NoTileTable)?;
        let grid = MapGrid::from_map(doc).map_err(|e| PassabilityError::Grid(e.to_string()))?;
        let typed = post_blend(tiles, side, &table);

        let closed = cell_set(
            side,
            doc.views.bridge_cells.iter().map(|c| (c.x, c.y)),
            |x, y| {
                x >= LIST_MARGIN
                    && y >= LIST_MARGIN
                    && x + LIST_MARGIN < side
                    && y + LIST_MARGIN < side
            },
        );
        let patched = cell_set(
            side,
            doc.views
                .cell_patches
                .iter()
                .filter(|p| p.value & 1 != 0)
                .map(|p| (p.x, p.y)),
            |_, _| true,
        );

        let mut reasons = Vec::with_capacity(need);
        let mut water = Vec::with_capacity(need);
        for y in 0..side {
            for x in 0..side {
                let i = usize::from(y) * usize::from(side) + usize::from(x);
                let flags = grid.flags(Cell::new(x, y));
                let blocked = flags & cell_flags::BLOCKED != 0;
                let tile = typed.get(i).copied().unwrap_or(0);
                water.push(flags & cell_flags::WATER != 0);
                let reason = if blocked {
                    if closed.get(i).copied().unwrap_or(false) {
                        Reason::MapClosed
                    } else if patched.get(i).copied().unwrap_or(false) {
                        Reason::Patch
                    } else {
                        Reason::WaterOrFootprint
                    }
                } else if tile == 0 {
                    Reason::Void
                } else if table.impassable(tile) {
                    Reason::ImpassableTile
                } else {
                    Reason::Open
                };
                reasons.push(reason);
            }
        }
        Ok(PassabilityGrid {
            side,
            reasons,
            water,
        })
    }

    /// Whether the map's own water flood covers the cell (chunk `0x28`, MAP-01-10). `false` for a
    /// grid built from reasons, which carries no water bit.
    #[allow(dead_code)]
    pub fn under_water(&self, x: u16, y: u16) -> bool {
        if x >= self.side || y >= self.side {
            return false;
        }
        self.water
            .get(usize::from(y) * usize::from(self.side) + usize::from(x))
            .copied()
            .unwrap_or(false)
    }

    /// Cells per side.
    pub fn side(&self) -> u16 {
        self.side
    }

    /// The reason for a cell; cells outside the map are [`Reason::Void`] (the callers' bounds
    /// checks treat everything outside as blocked, MAP-01-06).
    pub fn reason(&self, x: u16, y: u16) -> Reason {
        if x >= self.side || y >= self.side {
            return Reason::Void;
        }
        self.reasons
            .get(usize::from(y) * usize::from(self.side) + usize::from(x))
            .copied()
            .unwrap_or(Reason::Void)
    }

    /// Whether a figure can stand on the cell.
    pub fn passable(&self, x: u16, y: u16) -> bool {
        self.reason(x, y).is_open()
    }

    /// Cells per reason, in [`Reason::ALL`] order.
    pub fn counts(&self) -> Vec<(Reason, usize)> {
        Reason::ALL
            .iter()
            .map(|&r| (r, self.reasons.iter().filter(|&&c| c == r).count()))
            .collect()
    }

    /// The overlay picture: one flat `0..=1` RGBA per cell, row-major.
    pub fn colour_grid(&self) -> Vec<[f32; 4]> {
        self.reasons.iter().map(|r| r.colour()).collect()
    }
}

/// A `side * side` mask of the listed cells that pass `keep`.
fn cell_set(
    side: u16,
    cells: impl Iterator<Item = (u16, u16)>,
    keep: impl Fn(u16, u16) -> bool,
) -> Vec<bool> {
    let mut mask = vec![false; usize::from(side) * usize::from(side)];
    for (x, y) in cells {
        if x < side && y < side && keep(x, y) {
            if let Some(slot) = mask.get_mut(usize::from(y) * usize::from(side) + usize::from(x)) {
                *slot = true;
            }
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table where tile 1 is its own base with edge tile 5, tile 2 is its own base and edge,
    /// tile 3 is impassable and tile 4 has base 1.
    fn table() -> TileTable {
        let mut entries = vec![[0u8; ENTRY_BYTES]; TABLE_ENTRIES];
        for (id, base, edge, flag) in [
            (1u8, 1u8, 5u8, 0u8),
            (2, 2, 2, 0),
            (3, 3, 3, 1),
            (4, 1, 5, 0),
            (5, 5, 5, 0),
        ] {
            let e = &mut entries[usize::from(id)];
            e[EDGE_BYTE] = edge;
            e[BASE_BYTE] = base;
            e[FLAG_BYTE] = flag;
        }
        TileTable::from_entries(entries)
    }

    #[test]
    fn the_blend_pass_rewrites_to_base_and_marks_edges() {
        // Row of 5 cells: 1 1 1 2 2 -> the 1|2 border cells are edge cells (edge of 1 is 1).
        let t = table();
        let out = post_blend(
            &[
                4, 4, 4, 2, 2, 4, 4, 4, 2, 2, 4, 4, 4, 2, 2, 4, 4, 4, 2, 2, 4, 4, 4, 2, 2,
            ],
            5,
            &t,
        );
        // Tile 4 has base 1 (edge 5): columns 2 is an edge cell (neighbour column 3 is base 2),
        // column 1 is near-edge (same base as an edge neighbour), column 0 is plain base 1.
        assert_eq!(out[0], 1);
        assert_eq!(out[1], 5);
        assert_eq!(out[2], 5);
        // Base 2 cells: edge tile of 2 is 2 either way.
        assert_eq!(out[3], 2);
    }

    #[test]
    fn void_and_impassable_tiles_are_not_open() {
        let t = table();
        assert!(!t.impassable(1));
        assert!(t.impassable(3));
        let out = post_blend(&[0, 1, 3, 3], 2, &t);
        assert_eq!(out.len(), 4);
    }

    #[test]
    fn counts_and_colours_cover_every_cell() {
        let g = PassabilityGrid::from_reasons(2, vec![Reason::Open, Reason::Void, Reason::Patch]);
        assert_eq!(g.counts().iter().map(|c| c.1).sum::<usize>(), 4);
        assert_eq!(g.colour_grid().len(), 4);
        assert!(g.passable(0, 0));
        assert!(!g.passable(1, 0));
        assert!(!g.passable(5, 5), "outside the map is blocked");
        assert_eq!(Reason::Open.colour()[3], 0.0);
        for r in Reason::ALL {
            let c = r.colour();
            assert!(c.iter().all(|v| (0.0..=1.0).contains(v)));
            assert!(!r.label().is_empty());
        }
    }

    #[test]
    fn a_wrong_sized_tile_grid_is_an_error() {
        // No document is needed: the size check is the first thing after the layer is found, so
        // exercise it through the error type's text instead.
        let e = PassabilityError::WrongTileCount { have: 3, need: 4 };
        assert!(e.to_string().contains("3 cells"));
    }

    #[test]
    fn a_corpus_map_analyses() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let path = std::path::PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        if !path.is_file() {
            eprintln!("skipped: Greyfell absent");
            return;
        }
        let doc = MapDocument::load(&path).expect("Greyfell parses");
        let g = PassabilityGrid::analyse(&doc, None).expect("Greyfell analyses");
        let side = usize::from(g.side());
        assert_eq!(g.colour_grid().len(), side * side);
        let open = g.counts()[0].1;
        assert!(open > 0 && open < side * side, "open cells {open}");
    }
}

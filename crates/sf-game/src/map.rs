// SPDX-License-Identifier: GPL-3.0-or-later
//! The world grid: per-cell flags, sector, path bits and tile type, plus heights (MAP-01).
//!
//! Built from a `.map` the way the engine's loader builds it: tile types and heights, the tile
//! table and its blend pass, the map's own blocked and flagged cell lists, water, the cell patches,
//! then the path bits between walkable neighbours and the connected sectors.
//!
//! Object and building footprints (MAP-01-07) need the outline polygons from `GameData.cff`; they
//! are placed when a [`FootprintCatalog`] is given ([`MapGrid::from_map_with`]).

use std::collections::{BTreeMap, VecDeque};

use sf_map::MapDocument;

use crate::direction::Direction;
use crate::figure::Cell;
use crate::footprint::{self, FootprintCatalog};

/// Cell flag bits (MAP-01-03).
pub mod cell_flags {
    pub const BUILDING: u16 = 0x0001;
    pub const BUILDING_FIELD: u16 = 0x0002;
    pub const BLOCKED: u16 = 0x0004;
    /// Set from chunk `0x38`, object footprints and `0x3C` patches; meaning not established.
    pub const BIT3: u16 = 0x0008;
    pub const FIGURE: u16 = 0x0010;
    pub const OBJECT: u16 = 0x0020;
    pub const WATER: u16 = 0x0040;
    pub const CHECK: u16 = 0x0080;
    pub const WORK: u16 = 0x0100;
    pub const BLEND_EDGE: u16 = 0x0200;
    pub const BLEND_NEAR_EDGE: u16 = 0x0400;
    pub const SHORE: u16 = 0x0800;
    /// Chunk `0x2A`: the map's own closed cells.
    pub const MAP_BLOCKED: u16 = 0x1000;
    pub const APRON: u16 = 0x2000;
}

use cell_flags as cf;

/// One grid cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellState {
    pub flags: u16,
    /// Connected-region id, 0 = none. Ids are allocation order, compare them only for equality.
    pub sector: u16,
    /// Bit `d` set: the neighbour in direction `d` can be stepped to.
    pub path_bits: u8,
    /// Tile type after the blend pass.
    pub tile: u8,
}

impl CellState {
    /// All eight neighbours can be stepped to: what the footprint test asks of every cell of a
    /// building site (0x006D7D30, RTS-01-129).
    pub fn open_all_round(&self) -> bool {
        self.path_bits == 0xFF
    }
}

/// One tile-table entry (14 bytes, chunk 3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TileEntry {
    pub bytes: [u8; 14],
}

impl TileEntry {
    pub fn edge_tile(&self) -> u8 {
        self.bytes[6]
    }
    pub fn base_tile(&self) -> u8 {
        self.bytes[7]
    }
    /// The block value: the terrain's walk cost, read by both the grid search and the walk step
    /// (byte 10; FIG-JOB-08, PATH-01-02). The engine recomputes it at load from the GameData
    /// terrain rows (0x0074F780); the map's own table value is used here until that is built.
    pub fn walk_cost(&self) -> u8 {
        self.bytes[10]
    }
    pub fn impassable(&self) -> bool {
        self.bytes[12] & 1 != 0
    }
}

/// Why a grid could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapError {
    NoTileLayer,
    NoTileTable,
}

impl std::fmt::Display for MapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MapError::NoTileLayer => write!(f, "the map has no tile layer (chunk 0x2)"),
            MapError::NoTileTable => write!(f, "the map has no tile table (chunk 3)"),
        }
    }
}

impl std::error::Error for MapError {}

/// Water deeper than this many height units blocks the cell (MAP-01-10).
const DEEP_WATER: u32 = 50;
/// Water and shore never reach within this many cells of the edge.
const WATER_MARGIN: u16 = 5;

/// The smallest rectangle holding both (placestutter20's change bounds).
pub(crate) fn union_bb(a: (Cell, Cell), b: (Cell, Cell)) -> (Cell, Cell) {
    (
        Cell::new(a.0.x.min(b.0.x), a.0.y.min(b.0.y)),
        Cell::new(a.1.x.max(b.1.x), a.1.y.max(b.1.y)),
    )
}

/// The world grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapGrid {
    pub(crate) size: u16,
    pub(crate) cells: Vec<CellState>,
    pub(crate) heights: Vec<u16>,
    pub(crate) tiles: Vec<TileEntry>,
    /// The `Height` of the object type at each anchor an object blocks by its anchor (chunk
    /// 2050): what the line of sight adds over that cell (AI-01-21). Other blocked anchors add
    /// 500.
    pub(crate) object_tops: BTreeMap<Cell, u16>,
}

impl MapGrid {
    /// A grid with no cells (the placeholder a hand-over keeps while another thread owns the
    /// real world; it is never stepped or drawn).
    pub fn empty(size: u16) -> Self {
        Self {
            size,
            cells: Vec::new(),
            heights: Vec::new(),
            tiles: Vec::new(),
            object_tops: BTreeMap::new(),
        }
    }

    /// Build the grid from a parsed map (MAP-01-02, -05, -06, -08, -09, -10), without object and
    /// building footprints.
    pub fn from_map(doc: &MapDocument) -> Result<Self, MapError> {
        Self::from_map_with(doc, None)
    }

    /// Build the grid from a parsed map; with a footprint catalogue the map's objects and
    /// buildings are placed too (MAP-01-07).
    pub fn from_map_with(
        doc: &MapDocument,
        footprints: Option<&FootprintCatalog>,
    ) -> Result<Self, MapError> {
        let layer = doc.views.tile_layer.as_ref().ok_or(MapError::NoTileLayer)?;
        let size = layer.map_size;
        let n = usize::from(size) * usize::from(size);
        let cells: Vec<CellState> = (0..n)
            .map(|i| CellState {
                tile: layer.tiles.get(i).copied().unwrap_or(0),
                ..CellState::default()
            })
            .collect();
        let heights = doc.height_field().unwrap_or_else(|| vec![0; n]);

        let table = doc
            .chunks_with(3)
            .into_iter()
            .next()
            .ok_or(MapError::NoTileTable)?;
        let clear_impassable = table.version < 3;
        let tiles: Vec<TileEntry> = (0..255)
            .map(|i| {
                let mut bytes = [0u8; 14];
                if let Some(src) = table.payload.get(i * 14..i * 14 + 14) {
                    bytes.copy_from_slice(src);
                }
                if clear_impassable {
                    bytes[12] &= !1;
                }
                TileEntry { bytes }
            })
            .collect();

        let mut grid = MapGrid {
            size,
            cells,
            heights,
            tiles,
            object_tops: BTreeMap::new(),
        };
        for c in &doc.views.bridge_cells {
            grid.or_flags(Cell::new(c.x, c.y), cf::MAP_BLOCKED);
        }
        for c in &doc.views.flagged_cells {
            grid.or_flags(Cell::new(c.x, c.y), cf::BIT3);
        }
        grid.blend_pass();

        // The map's own closed cells, except within 2 of the border.
        for y in 2..size.saturating_sub(2) {
            for x in 2..size.saturating_sub(2) {
                let cell = Cell::new(x, y);
                if grid.flags(cell) & cf::MAP_BLOCKED != 0 {
                    grid.or_flags(cell, cf::BLOCKED);
                }
            }
        }
        for seed in &doc.views.region_seeds {
            grid.add_water(Cell::new(seed.w0, seed.w1), seed.w2);
        }
        // The engine labels sectors here, before anything is placed (MAP-01-06 step 4); what is
        // blocked later splits them incrementally.
        grid.recompute_path_bits();
        grid.label_sectors();
        let labelled: Vec<bool> = grid.cells.iter().map(|c| c.sector != 0).collect();
        // The labelling marks every cell Check and clears it where the flood reaches; the mark
        // stays on the rest, and the save keeps it.
        for c in &mut grid.cells {
            if c.sector == 0 {
                c.flags |= cf::CHECK;
            }
        }
        // Objects and buildings (MAP-01-07), then the patches.
        if let Some(catalog) = footprints {
            footprint::place_from_map(&mut grid, doc, catalog);
        }
        for p in &doc.views.cell_patches {
            let cell = Cell::new(p.x, p.y);
            if p.value & 1 != 0 {
                grid.or_flags(cell, cf::BLOCKED);
            }
            if p.value & 2 != 0 {
                grid.or_flags(cell, cf::BIT3);
            }
        }
        grid.recompute_path_bits();
        grid.label_sectors();
        grid.finish_splits(&labelled);
        Ok(grid)
    }

    /// A flat, fully walkable grid of one tile type (tests and tools).
    pub fn flat(size: u16) -> Self {
        let n = usize::from(size) * usize::from(size);
        let mut tile = TileEntry::default();
        tile.bytes[6] = 1;
        tile.bytes[7] = 1;
        tile.bytes[10] = 10;
        let mut grid = MapGrid {
            size,
            cells: vec![
                CellState {
                    tile: 1,
                    ..CellState::default()
                };
                n
            ],
            heights: vec![0; n],
            tiles: vec![tile; 255],
            object_tops: BTreeMap::new(),
        };
        grid.recompute_path_bits();
        grid.label_sectors();
        grid
    }

    /// The grid of a map's height field (`size x size`, row-major, raw engine units) with every
    /// cell walkable ground: a test and tool fixture for the drawn terrain (a raw 0 cell is the
    /// map's void, drawn as the sea's floor, `crate::terrain::VOID_DRAWN_DEPTH`).
    pub fn from_heights(size: u16, heights: &[u16]) -> Self {
        let mut grid = MapGrid::flat(size);
        for (slot, &h) in grid.heights.iter_mut().zip(heights) {
            *slot = h;
        }
        grid
    }

    /// The terrain rows (GameData chunk 2032) rewrite every tile entry's walk cost at load
    /// (0x0074F780, WORLD-01-02): a single-texture entry (byte 4 = 0) takes its tile's row, a
    /// mix the mean of the rows of its tile id and of slot A (byte 0), a three-texture entry
    /// the mean over slot C as well. Rows are looked up by tile id - edge entries (224..=254)
    /// use their base tile (index + 0x21). A tile id with no row costs 0, as the engine's
    /// lookup returns a zeroed row. The rows' cultivation bits fold into byte 11 only when the
    /// weights of the flagged slots sum above 126 (RTS-01-23 reads the bits live instead).
    pub fn apply_terrain_costs(&mut self, terrain: &BTreeMap<u16, (u8, u8)>) {
        let row = |id: u8| terrain.get(&u16::from(id)).copied().unwrap_or((0, 0));
        let mut costs = Vec::with_capacity(self.tiles.len());
        for (i, entry) in self.tiles.iter().enumerate() {
            let i = i as u8;
            let key = if i >= 0xE0 { i.wrapping_add(0x21) } else { i };
            let keyed = self
                .tiles
                .get(usize::from(key))
                .copied()
                .unwrap_or_default();
            let (block1, flags1) = row(key);
            if entry.bytes[4] == 0 {
                costs.push((block1, flags1, true));
                continue;
            }
            let (block2, flags2) = row(keyed.bytes[0]);
            let mut weight = 0u32;
            if flags1 != 0 {
                weight += u32::from(entry.bytes[3]);
            }
            let ((sum, count), flags) = if entry.bytes[5] == 0 {
                if flags2 != 0 {
                    weight += u32::from(entry.bytes[4]);
                }
                ((u32::from(block1) + u32::from(block2), 2), flags1 | flags2)
            } else {
                let (block3, flags3) = row(keyed.bytes[2]);
                if flags2 != 0 {
                    weight += u32::from(entry.bytes[4]);
                }
                if flags3 != 0 {
                    weight += u32::from(entry.bytes[5]);
                }
                (
                    (u32::from(block1) + u32::from(block2) + u32::from(block3), 3),
                    flags1 | flags2 | flags3,
                )
            };
            costs.push((u8::try_from(sum / count).unwrap_or(0), flags, weight > 0x7E));
        }
        for (tile, (cost, flags, fold)) in self.tiles.iter_mut().zip(costs) {
            tile.bytes[10] = cost;
            if fold {
                tile.bytes[11] |= flags;
            }
        }
    }

    /// MAP-01-09: what the engine's incremental split (0x0074E250) leaves behind when a labelled
    /// cell is blocked after the labelling. A walkable cell cut off from every neighbour keeps a
    /// sector of its own (the split never clears a walkable cell, while a cell isolated from the
    /// start is never labelled), and the split clears the Check mark on the newly blocked cell's
    /// neighbours outside its sector, which are exactly the neighbours the labelling never reached.
    fn finish_splits(&mut self, labelled: &[bool]) {
        let was_labelled = |grid: &MapGrid, cell: Cell| {
            grid.index(cell)
                .and_then(|i| labelled.get(i).copied())
                .unwrap_or(false)
        };
        let mut next = self.cells.iter().map(|c| c.sector).max().unwrap_or(0);
        let mut unmark = Vec::new();
        let size = self.size;
        for y in 0..size {
            for x in 0..size {
                let cell = Cell::new(x, y);
                if !was_labelled(self, cell) {
                    continue;
                }
                if self.flags(cell) & cf::BLOCKED != 0 {
                    unmark.extend(
                        (0..8)
                            .filter_map(|d| cell.step(Direction::new(d)))
                            .filter(|&n| !was_labelled(self, n)),
                    );
                    continue;
                }
                if self.sector(cell) != 0 || !self.passable(cell) {
                    continue;
                }
                next = next.saturating_add(1).min(0xFFFD);
                if let Some(c) = self.cell_mut(cell) {
                    c.sector = next;
                }
            }
        }
        for cell in unmark {
            if let Some(c) = self.cell_mut(cell) {
                c.flags &= !cf::CHECK;
            }
        }
    }

    pub fn size(&self) -> u16 {
        self.size
    }

    /// Every cell, row-major (y, then x).
    pub fn cells(&self) -> &[CellState] {
        &self.cells
    }

    /// Overwrite a cell's dynamic state (flags, sector, path bits) from a save's cell array
    /// (`0x1A/s0`); the tile type stays the map's. `false` when the cell is off the grid.
    pub fn set_dynamic(&mut self, cell: Cell, flags: u16, sector: u16, path_bits: u8) -> bool {
        match self.cell_mut(cell) {
            Some(c) => {
                c.flags = flags;
                c.sector = sector;
                c.path_bits = path_bits;
                true
            }
            None => false,
        }
    }

    fn index(&self, cell: Cell) -> Option<usize> {
        (cell.x < self.size && cell.y < self.size)
            .then(|| usize::from(cell.y) * usize::from(self.size) + usize::from(cell.x))
    }

    pub fn cell(&self, cell: Cell) -> Option<&CellState> {
        self.index(cell).and_then(|i| self.cells.get(i))
    }

    fn cell_mut(&mut self, cell: Cell) -> Option<&mut CellState> {
        let i = self.index(cell)?;
        self.cells.get_mut(i)
    }

    pub fn flags(&self, cell: Cell) -> u16 {
        self.cell(cell).map_or(0, |c| c.flags)
    }

    pub(crate) fn or_flags(&mut self, cell: Cell, bits: u16) {
        if let Some(c) = self.cell_mut(cell) {
            c.flags |= bits;
        }
    }

    pub(crate) fn and_flags(&mut self, cell: Cell, bits: u16) {
        if let Some(c) = self.cell_mut(cell) {
            c.flags &= bits;
        }
    }

    /// Clear exactly `bits` on the cell (the change path's footprint clear, 0x006C0260's
    /// counterpart): a door that opened stops blocking the cells its closed shape covered.
    pub(crate) fn clear_flags(&mut self, cell: Cell, bits: u16) {
        if let Some(c) = self.cell_mut(cell) {
            c.flags &= !bits;
        }
    }

    pub(crate) fn set_height(&mut self, cell: Cell, height: u16) {
        if let Some(h) = self.index(cell).and_then(|i| self.heights.get_mut(i)) {
            *h = height;
        }
    }

    /// Record the height of an object that blocks its anchor (footprint placement).
    pub(crate) fn set_object_top(&mut self, anchor: Cell, height: u16) {
        self.object_tops.insert(anchor, height);
    }

    /// Forget the object height at `anchor` (the object there changed or went away); the line of
    /// sight falls back to the walkable default (AI-01-21).
    pub(crate) fn remove_object_top(&mut self, anchor: Cell) {
        self.object_tops.remove(&anchor);
    }

    /// What an object anchored at `cell` adds to the line of sight over it: its type's `Height`
    /// when the type blocks its anchor, else 500 (0x0075083D, AI-01-21).
    pub fn object_top(&self, cell: Cell) -> u16 {
        self.object_tops.get(&cell).copied().unwrap_or(500)
    }

    pub fn height(&self, cell: Cell) -> u16 {
        self.index(cell)
            .and_then(|i| self.heights.get(i).copied())
            .unwrap_or(0)
    }

    pub fn tile(&self, tile: u8) -> TileEntry {
        self.tiles
            .get(usize::from(tile))
            .copied()
            .unwrap_or_default()
    }

    /// Terrain walk cost of a cell (FIG-JOB-08).
    pub fn walk_cost(&self, cell: Cell) -> u32 {
        self.cell(cell)
            .map_or(0, |c| u32::from(self.tile(c.tile).walk_cost()))
    }

    /// A figure may stand on and step through the cell (MAP-01-08).
    pub fn passable(&self, cell: Cell) -> bool {
        self.cell(cell).is_some_and(|c| {
            c.flags & cf::BLOCKED == 0 && c.tile != 0 && !self.tile(c.tile).impassable()
        })
    }

    /// Whether the step from `cell` in `direction` is open in the path bits.
    pub fn can_step(&self, cell: Cell, direction: Direction) -> bool {
        self.cell(cell)
            .is_some_and(|c| c.path_bits & (1 << direction.index()) != 0)
    }

    pub fn sector(&self, cell: Cell) -> u16 {
        self.cell(cell).map_or(0, |c| c.sector)
    }

    /// MAP-01-05: rewrite every cell to its base tile, mark edges between different base tiles and
    /// the cells next to them, then give edge cells their edge tile.
    fn blend_pass(&mut self) {
        let size = self.size;
        let tiles = self.tiles.clone();
        let entry = |t: u8| tiles.get(usize::from(t)).copied().unwrap_or_default();
        for c in &mut self.cells {
            c.tile = entry(c.tile).base_tile();
            c.flags &= !(cf::BLEND_EDGE | cf::BLEND_NEAR_EDGE);
        }
        let base_of =
            |grid: &MapGrid, cell: Cell| grid.cell(cell).map(|c| grid.tile(c.tile).base_tile());
        let mut edges = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let here = Cell::new(x, y);
                let mine = base_of(self, here);
                let differs = (0..8).any(|d| {
                    here.step(Direction::new(d))
                        .and_then(|n| base_of(self, n))
                        .is_some_and(|b| Some(b) != mine)
                });
                if differs {
                    edges.push(here);
                }
            }
        }
        for cell in &edges {
            self.or_flags(*cell, cf::BLEND_EDGE);
        }
        let mut near = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let here = Cell::new(x, y);
                if self.flags(here) & (cf::BLEND_EDGE | cf::BLEND_NEAR_EDGE) != 0 {
                    continue;
                }
                let mine = base_of(self, here);
                let touches = (0..8).any(|d| {
                    here.step(Direction::new(d)).is_some_and(|n| {
                        self.flags(n) & cf::BLEND_EDGE != 0 && base_of(self, n) == mine
                    })
                });
                if touches {
                    near.push(here);
                }
            }
        }
        for cell in &near {
            self.or_flags(*cell, cf::BLEND_NEAR_EDGE);
        }
        for c in &mut self.cells {
            if c.flags & (cf::BLEND_EDGE | cf::BLEND_NEAR_EDGE) != 0 {
                c.tile = entry(c.tile).edge_tile();
            }
        }
    }

    fn inside_water_margin(&self, cell: Cell) -> bool {
        let hi = self.size.saturating_sub(WATER_MARGIN);
        (WATER_MARGIN..=hi).contains(&cell.x) && (WATER_MARGIN..=hi).contains(&cell.y)
    }

    /// MAP-01-10: a water source floods every cell below its level; it is dropped if the flood
    /// touches an invalid cell, else it marks Water (and Blocked where deep) and Shore around it.
    fn add_water(&mut self, source: Cell, depth: u16) {
        let level = u32::from(self.height(source)) + u32::from(depth);
        let valid = |grid: &MapGrid, cell: Cell| {
            let f = grid.flags(cell);
            grid.inside_water_margin(cell)
                && f & (cf::WATER | cf::BUILDING_FIELD) == 0
                && f & cf::SHORE == 0
                && grid.cell(cell).is_some_and(|c| c.tile != 0)
                && (f & cf::FIGURE == 0 || level <= u32::from(grid.height(cell)) + DEEP_WATER)
                && f & cf::OBJECT == 0
        };
        let flood = self.flood_below(source, level);
        if flood.iter().any(|&c| !valid(self, c)) {
            return;
        }
        let mut shore = Vec::new();
        for &cell in &flood {
            for d in 0..8 {
                if let Some(n) = cell.step(Direction::new(d)) {
                    if self.inside_water_margin(n) && u32::from(self.height(n)) >= level {
                        shore.push(n);
                    }
                }
            }
        }
        for &cell in &flood {
            let mut bits = cf::WATER;
            if u32::from(self.height(cell)) + DEEP_WATER < level {
                bits |= cf::BLOCKED;
            }
            self.or_flags(cell, bits);
        }
        for cell in shore {
            self.or_flags(cell, cf::SHORE);
        }
    }

    /// Cells 8-connected to `start` whose height is below `level`, within the water margin.
    fn flood_below(&self, start: Cell, level: u32) -> Vec<Cell> {
        let mut seen = vec![false; self.cells.len()];
        let mut out = Vec::new();
        let mut queue = VecDeque::new();
        if let Some(slot) = self.index(start).and_then(|i| seen.get_mut(i)) {
            *slot = true;
            queue.push_back(start);
        }
        while let Some(cell) = queue.pop_front() {
            out.push(cell);
            for d in 0..8 {
                let Some(n) = cell.step(Direction::new(d)) else {
                    continue;
                };
                if !self.inside_water_margin(n) || u32::from(self.height(n)) >= level {
                    continue;
                }
                let Some(slot) = self.index(n).and_then(|i| seen.get_mut(i)) else {
                    continue;
                };
                if *slot {
                    continue;
                }
                *slot = true;
                queue.push_back(n);
            }
        }
        out
    }

    /// MAP-01-08: bit `d` of a cell is set when it and its neighbour in direction `d` are both
    /// passable. No corner-cutting rule.
    pub fn recompute_path_bits(&mut self) {
        let size = self.size;
        for y in 0..size {
            for x in 0..size {
                let here = Cell::new(x, y);
                let mut bits = 0u8;
                if self.passable(here) {
                    for d in 0..8 {
                        if here
                            .step(Direction::new(d))
                            .is_some_and(|n| self.passable(n))
                        {
                            bits |= 1 << d;
                        }
                    }
                }
                if let Some(c) = self.cell_mut(here) {
                    c.path_bits = bits;
                }
            }
        }
    }

    /// MAP-01-09: flood-fill connected regions along the path bits, in raster order.
    pub fn label_sectors(&mut self) {
        for c in &mut self.cells {
            c.sector = 0;
        }
        let size = self.size;
        let mut next: u16 = 1;
        for y in 0..size {
            for x in 0..size {
                let start = Cell::new(x, y);
                let Some(c) = self.cell(start) else { continue };
                if c.sector != 0 || c.path_bits == 0 || c.tile == 0 {
                    continue;
                }
                let id = next;
                next = next.saturating_add(1).min(0xFFFD);
                let mut queue = VecDeque::from([start]);
                if let Some(c) = self.cell_mut(start) {
                    c.sector = id;
                }
                while let Some(cell) = queue.pop_front() {
                    let bits = self.cell(cell).map_or(0, |c| c.path_bits);
                    for d in 0..8u8 {
                        if bits & (1 << d) == 0 {
                            continue;
                        }
                        let Some(n) = cell.step(Direction::new(d)) else {
                            continue;
                        };
                        if let Some(nc) = self.cell_mut(n) {
                            if nc.sector == 0 {
                                nc.sector = id;
                                queue.push_back(n);
                            }
                        }
                    }
                }
            }
        }
    }

    /// The cells from `lo` to `hi` were blocked or freed after the load (a building placed, an
    /// object grown or removed; MAP-01-06/-07 via 0x0074D480 / 0x007502E0): recompute the path
    /// bits of the rectangle grown by one (0x0074D5C0) and split or merge the sectors that touch
    /// it (0x0074E250, 0x0074DE50). Returns whether any path bit changed.
    pub fn refresh_region(&mut self, lo: Cell, hi: Cell) -> bool {
        self.refresh_region_changed(lo, hi).is_some()
    }

    /// [`MapGrid::refresh_region`], also answering the rectangle whose cells differ afterwards:
    /// the path bits in `lo..hi`'s one-cell ring and every cell whose **sector id** the relabel
    /// changed. A split or a merge relabels the whole region a building stands in, so the ids it
    /// changes can lie far outside `lo..hi` (placestutter20: the coarse tree keeps its block
    /// answers and must forget exactly the blocks that touch such a cell).
    pub fn refresh_region_changed(&mut self, lo: Cell, hi: Cell) -> Option<(Cell, Cell)> {
        let last = self.size.saturating_sub(1);
        let (x0, y0) = (lo.x.saturating_sub(1), lo.y.saturating_sub(1));
        let (x1, y1) = (
            hi.x.saturating_add(1).min(last),
            hi.y.saturating_add(1).min(last),
        );
        let mut changed = false;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let here = Cell::new(x, y);
                let mut bits = 0u8;
                if self.passable(here) {
                    for d in 0..8 {
                        if here
                            .step(Direction::new(d))
                            .is_some_and(|n| self.passable(n))
                        {
                            bits |= 1 << d;
                        }
                    }
                }
                if let Some(c) = self.cell_mut(here) {
                    changed |= c.path_bits != bits;
                    c.path_bits = bits;
                }
            }
        }
        if !changed {
            return None;
        }
        let relabelled = self.relabel_around(Cell::new(x0, y0), Cell::new(x1, y1));
        // The bits' ring, and the ids the relabel changed wherever they lie.
        Some(match relabelled {
            Some(bb) => union_bb((Cell::new(x0, y0), Cell::new(x1, y1)), bb),
            None => (Cell::new(x0, y0), Cell::new(x1, y1)),
        })
    }

    /// Give every connected region that reaches into the rectangle one sector id of its own: the
    /// regions are flooded along the path bits from the rectangle's walkable cells in raster
    /// order; each keeps the lowest old id among its cells that no earlier region took, else it
    /// gets the lowest id not in use (0x006C1180). A split keeps the old id on the first part, a
    /// merge the lowest of the joined ids. Cells without path bits keep their id. Draft for which
    /// part keeps the id; the partition is the engine's.
    /// The rectangle of the cells whose sector id this changed, `None` when every region already
    /// had the id it keeps.
    fn relabel_around(&mut self, lo: Cell, hi: Cell) -> Option<(Cell, Cell)> {
        let mut changed: Option<(Cell, Cell)> = None;
        let mut seen = vec![false; self.cells.len()];
        let mut taken = std::collections::BTreeSet::new();
        let mut used: std::collections::BTreeSet<u16> = self
            .cells
            .iter()
            .filter(|c| c.path_bits != 0)
            .map(|c| c.sector)
            .collect();
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let start = Cell::new(x, y);
                let Some(i) = self.index(start) else { continue };
                if seen.get(i).copied().unwrap_or(true)
                    || self.cell(start).is_none_or(|c| c.path_bits == 0)
                {
                    continue;
                }
                // Flood the region.
                let mut region = Vec::new();
                let mut queue = VecDeque::from([start]);
                if let Some(s) = seen.get_mut(i) {
                    *s = true;
                }
                while let Some(cell) = queue.pop_front() {
                    region.push(cell);
                    let bits = self.cell(cell).map_or(0, |c| c.path_bits);
                    for d in 0..8u8 {
                        if bits & (1 << d) == 0 {
                            continue;
                        }
                        let Some(n) = cell.step(Direction::new(d)) else {
                            continue;
                        };
                        let Some(j) = self.index(n) else { continue };
                        if let Some(s) = seen.get_mut(j) {
                            if !*s {
                                *s = true;
                                queue.push_back(n);
                            }
                        }
                    }
                }
                let keep = region
                    .iter()
                    .map(|&c| self.sector(c))
                    .filter(|&s| s != 0 && !taken.contains(&s))
                    .min();
                let id = match keep {
                    Some(s) => s,
                    None => {
                        let fresh = (1..0xFFFE).find(|s| !used.contains(s)).unwrap_or(0);
                        used.insert(fresh);
                        fresh
                    }
                };
                taken.insert(id);
                for c in region {
                    if let Some(cs) = self.cell_mut(c) {
                        if cs.sector != id {
                            changed = Some(match changed {
                                Some(bb) => union_bb(bb, (c, c)),
                                None => (c, c),
                            });
                        }
                        cs.sector = id;
                    }
                }
            }
        }
        changed
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn terrain(rows: &[(u16, u8)]) -> BTreeMap<u16, (u8, u8)> {
        rows.iter().map(|&(id, block)| (id, (block, 0))).collect()
    }

    /// 0x0074F780: a single-texture entry takes its tile's row; a tile id with no row costs 0.
    #[test]
    fn a_single_texture_tile_takes_its_terrain_row() {
        let mut grid = MapGrid::flat(4);
        grid.tiles[1].bytes[0] = 1;
        grid.tiles[2].bytes[0] = 2;
        grid.apply_terrain_costs(&terrain(&[(1, 12), (2, 6)]));
        assert_eq!(grid.tiles[1].walk_cost(), 12);
        assert_eq!(grid.tiles[2].walk_cost(), 6);
        assert_eq!(grid.tiles[3].walk_cost(), 0);
        assert_eq!(grid.tiles[0].walk_cost(), 0);
    }

    /// A mix (byte 4 set, byte 5 clear) means the mean of the tile's own row and slot A's.
    #[test]
    fn a_mix_takes_the_mean_of_its_tile_row_and_slot_a() {
        let mut grid = MapGrid::flat(4);
        let t = &mut grid.tiles[32];
        t.bytes[0] = 28;
        t.bytes[3] = 127;
        t.bytes[4] = 127;
        grid.apply_terrain_costs(&terrain(&[(32, 8), (28, 20)]));
        assert_eq!(grid.tiles[32].walk_cost(), 14);
    }

    /// Three textures (byte 5 set too) mean all three rows; slot B (byte 1) is not in the mean.
    #[test]
    fn a_three_texture_tile_means_three_rows() {
        let mut grid = MapGrid::flat(4);
        let t = &mut grid.tiles[40];
        t.bytes[0] = 1;
        t.bytes[1] = 2;
        t.bytes[2] = 3;
        t.bytes[3] = 85;
        t.bytes[4] = 85;
        t.bytes[5] = 85;
        grid.apply_terrain_costs(&terrain(&[(40, 30), (1, 5), (2, 7), (3, 12)]));
        assert_eq!(grid.tiles[40].walk_cost(), (30 + 5 + 12) / 3);
    }

    /// Edge entries (224..=254) look their row up by their base tile (index + 0x21).
    #[test]
    fn an_edge_tile_takes_its_base_tile_s_row() {
        let mut grid = MapGrid::flat(4);
        grid.tiles[224].bytes[6] = 0x20;
        grid.tiles[224].bytes[7] = 1;
        grid.apply_terrain_costs(&terrain(&[(1, 25)]));
        assert_eq!(grid.tiles[224].walk_cost(), 25);
    }

    /// The cultivation bits fold into byte 11 only when the flagged slots' weights sum above 126.
    #[test]
    fn cultivation_flags_fold_only_above_the_weight_sum() {
        let mut grid = MapGrid::flat(4);
        grid.tiles[5].bytes[0] = 1;
        grid.tiles[5].bytes[4] = 126;
        let mut rows = terrain(&[(5, 10)]);
        rows.insert(1, (10, 0x03));
        grid.apply_terrain_costs(&rows);
        assert_eq!(grid.tiles[5].bytes[11] & 0x03, 0);
        grid.tiles[5].bytes[4] = 127;
        grid.apply_terrain_costs(&rows);
        assert_eq!(grid.tiles[5].bytes[11] & 0x03, 0x03);
    }

    /// The terrain term of the step time (WORLD-01-02, 0x006F7F68): the walk cost of the cell
    /// left and the cell entered scales the step. On the engine's ground (cost 10 both) a
    /// straight non-running step of a walk-speed-100 figure arms 8 ticks (FIG-JOB-08:
    /// 1.2 * 7 = 8.4); a cost-40 cell doubles the terrain share, 1.2 * 7 * 2.5 = 21.
    #[test]
    fn the_step_time_scales_with_the_terrain_cost_of_both_cells() {
        use crate::{GridPlanner, JobId, JobTable};
        let mut w = crate::World::new(
            MapGrid::flat(64),
            JobTable::from_millis(&[(JobId::GOTO, 790)]),
        );
        for y in 0..64u16 {
            if let Some(c) = w.grid.cells.get_mut(usize::from(y) * 64 + 12) {
                c.tile = 2;
            }
        }
        w.grid.tiles[2].bytes[10] = 40;
        let mut f = crate::Figure {
            owner: 1,
            cell: Cell::new(10, 20),
            destination: Cell::new(20, 20),
            ..crate::Figure::default()
        };
        f.stats.get_mut(crate::stats::AttributeId::WalkSpeed).base = 100;
        f.stats.get_mut(crate::stats::AttributeId::Life).base = 50;
        f.stats.get_mut(crate::stats::AttributeId::Stamina).base = 50;
        f.job.id = JobId::WARRIOR_NOTHING;
        w.insert(1, f);
        w.order_walk(1, Cell::new(20, 20), false);
        let mut planner = GridPlanner;
        let mut armed: Vec<(u16, u16)> = Vec::new();
        for _ in 0..200 {
            w.step(&mut planner);
            if let Some(f) = w.figure(1) {
                if f.cell.y == 20 && (11..=14).contains(&f.cell.x) {
                    let at = (f.cell.x, f.anim_length);
                    if armed.last() != Some(&at) {
                        armed.push(at);
                    }
                }
                if f.cell.x >= 14 {
                    break;
                }
            }
        }
        assert_eq!(
            armed,
            // The expensive column is x = 12 only: steps into it and out of it cost 21, the next
            // ordinary step 9 because the sub-tick carry of the two long ones (FIG-JOB-08) lands
            // on it.
            vec![(11, 8), (12, 21), (13, 21), (14, 9)],
            "the steps into and out of the expensive column are stretched"
        );
    }
}

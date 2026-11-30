// SPDX-License-Identifier: GPL-3.0-or-later
//! Tile painting: the brush picks cells, the cells get a tile id, the history can take it back.
//!
//! # The rule (ours for the brush, the engine's for what a painted cell becomes)
//!
//! * **Which cells** — the same disc the height brush uses ([`super::brush::cells`], radius in
//!   cells, `BRUSH_MIN_RADIUS..=BRUSH_MAX_RADIUS`, capped at `MAX_BRUSH_CELLS`). Painting has no
//!   falloff: every cell of the disc takes the tile. The shape is ours; the engine's own editor
//!   is not decoded.
//! * **What is written** — the tile layer's byte for the cell (chunk `0x2`, one byte per cell,
//!   an index into the map's tile table). On save, [`TileGrid::edits_against`] turns the cells
//!   that differ from the source into `sf_map::MapEdit::Tile` edits, which the writer applies by
//!   re-encoding only that chunk.
//! * **Valid ids** — `0..=254` (the table has 255 entries, MAP-01-05) whose entry is not all zero;
//!   tile 0 is the void and is always allowed (it is how the author erases ground).
//!
//! # What a painted cell looks like (the neighbour rules)
//!
//! The engine bakes one texture per tile id and decides the look **per cell** from the tile table
//! and the blend pass (`docs/spec/MAP-01.md` MAP-01-05 and MAP-01-T2, src: 0x006C2B20,
//! 0x0089F4E0 [decomp]). A painted cell therefore does not carry its own blend; these rules
//! decide it, and [`look`] evaluates them for one cell:
//!
//! 1. The cell is rewritten to its tile's **base tile** (table byte 7).
//! 2. It is an **edge cell** when any of its 8 neighbours has a different base tile.
//! 3. It is a **near-edge cell** when it is not an edge cell and a neighbour with the same base
//!    tile is an edge cell.
//! 4. Edge and near-edge cells are rewritten to the base tile's **edge tile** (table byte 6), whose
//!    texture is the `...d` (second-stage) block of the same ground — an alpha-strip atlas, which
//!    softens the border. It is **not** a weighted blend of the neighbouring grounds.
//! 5. The renderer (`sf_render::terrain_blend`, ours where the engine's strip geometry is
//!    undecoded) then cross-fades the four nearest cells' mixes bilinearly.
//!
//! So painting one cell changes the *rendered type* of every cell within 2 of it: edge status
//! reads the 8 neighbours (radius 1), near-edge status reads the neighbours' edge status (one
//! more). [`dirty_rect`] returns that rectangle, which is what a view must refresh.
//!
//! # Undo
//!
//! Like the height brush, one entry is one stroke: [`merge_stroke`] folds the steps of a drag
//! into one list of [`TileChange`]s (first `before`, last `after` per cell), and [`TileHistory`]
//! replays it backwards or forwards. `terrain::history::History` is typed to height changes, so
//! tile strokes keep their own bounded history here.

// The neighbour rules below ([`look`], [`dirty_rect`]) are the tiling view's refresh model and
// are tested, but the current UI repaints the whole tiling scene after a stroke, so nothing calls
// them yet. They are kept as the documented model with the dead-code allowance on those items.

use std::collections::BTreeMap;

use sf_map::{MapDocument, MapEdit};

use super::brush;
use super::passability::TileTable;

/// How many strokes the tile history keeps (the height history's cap).
pub const HISTORY_MAX: usize = 256;

/// The 8 neighbour offsets.
const NEIGHBOURS: [(i32, i32); 8] = [
    (1, 0),
    (1, -1),
    (0, -1),
    (-1, -1),
    (-1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// What painting can refuse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaintError {
    /// The tile id has no usable entry in the map's tile table.
    TileNotInTable(u8),
    /// The tile grid does not have `side * side` cells.
    WrongTileCount { have: usize, need: usize },
}

impl std::fmt::Display for PaintError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PaintError::TileNotInTable(t) => {
                write!(f, "tile {t} has no entry in the map's tile table")
            }
            PaintError::WrongTileCount { have, need } => {
                write!(f, "the tile grid has {have} cells, the map needs {need}")
            }
        }
    }
}

impl std::error::Error for PaintError {}

/// The paint brush: a tile id and a radius in cells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintBrush {
    pub tile: u8,
    pub radius: f32,
}

impl Default for PaintBrush {
    fn default() -> Self {
        Self {
            tile: 1,
            radius: brush::DEFAULT_RADIUS,
        }
    }
}

/// One cell a paint step changed: where, and its tile before and after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileChange {
    pub x: u16,
    pub y: u16,
    pub before: u8,
    pub after: u8,
}

/// The editable tile layer: `side * side` tile ids, row-major.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileGrid {
    side: u16,
    tiles: Vec<u8>,
}

impl TileGrid {
    /// A grid from a tile layer's bytes.
    pub fn new(side: u16, tiles: Vec<u8>) -> Result<TileGrid, PaintError> {
        let need = usize::from(side) * usize::from(side);
        if tiles.len() != need {
            return Err(PaintError::WrongTileCount {
                have: tiles.len(),
                need,
            });
        }
        Ok(TileGrid { side, tiles })
    }

    /// The document's tile layer.
    pub fn from_document(doc: &MapDocument) -> Option<TileGrid> {
        let layer = doc.views.tile_layer.as_ref()?;
        TileGrid::new(layer.map_size, layer.tiles.clone()).ok()
    }

    /// Cells per side (the document that owns the layer is the usual source).
    #[allow(dead_code)]
    pub fn side(&self) -> u16 {
        self.side
    }

    /// All tile ids, row-major.
    pub fn tiles(&self) -> &[u8] {
        &self.tiles
    }

    /// The tile at a cell, `None` outside the map.
    pub fn get(&self, x: u16, y: u16) -> Option<u8> {
        if x >= self.side || y >= self.side {
            return None;
        }
        self.tiles
            .get(usize::from(y) * usize::from(self.side) + usize::from(x))
            .copied()
    }

    fn get_i(&self, x: i32, y: i32) -> Option<u8> {
        let x = u16::try_from(x).ok()?;
        let y = u16::try_from(y).ok()?;
        self.get(x, y)
    }

    fn set(&mut self, x: u16, y: u16, tile: u8) {
        if x >= self.side || y >= self.side {
            return;
        }
        let at = usize::from(y) * usize::from(self.side) + usize::from(x);
        if let Some(slot) = self.tiles.get_mut(at) {
            *slot = tile;
        }
    }

    /// One paint step centred at `center` (cell coordinates, like the height brush). Returns the
    /// cells that changed; a step that changes nothing returns an empty list.
    pub fn paint(
        &mut self,
        brush: &PaintBrush,
        table: &TileTable,
        center: (f32, f32),
    ) -> Result<Vec<TileChange>, PaintError> {
        if !table.is_defined(brush.tile) {
            return Err(PaintError::TileNotInTable(brush.tile));
        }
        let mut changes = Vec::new();
        for ((x, y), _weight) in brush::cells(center, brush.radius, self.side) {
            let Some(before) = self.get(x, y) else {
                continue;
            };
            if before != brush.tile {
                self.set(x, y, brush.tile);
                changes.push(TileChange {
                    x,
                    y,
                    before,
                    after: brush.tile,
                });
            }
        }
        Ok(changes)
    }

    /// Replay a stroke: forwards (`after`) or, with `undo`, backwards (`before`).
    pub fn replay(&mut self, stroke: &[TileChange], undo: bool) {
        for c in stroke {
            self.set(c.x, c.y, if undo { c.before } else { c.after });
        }
    }

    /// The save edits: one `MapEdit::Tile` for every cell that differs from `source` (the tile
    /// layer as the file holds it), in raster order. A `source` of the wrong size yields no edit
    /// for the cells it does not cover.
    pub fn edits_against(&self, source: &[u8]) -> Vec<MapEdit> {
        let side = usize::from(self.side);
        self.tiles
            .iter()
            .enumerate()
            .filter_map(|(i, &tile)| {
                if source.get(i) == Some(&tile) {
                    return None;
                }
                source.get(i)?;
                Some(MapEdit::Tile {
                    x: u16::try_from(i % side).ok()?,
                    y: u16::try_from(i / side).ok()?,
                    tile,
                })
            })
            .collect()
    }
}

/// Fold the steps of one drag into one stroke: per cell the first `before` and the last `after`,
/// cells that ended where they began dropped, in raster order.
pub fn merge_stroke(steps: &[Vec<TileChange>]) -> Vec<TileChange> {
    let mut by_cell: BTreeMap<(u16, u16), (u8, u8)> = BTreeMap::new();
    for c in steps.iter().flatten() {
        by_cell
            .entry((c.y, c.x))
            .and_modify(|e| e.1 = c.after)
            .or_insert((c.before, c.after));
    }
    by_cell
        .into_iter()
        .filter(|(_, (before, after))| before != after)
        .map(|((y, x), (before, after))| TileChange {
            x,
            y,
            before,
            after,
        })
        .collect()
}

/// The rectangle `(x0, y0, x1, y1)`, inclusive, whose rendered type a stroke can change: the
/// changed cells grown by 2 (edge status reads 1 neighbour out, near-edge status one more),
/// clipped to the map. `None` for an empty stroke.
#[cfg_attr(not(test), allow(dead_code))]
pub fn dirty_rect(changes: &[TileChange], side: u16) -> Option<(u16, u16, u16, u16)> {
    let first = changes.first()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
    for c in changes {
        x0 = x0.min(c.x);
        y0 = y0.min(c.y);
        x1 = x1.max(c.x);
        y1 = y1.max(c.y);
    }
    let last = side.saturating_sub(1);
    Some((
        x0.saturating_sub(2),
        y0.saturating_sub(2),
        x1.saturating_add(2).min(last),
        y1.saturating_add(2).min(last),
    ))
}

/// How the blend pass sees one cell (see the module's rules 1-4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellLook {
    /// The tile id in the layer.
    pub painted: u8,
    /// Its base tile (table byte 7).
    pub base: u8,
    /// A neighbour has another base tile.
    pub is_edge: bool,
    /// Not an edge, but a same-base neighbour is.
    pub is_near_edge: bool,
    /// The tile the passability rule and the texture bake see: the edge tile for edge and
    /// near-edge cells, else the base tile.
    pub rendered: u8,
}

/// Evaluate the blend rules for one cell, `None` outside the map.
#[cfg_attr(not(test), allow(dead_code))]
pub fn look(grid: &TileGrid, table: &TileTable, x: u16, y: u16) -> Option<CellLook> {
    let painted = grid.get(x, y)?;
    let base = table.base(painted);
    let base_at = |cx: i32, cy: i32| grid.get_i(cx, cy).map(|t| table.base(t));
    let is_edge_at = |cx: i32, cy: i32| -> bool {
        let Some(mine) = base_at(cx, cy) else {
            return false;
        };
        NEIGHBOURS
            .iter()
            .filter_map(|&(dx, dy)| base_at(cx + dx, cy + dy))
            .any(|b| b != mine)
    };
    let (cx, cy) = (i32::from(x), i32::from(y));
    let is_edge = is_edge_at(cx, cy);
    let is_near_edge = !is_edge
        && NEIGHBOURS.iter().any(|&(dx, dy)| {
            base_at(cx + dx, cy + dy) == Some(base) && is_edge_at(cx + dx, cy + dy)
        });
    let rendered = if is_edge || is_near_edge {
        table.edge(base)
    } else {
        base
    };
    Some(CellLook {
        painted,
        base,
        is_edge,
        is_near_edge,
        rendered,
    })
}

/// The bounded undo and redo stacks of tile strokes.
#[derive(Default)]
pub struct TileHistory {
    undo: Vec<Vec<TileChange>>,
    redo: Vec<Vec<TileChange>>,
}

impl TileHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a finished stroke; an empty stroke is not recorded, and a new stroke clears redo.
    pub fn push(&mut self, stroke: Vec<TileChange>) {
        if stroke.is_empty() {
            return;
        }
        self.redo.clear();
        self.undo.push(stroke);
        if self.undo.len() > HISTORY_MAX {
            self.undo.remove(0);
        }
    }

    /// Undo the last stroke on `grid`; returns the stroke so the view can refresh its cells.
    /// The editor replays `take_undo` on `OpenMap`'s grid instead.
    #[allow(dead_code)]
    pub fn undo(&mut self, grid: &mut TileGrid) -> Option<Vec<TileChange>> {
        let stroke = self.undo.pop()?;
        grid.replay(&stroke, true);
        self.redo.push(stroke.clone());
        Some(stroke)
    }

    /// Take the last stroke off the undo stack (the caller replays it on its own grid, which may
    /// be [`super::map::OpenMap`]'s copy rather than a bare [`TileGrid`]); it becomes the redo
    /// entry.
    pub fn take_undo(&mut self) -> Option<Vec<TileChange>> {
        let stroke = self.undo.pop()?;
        self.redo.push(stroke.clone());
        Some(stroke)
    }

    /// Take the last undone stroke off the redo stack; it returns to the undo stack.
    pub fn take_redo(&mut self) -> Option<Vec<TileChange>> {
        let stroke = self.redo.pop()?;
        self.undo.push(stroke.clone());
        Some(stroke)
    }

    /// Redo the last undone stroke on `grid`.
    #[allow(dead_code)]
    pub fn redo(&mut self, grid: &mut TileGrid) -> Option<Vec<TileChange>> {
        let stroke = self.redo.pop()?;
        grid.replay(&stroke, false);
        self.undo.push(stroke.clone());
        Some(stroke)
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// Forget everything (a new map was opened).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tiles 1 (edge 9) and 2 (edge 10) are their own base; 3 has base 1.
    fn table() -> TileTable {
        let mut entries = vec![[0u8; 14]; 255];
        for (id, base, edge) in [
            (1usize, 1u8, 9u8),
            (2, 2, 10),
            (3, 1, 9),
            (9, 9, 9),
            (10, 10, 10),
        ] {
            entries[id][6] = edge;
            entries[id][7] = base;
        }
        TileTable::from_entries(entries)
    }

    fn grid(side: u16, tile: u8) -> TileGrid {
        TileGrid::new(side, vec![tile; usize::from(side) * usize::from(side)]).expect("size")
    }

    #[test]
    fn a_wrong_sized_layer_is_refused() {
        assert_eq!(
            TileGrid::new(4, vec![0; 15]),
            Err(PaintError::WrongTileCount { have: 15, need: 16 })
        );
    }

    #[test]
    fn painting_fills_the_disc_and_reports_only_changed_cells() {
        let t = table();
        let mut g = grid(16, 1);
        let brush = PaintBrush {
            tile: 2,
            radius: 2.0,
        };
        let changes = g.paint(&brush, &t, (8.0, 8.0)).expect("paints");
        assert!(!changes.is_empty());
        assert!(changes.iter().all(|c| c.before == 1 && c.after == 2));
        assert_eq!(g.get(8, 8), Some(2));
        assert_eq!(g.get(0, 0), Some(1), "outside the disc");
        // Painting the same tile again changes nothing.
        assert!(g.paint(&brush, &t, (8.0, 8.0)).expect("paints").is_empty());
    }

    #[test]
    fn an_undefined_tile_is_refused_and_the_void_is_allowed() {
        let t = table();
        let mut g = grid(8, 1);
        let bad = PaintBrush {
            tile: 77,
            radius: 1.0,
        };
        assert_eq!(
            g.paint(&bad, &t, (4.0, 4.0)),
            Err(PaintError::TileNotInTable(77))
        );
        let void = PaintBrush {
            tile: 0,
            radius: 1.0,
        };
        assert!(!g
            .paint(&void, &t, (4.0, 4.0))
            .expect("void paints")
            .is_empty());
    }

    #[test]
    fn a_stroke_undoes_and_redoes() {
        let t = table();
        let mut g = grid(16, 1);
        let original = g.clone();
        let mut h = TileHistory::new();
        let brush = PaintBrush {
            tile: 2,
            radius: 3.0,
        };
        let a = g.paint(&brush, &t, (6.0, 6.0)).expect("paints");
        let b = g.paint(&brush, &t, (9.0, 6.0)).expect("paints");
        let painted = g.clone();
        h.push(merge_stroke(&[a, b]));
        assert_eq!(h.undo_len(), 1);
        assert!(h.undo(&mut g).is_some());
        assert_eq!(g, original);
        assert!(h.redo(&mut g).is_some());
        assert_eq!(g, painted);
        h.push(Vec::new());
        assert_eq!(h.undo_len(), 1, "an empty stroke is not recorded");
    }

    #[test]
    fn merging_keeps_the_first_before_and_drops_round_trips() {
        let steps = vec![
            vec![
                TileChange {
                    x: 1,
                    y: 1,
                    before: 1,
                    after: 2,
                },
                TileChange {
                    x: 2,
                    y: 1,
                    before: 1,
                    after: 2,
                },
            ],
            vec![
                TileChange {
                    x: 1,
                    y: 1,
                    before: 2,
                    after: 3,
                },
                TileChange {
                    x: 2,
                    y: 1,
                    before: 2,
                    after: 1,
                },
            ],
        ];
        let merged = merge_stroke(&steps);
        assert_eq!(
            merged,
            vec![TileChange {
                x: 1,
                y: 1,
                before: 1,
                after: 3
            }]
        );
    }

    #[test]
    fn save_edits_are_the_cells_that_differ_from_the_source() {
        let t = table();
        let source = grid(8, 1);
        let mut g = source.clone();
        g.paint(
            &PaintBrush {
                tile: 2,
                radius: 1.0,
            },
            &t,
            (3.0, 3.0),
        )
        .expect("paints");
        let edits = g.edits_against(source.tiles());
        assert!(!edits.is_empty());
        assert!(edits
            .iter()
            .all(|e| matches!(e, MapEdit::Tile { tile: 2, .. })));
        assert!(source.edits_against(source.tiles()).is_empty());
    }

    #[test]
    fn the_blend_rules_mark_edge_and_near_edge_cells() {
        let t = table();
        // A 8x1-wide strip painted: columns 0..4 tile 1, columns 4..8 tile 2.
        let mut tiles = Vec::new();
        for _y in 0..8 {
            for x in 0..8 {
                tiles.push(if x < 4 { 1 } else { 2 });
            }
        }
        let g = TileGrid::new(8, tiles).expect("size");
        let col = |x: u16| look(&g, &t, x, 4).expect("inside");
        assert!(col(3).is_edge && col(3).rendered == 9, "{:?}", col(3));
        assert!(col(4).is_edge && col(4).rendered == 10);
        assert!(col(2).is_near_edge && col(2).rendered == 9);
        assert!(!col(0).is_edge && !col(0).is_near_edge && col(0).rendered == 1);
        assert!(look(&g, &t, 9, 9).is_none());
    }

    #[test]
    fn a_tile_with_the_same_base_is_not_an_edge() {
        let t = table();
        // Tile 3 has base 1: next to tile 1 it is no edge.
        let g =
            TileGrid::new(4, vec![1, 3, 1, 3, 1, 3, 1, 3, 1, 3, 1, 3, 1, 3, 1, 3]).expect("size");
        assert!(!look(&g, &t, 1, 1).expect("inside").is_edge);
    }

    #[test]
    fn the_dirty_rect_grows_by_two_and_clips() {
        let c = [TileChange {
            x: 1,
            y: 5,
            before: 0,
            after: 1,
        }];
        assert_eq!(dirty_rect(&c, 16), Some((0, 3, 3, 7)));
        let edge = [TileChange {
            x: 15,
            y: 15,
            before: 0,
            after: 1,
        }];
        assert_eq!(dirty_rect(&edge, 16), Some((13, 13, 15, 15)));
        assert_eq!(dirty_rect(&[], 16), None);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Watching the map's tile layer between frames.
//!
//! The terrain editor reports a tile stroke as one flag ("rebuild the scene"), which is not
//! enough to keep a paint visible quickly: the shell needs to know *which* cells changed, because
//! the ground's appearance is a per-cell mix of ground types (`sf_render::terrain_blend`) and the
//! cells around a stroke change with it (the edge/near-edge rule, `docs/spec/MAP-01.md`
//! MAP-01-T3). This watch keeps the layer of the previous frame and hands back the cells that
//! differ, plus whether the change also alters the ground's *shape* — a cell that leaves or
//! enters tile 0 changes the terrain mesh's index list (a tile-0 quad is not drawn), which no cell
//! texture can show and which therefore needs the index list re-made.
//!
//! [`GroundWatch`] turns those cells into the packed texels the renderer's two data textures
//! take (`sf_render::GpuRenderer::update_terrain_cells`), so a stroke shows in the next frame
//! instead of after the editor's 6-9 s scene rebuild.

use sf_render::terrain_blend::{CellPaint, TerrainSurface};

/// What one frame's tile edits changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TileChanges {
    /// The cells whose tile id changed, row-major order of the map.
    pub cells: Vec<(u16, u16)>,
    /// Whether a cell left or entered tile 0 (the void), so a ground quad appears or disappears.
    pub quads: bool,
}

impl TileChanges {
    /// How many cells changed.
    pub fn count(&self) -> usize {
        self.cells.len()
    }

    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}

/// The previous frame's tile layer, and the side it belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TileWatch {
    side: u16,
    tiles: Vec<u8>,
}

impl TileWatch {
    /// Watch `tiles` (a `side × side` layer) from now on.
    pub fn new(side: u16, tiles: &[u8]) -> Self {
        let expected = usize::from(side).saturating_mul(usize::from(side));
        let tiles = if tiles.len() == expected {
            tiles.to_vec()
        } else {
            Vec::new()
        };
        Self { side, tiles }
    }

    /// Start over from a layer (a map was opened).
    pub fn reset(&mut self, side: u16, tiles: &[u8]) {
        *self = Self::new(side, tiles);
    }

    /// The cells that changed since the last call; `None` when nothing did (or when `tiles` is
    /// not a layer of this watch's side, which restarts the watch).
    pub fn changed(&mut self, tiles: &[u8]) -> Option<TileChanges> {
        let expected = usize::from(self.side).saturating_mul(usize::from(self.side));
        if tiles.len() != expected || self.tiles.len() != expected {
            self.tiles = tiles.to_vec();
            return None;
        }
        let mut changes = TileChanges::default();
        for (at, (old, new)) in self.tiles.iter().zip(tiles.iter()).enumerate() {
            if old == new {
                continue;
            }
            let (x, y) = match self.side {
                0 => (0, 0),
                side => {
                    let across = usize::from(side);
                    // A 512-cell map has cells far past `u16::MAX` in row-major order: the index
                    // is a position in the layer, not a cell, and must not be narrowed.
                    let x = u16::try_from(at % across).unwrap_or_default();
                    let y = u16::try_from(at / across).unwrap_or_default();
                    (x, y)
                }
            };
            if *old == 0 || *new == 0 {
                changes.quads = true;
            }
            changes.cells.push((x, y));
        }
        self.tiles.copy_from_slice(tiles);
        if changes.is_empty() {
            None
        } else {
            Some(changes)
        }
    }
}

/// The built ground's tile id → texel table: for every tile id the map's *filled* layer holds at
/// build time, the packed `(layers, weights)` bytes the renderer's per-cell data textures take.
/// Every cell of one tile id carries the same bytes (the mix is a function of the tile id,
/// MAP-01-T2, plus the edge tile's under ground in the fourth channel), so one entry shows any
/// cell of that tile.
///
/// The layer to pass is the one the scene was built from — the tile layer with its void cells
/// filled ([`crate::terrain::scene::fill_empty_tiles`]'s rule): a void cell within six cells of
/// the coast draws its neighbour's ground texels, which is why a stroke at a coast has to write
/// them too (see [`GroundWatch::patch`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroundTable {
    entries: Vec<Option<([u8; 4], [u8; 4])>>,
}

impl GroundTable {
    /// Read the table off a built ground (`side * side` layer and weight texels).
    pub fn from_surface(filled: &[u8], surface: &TerrainSurface) -> Self {
        let mut entries = vec![None; 256];
        if filled.len() != surface.cell_layers.len() || filled.len() != surface.cell_weights.len() {
            return Self::default();
        }
        for (at, tile) in filled.iter().enumerate() {
            let (Some(layers), Some(weights)) =
                (surface.cell_layers.get(at), surface.cell_weights.get(at))
            else {
                continue;
            };
            if let Some(slot) = entries.get_mut(usize::from(*tile)) {
                if slot.is_none() {
                    *slot = Some((*layers, *weights));
                }
            }
        }
        Self { entries }
    }

    /// A cell of `tile` as the two data textures take it; `None` for a ground the built layers do
    /// not hold — the scene carries no layer for it, so the ground must be built again.
    pub fn cell(&self, tile: u8) -> Option<([u8; 4], [u8; 4])> {
        self.entries.get(usize::from(tile)).copied().flatten()
    }

    /// The table the scene built for the map's whole tile table
    /// ([`crate::terrain::scene::TileTexels`]): every tile id the map's table names, whether or
    /// not a cell of the map uses it.
    pub fn from_tile_texels(texels: &crate::terrain::scene::TileTexels) -> Self {
        Self {
            entries: (0..=255u8).map(|tile| texels.cell(tile)).collect(),
        }
    }
}

/// What a tile stroke asks of the built ground.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GroundPatch {
    /// No tile cell changed: the rebuild was asked for something else.
    #[default]
    Unchanged,
    /// Write these cells into the ground's data textures (`quads`: also re-make its index list,
    /// a cell left or entered the void).
    Cells { paints: Vec<CellPaint>, quads: bool },
    /// The built ground cannot show the stroke (it holds no layer for a painted ground, or the
    /// tile layer is not the size it was built for): the scene is built again.
    Rebuild,
}

/// A built ground and the tile layer it was built from: what a later tile stroke must write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroundWatch {
    watch: TileWatch,
    table: GroundTable,
    /// Whether a ground was built for the watched layer (a fresh watch has no baseline).
    watching: bool,
}

impl GroundWatch {
    /// Start watching a freshly built ground: `tiles` is the layer the surface was made from
    /// (`None` for a scene without a ground, e.g. the tiled view).
    pub fn reset(&mut self, side: u16, tiles: &[u8], surface: Option<&TerrainSurface>) {
        self.watch.reset(side, tiles);
        self.table = match surface {
            Some(surface) if surface.side == usize::from(side) => {
                // The scene fills the void cells of its layer before it mixes (`surface_terrain`,
                // MAP-01-T2): a coastal void cell draws its neighbour's ground, so the table is
                // read against the same filled layer the build used.
                let filled = crate::terrain::scene::fill_empty_tiles(tiles, usize::from(side));
                GroundTable::from_surface(&filled, surface)
            }
            _ => GroundTable::default(),
        };
        self.watching = surface.is_some();
    }

    /// Hand the built ground's own tile → texels table (the scene's,
    /// [`crate::terrain::scene::TileTexels`]: every tile id the map's table names). Without it the
    /// table is read off the surface's cells, which holds only the grounds the map used; with it
    /// a stroke may paint a ground the map lacked at build without a scene rebuild. The shell
    /// calls this right after [`Self::reset`].
    pub fn set_tile_texels(&mut self, texels: &crate::terrain::scene::TileTexels) {
        self.table = GroundTable::from_tile_texels(texels);
    }

    /// The tile ids of the layer `tiles` that the built table holds no texels for (the void is no
    /// ground): the stroke painted a ground the layers do not hold yet, and
    /// [`GroundWatch::patch`] would ask for a rebuild. Empty without a built ground. Ascending.
    pub fn missing_tiles(&self, tiles: &[u8]) -> Vec<u8> {
        if !self.watching {
            return Vec::new();
        }
        let mut present = [false; 256];
        for t in tiles {
            if let Some(slot) = present.get_mut(usize::from(*t)) {
                *slot = true;
            }
        }
        (1..=255u8)
            .filter(|t| present.get(usize::from(*t)).copied().unwrap_or(false))
            .filter(|t| self.table.cell(*t).is_none())
            .collect()
    }

    /// The cells a stroke changed since the last call, as data-texture writes.    ///
    /// The set is the changed cells plus the **void cells beside them**. A cell the stroke turned
    /// into the void stops drawing its own quad, and a void cell beside ground draws the ground of
    /// its nearest neighbour — the fill rule ([`crate::terrain::scene::fill_empty_tiles`], six
    /// passes, left/right/up/down), whose first pass reads the layer itself. A rebuild grows that
    /// fill into the whole band around a new coast; the cells whose texel a player can see are the
    /// stroke's own and the void cells a side away, because the shader blends a cell only with the
    /// four cells whose centres surround the point (`texel_weights`), so that is exactly the set
    /// written here. A void cell no ground reaches takes nothing, and when the built ground holds
    /// no texel for a tile the new fill names, the scene is built again.
    pub fn patch(&mut self, side: u16, tiles: &[u8]) -> GroundPatch {
        if !self.watching {
            return GroundPatch::Rebuild;
        }
        let Some(changes) = self.watch.changed(tiles) else {
            return GroundPatch::Unchanged;
        };
        let across = usize::from(side);
        let mut seen = std::collections::BTreeSet::new();
        let mut paints = Vec::with_capacity(changes.count().saturating_mul(3));
        let mut rebuild = false;
        // One cell's data texels: its own ground, or the ground a void cell is filled with.
        let mut write = |x: u16, y: u16, paints: &mut Vec<CellPaint>, rebuild: &mut bool| {
            if !seen.insert((y, x)) {
                return;
            }
            let Some(raw) = tiles.get(usize::from(y) * across + usize::from(x)).copied() else {
                return;
            };
            // A cell the layer calls void draws what the fill hands it: the first textured
            // 4-neighbour (the fill's first pass), or nothing when none has ground.
            let tile = if raw == 0 {
                crate::terrain::scene::first_ground_neighbour(
                    tiles,
                    across,
                    usize::from(x),
                    usize::from(y),
                )
            } else {
                raw
            };
            // A void cell no ground reaches draws nothing: no quad shows it and no ground cell
            // blends with it, so it needs no write.
            if tile == 0 {
                return;
            }
            match self.table.cell(tile) {
                Some((layers, weights)) => paints.push(CellPaint::new(x, y, layers, weights)),
                None => *rebuild = true,
            }
        };
        for &(x, y) in &changes.cells {
            write(x, y, &mut paints, &mut rebuild);
            // The void beside a changed cell shows that cell's ground in the half cell up to
            // their shared border, so its texel is written with the stroke's fill.
            for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                let (Ok(nx), Ok(ny)) = (
                    u16::try_from(i32::from(x) + dx),
                    u16::try_from(i32::from(y) + dy),
                ) else {
                    continue;
                };
                if nx >= side || ny >= side {
                    continue;
                }
                if tiles
                    .get(usize::from(ny) * across + usize::from(nx))
                    .copied()
                    == Some(0)
                {
                    write(nx, ny, &mut paints, &mut rebuild);
                }
            }
        }
        if rebuild {
            return GroundPatch::Rebuild;
        }
        if paints.is_empty() && !changes.quads {
            return GroundPatch::Unchanged;
        }
        GroundPatch::Cells {
            paints,
            quads: changes.quads,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_layer_is_the_baseline_and_edits_are_reported_once() {
        let mut watch = TileWatch::new(2, &[1, 1, 1, 1]);
        assert_eq!(
            watch.changed(&[1, 2, 1, 1]),
            Some(TileChanges {
                cells: vec![(1, 0)],
                quads: false,
            })
        );
        assert_eq!(
            watch.changed(&[1, 2, 1, 1]),
            None,
            "a still layer is not a change"
        );
    }

    #[test]
    fn a_cell_that_enters_or_leaves_the_void_changes_the_grounds_shape() {
        let mut watch = TileWatch::new(2, &[0, 1, 1, 1]);
        let grew = watch.changed(&[3, 1, 1, 1]);
        assert_eq!(
            grew,
            Some(TileChanges {
                cells: vec![(0, 0)],
                quads: true,
            })
        );
        let shrank = watch.changed(&[0, 1, 1, 1]);
        assert_eq!(shrank.map(|c| c.quads), Some(true));
        assert_eq!(watch.changed(&[0, 2, 1, 1]).map(|c| c.quads), Some(false));
    }

    #[test]
    fn a_stroke_reports_every_cell_it_touched() {
        let mut watch = TileWatch::new(3, &[0; 9]);
        let mut tiles = [0u8; 9];
        for cell in [1u8, 2, 4, 5] {
            if let Some(slot) = tiles.get_mut(usize::from(cell)) {
                *slot = 7;
            }
        }
        let changes = watch.changed(&tiles);
        match changes {
            Some(changes) => {
                assert_eq!(changes.count(), 4);
                assert!(changes.cells.contains(&(1, 0)));
                assert!(changes.cells.contains(&(1, 1)));
                assert!(changes.quads, "every one of them left the void");
            }
            None => assert!(changes.is_none(), "four cells changed"),
        }
    }

    #[test]
    fn a_layer_of_another_size_restarts_the_watch() {
        let mut watch = TileWatch::new(2, &[1, 1, 1, 1]);
        assert_eq!(watch.changed(&[1, 1, 1]), None, "not a 2x2 layer");
        // The watch took the odd layer; the next proper one differs from it and is reported.
        let _ = watch.changed(&[1, 1, 1, 1]);
    }

    /// A built 2x2 ground whose cell texels are `cells` (row-major).
    fn surface(side: usize, cells: Vec<([u8; 4], [u8; 4])>) -> TerrainSurface {
        let (cell_layers, cell_weights) = cells.into_iter().unzip();
        TerrainSurface {
            side,
            layers: Vec::new().into(),
            detail_layers: Vec::new().into(),
            normal_layers: Vec::new().into(),
            detail_is_base: Vec::new(),
            mirrored: Vec::new(),
            d_variant_from: 0,
            cell_layers,
            cell_weights,
            repeat_cells: 4.0,
            base_repeats: 4.0,
            mesh: 0,
            lightmap: None,
            heights: Vec::new(),
            contact: Vec::new(),
            overlay: Default::default(),
        }
    }

    #[test]
    fn a_stroke_is_written_from_the_texels_the_built_ground_holds() {
        // Tile 1 draws ground [1], tile 2 ground [2] (the built scene has both).
        let tiles = [1u8, 2, 1, 1];
        let ground = surface(
            2,
            vec![
                ([1, 0, 0, 0], [255, 0, 0, 0]),
                ([2, 0, 0, 0], [255, 0, 0, 0]),
                ([1, 0, 0, 0], [255, 0, 0, 0]),
                ([1, 0, 0, 0], [255, 0, 0, 0]),
            ],
        );
        let mut watch = GroundWatch::default();
        watch.reset(2, &tiles, Some(&ground));
        assert_eq!(watch.patch(2, &tiles), GroundPatch::Unchanged);
        // Cell (0, 0) is painted with tile 2, which the built ground holds.
        assert_eq!(
            watch.patch(2, &[2, 2, 1, 1]),
            GroundPatch::Cells {
                paints: vec![CellPaint::new(0, 0, [2, 0, 0, 0], [255, 0, 0, 0])],
                quads: false,
            }
        );
        // Tile 3 was not in the map at build time: the scene has no layer for it.
        assert_eq!(watch.patch(2, &[3, 2, 1, 1]), GroundPatch::Rebuild);
    }

    #[test]
    fn a_cell_that_enters_the_void_is_filled_from_its_neighbour() {
        let tiles = [4u8, 1, 1, 1];
        let ground = surface(
            2,
            vec![
                ([1, 0, 0, 0], [255, 0, 0, 0]),
                ([1, 0, 0, 0], [255, 0, 0, 0]),
                ([1, 0, 0, 0], [255, 0, 0, 0]),
                ([1, 0, 0, 0], [255, 0, 0, 0]),
            ],
        );
        let mut watch = GroundWatch::default();
        watch.reset(2, &tiles, Some(&ground));
        assert_eq!(
            watch.patch(2, &[0, 1, 1, 1]),
            GroundPatch::Cells {
                paints: vec![CellPaint::new(0, 0, [1, 0, 0, 0], [255, 0, 0, 0])],
                quads: true,
            },
            "the void cell draws its neighbour's ground in the half cell up to the border"
        );
    }

    /// A ground layer's cell texels under a made-up rule (`tile -> its own layer`), the shape the
    /// scene's mix has: every filled cell of one tile carries the same bytes.
    fn texels_of(tile: u8) -> ([u8; 4], [u8; 4]) {
        if tile == 0 {
            ([9, 0, 0, 0], [255, 0, 0, 0])
        } else {
            ([tile, 0, 0, 0], [255, 0, 0, 0])
        }
    }

    /// The surface a build of `filled` gives: one cell of texels per cell.
    fn surface_of(filled: &[u8], side: usize) -> TerrainSurface {
        surface(side, filled.iter().map(|t| texels_of(*t)).collect())
    }

    /// Whether a cell's texels reach the picture: it draws a quad (a nonzero tile), or a cell it
    /// shares a side with does — the renderer blends a cell with its four side-neighbours.
    fn is_visible(tiles: &[u8], side: usize, x: usize, y: usize) -> bool {
        let drawn = |x: usize, y: usize| tiles.get(y * side + x).copied().unwrap_or(0) != 0;
        drawn(x, y)
            || (x > 0 && drawn(x - 1, y))
            || (x + 1 < side && drawn(x + 1, y))
            || (y > 0 && drawn(x, y - 1))
            || (y + 1 < side && drawn(x, y + 1))
    }

    /// A coast: the left half of an 8x8 map is ground, the right half the void. The fill still
    /// gives the first six void columns their neighbour's ground (that is what the build writes
    /// there); the stroke paints ground over the first two void cells of rows 3 and 4.
    #[test]
    fn a_stroke_at_a_void_coast_writes_the_ring_a_rebuild_would_show() {
        let side = 8usize;
        let coast = |x: usize| if x < 4 { 1u8 } else { 0u8 };
        let tiles: Vec<u8> = (0..side * side).map(|i| coast(i % side)).collect();
        let filled = crate::terrain::scene::fill_empty_tiles(&tiles, side);
        let ground = surface_of(&filled, side);
        let mut watch = GroundWatch::default();
        watch.reset(side as u16, &tiles, Some(&ground));
        // The scene's table holds every tile id of the map's tile table (item 2), so the painted
        // ground, which the map did not use at build, is there too.
        watch.table = GroundTable {
            entries: (0..=255u8).map(|t| Some(texels_of(t))).collect(),
        };
        let mut painted = tiles.clone();
        for &(x, y) in &[(4u16, 3u16), (4, 4), (5, 3), (5, 4)] {
            let at = usize::from(y) * side + usize::from(x);
            painted[at] = 2;
        }
        let patch = watch.patch(side as u16, &painted);
        let GroundPatch::Cells { paints, quads } = patch else {
            panic!("a coast stroke is written, not rebuilt: {patch:?}");
        };
        assert!(quads, "six cells left the void");
        let written: std::collections::BTreeMap<(u16, u16), ([u8; 4], [u8; 4])> = paints
            .iter()
            .map(|p| ((p.x, p.y), (p.layers, p.weights)))
            .collect();
        assert_eq!(written.len(), paints.len(), "one paint per cell");

        // 1. Everything a rebuild would change *and* the picture can show is written, with the
        //    rebuild's own texels.
        let after = crate::terrain::scene::fill_empty_tiles(&painted, side);
        for y in 0..side {
            for x in 0..side {
                let at = y * side + x;
                if !is_visible(&painted, side, x, y) {
                    continue;
                }
                let after_texels = texels_of(after[at]);
                if texels_of(filled[at]) == after_texels {
                    continue;
                }
                assert_eq!(
                    written.get(&(x as u16, y as u16)),
                    Some(&after_texels),
                    "cell ({x}, {y}) shows different texels after a rebuild ({} -> {}) but the \
                     stroke did not write it",
                    filled[at],
                    after[at]
                );
            }
        }

        // 2. Nothing wider is written: a cell the stroke changed, or a void cell beside one - the
        //    stroke's four cells and the six void cells beside them.
        let changed: std::collections::BTreeSet<(u16, u16)> = (3..=4u16)
            .flat_map(|y| (4..=5u16).map(move |x| (x, y)))
            .collect();
        let mut expected = changed.clone();
        for &(x, y) in &changed {
            for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                let (Ok(nx), Ok(ny)) = (
                    u16::try_from(i32::from(x) + dx),
                    u16::try_from(i32::from(y) + dy),
                ) else {
                    continue;
                };
                if nx >= side as u16 || ny >= side as u16 {
                    continue;
                }
                if painted[usize::from(ny) * side + usize::from(nx)] == 0 {
                    expected.insert((nx, ny));
                }
            }
        }
        assert_eq!(
            written
                .keys()
                .copied()
                .collect::<std::collections::BTreeSet<_>>(),
            expected,
            "the painted cells and the void cells beside them"
        );
        // 3. Each written cell carries the ground the rebuild draws there.
        for (&(x, y), texels) in &written {
            let at = usize::from(y) * side + usize::from(x);
            assert_eq!(
                *texels,
                texels_of(after[at]),
                "({x}, {y}) carries the rebuild's ground (tile {})",
                after[at]
            );
        }
    }

    #[test]
    fn a_scene_without_a_ground_is_built_again() {
        let mut watch = GroundWatch::default();
        watch.reset(2, &[1, 1, 1, 1], None);
        assert_eq!(watch.patch(2, &[2, 1, 1, 1]), GroundPatch::Rebuild);
    }

    /// A ground the map did not use at build: the scene registers every ground of the map's tile
    /// table, and hands the stroke its own table, so the painted ground shows at once.
    #[test]
    fn a_ground_the_map_lacked_at_build_is_still_painted_live() {
        let tiles = [1u8, 1, 1, 1];
        let ground = surface(
            2,
            vec![
                ([1, 0, 0, 0], [255, 0, 0, 0]),
                ([1, 0, 0, 0], [255, 0, 0, 0]),
                ([1, 0, 0, 0], [255, 0, 0, 0]),
                ([1, 0, 0, 0], [255, 0, 0, 0]),
            ],
        );
        // The scene's table holds tile 7's layer (the third ground layer), which no cell uses.
        let mut entries: Vec<Option<([u8; 4], [u8; 4])>> = vec![None; 256];
        entries[1] = Some(([1, 0, 0, 0], [255, 0, 0, 0]));
        entries[7] = Some(([7, 0, 0, 0], [255, 0, 0, 0]));
        let table = crate::terrain::scene::TileTexels::for_test(entries);
        let mut watch = GroundWatch::default();
        watch.reset(2, &tiles, Some(&ground));
        watch.set_tile_texels(&table);
        assert_eq!(
            watch.patch(2, &[7, 1, 1, 1]),
            GroundPatch::Cells {
                paints: vec![CellPaint::new(0, 0, [7, 0, 0, 0], [255, 0, 0, 0])],
                quads: false,
            },
            "the built layers already hold tile 7's picture"
        );
    }

    /// A large map's stroke reaches the watch: cells past `65536` of the layer (row 128 of a
    /// 512-cell map, where the owner painted on Greyfell) were dropped by a narrowed index.
    #[test]
    fn a_cell_far_along_a_large_layer_is_reported() {
        let side = 512usize;
        let mut tiles = vec![7u8; side * side];
        let mut watch = TileWatch::new(side as u16, &tiles);
        // (250, 250) is layer position 128250, nearly twice `u16::MAX`.
        let at = 250 * side + 250;
        tiles[at] = 20;
        let changes = watch.changed(&tiles).expect("one cell changed");
        assert_eq!(changes.cells, vec![(250, 250)]);
        assert!(!changes.quads);
    }
}

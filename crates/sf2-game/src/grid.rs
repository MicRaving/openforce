// SPDX-License-Identifier: GPL-3.0-or-later
//! The static walk grids derived at load (`SF2-WORLD-BLOCK`, `SF2-WORLD-NODES`, `SF2-WORLD-FLY`).
//!
//! * [`BlockGrid`] - one bit per map cell, blocked or not. The rule is the engine's recompute loop,
//!   `src: 0x00805480 [decomp]`: a cell is blocked iff its flag byte has bit 1 (deep water) or bit 2
//!   (hand block) set, **or** the palette flag of its material slot is non-zero. Shallow water (flag
//!   bit 0 alone) does not block. Measured on the 112 maps: 106 exact, the other six differ on 774 of
//!   24.2 M cells (`target/sf2-effort/sf2path/REPORT.md`).
//! * [`NodeGrid`] - the path machine's map, at twice the resolution: one cell is 2x2 nodes, each
//!   node blocked (0), next to a blocked node (1) or free (3). `src: 0x00A83470 [decomp]` writes the
//!   four nodes of a cell from its bit, `src: 0x00A829A0 [decomp]` demotes a free node that has a
//!   blocked neighbour among its eight (`src: 0x00A827D0 [decomp]`).
//! * [`flying_height`] - the flying-height field, recomputed from the terrain, `src: 0x00802530
//!   [decomp]`.

use sf2_map::{Terrain, WorldRecord};

/// A blocked node.
pub const NODE_BLOCKED: u8 = 0;
/// A free node with a blocked node among its eight neighbours.
pub const NODE_NEAR_BLOCKED: u8 = 1;
/// A free node with no blocked neighbour.
pub const NODE_FREE: u8 = 3;

/// The flag-byte bits that block on their own (`src: 0x00805480`): deep water and the hand block.
/// The map crate owns the rule ([`sf2_map::FLAG_STATIC_BLOCK`]); this is the same mask.
pub const FLAG_BLOCK_MASK: u8 = sf2_map::FLAG_STATIC_BLOCK;

/// The window half-width of the flying-height rule, in cells (`src: 0x00802530`).
pub const FLY_RADIUS: u32 = 10;

/// The distance falloff of the flying-height rule: `w = 1.25 - FLY_FALLOFF * distance`, the engine's
/// `0.20408162 * 0.5` (`src: 0x00802530`).
pub const FLY_FALLOFF: f32 = 0.204_081_62 * 0.5;

/// The static blocking bit of every cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockGrid {
    width: u32,
    height: u32,
    blocked: Vec<bool>,
}

impl BlockGrid {
    /// Derive the grid from the material indices, the flag bytes and the palette flags.
    ///
    /// `palette_flag(material)` is the flag word beside the material's slot path; an index with no
    /// slot counts as 0.
    pub fn derive(
        width: u32,
        height: u32,
        material_at: impl Fn(u32, u32) -> u8,
        flag_at: impl Fn(u32, u32) -> u8,
        palette_flag: impl Fn(u8) -> u32,
    ) -> Self {
        let mut blocked = Vec::with_capacity((width as usize).saturating_mul(height as usize));
        for y in 0..height {
            for x in 0..width {
                let flags = flag_at(x, y);
                blocked.push(flags & FLAG_BLOCK_MASK != 0 || palette_flag(material_at(x, y)) != 0);
            }
        }
        Self {
            width,
            height,
            blocked,
        }
    }

    /// Derive the grid from a parsed world record through the map crate's rule
    /// ([`WorldRecord::blocks_walking`]: flag bits 1 and 2, or the material slot's flag); `None`
    /// when the record has no material or flag map of the world's size. A material index past
    /// the slot list has no flag and counts as 0, as [`Self::derive`] counts it.
    #[must_use]
    pub fn from_record(record: &WorldRecord<'_>) -> Option<Self> {
        let materials = record.materials()?;
        let flags = record.flags()?;
        let (width, height) = (materials.width(), materials.height());
        if flags.width() != width || flags.height() != height {
            return None;
        }
        let mut blocked = Vec::with_capacity((width as usize).saturating_mul(height as usize));
        for y in 0..height {
            for x in 0..width {
                blocked.push(
                    record
                        .blocks_walking(x, y)
                        .unwrap_or_else(|| flags.static_block(x, y).unwrap_or(false)),
                );
            }
        }
        Some(Self {
            width,
            height,
            blocked,
        })
    }

    /// A grid from explicit bits, row by row (for tests and for editing the grid at run time).
    #[must_use]
    pub fn from_bits(width: u32, height: u32, bits: Vec<bool>) -> Option<Self> {
        let want = (width as usize).checked_mul(height as usize)?;
        (bits.len() == want).then_some(Self {
            width,
            height,
            blocked: bits,
        })
    }

    /// Cells per row.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Rows.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    fn index(&self, x: u32, y: u32) -> Option<usize> {
        if x >= self.width || y >= self.height {
            return None;
        }
        (y as usize)
            .checked_mul(self.width as usize)?
            .checked_add(x as usize)
    }

    /// Whether a cell is blocked; `None` outside the grid.
    #[must_use]
    pub fn is_blocked(&self, x: u32, y: u32) -> Option<bool> {
        self.blocked.get(self.index(x, y)?).copied()
    }

    /// How many cells are blocked.
    #[must_use]
    pub fn blocked_count(&self) -> usize {
        self.blocked.iter().filter(|bit| **bit).count()
    }

    /// The bits row by row, `x` fastest.
    #[must_use]
    pub fn bits(&self) -> &[bool] {
        &self.blocked
    }

    /// Compare against the world's stored 1-bit grid: `(agreeing cells, cells)`. The stored grid
    /// is one bit per cell, rows padded to 32 bits ([`sf2_map::Grid`]).
    #[must_use]
    pub fn agreement(&self, stored: &sf2_map::Grid<'_>) -> (usize, usize) {
        let mut same = 0usize;
        let mut total = 0usize;
        for y in 0..self.height {
            for x in 0..self.width {
                total += 1;
                let mine = self.is_blocked(x, y);
                let theirs = stored.sample(x, y).map(|bit| bit != 0);
                if mine.is_some() && mine == theirs {
                    same += 1;
                }
            }
        }
        (same, total)
    }
}

/// The path machine's walk map: twice the cell resolution, one state byte per node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeGrid {
    width: u32,
    height: u32,
    states: Vec<u8>,
}

impl NodeGrid {
    /// Build the node grid from the blocking grid: the four nodes of a free cell are
    /// [`NODE_FREE`], of a blocked cell [`NODE_BLOCKED`]; then a free node with a blocked node
    /// among its eight neighbours becomes [`NODE_NEAR_BLOCKED`].
    #[must_use]
    pub fn build(blocks: &BlockGrid) -> Self {
        let width = blocks.width().saturating_mul(2);
        let height = blocks.height().saturating_mul(2);
        let mut states = vec![NODE_FREE; (width as usize).saturating_mul(height as usize)];
        let mut grid = Self {
            width,
            height,
            states: Vec::new(),
        };
        for ny in 0..height {
            for nx in 0..width {
                let blocked = blocks.is_blocked(nx / 2, ny / 2).unwrap_or(true);
                if blocked {
                    if let Some(at) = grid.index(nx, ny) {
                        if let Some(slot) = states.get_mut(at) {
                            *slot = NODE_BLOCKED;
                        }
                    }
                }
            }
        }
        grid.states = states;
        // The demotion reads only blocked nodes and writes only free ones, so scan order is free.
        let mut demote = Vec::new();
        for ny in 0..height {
            for nx in 0..width {
                if grid.state(nx, ny) == Some(NODE_FREE) && grid.touches_blocked(nx, ny) {
                    if let Some(at) = grid.index(nx, ny) {
                        demote.push(at);
                    }
                }
            }
        }
        for at in demote {
            if let Some(slot) = grid.states.get_mut(at) {
                *slot = NODE_NEAR_BLOCKED;
            }
        }
        grid
    }

    /// Nodes per row (twice the map's width).
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Rows (twice the map's height).
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    fn index(&self, x: u32, y: u32) -> Option<usize> {
        if x >= self.width || y >= self.height {
            return None;
        }
        (y as usize)
            .checked_mul(self.width as usize)?
            .checked_add(x as usize)
    }

    /// The state of a node; `None` outside the grid.
    #[must_use]
    pub fn state(&self, x: u32, y: u32) -> Option<u8> {
        self.states.get(self.index(x, y)?).copied()
    }

    /// The node states row by row, `x` fastest.
    #[must_use]
    pub fn states(&self) -> &[u8] {
        &self.states
    }

    /// Whether any of the eight neighbours of a node is blocked (nodes outside the grid are
    /// ignored, as in `0x00A827D0`).
    #[must_use]
    pub fn touches_blocked(&self, x: u32, y: u32) -> bool {
        for dy in -1i64..=1 {
            for dx in -1i64..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (Ok(nx), Ok(ny)) = (
                    u32::try_from(i64::from(x) + dx),
                    u32::try_from(i64::from(y) + dy),
                ) else {
                    continue;
                };
                if self.state(nx, ny) == Some(NODE_BLOCKED) {
                    return true;
                }
            }
        }
        false
    }

    /// Whether a unit may stand on a node: its state is at least `min_state`
    /// ([`NODE_NEAR_BLOCKED`] admits everything but blocked nodes; the clearance a unit of a given
    /// size needs is **open**, `SF2-WORLD-NODES`).
    #[must_use]
    pub fn walkable(&self, x: u32, y: u32, min_state: u8) -> bool {
        self.state(x, y)
            .is_some_and(|state| state != NODE_BLOCKED && state >= min_state)
    }
}

/// The flying height at a cell: the ground height there, raised by the highest ground inside a
/// window of [`FLY_RADIUS`] cells, weighted by `w = clamp(1.25 - 0.102 x chebyshev distance, 0, 1)`
/// (`src: 0x00802530 [decomp]`):
///
/// ```text
/// result = base + max(0, max over the window of w * (height - base))
/// ```
///
/// The window is clamped to the grid. The stored second terrain object matches this on only 42 % of
/// sampled cells and is not used (`SF2-WORLD-FLY`).
#[must_use]
pub fn flying_height(terrain: &Terrain<'_>, x: u32, y: u32) -> Option<f32> {
    // A cell outside the grid has no height (the map crate's position query wraps at the border).
    terrain.sample(x, y)?;
    let [per_x, per_z] = terrain.grid_per_world();
    // The map crate's rule takes a world position; the cell's own corner, nudged up by the
    // rounding the two scalings can lose, lands in the same cell and on its sample.
    let mut wx = x as f32 / per_x;
    let mut wz = y as f32 / per_z;
    while ((wx * per_x).trunc() as i64) < i64::from(x) {
        wx = next_up(wx);
    }
    while ((wz * per_z).trunc() as i64) < i64::from(y) {
        wz = next_up(wz);
    }
    terrain.flying_height(wx, wz)
}

fn next_up(value: f32) -> f32 {
    f32::from_bits(value.to_bits() + 1)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use sf2_map::TerrainLevels;

    fn terrain_bytes(width: u32, height: u32, spike: Option<(u32, u32, f32)>) -> Vec<u8> {
        let levels = TerrainLevels::new(width, height).unwrap();
        let mut out = Vec::new();
        for index in 0..levels.samples() {
            let mut value = 0.0f32;
            if let Some((sx, sy, h)) = spike {
                if index == (sy * width + sx) as usize {
                    value = h;
                }
            }
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    #[test]
    fn a_cell_is_blocked_by_deep_water_hand_block_or_the_palette() {
        let flags = [0u8, 1, 2, 4, 8, 0];
        let materials = [0u8, 0, 0, 0, 0, 1];
        let grid = BlockGrid::derive(
            6,
            1,
            |x, _| materials.get(x as usize).copied().unwrap_or(0),
            |x, _| flags.get(x as usize).copied().unwrap_or(0),
            |material| u32::from(material == 1),
        );
        let bits: Vec<bool> = (0..6).map(|x| grid.is_blocked(x, 0).unwrap()).collect();
        // free, shallow water (bit 0), deep (bit 1), hand block (bit 2), flag 8, palette-blocked
        assert_eq!(bits, vec![false, false, true, true, false, true]);
        assert_eq!(grid.is_blocked(6, 0), None);
        assert_eq!(grid.blocked_count(), 3);
    }

    #[test]
    fn the_node_grid_doubles_the_map_and_marks_the_ring_around_a_block() {
        // 5x5 cells, the centre cell blocked.
        let mut bits = vec![false; 25];
        if let Some(bit) = bits.get_mut(12) {
            *bit = true;
        }
        let blocks = BlockGrid::from_bits(5, 5, bits).unwrap();
        let nodes = NodeGrid::build(&blocks);
        assert_eq!((nodes.width(), nodes.height()), (10, 10));
        // The centre cell's four nodes are (4,4) (5,4) (4,5) (5,5).
        for (x, y) in [(4, 4), (5, 4), (4, 5), (5, 5)] {
            assert_eq!(nodes.state(x, y), Some(NODE_BLOCKED));
        }
        // The ring around them is next-to-blocked, two nodes away is free.
        for (x, y) in [(3, 3), (6, 6), (3, 5), (5, 3), (6, 4)] {
            assert_eq!(nodes.state(x, y), Some(NODE_NEAR_BLOCKED), "{x},{y}");
        }
        assert_eq!(nodes.state(2, 2), Some(NODE_FREE));
        assert_eq!(nodes.state(0, 9), Some(NODE_FREE));
        assert_eq!(nodes.state(10, 0), None);
        assert!(!nodes.walkable(4, 4, 0));
        assert!(nodes.walkable(3, 3, NODE_NEAR_BLOCKED));
        assert!(!nodes.walkable(3, 3, NODE_FREE));
    }

    #[test]
    fn flying_height_rises_over_a_spike_with_the_engines_falloff() {
        let bytes = terrain_bytes(32, 32, Some((16, 16, 20.0)));
        let levels = TerrainLevels::new(32, 32).unwrap();
        let terrain = Terrain::new(levels, [44.8, 44.8], &bytes).unwrap();
        // On the spike: its own height.
        assert_eq!(flying_height(&terrain, 16, 16), Some(20.0));
        // Five cells away: weight 1.25 - 5 x 0.10204 = 0.7398 of the 20 above the (flat) base.
        let five = flying_height(&terrain, 21, 16).unwrap();
        assert!(
            (five - 20.0 * (1.25 - 5.0 * FLY_FALLOFF)).abs() < 1e-3,
            "{five}"
        );
        // Chebyshev distance: a diagonal neighbour 5 away reads the same.
        let diagonal = flying_height(&terrain, 21, 21).unwrap();
        assert!((diagonal - five).abs() < 1e-3);
        // Inside two cells the weight is capped at 1: the full spike height.
        assert_eq!(flying_height(&terrain, 18, 16), Some(20.0));
        // Past the window: ground only.
        assert_eq!(flying_height(&terrain, 27, 16), Some(0.0));
        assert_eq!(flying_height(&terrain, 32, 0), None);
    }

    #[test]
    fn a_pit_never_lowers_the_flying_height() {
        let bytes = terrain_bytes(16, 16, Some((8, 8, -30.0)));
        let levels = TerrainLevels::new(16, 16).unwrap();
        let terrain = Terrain::new(levels, [22.4, 22.4], &bytes).unwrap();
        assert_eq!(flying_height(&terrain, 8, 9), Some(0.0));
    }
}

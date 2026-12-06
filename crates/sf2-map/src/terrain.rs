// SPDX-License-Identifier: GPL-3.0-or-later
//! The terrain grids of chunk `1000`: the height field and its max pyramid.
//!
//! The world record carries two terrain objects (`SF2-MAP-WORLD`), both built by `src: 0x005190C0
//! [decomp]`. Each one is a grid of `f32` heights plus a max pyramid over it. The layout of the
//! float array is fixed by the level table `src: 0x00518520 [decomp]`:
//!
//! ```text
//! level 0              width x height          the heights themselves
//! level 1              width x height          the same size, not half — see below
//! level 2 .. n         width/2^k x height/2^k  halving on both axes, each side floored at 1
//! ```
//!
//! `0x00518520` counts the levels (a field of the object, `+0x0c`) and records for each level its
//! offset into the float array (`+0x10 + 4k`), its width (`+0x48 + 4k`) and its height
//! (`+0x84 + 4k`), then stores the total count at `+0xb8` — and checks nothing: the count it stores
//! is the size the record then reads. Level 1 gets the base width and height because the loop halves
//! *after* storing a level, so the first halved level is level 2. That is why the count is
//! `w·h + w·h + the halves` — 611,669 at 512×512, 305,835 at 512×256, 152,917 at 256×256 — and not
//! just a mip chain.
//!
//! Every level above the base is a **maximum**: `src: 0x005185D0 [decomp]` (the builder the save
//! path calls after filling the grid) writes the max of a 2×2 window into the next level, reading
//! `(x, y)`, `(x+1, y)`, `(x, y+1)` and `(x+1, y+1)` with the indices masked by `width-1` and
//! `height-1`, so the window wraps at the edge instead of clamping. The same relation holds on the
//! shipped maps — `crates/sf2-map/tests/terrain.rs` proves it on every level of all 112 maps, the
//! root of six of them excepted — so level `k` holds the highest height of the
//! `2^(k-1) × 2^(k-1)` block that starts at its own cell, wrapping at the border, and the root
//! covers only the block at `(0, 0)`.
//!
//! The record's **first** object is the height field; everything in the map stands on it. The
//! second has the same table but its level 1 is *not* the maximum of its level 0 on any map, and
//! its levels 2 … n are a chain of that level 1 — it is the grid the engine recomputes as the
//! **flying heights** (`src: 0x00802530 [decomp]`, `src: 0x00805480 [decomp]`);
//! [`Terrain::flying_height`] computes them from the first object (`docs/spec/SF2-MAP.md` M35).
//!
//! **The height of a position** is `src: 0x005195F0 [decomp]`, called with the position in *grid*
//! units — `x · 1/extent_x`, `z · 1/extent_z`, the inverse scales the object stores at `+0xd0` and
//! `+0xd4` (`SF2-MAP-WORLD`). It splits the position into a cell (`ROUND`) and fractions, then
//! interpolates over one of the two triangles that split the cell: the diagonal alternates with the
//! cell's parity and the triangle is chosen by the fractions, every corner index masked like the
//! pyramid. The two callers that place an entity on the ground, `src: 0x0081D2C0 [decomp]` and
//! `src: 0x00839EC0 [decomp]`, read the first object (world `+0x138`); the first of them also adds
//! the entity's own offset, the first of the two floats at object `+0xc8`.
//!
//! One height unit is one world unit: the object's extent is 1.4 × its sample count, so a cell spans
//! 1.4 world units, and the heights run -25 … 177 over the corpus.

use crate::world::WorldRecord;

/// The world units one cell of the grid spans: the object's extent is 1.4 × its sample count,
/// which `src: 0x005190C0 [decomp]` also stores as the world's own extents (`+0x84`/`+0x88`).
pub const CELL_SIZE: f32 = 1.4;

/// The most levels `src: 0x00518520 [decomp]` builds: its halving loop stops at 14.
pub const MAX_LEVELS: usize = 14;

/// The flying-height window's half-width, in cells: `src: 0x00802530 [decomp]` scans from
/// `cell - 10` up to (excluding) `min(cell + 10, size - 1)` (`docs/spec/SF2-MAP.md`
/// SF2-MAP-TERRAIN, M35).
pub const FLYING_WINDOW: i32 = 10;

/// The weight `src: 0x00802530 [decomp]` starts from: `1.25`.
pub const FLYING_WEIGHT_BASE: f32 = 1.25;

/// The weight's slope per cell of Chebyshev distance: the code computes
/// `1.25 - d * 0.20408162 * 0.5`, i.e. `1.25 - 0.10204082 · d`, clamped to `0 … 1`
/// (`src: 0x00802530 [decomp]`).
pub const FLYING_WEIGHT_SLOPE: f32 = 0.102_040_82;

/// Everything that can go wrong while reading a terrain grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainError {
    /// The grid has a zero dimension, or dimensions no level table can be built for.
    Size {
        /// The declared width.
        width: u32,
        /// The declared height.
        height: u32,
    },
    /// The float block is not the size the level table asks for.
    Samples {
        /// Bytes the level table needs.
        want: usize,
        /// Bytes the record holds.
        got: usize,
    },
}

impl std::fmt::Display for TerrainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Size { width, height } => {
                write!(f, "terrain grid {width} × {height} has no level table")
            }
            Self::Samples { want, got } => write!(
                f,
                "the terrain grid needs {want} B of samples, its block holds {got} B"
            ),
        }
    }
}

impl std::error::Error for TerrainError {}

/// One level of the object's float array: its dimensions and where it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainLevel {
    width: u32,
    height: u32,
    offset: usize,
}

impl TerrainLevel {
    /// Samples per row.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Rows.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The level's first sample, counted from the start of the object's float block.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// How many `f32` the level holds.
    #[must_use]
    pub fn samples(&self) -> usize {
        (self.width as usize).saturating_mul(self.height as usize)
    }
}

/// The level table of one terrain object: level 0 is the height field, every later level its max
/// pyramid (see the module documentation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainLevels {
    levels: [TerrainLevel; MAX_LEVELS],
    count: usize,
    samples: usize,
}

impl TerrainLevels {
    /// The level table of a `width × height` grid, in the shape `src: 0x00518520 [decomp]` builds.
    ///
    /// # Errors
    ///
    /// [`TerrainError::Size`] for a zero dimension or one whose sample count would overflow.
    pub fn new(width: u32, height: u32) -> Result<Self, TerrainError> {
        if width == 0 || height == 0 {
            return Err(TerrainError::Size { width, height });
        }
        let empty = TerrainLevel {
            width: 1,
            height: 1,
            offset: 0,
        };
        let mut levels = [empty; MAX_LEVELS];
        let mut count = 0usize;
        let mut offset = 0usize;
        let mut level_width = width;
        let mut level_height = height;
        loop {
            let level = TerrainLevel {
                width: level_width,
                height: level_height,
                offset,
            };
            offset = offset
                .checked_add(level.samples())
                .ok_or(TerrainError::Size { width, height })?;
            if let Some(slot) = levels.get_mut(count) {
                *slot = level;
            }
            count += 1;
            if count == MAX_LEVELS || (level_width == 1 && level_height == 1) {
                break;
            }
            // The first step repeats the base size; every later one halves both axes.
            if count > 1 {
                level_width = (level_width / 2).max(1);
                level_height = (level_height / 2).max(1);
            }
        }
        Ok(Self {
            levels,
            count,
            samples: offset,
        })
    }

    /// The levels, fine to coarse: the height field first, then its max pyramid.
    #[must_use]
    pub fn levels(&self) -> &[TerrainLevel] {
        self.levels.get(..self.count).unwrap_or(&[])
    }

    /// One level, when the table has it.
    #[must_use]
    pub fn level(&self, index: usize) -> Option<TerrainLevel> {
        self.levels().get(index).copied()
    }

    /// How many levels the table holds: 11 at 512×512, 10 at 256×256 and at 512×256.
    #[must_use]
    pub fn len(&self) -> usize {
        self.count
    }

    /// Whether the table is empty; it never is, so this is always `false`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// How many `f32` the whole object holds — the record's `count` word.
    #[must_use]
    pub fn samples(&self) -> usize {
        self.samples
    }

    /// The bytes the whole object's float block occupies.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.samples.saturating_mul(4)
    }
}

/// A terrain object's sample block, seen as the height field plus its max pyramid.
///
/// Build it with [`Terrain::new`]; [`crate::WorldRecord::objects`] gives the record's two objects,
/// whose first one is the height everything stands on (`SF2-MAP-TERRAIN`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Terrain<'a> {
    levels: TerrainLevels,
    extent: [f32; 2],
    block: &'a [u8],
}

impl<'a> Terrain<'a> {
    /// View a float block with the level table the object's dimensions imply.
    ///
    /// # Errors
    ///
    /// [`TerrainError::Size`] for an impossible grid and [`TerrainError::Samples`] when the block is
    /// not exactly the size the table needs — the shipped records always match.
    pub fn new(
        levels: TerrainLevels,
        extent: [f32; 2],
        block: &'a [u8],
    ) -> Result<Self, TerrainError> {
        let want = levels.bytes();
        if block.len() != want {
            return Err(TerrainError::Samples {
                want,
                got: block.len(),
            });
        }
        Ok(Self {
            levels,
            extent,
            block,
        })
    }

    /// Samples per row of the height field (level 0).
    #[must_use]
    pub fn width(&self) -> u32 {
        self.levels.level(0).map_or(0, |level| level.width())
    }

    /// Rows of the height field (level 0).
    #[must_use]
    pub fn height(&self) -> u32 {
        self.levels.level(0).map_or(0, |level| level.height())
    }

    /// The two extent floats the object stores: measured 1.4 × the sample count.
    #[must_use]
    pub fn extent(&self) -> [f32; 2] {
        self.extent
    }

    /// The world units one cell spans on each axis: `extent / size`.
    #[must_use]
    pub fn cell_size(&self) -> [f32; 2] {
        let width = self.width();
        let height = self.height();
        if width == 0 || height == 0 {
            return [CELL_SIZE, CELL_SIZE];
        }
        [
            self.extent[0] / width as f32,
            self.extent[1] / height as f32,
        ]
    }

    /// The reciprocal of [`Self::cell_size`]: grid units per world unit. This is the pair the engine
    /// stores at object `+0xd0`/`+0xd4` and scales a position by before a height query.
    #[must_use]
    pub fn grid_per_world(&self) -> [f32; 2] {
        let [x, z] = self.cell_size();
        [1.0 / x, 1.0 / z]
    }

    /// The level table.
    #[must_use]
    pub fn levels(&self) -> TerrainLevels {
        self.levels
    }

    /// One sample of the height field, `None` outside its bounds.
    #[must_use]
    pub fn sample(&self, x: u32, y: u32) -> Option<f32> {
        if x >= self.width() || y >= self.height() {
            return None;
        }
        self.level_value(0, x, y)
    }

    /// One sample of a level, `None` for a level the table does not have or a sample outside it.
    #[must_use]
    pub fn level_value(&self, level: usize, x: u32, y: u32) -> Option<f32> {
        let level = self.levels.level(level)?;
        if x >= level.width() || y >= level.height() {
            return None;
        }
        let index = level
            .offset()
            .checked_add((y as usize).checked_mul(level.width() as usize)?)?
            .checked_add(x as usize)?;
        sample(self.block, index)
    }

    /// The lowest height of the grid.
    #[must_use]
    pub fn min(&self) -> Option<f32> {
        self.iter().fold(None, |low: Option<f32>, value| match low {
            Some(low) if low <= value => Some(low),
            _ => Some(value),
        })
    }

    /// The highest height of the grid. The pyramid's last level holds the same value.
    #[must_use]
    pub fn max(&self) -> Option<f32> {
        self.iter()
            .fold(None, |high: Option<f32>, value| match high {
                Some(high) if high >= value => Some(high),
                _ => Some(value),
            })
    }

    /// The height field's samples in record order: row by row, `x` fastest.
    pub fn iter(&self) -> impl Iterator<Item = f32> + '_ {
        let count = (self.width() as usize).saturating_mul(self.height() as usize);
        (0..count).filter_map(move |index| sample(self.block, index))
    }

    /// The height at a position, the way `src: 0x005195F0 [decomp]` computes it.
    ///
    /// `x` and `z` are world units; the position is scaled by [`Self::grid_per_world`], split into a
    /// cell and fractions, and interpolated over one of the two triangles of that cell. The
    /// diagonal alternates with the cell's parity and the corner indices wrap at the grid edge,
    /// exactly as the engine's masks do — a position past the border reads the ground at the
    /// opposite edge.
    #[must_use]
    pub fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        let [scale_x, scale_z] = self.grid_per_world();
        let gx = x * scale_x;
        let gz = z * scale_z;
        if !gx.is_finite() || !gz.is_finite() {
            return None;
        }
        let cell_x = gx.trunc();
        let cell_z = gz.trunc();
        let fx = gx - cell_x;
        let fz = gz - cell_z;
        let width = i64::from(self.width());
        let height = i64::from(self.height());
        if width <= 0 || height <= 0 {
            return None;
        }
        let column = |dx: i64| (cell_x as i64).wrapping_add(dx).rem_euclid(width) as u32;
        let row = |dz: i64| (cell_z as i64).wrapping_add(dz).rem_euclid(height) as u32;
        // The four corners of the cell, in the order (0,0), (1,0), (0,1), (1,1).
        let h00 = self.sample(column(0), row(0))?;
        let h10 = self.sample(column(1), row(0))?;
        let h01 = self.sample(column(0), row(1))?;
        let h11 = self.sample(column(1), row(1))?;
        // `0x005195F0` picks the split by the cell's parity and the triangle by the fractions: an
        // even cell splits along (0,0)-(1,1), an odd one along (1,0)-(0,1).
        let even = ((cell_x as i64) ^ (cell_z as i64)) & 1 == 0;
        Some(if even {
            if fz <= fx {
                h10 + (1.0 - fx) * (h00 - h10) + fz * (h11 - h10)
            } else {
                h01 + fx * (h11 - h01) + (1.0 - fz) * (h00 - h01)
            }
        } else if 1.0 <= fx + fz {
            h11 + (1.0 - fx) * (h01 - h11) + (1.0 - fz) * (h10 - h11)
        } else {
            h00 + fx * (h10 - h00) + fz * (h01 - h00)
        })
    }

    /// The height of the sample nearest to a position — the plain lookup, without the
    /// interpolation of [`Self::height_at`].
    #[must_use]
    pub fn nearest(&self, x: f32, z: f32) -> Option<f32> {
        let [scale_x, scale_z] = self.grid_per_world();
        let gx = (x * scale_x).round();
        let gz = (z * scale_z).round();
        if !gx.is_finite() || !gz.is_finite() {
            return None;
        }
        let width = i64::from(self.width());
        let height = i64::from(self.height());
        if width <= 0 || height <= 0 {
            return None;
        }
        let column = (gx as i64).rem_euclid(width) as u32;
        let row = (gz as i64).rem_euclid(height) as u32;
        self.sample(column, row)
    }

    /// The **flying height** the engine computes for a position: the ground at the point plus the
    /// highest weighted rise of any cell within [`FLYING_WINDOW`] cells of it
    /// (`src: 0x00802530 [decomp]`, `docs/spec/SF2-MAP.md` SF2-MAP-TERRAIN, M35).
    ///
    /// ```text
    /// flying = base + max over the window of  max(0, w · (h(cell) − base))
    /// w(d)   = clamp(1.25 − 0.10204082 · max(|dx|, |dz|), 0, 1)
    /// ```
    ///
    /// `base` is [`Self::height_at`] at `x`, `z` — the same interpolated ground a walker stands on —
    /// and the window is **asymmetric**: rows and columns run from `max(0, c - 10)` up to, but
    /// excluding, `min(c + 10, size - 1)`, so the cell's own `+10` neighbour and the last row and
    /// column are never visited. The engine writes the result into the **second** terrain object
    /// (world `+0x13C`), one sample per integer cell, whenever a map region is reloaded (the region
    /// driver, `src: 0x00805480 [decomp]`, which skips cells whose per-cell test returns 8; that
    /// test's meaning is unread, M35). This method is an extension of the per-cell rule to an
    /// arbitrary float position: `base` is the interpolated ground there.
    ///
    /// The agreement with the copy a map ships in that second object is measured, not assumed:
    /// `crates/sf2-map/tests/terrain.rs` prints the number and asserts a floor.
    #[must_use]
    pub fn flying_height(&self, x: f32, z: f32) -> Option<f32> {
        let base = self.height_at(x, z)?;
        let [scale_x, scale_z] = self.grid_per_world();
        let gx = x * scale_x;
        let gz = z * scale_z;
        if !gx.is_finite() || !gz.is_finite() {
            return None;
        }
        let cell_x = gx.trunc() as i64;
        let cell_z = gz.trunc() as i64;
        let last = i64::from(FLYING_WINDOW);
        // The window is `[cell - 10, min(cell + 10, size - 1))`: the low end clamps at 0, the high
        // end is exclusive and never reaches the last row or column (`src: 0x00802530 [decomp]`).
        let clamp = |cell: i64, size: u32| -> (u32, u32) {
            let end = i64::from(size).saturating_sub(1).max(0);
            let low = cell.saturating_sub(last).clamp(0, end) as u32;
            let high = cell.saturating_add(last).min(end).max(0) as u32;
            (low, high)
        };
        let (x0, x1) = clamp(cell_x, self.width());
        let (y0, y1) = clamp(cell_z, self.height());
        let mut best = base;
        for y in y0..y1 {
            for x in x0..x1 {
                let distance = i64::from(x)
                    .abs_diff(cell_x)
                    .max(i64::from(y).abs_diff(cell_z)) as f32;
                let weight = (FLYING_WEIGHT_BASE - FLYING_WEIGHT_SLOPE * distance).clamp(0.0, 1.0);
                if let Some(height) = self.sample(x, y) {
                    let lifted = base + weight * (height - base);
                    if lifted > best {
                        best = lifted;
                    }
                }
            }
        }
        Some(best)
    }
}

impl<'a> WorldRecord<'a> {
    /// The flying height at a position, from the **first** terrain object's ground
    /// (`src: 0x00802530 [decomp]`, [`Terrain::flying_height`], M35).
    #[must_use]
    pub fn flying_height(&self, x: f32, z: f32) -> Option<f32> {
        self.height_grid().ok()?.flying_height(x, z)
    }

    /// The **second** terrain object's level-0 grid as a [`Terrain`] — the copy of the flying
    /// heights a map ships (world `+0x13C`), exposed for comparison with [`Self::flying_height`]
    /// (the measured agreement is printed by `tests/terrain.rs`, M35).
    #[must_use]
    pub fn stored_flying_grid(&self) -> Option<Terrain<'a>> {
        let [_, second] = self.objects();
        second.terrain().ok()
    }
}

/// One `f32` of the block, little-endian, `None` when the block is short.
fn sample(block: &[u8], index: usize) -> Option<f32> {
    let at = index.checked_mul(4)?;
    let bytes = block.get(at..at.checked_add(4)?)?;
    let array = <[u8; 4]>::try_from(bytes).ok()?;
    Some(f32::from_le_bytes(array))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn block(
        width: u32,
        height: u32,
        values: impl Fn(u32, u32) -> f32,
    ) -> (TerrainLevels, Vec<u8>) {
        let levels = TerrainLevels::new(width, height).expect("a level table");
        let mut bytes = Vec::with_capacity(levels.bytes());
        // The base grid from the closure, every level above it the max of its wrapping 2x2.
        let mut level = 0;
        while let Some(size) = levels.level(level) {
            if level == 0 {
                for y in 0..size.height() {
                    for x in 0..size.width() {
                        bytes.extend_from_slice(&values(x, y).to_le_bytes());
                    }
                }
            } else {
                let source = levels.level(level - 1).expect("the level before");
                let read = |data: &[u8], x: u32, y: u32| -> f32 {
                    let at =
                        source.offset() + (y as usize) * (source.width() as usize) + x as usize;
                    let mut array = [0u8; 4];
                    if let Some(bytes) = data.get(at * 4..at * 4 + 4) {
                        array.copy_from_slice(bytes);
                    }
                    f32::from_le_bytes(array)
                };
                let mut row = Vec::with_capacity(size.samples() * 4);
                for y in 0..size.height() {
                    for x in 0..size.width() {
                        let far_x = if size.width() == source.width() {
                            x + 1
                        } else {
                            x * 2 + 1
                        };
                        let far_y = if size.height() == source.height() {
                            y + 1
                        } else {
                            y * 2 + 1
                        };
                        let near_x = if size.width() == source.width() {
                            x
                        } else {
                            x * 2
                        };
                        let near_y = if size.height() == source.height() {
                            y
                        } else {
                            y * 2
                        };
                        let max = read(&bytes, near_x % source.width(), near_y % source.height())
                            .max(read(
                                &bytes,
                                far_x % source.width(),
                                near_y % source.height(),
                            ))
                            .max(read(
                                &bytes,
                                near_x % source.width(),
                                far_y % source.height(),
                            ))
                            .max(read(
                                &bytes,
                                far_x % source.width(),
                                far_y % source.height(),
                            ));
                        row.extend_from_slice(&max.to_le_bytes());
                    }
                }
                bytes.extend_from_slice(&row);
            }
            level += 1;
        }
        assert_eq!(bytes.len(), levels.bytes());
        (levels, bytes)
    }

    #[test]
    fn the_level_table_repeats_the_base_size_once() {
        for (width, height, samples, levels) in [
            (512u32, 512u32, 611_669usize, 11usize),
            (256, 256, 152_917, 10),
            (512, 256, 305_835, 11),
        ] {
            let table = TerrainLevels::new(width, height).expect("a table");
            assert_eq!(table.samples(), samples, "{width}×{height}");
            assert_eq!(table.len(), levels, "{width}×{height}");
            let first = table.level(0).expect("level 0");
            let second = table.level(1).expect("level 1");
            assert_eq!((first.width(), first.height()), (width, height));
            assert_eq!((second.width(), second.height()), (width, height));
            assert_eq!(second.offset(), (width as usize) * (height as usize));
            let third = table.level(2).expect("level 2");
            assert_eq!((third.width(), third.height()), (width / 2, height / 2));
            let last = table.level(table.len() - 1).expect("the last level");
            assert_eq!((last.width(), last.height()), (1, 1));
            assert_eq!(last.offset() + 1, table.samples());
        }
        // The halving floors both sides at one, on an odd, non-square grid too.
        let table = TerrainLevels::new(5, 3).expect("a table");
        let sizes: Vec<(u32, u32)> = table
            .levels()
            .iter()
            .map(|level| (level.width(), level.height()))
            .collect();
        assert_eq!(sizes, vec![(5, 3), (5, 3), (2, 1), (1, 1)]);
    }

    #[test]
    fn the_flying_height_is_the_ground_plus_the_weighted_window() {
        // Flat ground: the window lifts nothing, so the query is the height field itself.
        let (levels, bytes) = block(32, 32, |_, _| 5.0);
        let extent = [32.0 * CELL_SIZE, 32.0 * CELL_SIZE];
        let flat = Terrain::new(levels, extent, &bytes).expect("a grid");
        let same = flat
            .flying_height(4.0 * CELL_SIZE, 4.0 * CELL_SIZE)
            .expect("a flying height");
        assert!((same - 5.0).abs() < 1e-5, "{same}");

        // One peak of 9.0 at the cell (16, 16) over ground of 5.0.
        let (levels, bytes) = block(32, 32, |x, y| if (x, y) == (16, 16) { 9.0 } else { 5.0 });
        let peak = Terrain::new(levels, extent, &bytes).expect("a grid");
        let at_peak = peak
            .flying_height(16.0 * CELL_SIZE, 16.0 * CELL_SIZE)
            .expect("a flying height");
        assert!((at_peak - 9.0).abs() < 1e-4, "{at_peak}");
        // Three cells away the peak is weighted by `1.25 - 0.10204082 * 3`.
        let weight = FLYING_WEIGHT_BASE - 3.0 * FLYING_WEIGHT_SLOPE;
        let three = peak
            .flying_height(19.0 * CELL_SIZE, 16.0 * CELL_SIZE)
            .expect("a flying height");
        assert!(
            (three - (5.0 + weight * 4.0)).abs() < 1e-3,
            "{three} against {}",
            5.0 + weight * 4.0
        );
        // Sixteen cells away the peak is outside the window and its weight is below zero, so the
        // corner reads the plain ground.
        let far = peak.flying_height(0.0, 0.0).expect("a flying height");
        assert!((far - 5.0).abs() < 1e-5, "{far}");
        // A position that is not a number has no height rather than a guess.
        assert_eq!(peak.flying_height(f32::NAN, 0.0), None);
    }

    #[test]
    fn every_level_is_the_max_of_its_wrapping_two_by_two() {
        let (levels, bytes) = block(8, 4, |x, y| (x * 3 + y) as f32);
        let terrain = Terrain::new(levels, [11.2, 5.6], &bytes).expect("a grid");
        let mut previous: (Vec<f32>, usize, usize) = (
            (0..4)
                .flat_map(|y| (0..8).map(move |x| (x, y)))
                .map(|(x, y)| terrain.sample(x, y).expect("a sample"))
                .collect(),
            8,
            4,
        );
        for index in 1..levels.len() {
            let level = levels.level(index).expect("a level");
            let (source, source_width, source_height) = previous;
            let scale_x = source_width / level.width() as usize;
            let scale_y = source_height / level.height() as usize;
            for y in 0..level.height() as usize {
                for x in 0..level.width() as usize {
                    let want = (0..=1)
                        .flat_map(|dy| (0..=1).map(move |dx| (dx, dy)))
                        .map(|(dx, dy)| {
                            let sx = (x * scale_x + dx) % source_width;
                            let sy = (y * scale_y + dy) % source_height;
                            source
                                .get(sy * source_width + sx)
                                .copied()
                                .unwrap_or(f32::NEG_INFINITY)
                        })
                        .fold(f32::NEG_INFINITY, f32::max);
                    let got = terrain
                        .level_value(index, x as u32, y as u32)
                        .expect("a sample");
                    assert_eq!(got, want, "level {index} at {x},{y}");
                }
            }
            previous = (
                (0..level.height())
                    .flat_map(|y| (0..level.width()).map(move |x| (x, y)))
                    .map(|(x, y)| terrain.level_value(index, x, y).expect("a sample"))
                    .collect(),
                level.width() as usize,
                level.height() as usize,
            );
        }
    }

    #[test]
    fn a_position_reads_the_triangle_of_its_cell() {
        // Heights equal to `x * 4 + y * 8`: the interpolation is exact on a plane, so every
        // position must return the plane's own value however the cell is split.
        let (levels, bytes) = block(8, 8, |x, y| (x * 4 + y * 8) as f32);
        let terrain = Terrain::new(levels, [11.2, 11.2], &bytes).expect("a grid");
        assert_eq!(terrain.cell_size(), [1.4, 1.4]);
        assert!((terrain.grid_per_world()[0] - 1.0 / 1.4).abs() < 1e-6);
        for y in 0..7 {
            for x in 0..7 {
                for (fx, fz) in [
                    (0.0f32, 0.0f32),
                    (0.25, 0.25),
                    (0.75, 0.25),
                    (0.25, 0.75),
                    (0.75, 0.75),
                    (0.5, 0.5),
                    (0.9, 0.1),
                    (0.1, 0.9),
                ] {
                    let world_x = (x as f32 + fx) * 1.4;
                    let world_z = (y as f32 + fz) * 1.4;
                    let height = terrain.height_at(world_x, world_z).expect("a height");
                    let want = (x as f32 + fx) * 4.0 + (y as f32 + fz) * 8.0;
                    assert!(
                        (height - want).abs() < 1e-2,
                        "cell {x},{y} at {fx},{fz}: {height} vs {want}"
                    );
                }
            }
        }
        // The surface is continuous across a cell edge, which two different triangles meet on.
        for z in [0.3f32, 1.7, 5.3] {
            let lower = terrain.height_at(3.999_9 * 1.4, z * 1.4).expect("a height");
            let upper = terrain.height_at(4.000_1 * 1.4, z * 1.4).expect("a height");
            assert!((lower - upper).abs() < 1e-2, "{lower} vs {upper}");
        }
        // Outside the grid the engine wraps, so the query still answers.
        assert!(terrain.height_at(-2.0, 1000.0).is_some());
        assert_eq!(terrain.nearest(0.0, 0.0), Some(0.0));
        assert_eq!(terrain.min(), Some(0.0));
        assert_eq!(terrain.max(), Some(7.0 * 4.0 + 7.0 * 8.0));
    }

    #[test]
    fn refuses_a_block_that_is_not_the_size_of_its_table() {
        let levels = TerrainLevels::new(4, 4).expect("a table");
        let error = Terrain::new(levels, [5.6, 5.6], &[0u8; 16]).expect_err("short");
        assert!(matches!(error, TerrainError::Samples { want, got: 16 } if want == levels.bytes()));
        assert!(TerrainLevels::new(0, 4).is_err());
        assert!(TerrainLevels::new(4, 0).is_err());
    }
}

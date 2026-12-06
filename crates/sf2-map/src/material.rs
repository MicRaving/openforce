// SPDX-License-Identifier: GPL-3.0-or-later
//! The terrain's material index — chunk `1000`'s second byte grid (world `+0x148`).
//!
//! The world carries three grids after its 32 terrain slots (`SF2-MAP-WORLD`): a 1-bit grid, then
//! two grids of one byte per cell. The **second of them** is the material map: the world stores it at
//! `+0x148` (`src: 0x00805A80 [decomp]`, read by `src: 0x00802180 [decomp]`), a
//! `TplArray2D<unsigned char>` — the twelve-byte `{data, width, height}` object the byte-grid reader
//! builds.
//!
//! Each cell's byte names one of the world's **32 terrain slots** (`…\terrain_…_01` … `_32`): the
//! editor's texture brush (`editor.exe` `src: 0x004048E0 [decomp]`) reads the cell's current value
//! out of that grid, tests the cell against the brush, and paints the selected material **only when
//! it is below `0x20`** — the slot count; the auto-texturer (`editor.exe` `src: 0x004060A0
//! [decomp]` → `src: 0x00405F10 [decomp]`) walks the same grid cell by cell and re-emits a material
//! for every cell from it. The brush paints at the cell's **centre** `(x + 0.5, y + 0.5)`, which
//! matches the height field's corner-based cells (`SF2-MAP-TERRAIN`).
//!
//! **One index per cell, no weights.** The record has a single byte here, so a cell shows exactly
//! one material and there is no per-cell blend weight in chunk `1000`; the flags grid beside it is a
//! bit field (M34), not a second weight. How the renderer blends two materials across a boundary is
//! **open** (M36): `CVisTerrain::CVisTerrain` (`src: 0x0075B940 [decomp]`) loads
//! `smooth_transition.dds`, and the distant picture is the pre-lit texture of chunk `9010`
//! (`SF2-MAP-TEXTURE`).
//!
//! Measured on all 112 maps: the grid is the world's size, every value is below the slot count, and
//! most maps use all 32. The index explains 13 %…44 % of the variance of chunk `9010`'s colour
//! (against 1 %…7 % for the flags grid beside it), which is what a baked picture of these materials
//! looks like.

use crate::terrain::Terrain;
use crate::world::{Grid, TerrainSlot, WorldRecord};

/// The number of terrain slots a material index may name — the world's own count (`TERRAIN_SLOTS`).
pub const MATERIAL_SLOTS: u8 = 32;

/// The world's material map, seen cell by cell: one slot index per cell, row by row, `x` fastest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Materials<'a> {
    grid: Grid<'a>,
}

impl<'a> Materials<'a> {
    /// View a grid as the material map, or `None` when it is not one byte per sample (the world's
    /// first grid is 1 bit, which is not the material map).
    #[must_use]
    pub fn new(grid: Grid<'a>) -> Option<Self> {
        if grid.packed() {
            return None;
        }
        Some(Self { grid })
    }

    /// Samples per row — the world's width.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.grid.width()
    }

    /// Rows — the world's height.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.grid.height()
    }

    /// The raw material index at a cell, `None` outside the grid.
    #[must_use]
    pub fn index_at(&self, x: u32, y: u32) -> Option<u8> {
        self.grid.sample(x, y)
    }

    /// The grid verbatim, for a caller that wants the samples rather than the indices.
    #[must_use]
    pub fn grid(&self) -> Grid<'a> {
        self.grid
    }

    /// How many cells carry each index: `[count for 0, count for 1, …]`, [`MATERIAL_SLOTS`] long.
    #[must_use]
    pub fn histogram(&self) -> [usize; MATERIAL_SLOTS as usize] {
        let mut counts = [0usize; MATERIAL_SLOTS as usize];
        for y in 0..self.height() {
            for x in 0..self.width() {
                if let Some(index) = self.index_at(x, y) {
                    if let Some(slot) = counts.get_mut(usize::from(index)) {
                        *slot += 1;
                    }
                }
            }
        }
        counts
    }
}

/// The flag byte's bits. `src: 0x00802340 [decomp]` writes them and `src: 0x008BE4F0 [decomp]`
/// tests two of them; the shipped corpus only ever stores sums of these four
/// (`docs/spec/SF2-MAP.md` SF2-MAP-MATERIAL, M34).
///
/// - [`FLAG_WATER`] is set on every cell a water region covers (`0x00802340` sets it in both of its
///   branches), at any depth.
/// - [`FLAG_DEEP_WATER`] is set **together with** [`FLAG_WATER`]: `0x008BE4F0` calls the setter with
///   `level - ground <= 0.5`, and the setter writes `3` (both bits) when that is false — deeper
///   than half a unit — and `1` (bit 0 alone) when it is true, so shallow water never carries this
///   bit.
/// - [`FLAG_BLOCKED`] is the editor's hand block: its block-bits brushes (`CVisHandBlockBits` /
///   `CVisWaterBlockBits`, RTTI `0x00CAB090` / `0x00CAB06C`) are the only writer found, and the
///   measured blocking grid follows it on every map (below). The bit's exact name is open.
/// - [`FLAG_NO_FLOOD`] makes the flood placer skip the cell: `0x008BE4F0` tests `& 8` next to
///   `& 1` before it floods anything, so a cell marked with it is excluded from flooding.
///
/// The measured split (M34, `target/sf2-effort/sf2path/REPORT.md`): bits 0 and 1 both read as
/// water, bit 2 as a band of higher ground along the water — nothing in the game code names that
/// right; bit 3 is rarely set.
pub const FLAG_WATER: u8 = 0x01;

/// Deep water: set with [`FLAG_WATER`] when the water is more than 0.5 units above the ground.
pub const FLAG_DEEP_WATER: u8 = 0x02;

/// The hand-placed block (the editor's "Blockbits" brush).
pub const FLAG_BLOCKED: u8 = 0x04;

/// The cell is excluded from flooding (`src: 0x008BE4F0 [decomp]` tests it).
pub const FLAG_NO_FLOOD: u8 = 0x08;

/// The bits the engine's own static-blocking rule reads: `flag & 6 != 0`, i.e. deep water or a
/// hand block (`src: 0x00805480 [decomp]`).
pub const FLAG_STATIC_BLOCK: u8 = FLAG_DEEP_WATER | FLAG_BLOCKED;

/// The per-cell flag grid of chunk `1000` (world `+0x150`): a byte whose **low bits** are flags.
///
/// The bits are named in [`FLAG_WATER`] … [`FLAG_NO_FLOOD`]. The engine derives the world's 1-bit
/// grid from this byte and the material palette — [`WorldRecord::blocks_walking`]
/// (`docs/spec/SF2-MAP.md` M34, `src: 0x00805480`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flags<'a> {
    grid: Grid<'a>,
}

impl<'a> Flags<'a> {
    /// View the world's third grid as the flag map, or `None` when it is 1 bit per sample.
    #[must_use]
    pub fn new(grid: Grid<'a>) -> Option<Self> {
        if grid.packed() {
            return None;
        }
        Some(Self { grid })
    }

    /// Samples per row — the world's width.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.grid.width()
    }

    /// Rows — the world's height.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.grid.height()
    }

    /// The whole byte at a cell, `None` outside the grid.
    #[must_use]
    pub fn byte_at(&self, x: u32, y: u32) -> Option<u8> {
        self.grid.sample(x, y)
    }

    /// One flag bit of a cell, `bit` 0 … 7, `None` outside the grid or past bit 7.
    #[must_use]
    pub fn bit_at(&self, x: u32, y: u32, bit: u8) -> Option<bool> {
        let byte = self.byte_at(x, y)?;
        if bit > 7 {
            return None;
        }
        Some(byte >> bit & 1 == 1)
    }

    /// Whether a water region covers the cell ([`FLAG_WATER`]).
    #[must_use]
    pub fn water(&self, x: u32, y: u32) -> Option<bool> {
        self.bit_at(x, y, 0)
    }

    /// Whether the covering water is deeper than half a unit ([`FLAG_DEEP_WATER`]).
    #[must_use]
    pub fn deep_water(&self, x: u32, y: u32) -> Option<bool> {
        self.bit_at(x, y, 1)
    }

    /// Whether the cell is hand-blocked ([`FLAG_BLOCKED`]).
    #[must_use]
    pub fn blocked(&self, x: u32, y: u32) -> Option<bool> {
        self.bit_at(x, y, 2)
    }

    /// Whether the cell is excluded from flooding ([`FLAG_NO_FLOOD`]).
    #[must_use]
    pub fn no_flood(&self, x: u32, y: u32) -> Option<bool> {
        self.bit_at(x, y, 3)
    }

    /// Whether **this byte alone** blocks walking: deep water or a hand block, the engine's
    /// `flag & 6 != 0` (`src: 0x00805480 [decomp]`). Shallow water and [`FLAG_NO_FLOOD`] do not.
    /// The palette half of the rule is [`WorldRecord::blocks_walking`].
    #[must_use]
    pub fn static_block(&self, x: u32, y: u32) -> Option<bool> {
        Some(self.byte_at(x, y)? & FLAG_STATIC_BLOCK != 0)
    }

    /// The grid verbatim.
    #[must_use]
    pub fn grid(&self) -> Grid<'a> {
        self.grid
    }
}

impl<'a> WorldRecord<'a> {
    /// The material map: the world's second grid (record order: 1 bit, then two of 1 byte), whose
    /// bytes index [`Self::terrain`]'s slots.
    #[must_use]
    pub fn materials(&self) -> Option<Materials<'a>> {
        Materials::new(*self.grids().get(1)?)
    }

    /// The flag map: the world's third grid (`+0x150`), the small per-cell bit field.
    #[must_use]
    pub fn flags(&self) -> Option<Flags<'a>> {
        Flags::new(*self.grids().get(2)?)
    }

    /// The terrain slot a material index names, `None` when the index is past the slot list.
    #[must_use]
    pub fn material_slot(&self, index: u8) -> Option<&TerrainSlot<'a>> {
        self.terrain().get(usize::from(index))
    }

    /// The material a cell of the height field shows: the slot its index names, `None` outside the
    /// grid or when the index is past the slot list.
    #[must_use]
    pub fn material_at(&self, x: u32, y: u32) -> Option<&TerrainSlot<'a>> {
        self.material_slot(self.materials()?.index_at(x, y)?)
    }

    /// Whether the cell blocks walking, the way the engine derives the world's 1-bit grid: the flag
    /// byte's [`FLAG_STATIC_BLOCK`] bits, **or** the material slot's own flag
    /// ([`TerrainSlot::flag`]) — `(flags & 6 != 0) | palette_flag[material]`
    /// (`src: 0x00805480 [decomp]`, `docs/spec/SF2-MAP.md` M34).
    ///
    /// This is the rule, not the stored grid: measured on all 112 maps and 24.2 M cells it agrees
    /// with the record's 1-bit grid on **99.9968 %**, exactly on 106 of the 112 maps, and the 774
    /// differing cells sit on six maps as editor leftovers (`target/sf2-effort/sf2path/REPORT.md`).
    /// A pathfinder should therefore derive the grid from these two bytes rather than read it.
    ///
    /// `None` outside the grids.
    #[must_use]
    pub fn blocks_walking(&self, x: u32, y: u32) -> Option<bool> {
        let flags = self.flags()?.byte_at(x, y)?;
        let palette = self.material_at(x, y)?.flag();
        Some(flags & FLAG_STATIC_BLOCK != 0 || palette != 0)
    }
}

/// The material cell a world position falls in, the way the brush and the renderer address cells:
/// `x · 1/extent_x` and `z · 1/extent_z`, rounded **down** to the cell the point is inside.
#[must_use]
pub fn material_cell(terrain: &Terrain<'_>, x: f32, z: f32) -> Option<(u32, u32)> {
    let [scale_x, scale_z] = terrain.grid_per_world();
    let cell_x = (x * scale_x).floor();
    let cell_z = (z * scale_z).floor();
    if !cell_x.is_finite() || !cell_z.is_finite() || cell_x < 0.0 || cell_z < 0.0 {
        return None;
    }
    Some((cell_x as u32, cell_z as u32))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn a_cell_carries_one_index_and_the_histogram_counts_them() {
        let samples: &'static [u8] = Box::leak(vec![0u8, 1, 1, 2].into_boxed_slice());
        let grid = Grid::from_samples(2, 2, false, samples);
        let materials = Materials::new(grid).expect("a material map");
        assert_eq!(materials.width(), 2);
        assert_eq!(materials.height(), 2);
        assert_eq!(materials.index_at(0, 0), Some(0));
        assert_eq!(materials.index_at(1, 0), Some(1));
        assert_eq!(materials.index_at(0, 1), Some(1));
        assert_eq!(materials.index_at(2, 0), None);
        let counts = materials.histogram();
        assert_eq!(counts[0], 1);
        assert_eq!(counts[1], 2);
        assert_eq!(counts[2], 1);
        assert_eq!(counts[31], 0);
        // A 1-bit grid is not a material map.
        let bits: &'static [u8] = Box::leak(vec![0u8; 4].into_boxed_slice());
        assert!(Materials::new(Grid::from_samples(8, 1, true, bits)).is_none());
    }

    #[test]
    fn the_flag_grid_reads_single_bits() {
        let samples: &'static [u8] = Box::leak(vec![0b1010u8, 0b0011].into_boxed_slice());
        let flags = Flags::new(Grid::from_samples(2, 1, false, samples)).expect("a flag map");
        assert_eq!(flags.byte_at(0, 0), Some(0b1010));
        assert_eq!(flags.bit_at(0, 0, 1), Some(true));
        assert_eq!(flags.bit_at(0, 0, 0), Some(false));
        assert_eq!(flags.bit_at(1, 0, 0), Some(true));
        assert_eq!(flags.bit_at(1, 0, 1), Some(true));
        assert_eq!(flags.bit_at(1, 0, 2), Some(false));
        assert_eq!(flags.bit_at(2, 0, 0), None);
        assert_eq!(flags.bit_at(0, 0, 8), None);
    }

    #[test]
    fn the_flag_bits_are_named_and_the_static_block_reads_bits_one_and_two() {
        // Water (1) and no-flood (8) do not block; deep water (3) and a hand block (4 or 5) do.
        let samples: &'static [u8] = Box::leak(vec![1u8, 3, 4, 8, 5, 0].into_boxed_slice());
        let flags = Flags::new(Grid::from_samples(6, 1, false, samples)).expect("a flag map");
        assert_eq!(flags.water(0, 0), Some(true));
        assert_eq!(flags.deep_water(0, 0), Some(false));
        assert_eq!(flags.no_flood(0, 0), Some(false));
        // Shallow water alone does not block the walker.
        assert_eq!(flags.static_block(0, 0), Some(false));
        assert_eq!(flags.deep_water(1, 0), Some(true));
        assert_eq!(flags.static_block(1, 0), Some(true));
        assert_eq!(flags.blocked(2, 0), Some(true));
        assert_eq!(flags.static_block(2, 0), Some(true));
        assert_eq!(flags.no_flood(3, 0), Some(true));
        assert_eq!(flags.static_block(3, 0), Some(false));
        assert_eq!(flags.water(4, 0), Some(true));
        assert_eq!(flags.blocked(4, 0), Some(true));
        assert_eq!(flags.static_block(4, 0), Some(true));
        assert_eq!(flags.static_block(5, 0), Some(false));
        assert_eq!(flags.static_block(6, 0), None);
    }
}

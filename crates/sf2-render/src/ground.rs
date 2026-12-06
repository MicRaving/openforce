// SPDX-License-Identifier: GPL-3.0-or-later
//! The ground: the map's `f32` height grid as the renderer's terrain mesh
//! (`SF2-RENDER-GROUND`).
//!
//! The height grid's sample `(x, y)` stands at [`Sf2Basis::sample`]; the mesh is built by
//! `sf-render`'s `terrain_mesh_from_f32`, whose triangle diagonal alternates with the cell's
//! parity exactly as the engine's height query does (`src: 0x005195F0 [decomp]`), so the drawn
//! surface is the surface entities stand on (proved below against [`Terrain::height_at`]).
//!
//! A map that is not square (512x256 and 256x512 exist) is padded to the longer side by repeating
//! its edge height, and only the cells of the real map are drawn ([`GroundGrid::keep`]); the
//! ground's per-cell tables of the later material pass need a square.

use sf2_map::Terrain;
use sf_render::error::{err, ErrorKind, R};
use sf_render::terrain::{terrain_mesh_from_f32, MAX_GRID_SIDE};
use sf_render::{Mesh, TerrainScale};

use crate::basis::{Sf2Basis, CELL_SIZE};

/// The renderer scale of the ground: a cell is [`CELL_SIZE`], a height unit one world unit.
pub const SCALE: TerrainScale = TerrainScale {
    cell_size: CELL_SIZE,
    height_scale: 1.0,
};

/// The raw height steps per world unit of the quantised copy: the light map's unit (0.01 world
/// unit per step).
const RAW_PER_UNIT: f32 = 100.0;

/// The height field of a map, padded to a square.
#[derive(Debug, Clone, PartialEq)]
pub struct GroundGrid {
    width: u16,
    depth: u16,
    side: u16,
    /// `side * side` world heights, row-major (`y * side + x`).
    heights: Vec<f32>,
}

impl GroundGrid {
    /// Read the level-0 heights of the map's terrain and pad them to a square.
    ///
    /// # Errors
    ///
    /// A grid larger than the renderer's limit, smaller than 2x2, or holding a non-finite height.
    pub fn from_terrain(terrain: &Terrain<'_>) -> R<Self> {
        let size = |v: u32| {
            u16::try_from(v)
                .ok()
                .filter(|v| (2..=MAX_GRID_SIDE).contains(v))
                .ok_or_else(|| {
                    err(
                        ErrorKind::Limit,
                        format!("terrain side {v} is outside 2..={MAX_GRID_SIDE}"),
                    )
                })
        };
        let width = size(terrain.width())?;
        let depth = size(terrain.height())?;
        let side = width.max(depth);
        let mut heights = Vec::with_capacity(usize::from(side) * usize::from(side));
        for y in 0..side {
            for x in 0..side {
                let at = (
                    u32::from(x.min(width.saturating_sub(1))),
                    u32::from(y.min(depth.saturating_sub(1))),
                );
                let h = terrain
                    .sample(at.0, at.1)
                    .filter(|h| h.is_finite())
                    .ok_or_else(|| {
                        err(
                            ErrorKind::Parse,
                            format!("terrain sample {at:?} is missing or not a number"),
                        )
                    })?;
                heights.push(h);
            }
        }
        Ok(Self {
            width,
            depth,
            side,
            heights,
        })
    }

    /// Samples of the real map along `x`.
    #[must_use]
    pub fn width(&self) -> u16 {
        self.width
    }

    /// Samples of the real map along `z`.
    #[must_use]
    pub fn depth(&self) -> u16 {
        self.depth
    }

    /// The padded square's side: `max(width, depth)`.
    #[must_use]
    pub fn side(&self) -> u16 {
        self.side
    }

    /// The padded heights, `side * side`, row-major.
    #[must_use]
    pub fn heights(&self) -> &[f32] {
        &self.heights
    }

    /// The height of a real map sample.
    #[must_use]
    pub fn sample(&self, x: u16, y: u16) -> Option<f32> {
        if x >= self.width || y >= self.depth {
            return None;
        }
        self.heights
            .get(usize::from(y) * usize::from(self.side) + usize::from(x))
            .copied()
    }

    /// The lowest and highest height.
    #[must_use]
    pub fn range(&self) -> (f32, f32) {
        self.heights
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), h| {
                (lo.min(*h), hi.max(*h))
            })
    }

    /// Whether the quad whose lowest corner is sample `(x, y)` lies on the real map. The last row
    /// and column have no quad (the engine wraps there), and the padding draws nothing.
    #[must_use]
    pub fn keep(&self, x: usize, y: usize) -> bool {
        x + 1 < usize::from(self.width) && y + 1 < usize::from(self.depth)
    }

    /// The terrain mesh: one vertex per padded sample, two triangles per real cell.
    ///
    /// # Errors
    ///
    /// The renderer's own refusal of the grid.
    pub fn mesh(&self) -> R<Mesh> {
        let mut mesh =
            terrain_mesh_from_f32(self.side, self.side, &self.heights, SCALE, |x, y| {
                self.keep(x, y)
            })?;
        // The builder places vertex (x, y) at (x * cell, height, y * cell), which is
        // `Sf2Basis::sample`; the conversion stays the one place that decides it.
        for (i, vertex) in mesh.vertices.iter_mut().enumerate() {
            let side = usize::from(self.side);
            let (x, y) = ((i % side) as u32, (i / side) as u32);
            vertex.position = Sf2Basis::sample(x, y, vertex.position[1]);
        }
        Ok(mesh)
    }

    /// The heights as `u16` steps of 0.01 world unit, offset so that the lowest is at least 1:
    /// what the light map and the sun re-sweep read. They look only at height differences, so the
    /// offset changes nothing (proved below); the mesh keeps the true heights.
    ///
    /// # Errors
    ///
    /// A height range that does not fit `u16` steps.
    pub fn quantised(&self) -> R<Vec<u16>> {
        let (low, high) = self.range();
        let offset = (1.0 / RAW_PER_UNIT - low).max(0.0);
        if (high + offset) * RAW_PER_UNIT > f32::from(u16::MAX) {
            return Err(err(
                ErrorKind::Limit,
                format!("height range {low}..{high} does not fit 16-bit steps"),
            ));
        }
        Ok(self
            .heights
            .iter()
            .map(|h| ((h + offset) * RAW_PER_UNIT).round().max(1.0) as u16)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use sf2_map::TerrainLevels;
    use sf_render::{Lightmap, SceneLight};

    /// A deterministic pseudo-random height in `-8 .. 56`.
    fn noise(x: u32, y: u32) -> f32 {
        let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA6B);
        h ^= h >> 13;
        h = h.wrapping_mul(0xC2B2_AE35);
        (h >> 20) as f32 / 64.0 - 8.0
    }

    fn block(width: u32, depth: u32) -> (TerrainLevels, Vec<u8>) {
        let levels = TerrainLevels::new(width, depth).unwrap();
        let mut bytes = Vec::with_capacity(levels.bytes());
        for y in 0..depth {
            for x in 0..width {
                bytes.extend_from_slice(&noise(x, y).to_le_bytes());
            }
        }
        bytes.resize(levels.bytes(), 0);
        (levels, bytes)
    }

    fn terrain<'a>(levels: TerrainLevels, bytes: &'a [u8], w: u32, d: u32) -> Terrain<'a> {
        Terrain::new(levels, [w as f32 * CELL_SIZE, d as f32 * CELL_SIZE], bytes).unwrap()
    }

    /// The drawn height at `(x, z)`: barycentric in the mesh triangle that holds the point.
    fn drawn(mesh: &Mesh, width: u16, x: f32, z: f32) -> f32 {
        let (cx, cz) = ((x / CELL_SIZE) as usize, (z / CELL_SIZE) as usize);
        let first = (cz * (usize::from(width) - 1) + cx) * 6;
        // The triangle the point is deepest inside (near the diagonal both nearly contain it).
        let mut best = (f32::MIN, f32::NAN);
        for tri in mesh.indices[first..first + 6].chunks(3) {
            let p: Vec<[f32; 3]> = tri
                .iter()
                .map(|i| mesh.vertices[*i as usize].position)
                .collect();
            let det = (p[1][2] - p[2][2]) * (p[0][0] - p[2][0])
                + (p[2][0] - p[1][0]) * (p[0][2] - p[2][2]);
            let a =
                ((p[1][2] - p[2][2]) * (x - p[2][0]) + (p[2][0] - p[1][0]) * (z - p[2][2])) / det;
            let b =
                ((p[2][2] - p[0][2]) * (x - p[2][0]) + (p[0][0] - p[2][0]) * (z - p[2][2])) / det;
            let c = 1.0 - a - b;
            let inside = a.min(b).min(c);
            if inside > best.0 {
                best = (inside, a * p[0][1] + b * p[1][1] + c * p[2][1]);
            }
        }
        assert!(
            best.0 > -1e-3,
            "({x}, {z}) is in neither triangle of cell ({cx}, {cz})"
        );
        best.1
    }

    /// The triangle-diagonal parity: the mesh surface is the engine's height query, on a square
    /// and on both non-square shapes.
    #[test]
    fn the_drawn_surface_is_the_engines_height_query() {
        for (w, d) in [(16u32, 16u32), (24, 12), (12, 24)] {
            let (levels, bytes) = block(w, d);
            let terrain = terrain(levels, &bytes, w, d);
            let grid = GroundGrid::from_terrain(&terrain).unwrap();
            let mesh = grid.mesh().unwrap();
            for i in 0..4000u32 {
                let fx = ((i * 7919) % 10_007) as f32 / 10_007.0;
                let fz = ((i * 4271) % 9_973) as f32 / 9_973.0;
                let x = fx * (w - 1) as f32 * CELL_SIZE * 0.999;
                let z = fz * (d - 1) as f32 * CELL_SIZE * 0.999;
                let want = terrain.height_at(x, z).unwrap();
                let got = drawn(&mesh, grid.width(), x, z);
                assert!(
                    (want - got).abs() < 1e-3,
                    "{w}x{d} at {x},{z}: {got} vs {want}"
                );
            }
        }
    }

    #[test]
    fn a_non_square_map_is_padded_and_the_padding_draws_nothing() {
        let (levels, bytes) = block(12, 8);
        let terrain = terrain(levels, &bytes, 12, 8);
        let grid = GroundGrid::from_terrain(&terrain).unwrap();
        assert_eq!((grid.width(), grid.depth(), grid.side()), (12, 8, 12));
        // The padding repeats the last real row.
        assert_eq!(grid.heights()[11 * 12 + 3], noise(3, 7));
        let mesh = grid.mesh().unwrap();
        assert_eq!(mesh.vertices.len(), 144);
        assert_eq!(mesh.indices.len(), 11 * 7 * 6);
        let (lo, hi) = mesh
            .indices
            .iter()
            .map(|i| mesh.vertices[*i as usize].position)
            .fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), p| {
                (
                    [lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])],
                    [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])],
                )
            });
        assert_eq!(lo[0], 0.0);
        assert!((hi[0] - 11.0 * CELL_SIZE).abs() < 1e-4);
        assert!((hi[2] - 7.0 * CELL_SIZE).abs() < 1e-4);
    }

    /// The quantised copy is offset; the light map reads differences, so it is unchanged.
    #[test]
    fn the_light_map_of_the_offset_heights_equals_that_of_any_other_offset() {
        let (levels, bytes) = block(64, 64);
        let terrain = terrain(levels, &bytes, 64, 64);
        let grid = GroundGrid::from_terrain(&terrain).unwrap();
        let raw = grid.quantised().unwrap();
        let (low, _) = grid.range();
        assert!(low < 0.0, "the sample grid dips below zero");
        assert_eq!(raw.iter().copied().min(), Some(1));
        let shifted: Vec<u16> = raw.iter().map(|h| h + 3000).collect();
        let (_, params) = SceneLight::at_day_fraction(0.35);
        assert_eq!(
            Lightmap::compute(&raw, 64, &params),
            Lightmap::compute(&shifted, 64, &params)
        );
    }
}

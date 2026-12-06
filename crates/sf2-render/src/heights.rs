// SPDX-License-Identifier: GPL-3.0-or-later
//! The ground as the OpenForce camera reads it (`SF2-RENDER-HEIGHTS`).
//!
//! `sf-render`'s standard camera runs over a [`HeightGrid`]: a square whose side is a power of two,
//! raw `u16` heights in steps of [`HEIGHT_UNIT`] and none below zero. SF2 heights are floats that
//! go below zero, so the grid is raised by [`CameraGround::offset`] and padded by repeating the
//! edge. A caller runs the camera in this raised space and takes the offset off what comes out.
//! Camera game space is `(x, z, height)` of SF2's `(x, height, z)`: the swap `sf-render`'s own
//! [`sf_render::to_render`] makes, so no second axis conversion exists here.

use sf_render::error::{err, ErrorKind, R};
use sf_render::std_camera::{terrain_ray_hit, CELL_SIZE, HEIGHT_UNIT};
use sf_render::{HeightGrid, Vec3};

use crate::ground::GroundGrid;

/// The raised, padded height grid of a map.
#[derive(Debug, Clone)]
pub struct CameraGround {
    grid: HeightGrid,
    /// World units added to every SF2 height.
    offset: f32,
}

impl CameraGround {
    /// The camera grid of a map's ground: raised by `-min(height)` (never lowered), its side the
    /// next power of two of the ground's, the edge repeated.
    ///
    /// # Errors
    ///
    /// A height range that does not fit the grid's `u16` steps, or a side past the grid's limit.
    pub fn new(ground: &GroundGrid) -> R<Self> {
        let side = ground.side().checked_next_power_of_two().ok_or_else(|| {
            err(
                ErrorKind::Limit,
                "the ground is too large for a camera grid",
            )
        })?;
        let (low, high) = ground.range();
        let offset = (-low).max(0.0);
        if (high + offset) / HEIGHT_UNIT > f32::from(u16::MAX) {
            return Err(err(
                ErrorKind::Limit,
                format!("height range {low}..{high} does not fit 16-bit steps"),
            ));
        }
        let own = usize::from(ground.side());
        let last = own.saturating_sub(1);
        let heights = (0..usize::from(side))
            .flat_map(|y| (0..usize::from(side)).map(move |x| (x.min(last), y.min(last))))
            .map(|(x, y)| {
                let h = ground.heights().get(y * own + x).copied().unwrap_or(low);
                ((h + offset) / HEIGHT_UNIT)
                    .round()
                    .clamp(0.0, f32::from(u16::MAX)) as u16
            })
            .collect();
        Ok(Self {
            grid: HeightGrid::new(side, heights),
            offset,
        })
    }

    /// The grid the camera runs over (raised space).
    #[must_use]
    pub fn grid(&self) -> &HeightGrid {
        &self.grid
    }

    /// World units the grid stands above SF2's own heights.
    #[must_use]
    pub fn offset(&self) -> f32 {
        self.offset
    }

    /// A camera game-space point `(x, z, height)` raised into the grid's space.
    #[must_use]
    pub fn raise(&self, p: Vec3) -> Vec3 {
        Vec3::new(p.x, p.y, p.z + self.offset)
    }

    /// A point of the raised space back in SF2's heights, still game space.
    #[must_use]
    pub fn lower(&self, p: Vec3) -> Vec3 {
        Vec3::new(p.x, p.y, p.z - self.offset)
    }

    /// The SF2 height of the drawn surface under world `(x, z)`.
    #[must_use]
    pub fn height_at(&self, x: f32, z: f32) -> f32 {
        self.grid.surface_raw(x / CELL_SIZE, z / CELL_SIZE) * HEIGHT_UNIT - self.offset
    }

    /// Where a game-space ray in SF2 heights hits the ground, as a game-space point in SF2
    /// heights (the camera's own cell walk).
    #[must_use]
    pub fn ray_hit(&self, origin: Vec3, direction: Vec3, max_length: f32) -> Option<Vec3> {
        terrain_ray_hit(&self.grid, self.raise(origin), direction, max_length)
            .map(|hit| self.lower(hit))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;
    use sf2_map::{Terrain, TerrainLevels};

    fn rough(x: u32, y: u32) -> f32 {
        -25.0 + ((x * 7 + y * 13) % 29) as f32 * 0.37
    }

    fn plane(x: u32, y: u32) -> f32 {
        -25.0 + 0.5 * x as f32 + 0.25 * y as f32
    }

    fn ground(
        width: u32,
        depth: u32,
        height: fn(u32, u32) -> f32,
    ) -> (GroundGrid, Vec<u8>, TerrainLevels) {
        let levels = TerrainLevels::new(width, depth).unwrap();
        let mut bytes = Vec::new();
        for y in 0..depth {
            for x in 0..width {
                let h = height(x, y);
                bytes.extend_from_slice(&h.to_le_bytes());
            }
        }
        bytes.resize(levels.bytes(), 0);
        let terrain = Terrain::new(
            levels,
            [width as f32 * CELL_SIZE, depth as f32 * CELL_SIZE],
            &bytes,
        )
        .unwrap();
        (GroundGrid::from_terrain(&terrain).unwrap(), bytes, levels)
    }

    #[test]
    fn the_raised_grid_reads_the_engines_height_and_round_trips() {
        for (w, d) in [(16u32, 16u32), (24, 12), (12, 24)] {
            let (ground, bytes, levels) = ground(w, d, rough);
            let terrain =
                Terrain::new(levels, [w as f32 * CELL_SIZE, d as f32 * CELL_SIZE], &bytes).unwrap();
            let camera = CameraGround::new(&ground).unwrap();
            assert!(camera.grid().size().is_power_of_two());
            assert!(camera.offset() > 24.9);
            for i in 0..500u32 {
                let x = (i * 37 % 101) as f32 / 101.0 * (w - 1) as f32 * CELL_SIZE * 0.999;
                let z = (i * 53 % 97) as f32 / 97.0 * (d - 1) as f32 * CELL_SIZE * 0.999;
                let want = terrain.height_at(x, z).unwrap();
                let got = camera.height_at(x, z);
                assert!((want - got).abs() < 0.02, "{w}x{d} ({x},{z}) {got} {want}");
            }
            let p = Vec3::new(1.0, 2.0, 3.0);
            assert!((camera.lower(camera.raise(p)) - p).length() < 1e-4);
        }
    }

    #[test]
    fn a_ray_from_above_hits_at_the_ground_height() {
        // On a plane every triangulation of the cells is the same surface.
        let (ground, ..) = ground(16, 16, plane);
        let camera = CameraGround::new(&ground).unwrap();
        let (x, z) = (7.3, 9.1);
        let hit = camera
            .ray_hit(Vec3::new(x, z, 100.0), Vec3::new(0.01, 0.01, -1.0), 0.0)
            .unwrap();
        let want = -25.0 + 0.5 * hit.x / CELL_SIZE + 0.25 * hit.y / CELL_SIZE;
        assert!((hit.z - want).abs() < 0.02, "{hit:?} {want}");
        assert!(
            (hit.x - x).abs() < 2.0 && (hit.y - z).abs() < 2.0,
            "{hit:?}"
        );
    }
}

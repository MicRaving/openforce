// SPDX-License-Identifier: GPL-3.0-or-later
//! The figure's selection ring as the engine builds it (`docs/spec/UI-01.md`
//! UI-01-299): a flat torus in the scene, hidden by the scene's depth.
//!
//! The engine's mouse-over effect (0x00887F30) builds one mesh per ring radius (0x00B08E20): a
//! torus of radius `max(1, select size) * 0.5` with a tube of radius 0.05, white vertices, between
//! 20 and 40 segments round the ring (growing with the radius) and 8 round the tube. It places it
//! at the entity's own position, 0.1 above it, squashes it to 0.66 in height and tints it with
//! the category's colour. The torus is rigid and level: it does not follow the ground, and what
//! stands in front of it hides it. So its centre is the figure's own, as the floor ring's under
//! it is, and it is closed wherever nothing is in front.

use super::draw::{EffectBatch, FxVertex};
use crate::math::Vec3;
use crate::scene::Blend;
use crate::std_camera::to_render;

/// The radius of the torus's tube, world units (0x00887F30 passes 0x3D4CCCCD to 0x00B08E20).
pub const RING_TUBE: f32 = 0.05;
/// The torus's height as a share of its tube (0x00887F30 scales the vertical axis by 0.66).
pub const RING_SQUASH: f32 = 0.66;
/// How far the torus's centre stands above a figure's or a map object's position (0x00887F30).
pub const RING_LIFT: f32 = 0.1;
/// The same for a building: the entry's kind byte 2 (0x00887F30, UI-01-299).
pub const BUILDING_RING_LIFT: f32 = 0.65;
/// The segments round the tube.
const TUBE_SEGMENTS: usize = 8;

/// The segments round a ring of `radius` (0x00887F30: `(radius - 0.5) / 4.5 * 20 + 20`, held
/// within 20..=40).
pub fn ring_segments(radius: f32) -> usize {
    let n = (radius - 0.5) / 4.5 * 20.0 + 20.0;
    n.clamp(20.0, 40.0) as usize
}

/// One selection ring of this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundRing {
    /// The marked thing's own position, game space (x, y, z up).
    pub at: [f32; 3],
    /// The ring's radius, world units (to the middle of the tube).
    pub radius: f32,
    /// The category's colour as the screen shows it, with its alpha.
    pub rgba: [u8; 4],
    /// How far the torus's centre stands above `at` ([`RING_LIFT`], [`BUILDING_RING_LIFT`]).
    pub lift: f32,
}

impl GroundRing {
    /// The torus's triangles, game space, each wound so that `(b - a) x (c - a)` points out of
    /// the tube.
    pub fn triangles(&self) -> Vec<[f32; 3]> {
        let round = ring_segments(self.radius);
        let point = |i: usize, j: usize| {
            let a = (i % round) as f32 / round as f32 * std::f32::consts::TAU;
            let b = (j % TUBE_SEGMENTS) as f32 / TUBE_SEGMENTS as f32 * std::f32::consts::TAU;
            let r = self.radius + RING_TUBE * b.cos();
            [
                self.at[0] + r * a.cos(),
                self.at[1] + r * a.sin(),
                self.at[2] + self.lift + RING_TUBE * b.sin() * RING_SQUASH,
            ]
        };
        let mut out = Vec::with_capacity(round * TUBE_SEGMENTS * 6);
        for i in 0..round {
            for j in 0..TUBE_SEGMENTS {
                let (a, b, c, d) = (
                    point(i, j),
                    point(i + 1, j),
                    point(i + 1, j + 1),
                    point(i, j + 1),
                );
                out.extend_from_slice(&[a, b, c, a, c, d]);
            }
        }
        out
    }
}

impl EffectBatch {
    /// Add the frame's selection rings, seen from `eye` (game space): one run after the effects,
    /// in the white layer. The torus is a z-buffered body as every mesh part with the engine's
    /// default material is (UI-01-299): it is tested against the scene's depth **and** writes
    /// its own, its faces turned away from the eye are not drawn, and its colour is blended with
    /// its alpha - so each pixel takes the ring's tint once.
    pub fn push_rings(&mut self, rings: &[GroundRing], eye: [f32; 3]) {
        let eye = Vec3::from_array(eye);
        let first = self.vertices.len() as u32;
        for ring in rings {
            let linear = |c: u8| (f32::from(c) / 255.0).powf(crate::math::DISPLAY_GAMMA);
            let [r, g, b, a] = ring.rgba;
            let colour = [linear(r), linear(g), linear(b), f32::from(a) / 255.0];
            let points = ring.triangles();
            let (faces, _) = points.as_chunks::<3>();
            for face in faces {
                let [a, b, c] = face.map(Vec3::from_array);
                if (b - a).cross(c - a).dot(eye - a) <= 0.0 {
                    continue;
                }
                // Render space: x, height, y (as the effects' own vertices).
                self.vertices.extend([a, b, c].map(|p| FxVertex {
                    position: to_render(p).to_array(),
                    uv: [0.5, 0.5],
                    colour,
                    layer: 0.0,
                    fog: 0.0,
                }));
            }
        }
        let count = self.vertices.len() as u32 - first;
        if count > 0 {
            // The effect pass's solid run: alpha-blended, depth tested and written.
            self.runs.push((Blend::Opaque, first, count));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(radius: f32) -> GroundRing {
        GroundRing {
            at: [10.0, 20.0, 3.0],
            radius,
            rgba: [120, 196, 140, 255],
            lift: RING_LIFT,
        }
    }

    /// UI-01-299: the torus is level, centred on the thing's own position, closed all
    /// the way round and never draped.
    #[test]
    fn the_ring_is_a_level_closed_torus_on_the_things_own_position() {
        let t = ring(0.5).triangles();
        assert_eq!(t.len(), 20 * TUBE_SEGMENTS * 6);
        let n = t.len() as f32;
        let mean = t.iter().fold([0.0f32; 3], |s, p| {
            [s[0] + p[0] / n, s[1] + p[1] / n, s[2] + p[2] / n]
        });
        assert!((mean[0] - 10.0).abs() < 1e-3 && (mean[1] - 20.0).abs() < 1e-3);
        assert!((mean[2] - 3.1).abs() < 1e-3, "lifted 0.1: {}", mean[2]);
        for p in &t {
            let r = (p[0] - 10.0).hypot(p[1] - 20.0);
            assert!((0.45 - 1e-4..=0.55 + 1e-4).contains(&r), "radius {r}");
            assert!(
                (p[2] - 3.1).abs() <= RING_TUBE * RING_SQUASH + 1e-4,
                "{p:?}"
            );
        }
        // Closed: every eighth of the turn has triangles.
        for k in 0..8 {
            assert!(t.iter().any(|p| {
                let a = (p[1] - 20.0)
                    .atan2(p[0] - 10.0)
                    .rem_euclid(std::f32::consts::TAU);
                (a / (std::f32::consts::TAU / 8.0)) as usize % 8 == k
            }));
        }
    }

    #[test]
    fn a_buildings_ring_stands_higher() {
        let mut r = ring(2.0);
        r.lift = BUILDING_RING_LIFT;
        let t = r.triangles();
        let mean = t.iter().map(|p| p[2]).sum::<f32>() / t.len() as f32;
        assert!((mean - 3.65).abs() < 1e-3, "{mean}");
    }

    #[test]
    fn the_segments_grow_with_the_radius_between_twenty_and_forty() {
        assert_eq!(ring_segments(0.5), 20);
        assert_eq!(ring_segments(0.9), 21);
        assert_eq!(ring_segments(2.75), 30);
        assert_eq!(ring_segments(12.0), 40);
        assert_eq!(ring_segments(0.2), 20);
    }

    #[test]
    fn the_rings_join_the_batch_as_one_depth_writing_run_of_their_near_faces() {
        let mut batch = EffectBatch::default();
        let eye = [10.0, 20.0, 103.0];
        batch.push_rings(&[], eye);
        assert!(batch.runs.is_empty());
        batch.push_rings(&[ring(0.5), ring(0.9)], eye);
        // From straight above, the upper half of each tube: four of its eight strips.
        assert_eq!(batch.runs, vec![(Blend::Opaque, 0, (20 + 21) * 24)]);
        let middle = 3.0 + RING_LIFT - 1e-4;
        assert!(batch.vertices.iter().all(|v| v.position[1] >= middle));
        assert!(batch
            .vertices
            .iter()
            .all(|v| v.layer == 0.0 && v.colour[3] == 1.0));
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! **Tall beams** at Lighting Extreme (ours, owner 2026-12-08; RENDER-01-R37-xlight37-1).
//!
//! The data draws some beams as a cylinder stretched a hundred units into the sky (`Obelisk`,
//! `ObeliskBeam`). From a close camera it passes beside the eye and reads as a translucent slab
//! over the whole screen. At Extreme such a beam still starts at its foot, but fades with its
//! height and towards the eye. Its two rings are too coarse to carry that, so its triangles
//! are cut into bands. Nothing here runs below Extreme.

use super::movie::Frame;
use crate::camera::Camera;
use crate::math::Vec3;

/// A mesh whose z axis is drawn at least this long (world units) is a tall beam. The monuments'
/// eye beams are 10 long and stay as they are; the obelisk's is 100.
pub const MIN_LENGTH: f32 = 20.0;
/// The height above its foot up to which a beam is whole...
pub const FADE_FROM: f32 = 3.0;
/// ...and from which nothing of it is left: the obelisk's crystal floats 6.4 above the foot of
/// its beam, so the beam is gone about as far again above the crystal.
pub const FADE_TO: f32 = 15.0;
/// The height of one band of a cut beam.
const BAND: f32 = 2.5;
/// The share of the camera's focus distance within which the beam is gone, and from which it
/// is whole again.
const NEAR: [f32; 2] = [0.35, 0.85];

/// A corner of a triangle: its mesh position and its texture coordinate.
pub type Corner = ([f32; 3], [f32; 2]);

/// One tall beam in the frame.
#[derive(Clone, Copy, Debug)]
pub struct Beam {
    /// The mesh's lowest z, and mesh units per world unit along z.
    low: f32,
    per_unit: f32,
    /// The world height of its foot (game space, z).
    foot: f32,
    eye: Vec3,
    focus: f32,
}

impl Beam {
    /// The beam `frame` makes of a mesh spanning `z`, or `None` when it is not a tall one
    /// standing upright.
    pub fn of(frame: &Frame, z: [f32; 2], camera: &Camera) -> Option<Beam> {
        let [low, high] = z;
        let scale = frame.axis_length(2);
        let length = (high - low) * scale;
        if !(length.is_finite() && length >= MIN_LENGTH) {
            return None;
        }
        let foot = frame.point([0.0, 0.0, low])[2];
        let top = frame.point([0.0, 0.0, high])[2];
        // Upright: a long thing lying along the ground is no beam.
        if top - foot < 0.7 * length {
            return None;
        }
        Some(Beam {
            low,
            per_unit: 1.0 / scale,
            foot,
            eye: camera.eye,
            focus: (camera.target - camera.eye).length(),
        })
    }

    /// What is left of the beam at world height `height` and render-space point `at`.
    pub fn fade(&self, height: f32, at: Vec3) -> f32 {
        let smooth = |a: f32, b: f32, v: f32| {
            let t = ((v - a) / (b - a).max(1e-3)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let up = 1.0 - smooth(FADE_FROM, FADE_TO, height - self.foot);
        let near = smooth(
            NEAR[0] * self.focus,
            NEAR[1] * self.focus,
            (at - self.eye).length(),
        );
        up * near
    }

    /// Cut `triangle` into bands up to [`FADE_TO`] and hand every corner of the pieces to
    /// `out`, three a triangle. What stands higher is dropped.
    pub fn slice(&self, triangle: [Corner; 3], mut out: impl FnMut([f32; 3], [f32; 2])) {
        let bands = (FADE_TO / BAND).ceil() as u32;
        for band in 0..bands {
            let from = self.low + (band as f32 * BAND) * self.per_unit;
            let to = self.low + (((band + 1) as f32 * BAND).min(FADE_TO)) * self.per_unit;
            let cut = clip(&clip(&triangle, from, 1.0), to, -1.0);
            let Some((first, rest)) = cut.split_first() else {
                continue;
            };
            for pair in rest.windows(2) {
                let [b, c] = pair else {
                    continue;
                };
                for (p, uv) in [first, b, c] {
                    out(*p, *uv);
                }
            }
        }
    }
}

/// The part of the polygon on the side `sign` of the plane `z = at`.
fn clip(polygon: &[Corner], at: f32, sign: f32) -> Vec<Corner> {
    let mut out = Vec::with_capacity(polygon.len() + 1);
    for (i, a) in polygon.iter().enumerate() {
        let Some(b) = polygon.get((i + 1) % polygon.len()) else {
            continue;
        };
        let (da, db) = ((a.0[2] - at) * sign, (b.0[2] - at) * sign);
        if da >= 0.0 {
            out.push(*a);
        }
        if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
            let t = da / (da - db);
            let mix = |x: f32, y: f32| x + (y - x) * t;
            out.push((
                [
                    mix(a.0[0], b.0[0]),
                    mix(a.0[1], b.0[1]),
                    mix(a.0[2], b.0[2]),
                ],
                [mix(a.1[0], b.1[0]), mix(a.1[1], b.1[1])],
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_tall_beam_is_cut_into_bands_that_keep_its_area_and_fade_out() {
        let beam = Beam {
            low: 0.0,
            per_unit: 0.01,
            foot: 2.0,
            eye: Vec3::new(0.0, 40.0, 0.0),
            focus: 40.0,
        };
        // One triangle of a hundred-unit cylinder: the base 1 wide, the tip at the top.
        let triangle = [
            ([0.0, 0.0, 0.0], [0.0, 0.0]),
            ([1.0, 0.0, 0.0], [1.0, 0.0]),
            ([0.0, 0.0, 1.0], [0.0, 1.0]),
        ];
        let mut corners = Vec::new();
        beam.slice(triangle, |p, uv| corners.push((p, uv)));
        let area: f32 = corners
            .as_chunks::<3>()
            .0
            .iter()
            .map(|[a, b, c]| {
                let u = (b.0[0] - a.0[0], b.0[2] - a.0[2]);
                let v = (c.0[0] - a.0[0], c.0[2] - a.0[2]);
                (u.0 * v.1 - u.1 * v.0).abs() * 0.5
            })
            .sum();
        let kept = 0.5 * (1.0 - (1.0 - FADE_TO * 0.01).powi(2));
        assert!((area - kept).abs() < 1e-4, "{area} {kept}");
        assert!(corners.iter().all(|c| c.0[2] <= FADE_TO * 0.01 + 1e-5));
        assert!(corners.iter().all(|c| (c.0[2] - c.1[1]).abs() < 1e-5));
        let ground = Vec3::new(0.0, 2.0, 0.0);
        assert!((beam.fade(2.0, ground) - 1.0).abs() < 1e-5);
        assert_eq!(beam.fade(2.0 + FADE_TO, ground), 0.0);
        assert_eq!(beam.fade(2.0, Vec3::new(0.0, 39.0, 0.0)), 0.0);
    }
}

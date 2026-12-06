// SPDX-License-Identifier: GPL-3.0-or-later
//! The game camera: OpenForce's standard camera over the SF2 map's raised height grid
//! (`SF2-RENDER-HEIGHTS`).
//!
//! The standard camera runs in the grid's space, which stands [`CameraGround::offset`] above SF2's
//! heights. This module keeps everything outside in SF2 heights: the view it hands out, the pick
//! ray and the aim calls. Camera game space `(x, y, z)` is SF2 `(x, z, height)`.

use sf2_render::heights::CameraGround;
use sf_render::std_camera::{HeroPose, View, ZoomOutcome, CELL_SIZE};
use sf_render::{StdCamera, Vec3};

/// The pixels a mouse press may move and still count as a click.
pub const CLICK_SLOP: f32 = 6.0;

/// The camera of a run.
#[derive(Debug, Clone)]
pub struct CameraRig {
    /// The standard camera. Its `target` is SF2 `(x, z)`.
    pub std: StdCamera,
}

/// A map's size in world units along SF2 `x` and `z`.
#[must_use]
pub fn map_extent(size: (u16, u16)) -> [f32; 2] {
    [
        f32::from(size.0.saturating_sub(1)) * CELL_SIZE,
        f32::from(size.1.saturating_sub(1)) * CELL_SIZE,
    ]
}

impl CameraRig {
    /// A camera on the SF2 point `(x, z)`.
    #[must_use]
    pub fn new(target: [f32; 2]) -> Self {
        Self {
            std: StdCamera::new(target),
        }
    }

    /// Keep the target on the map.
    pub fn clamp(&mut self, size: (u16, u16)) {
        for (axis, limit) in self.std.target.iter_mut().zip(map_extent(size)) {
            *axis = if axis.is_finite() {
                axis.clamp(0.0, limit)
            } else {
                limit / 2.0
            };
        }
    }

    /// The view, in SF2 heights.
    #[must_use]
    pub fn view(&self, ground: &CameraGround) -> View {
        let mut view = self.std.view(ground.grid());
        view.eye = ground.lower(view.eye);
        view
    }

    /// The SF2 `(x, z)` of the ground under a pixel, or `None` where the ray leaves the map.
    #[must_use]
    pub fn ground_at_pixel(
        &self,
        ground: &CameraGround,
        size: (u16, u16),
        pixel: (f32, f32),
        viewport: (u32, u32),
    ) -> Option<[f32; 2]> {
        let view = self.view(ground);
        let (origin, direction) = view.pick_ray(pixel.0, pixel.1, viewport.0, viewport.1);
        let hit = ground.ray_hit(origin, direction, 0.0)?;
        let [width, depth] = map_extent(size);
        ((0.0..=width).contains(&hit.x) && (0.0..=depth).contains(&hit.y)).then_some([hit.x, hit.y])
    }

    /// The pixel the SF2 point `(x, height, z)` shows at, or `None` behind the eye.
    #[must_use]
    pub fn project(
        &self,
        ground: &CameraGround,
        point: [f32; 3],
        viewport: (u32, u32),
    ) -> Option<(f32, f32)> {
        self.view(ground).project(
            Vec3::new(point[0], point[2], point[1]),
            viewport.0,
            viewport.1,
        )
    }

    /// One wheel event: positive notches (away from the user) zoom in. `hero` allows the closest
    /// step to hand over to the third-person camera and back.
    pub fn wheel(&mut self, notches: f32, hero: Option<HeroPose>) {
        if !notches.is_finite() || notches == 0.0 {
            return;
        }
        let count = notches.abs().round().clamp(1.0, 4.0) as u32;
        for _ in 0..count {
            if self.std.zoom_with_hero(-notches.signum(), hero) != ZoomOutcome::Stepped {
                break;
            }
        }
    }

    /// Third person: the pivot follows the avatar standing at SF2 `position`.
    pub fn follow(&mut self, ground: &CameraGround, position: [f32; 3]) {
        if !self.std.third_person {
            return;
        }
        let height = ground.height_at(position[0], position[2]) + ground.offset();
        self.std.follow([position[0], position[2]], height, None);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use sf2_map::{Terrain, TerrainLevels};
    use sf2_render::GroundGrid;

    use super::*;

    const SIDE: u32 = 64;

    /// A gentle slope that lies below zero, as SF2 maps do.
    fn ground() -> CameraGround {
        let levels = TerrainLevels::new(SIDE, SIDE).unwrap();
        let mut bytes = Vec::new();
        for y in 0..SIDE {
            for x in 0..SIDE {
                let h = -25.0 + 0.2 * x as f32 + 0.1 * y as f32;
                bytes.extend_from_slice(&h.to_le_bytes());
            }
        }
        bytes.resize(levels.bytes(), 0);
        let terrain = Terrain::new(
            levels,
            [SIDE as f32 * CELL_SIZE, SIDE as f32 * CELL_SIZE],
            &bytes,
        )
        .unwrap();
        CameraGround::new(&GroundGrid::from_terrain(&terrain).unwrap()).unwrap()
    }

    fn rig() -> CameraRig {
        CameraRig::new([40.0, 40.0])
    }

    #[test]
    fn the_view_is_in_sf2_heights_above_a_ground_below_zero() {
        let ground = ground();
        assert!(ground.offset() > 20.0);
        let view = rig().view(&ground);
        let below = ground.height_at(view.eye.x, view.eye.y);
        assert!(view.eye.z > below, "{} above {below}", view.eye.z);
        // The eye is not the raised grid's: it stands near the real ground, not the offset above.
        assert!(view.eye.z < below + 60.0);
    }

    #[test]
    fn a_projected_ground_point_picks_itself_back_in_both_camera_modes() {
        let ground = ground();
        let viewport = (1280, 720);
        let size = (SIDE as u16, SIDE as u16);
        let mut third = rig();
        third.std.enter_third_person(HeroPose {
            position: [40.0, 40.0],
            facing: [0.0, 1.0],
        });
        third.follow(&ground, [40.0, 0.0, 40.0]);
        for camera in [rig(), third] {
            for (x, z) in [(40.0f32, 40.0f32), (43.0, 45.0), (37.5, 41.0)] {
                let point = [x, ground.height_at(x, z), z];
                let pixel = camera.project(&ground, point, viewport).unwrap();
                let back = camera
                    .ground_at_pixel(&ground, size, pixel, viewport)
                    .unwrap();
                assert!(
                    (back[0] - x).abs() < 0.2 && (back[1] - z).abs() < 0.2,
                    "{back:?} for {x},{z}"
                );
            }
        }
    }

    #[test]
    fn a_pick_into_the_sky_or_off_the_map_is_nothing() {
        let ground = ground();
        let mut camera = rig();
        camera.std.pitch = 0.3;
        let size = (SIDE as u16, SIDE as u16);
        assert_eq!(
            camera.ground_at_pixel(&ground, size, (640.0, 1.0), (1280, 720)),
            None
        );
        // A map a few cells wide: the hit beyond it does not count.
        assert_eq!(
            rig().ground_at_pixel(&ground, (4, 4), (640.0, 360.0), (1280, 720)),
            None
        );
    }

    #[test]
    fn the_target_stays_on_the_map_and_the_wheel_steps_the_zoom() {
        let mut camera = CameraRig::new([-5.0, f32::NAN]);
        camera.clamp((65, 65));
        assert!(camera.std.target[0].abs() < 1e-6);
        assert!((camera.std.target[1] - 64.0 * CELL_SIZE / 2.0).abs() < 1e-3);
        let start = camera.std.step;
        camera.wheel(-1.0, None);
        assert_eq!(camera.std.step, start + 1);
        camera.wheel(1.0, None);
        assert_eq!(camera.std.step, start);
        camera.wheel(0.0, None);
        assert_eq!(camera.std.step, start);
    }
}

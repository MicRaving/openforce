// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's orbit camera: right-drag rotates, middle-drag moves the map, the wheel zooms.
//!
//! The game's camera (`sf_render::std_camera::StdCamera`) is the player's camera: it eases, it
//! auto-norths, it keeps a ground clearance and it hands over to third person. None of that suits
//! a modeller, who wants to point the eye at a cell and keep it there. The editor therefore owns
//! its own orbit camera and turns it into the renderer's [`Camera`] — the renderer's camera is
//! deliberately not part of the sim (`crates/sf-render/src/camera.rs`), so a second camera policy
//! costs the game nothing.
//!
//! # The two exact drags (WP-E-r55, e-mapview)
//!
//! Both drags keep the **ground point under the pointer at the press** exactly under the pointer
//! for the whole drag, at any pitch because both are solved, not accumulated:
//!
//! * **Middle drag** ([`OrbitCamera::pan_pinned`]) — the camera translates in the ground plane
//!   only. The ray through the pointer is `eye + s * u`; the eye must become `ground - s * u`, so
//!   the shift is `t = ground - eye - s * u` with `s = (ground.y - eye.y) / u.y`. `t.y` is zero by
//!   construction, so the camera keeps its height and the grabbed point lands on the new pixel.
//! * **Right drag** ([`OrbitCamera::rotate_pinned`]) — yaw and pitch change, the eye walks on the
//!   sphere of the distance it had to the pivot, and the pivot keeps its screen pixel: the eye is
//!   put back at `pivot - d * u'`, where `u'` is the ray through the same pixel in the new basis
//!   and `d` the old distance to the pivot. The look-at target follows the eye at the old
//!   eye-to-target distance.
//!
//! The units are the renderer's: one cell is [`CELL_SIZE`] units across, one raw height unit is
//! [`HEIGHT_UNIT`] (the engine's scale, `docs/spec/CAM-01.md`).

use sf_render::camera::Camera;
use sf_render::math::Vec3;
use sf_render::std_camera::{far, near, CELL_SIZE, HEIGHT_UNIT};

/// The closest the eye may come to its target, world units.
pub const MIN_DISTANCE: f32 = 6.0;
/// The furthest the eye may go, world units (a 1024-cell map is 1433 units across).
pub const MAX_DISTANCE: f32 = 2400.0;
/// The pitch limits, radians: never level with the horizon, never past straight down.
pub const MIN_PITCH: f32 = -1.55;
pub const MAX_PITCH: f32 = -0.12;
/// Radians of yaw per pixel dragged with the right button.
pub const YAW_PER_PIXEL: f32 = 0.008;
/// Radians of pitch per pixel dragged with the right button.
pub const PITCH_PER_PIXEL: f32 = 0.006;
/// World units of pan per pixel dragged with the middle button, times the distance / 100
/// (the fallback when the press ray misses the ground).
pub const PAN_PER_PIXEL: f32 = 0.0025;
/// The vertical field of view, degrees.
pub const FOV_Y_DEGREES: f32 = 50.0;

/// An orbit camera over a map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitCamera {
    /// The point the eye looks at, in cell coordinates (x, y) and raw height units.
    pub target: [f32; 3],
    /// Radians about the vertical; 0 looks north (+y).
    pub yaw: f32,
    /// Radians; negative looks down.
    pub pitch: f32,
    /// Eye-to-target distance, world units.
    pub distance: f32,
}

impl OrbitCamera {
    /// A camera over a map of `side` cells, looking at its middle from the south.
    pub fn over_map(side: u16) -> Self {
        let middle = f32::from(side) * 0.5;
        // Far enough that a 256-cell map fills a 1600-pixel window.
        let distance = (f32::from(side) * 1.6).clamp(MIN_DISTANCE, MAX_DISTANCE);
        Self {
            target: [middle, middle, 0.0],
            yaw: 0.0,
            pitch: -0.75,
            distance,
        }
    }

    /// Put the target on a cell at a raw height.
    pub fn look_at_cell(&mut self, x: f32, y: f32, raw: u16) {
        self.target = [x, y, f32::from(raw) * HEIGHT_UNIT];
    }

    /// Drag with the right button: yaw and pitch about the target.
    ///
    /// The viewport uses [`Self::rotate_pinned`] instead, which turns about the ground point
    /// under the pointer; this plain form turns about the target and is the fallback when the
    /// press ray hit no ground (the pointer was over the sky).
    pub fn rotate(&mut self, dx: f32, dy: f32) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        self.yaw -= dx * YAW_PER_PIXEL;
        self.pitch = (self.pitch - dy * PITCH_PER_PIXEL).clamp(MIN_PITCH, MAX_PITCH);
    }

    /// Drag with the middle button: the target moves in the ground plane, along the camera's own
    /// right and forward axes, so a drag moves the map with the pointer.
    ///
    /// The viewport uses [`Self::pan_pinned`] instead, which keeps the grabbed ground point
    /// exactly under the pointer; this plain form is the fallback when the press ray hit no
    /// ground, and it moves the map at the camera's scale (a pixel does not name a distance
    /// without a ground point).
    pub fn pan(&mut self, dx: f32, dy: f32) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let scale = PAN_PER_PIXEL * self.distance;
        let (sy, cy) = self.yaw.sin_cos();
        // Game space: x east, y north; the camera's right is (cy, -sy) and its forward on the
        // ground is (-sy, -cy) for a yaw of 0 looking north.
        let right = (cy, -sy);
        let forward = (-sy, -cy);
        self.target[0] += (-dx * right.0 + dy * forward.0) * scale;
        self.target[1] += (-dx * right.1 + dy * forward.1) * scale;
        self.clamp_target(None);
    }

    /// The wheel: a zoom factor, `factor < 1` moves in.
    pub fn zoom(&mut self, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        self.distance = (self.distance * factor).clamp(MIN_DISTANCE, MAX_DISTANCE);
    }

    /// Keep the target inside the map (`side` cells), with a little overscan so the edge is
    /// reachable.
    pub fn clamp_target(&mut self, side: Option<u16>) {
        if let Some(side) = side {
            let max = f32::from(side);
            self.target[0] = self.target[0].clamp(-8.0, max + 8.0);
            self.target[1] = self.target[1].clamp(-8.0, max + 8.0);
        }
        if !self.target[2].is_finite() {
            self.target[2] = 0.0;
        }
    }

    /// The eye in renderer space (x east, y up, z south).
    pub fn eye(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let forward = Vec3::new(-sy * cp, sp, -cy * cp);
        let target = self.target_render();
        target - forward.scale(self.distance)
    }

    /// The target in renderer space.
    pub fn target_render(&self) -> Vec3 {
        Vec3::new(
            self.target[0] * CELL_SIZE,
            self.target[2],
            self.target[1] * CELL_SIZE,
        )
    }

    /// The renderer's camera for this orbit.
    pub fn camera(&self) -> Camera {
        let mut camera =
            Camera::look_at(self.eye(), self.target_render(), Vec3::Y).with_clip(near(), far());
        camera.fov_y_degrees = FOV_Y_DEGREES;
        camera
    }

    /// The camera's screen basis for a viewport: the eye, the forward, right and up axes, the
    /// vertical half-field tangent and the viewport's aspect.
    fn basis(&self, width: u32, height: u32) -> (Vec3, Vec3, Vec3, Vec3, f32, f32) {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let camera = self.camera();
        let eye = camera.eye;
        let forward = (camera.target - camera.eye).normalize_or(Vec3::new(0.0, -1.0, 0.0));
        // The renderer is left-handed (`Mat4::look_at`: `right = up x forward`). The cross
        // product the other way round mirrors every pick in screen x, so a placement landed at the
        // mirror image of the cursor (WP-E-r58, e-placefix).
        let right = Vec3::Y
            .cross(forward)
            .normalize_or(Vec3::new(1.0, 0.0, 0.0));
        let up = forward.cross(right);
        let tan_half = (camera.fov_y_radians() * 0.5).tan();
        (eye, forward, right, up, tan_half, w / h)
    }

    /// A ray through a viewport pixel (top-left origin) in renderer space: origin, direction.
    pub fn ray(&self, px: f32, py: f32, width: u32, height: u32) -> (Vec3, Vec3) {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let (eye, forward, right, up, tan_half, aspect) = self.basis(width, height);
        let nx = (2.0 * px / w - 1.0) * tan_half * aspect;
        let ny = (1.0 - 2.0 * py / h) * tan_half;
        let dir = (forward + right.scale(nx) + up.scale(ny)).normalize_or(forward);
        (eye, dir)
    }

    /// Where a renderer-space point lands on the viewport, in pixels (top-left origin); `None`
    /// when it is behind the eye. (The shell uses it for pointer work and the tests for the exact
    /// drags; the panels here need no projection.)
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn screen_of(&self, world: Vec3, size: [u32; 2]) -> Option<(f32, f32)> {
        let (width, height) = (size[0], size[1]);
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let (eye, forward, right, up, tan_half, aspect) = self.basis(width, height);
        let to_point = world - eye;
        let depth = to_point.dot(forward);
        if depth <= 1e-3 || !depth.is_finite() {
            return None;
        }
        let nx = to_point.dot(right) / (depth * tan_half * aspect);
        let ny = to_point.dot(up) / (depth * tan_half);
        Some(((nx + 1.0) * 0.5 * w, (1.0 - ny) * 0.5 * h))
    }

    /// Middle-drag, exact: move the camera so that `ground` (renderer space, the point grabbed
    /// at the press) sits exactly under the viewport pixel `pixel` of a viewport `size`.
    ///
    /// The translation is solved, not stepped: with the ray direction `u` through the pixel, the
    /// eye has to become `ground - s * u` with `s = (ground.y - eye.y) / u.y`, so the shift has no
    /// vertical part and the camera keeps its height. Returns `false` (and moves nothing) when the
    /// pixel's ray does not look at the ground at all (a level or upward pitch).
    pub fn pan_pinned(&mut self, ground: Vec3, pixel: [f32; 2], size: [u32; 2]) -> bool {
        let [px, py] = pixel;
        if !ground.is_finite() || !px.is_finite() || !py.is_finite() {
            return false;
        }
        let (eye, dir) = self.ray(px, py, size[0], size[1]);
        if dir.y > -1e-4 {
            return false;
        }
        let s = (ground.y - eye.y) / dir.y;
        if !s.is_finite() || s <= 0.0 {
            return false;
        }
        let shift = ground - eye - dir.scale(s);
        if !shift.is_finite() {
            return false;
        }
        self.target[0] += shift.x / CELL_SIZE;
        self.target[1] += shift.z / CELL_SIZE;
        true
    }

    /// Right-drag, exact: turn yaw and pitch by `delta` pixels about `pivot` (renderer space, the
    /// ground point grabbed at the press), which keeps its screen pixel `press`: the eye walks on
    /// the sphere it had to the pivot and the look-at target follows at the old eye-to-target
    /// distance.
    ///
    /// Returns `false` (and turns nothing) when the pivot is not in front of the eye or the
    /// numbers are not finite. The pitch clamp still applies, as in [`Self::rotate`]; a pivot
    /// whose pixel would need a pitch outside the clamp stays as close as the clamp allows.
    pub fn rotate_pinned(
        &mut self,
        pivot: Vec3,
        delta: [f32; 2],
        press: [f32; 2],
        size: [u32; 2],
    ) -> bool {
        let [dx, dy] = delta;
        let [px, py] = press;
        if !pivot.is_finite() || !dx.is_finite() || !dy.is_finite() {
            return false;
        }
        if !px.is_finite() || !py.is_finite() {
            return false;
        }
        let (eye_old, _, _, _, _, _) = self.basis(size[0], size[1]);
        let radius = (pivot - eye_old).length();
        if !radius.is_finite() || radius < MIN_DISTANCE * 0.25 {
            return false;
        }
        let yaw = self.yaw - dx * YAW_PER_PIXEL;
        let pitch = (self.pitch - dy * PITCH_PER_PIXEL).clamp(MIN_PITCH, MAX_PITCH);
        if !yaw.is_finite() || !pitch.is_finite() {
            return false;
        }
        self.yaw = yaw;
        self.pitch = pitch;
        // The probe camera has the new basis; its eye is still the old one, so its ray through
        // the pivot's pixel is the direction the eye has to back off along.
        let (_, u) = self.ray(px, py, size[0], size[1]);
        let eye = pivot - u.scale(radius);
        if !eye.is_finite() {
            return false;
        }
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let forward = Vec3::new(-sy * cp, sp, -cy * cp);
        let target = eye + forward.scale(self.distance);
        if !target.is_finite() {
            return false;
        }
        self.target = [target.x / CELL_SIZE, target.z / CELL_SIZE, target.y];
        true
    }

    /// The ground point under a viewport pixel (renderer space): the ray's own point at the
    /// height of the cell it hits.
    ///
    /// [`sf_render::std_camera::ray_vs_heightfield`] answers the cell; the point on the ray at
    /// that cell's own height is the grab the exact drags keep under the pointer. `None` when the
    /// ray leaves the map, hits nothing or the cell has no height.
    pub fn ground_point(
        &self,
        pixel: [f32; 2],
        size: [u32; 2],
        grid: &sf_render::std_camera::HeightGrid,
    ) -> Option<Vec3> {
        let [px, py] = pixel;
        let (eye, dir) = self.ray(px, py, size[0], size[1]);
        let to_grid = |v: Vec3| Vec3::new(v.x / CELL_SIZE, v.z / CELL_SIZE, v.y / HEIGHT_UNIT);
        let (x, y) =
            sf_render::std_camera::ray_vs_heightfield(grid, to_grid(eye), to_grid(dir), 0.0)?;
        let raw = grid.raw(i32::from(x), i32::from(y))?;
        let level = f32::from(raw) * HEIGHT_UNIT;
        if dir.y.abs() < 1e-6 {
            return None;
        }
        let s = (level - eye.y) / dir.y;
        if !s.is_finite() || s <= 0.0 {
            return None;
        }
        let point = eye + dir.scale(s);
        point.is_finite().then_some(point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eye_orbits_the_target_at_the_distance() {
        let mut camera = OrbitCamera::over_map(64);
        for (yaw, pitch) in [(0.0, -0.75), (1.2, -0.4), (-2.0, -1.2)] {
            camera.yaw = yaw;
            camera.pitch = pitch;
            let eye = camera.eye();
            let target = camera.target_render();
            let d = (eye - target).length();
            assert!((d - camera.distance).abs() < 1e-3, "distance {d}");
            assert!(eye.y > target.y, "the eye is above the target");
        }
    }

    #[test]
    fn the_ray_through_the_centre_points_at_the_target() {
        let camera = OrbitCamera::over_map(64);
        let (eye, dir) = camera.ray(800.0, 450.0, 1600, 900);
        let to_target = (camera.target_render() - eye).normalize_or(Vec3::Y);
        assert!(dir.dot(to_target) > 0.999, "dot {}", dir.dot(to_target));
    }

    #[test]
    fn the_zoom_and_the_pitch_are_bounded() {
        let mut camera = OrbitCamera::over_map(64);
        for _ in 0..100 {
            camera.zoom(0.5);
        }
        assert!(
            (camera.distance - MIN_DISTANCE).abs() < 1e-3,
            "{}",
            camera.distance
        );
        for _ in 0..100 {
            camera.zoom(2.0);
        }
        assert!(
            (camera.distance - MAX_DISTANCE).abs() < 1e-2,
            "{}",
            camera.distance
        );
        // A drag down (positive dy) looks further down, a drag up looks towards the horizon.
        camera.rotate(0.0, 10_000.0);
        assert_eq!(camera.pitch, MIN_PITCH);
        camera.rotate(0.0, -10_000.0);
        assert_eq!(camera.pitch, MAX_PITCH);
    }

    #[test]
    fn a_pan_keeps_the_target_inside_the_map() {
        let mut camera = OrbitCamera::over_map(32);
        camera.pan(100_000.0, 100_000.0);
        camera.clamp_target(Some(32));
        assert!(camera.target[0].abs() <= 40.0 && camera.target[1].abs() <= 40.0);
    }

    /// Where the ray through a pixel meets the plane `y = point.y + slope * (x - point.x)`.
    fn hit_plane(
        camera: &OrbitCamera,
        px: f32,
        py: f32,
        w: u32,
        h: u32,
        point: Vec3,
        slope: f32,
    ) -> Vec3 {
        let (eye, dir) = camera.ray(px, py, w, h);
        let s = (point.y + slope * (eye.x - point.x) - eye.y) / (dir.y - slope * dir.x);
        assert!(s > 0.0, "the ray looks at the plane");
        eye + dir.scale(s)
    }

    #[test]
    fn a_pinned_pan_keeps_the_grabbed_point_under_the_pointer() {
        let (w, h) = (1600u32, 900u32);
        for (slope, pitch) in [(0.0f32, -0.75f32), (0.5, -0.55), (-0.4, -1.1)] {
            let mut camera = OrbitCamera::over_map(256);
            camera.pitch = pitch;
            let grabbed = hit_plane(&camera, 500.0, 300.0, w, h, Vec3::ZERO, slope);
            let height_before = camera.target[2];
            for (dx, dy) in [
                (120.0f32, 40.0f32),
                (-60.0, 15.0),
                (0.0, -200.0),
                (300.0, 90.0),
            ] {
                let (px, py) = (500.0 + dx, 300.0 + dy);
                assert!(
                    camera.pan_pinned(grabbed, [px, py], [w, h]),
                    "the pan solves for slope {slope}"
                );
                let (sx, sy) = camera
                    .screen_of(grabbed, [w, h])
                    .expect("the grabbed point is in front of the eye");
                assert!(
                    (sx - px).abs() <= 0.5 && (sy - py).abs() <= 0.5,
                    "slope {slope}: grabbed point re-projects to ({sx}, {sy}), pointer \
                     ({px}, {py})"
                );
            }
            assert!(
                (camera.target[2] - height_before).abs() < 1e-4,
                "a pan keeps the camera's height"
            );
        }
    }

    #[test]
    fn a_pinned_rotation_keeps_the_pivot_pixel_and_its_distance() {
        let (w, h) = (1280u32, 720u32);
        for (slope, px, py) in [(0.0f32, 900.0f32, 500.0f32), (0.3, 300.0, 650.0)] {
            let mut camera = OrbitCamera::over_map(256);
            camera.pitch = -0.8;
            let pivot = hit_plane(&camera, px, py, w, h, Vec3::new(20.0, 1.0, 20.0), slope);
            let before = {
                let (eye, _) = camera.ray(px, py, w, h);
                (pivot - eye).length()
            };
            for (dx, dy) in [(40.0f32, 0.0f32), (-15.0, 12.0), (0.0, -18.0), (25.0, 6.0)] {
                assert!(
                    camera.rotate_pinned(pivot, [dx, dy], [px, py], [w, h]),
                    "the rotation solves for slope {slope}"
                );
                let (sx, sy) = camera
                    .screen_of(pivot, [w, h])
                    .expect("the pivot is in front of the eye");
                assert!(
                    (sx - px).abs() <= 0.5 && (sy - py).abs() <= 0.5,
                    "slope {slope}: pivot re-projects to ({sx}, {sy}), grabbed at ({px}, {py})"
                );
                let (eye, _) = camera.ray(px, py, w, h);
                let now = (pivot - eye).length();
                assert!(
                    (now - before).abs() <= 0.05,
                    "the eye stays on its sphere: {before} -> {now}"
                );
            }
        }
    }

    #[test]
    fn the_pinned_drags_refuse_a_ray_that_misses_the_ground() {
        let mut camera = OrbitCamera::over_map(64);
        // Looking up: no pixel ray reaches the ground, so a pan solves nothing.
        camera.pitch = -0.12;
        let far_above = Vec3::new(0.0, 10_000.0, 0.0);
        let before = camera;
        assert!(!camera.pan_pinned(far_above, [800.0, 100.0], [1600, 900]));
        assert_eq!(camera, before, "a refused pan moves nothing");
        assert!(!camera.pan_pinned(Vec3::new(f32::NAN, 0.0, 0.0), [10.0, 10.0], [1600, 900]));
        assert!(!camera.rotate_pinned(Vec3::ZERO, [f32::NAN, 0.0], [10.0, 10.0], [1600, 900]));
    }

    /// Where the renderer's own view-projection draws a renderer-space point, in pixels.
    fn drawn_pixel(camera: &OrbitCamera, world: Vec3, w: u32, h: u32) -> (f32, f32) {
        let clip = camera
            .camera()
            .view_projection(w as f32 / h as f32)
            .transform_point4(world);
        let (nx, ny) = (clip[0] / clip[3], clip[1] / clip[3]);
        ((nx + 1.0) * 0.5 * w as f32, (1.0 - ny) * 0.5 * h as f32)
    }

    #[test]
    fn a_pick_lands_where_the_renderer_draws_the_ground_point_both_axes() {
        // The ground point of a pixel, drawn by the renderer's real (left-handed) matrices, must
        // come back to the same pixel: x and y, at several yaws (WP-E-r58 placement fix).
        let (w, h) = (1600u32, 900u32);
        let grid = sf_render::std_camera::HeightGrid::flat(128, 1_000);
        for yaw in [0.0f32, 0.9, -2.0, 3.0] {
            let mut camera = OrbitCamera::over_map(128);
            camera.yaw = yaw;
            for (px, py) in [
                (650.0f32, 480.0f32),
                (950.0, 480.0),
                (800.0, 560.0),
                (900.0, 400.0),
            ] {
                let point = camera
                    .ground_point([px, py], [w, h], &grid)
                    .expect("the ray hits the flat map");
                let (sx, sy) = drawn_pixel(&camera, point, w, h);
                assert!(
                    (sx - px).abs() < 1.0 && (sy - py).abs() < 1.0,
                    "yaw {yaw}: pixel ({px}, {py}) -> point drawn at ({sx}, {sy})"
                );
                let (ox, oy) = camera.screen_of(point, [w, h]).expect("in front");
                assert!((ox - sx).abs() < 1.0 && (oy - sy).abs() < 1.0);
            }
        }
    }

    #[test]
    fn a_picked_cell_projects_back_near_the_cursor() {
        // The cell a pick names, placed with `object_transform` and drawn by the renderer, sits
        // within one cell of the cursor on the left and the right of the view alike.
        let (w, h) = (1600u32, 900u32);
        let grid = sf_render::std_camera::HeightGrid::flat(128, 1_000);
        let camera = OrbitCamera::over_map(128);
        for px in [600.0f32, 800.0, 1000.0] {
            let (eye, dir) = camera.ray(px, 500.0, w, h);
            let to_grid = |v: Vec3| Vec3::new(v.x / CELL_SIZE, v.z / CELL_SIZE, v.y / HEIGHT_UNIT);
            let (cx, cy) =
                sf_render::std_camera::ray_vs_heightfield(&grid, to_grid(eye), to_grid(dir), 0.0)
                    .expect("the ray hits");
            let at = sf_render::objects::object_transform(sf_game::Cell::new(cx, cy), 10.0, 0)
                .transform_point(Vec3::ZERO);
            let (sx, _) = drawn_pixel(&camera, at, w, h);
            assert!(
                (sx - px).abs() < 40.0,
                "cursor x {px}: the cell draws at {sx}"
            );
        }
    }

    #[test]
    fn the_ground_point_of_a_flat_map_lies_on_the_ray_and_the_cell_height() {
        let camera = OrbitCamera::over_map(64);
        let grid = sf_render::std_camera::HeightGrid::flat(64, 1_000);
        let (eye, dir) = camera.ray(700.0, 400.0, 1400, 800);
        let point = camera
            .ground_point([700.0, 400.0], [1400, 800], &grid)
            .expect("the centre ray hits the flat map");
        assert!(
            (point.y - 10.0).abs() < 1e-3,
            "the cell's height: {}",
            point.y
        );
        let on_ray = point - eye;
        assert!(
            on_ray.normalize_or(Vec3::Y).dot(dir) > 0.9999,
            "the point is on the press ray"
        );
        // The pixel round-trips.
        let (sx, sy) = camera.screen_of(point, [1400, 800]).expect("in front");
        assert!((sx - 700.0).abs() < 0.5 && (sy - 400.0).abs() < 0.5);
        assert!(camera
            .ground_point([10_000.0, 10_000.0], [1400, 800], &grid)
            .is_none());
    }
}

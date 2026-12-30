// SPDX-License-Identifier: GPL-3.0-or-later
//! The standard in-game camera and terrain picking (`docs/spec/CAM-01.md`).
//!
//! # Coordinates
//!
//! The camera works in **game space**: x east, y north, z up, in world units (one map cell is
//! 1.4 units, one raw height unit is 0.01). Yaw 0 looks north (+y). The renderer's scene is
//! Y-up and left-handed, so [`to_render`] swaps y and z; that swap is a reflection, which is what
//! turns the right-handed game space into the renderer's left-handed one without mirroring the map.
//!
//! # What is implemented
//!
//! * the third-person ("RPG") camera the standard camera hands over to (CAM-01-11, CAM-01-14);
//! * the four zoom steps and their distance / pitch tables (CAM-01-02, -03);
//! * the per-frame easing `t = dt / (dt + ease_seconds)` and auto-north (CAM-01-04);
//! * the eye placement on the terrain-smoothed probe height (`smooth_height`), the truncated and
//!   masked eye cell, the `min_clearance` ground clearance and its push (CAM-01-05);
//! * `Move` with the keyboard, wheel and border-scroll inputs, including the slope correction of
//!   zoom steps 1 and 2 (CAM-01-06);
//! * `Rotate` (CAM-01-07) and the field of view / clip planes (CAM-01-08);
//! * the terrain pick by ray march over the height field (CAM-01-09).
//!
//! # What is not
//!
//! T-001 carries no map heights, so the smoothing and the clearance were measured on a real map
//! instead: `the_standard_eye_on_greyfells_slopes_keeps_the_engines_probe_and_clearance` walks
//! 6,348 standard views over Greyfell (all three zoom steps, every 11th cell) and checks the probe
//! height against the +/-30-cell weighted mean, the eye's base as a rounded raw unit under the view
//! ray, and the clamp's 5.0 clearance; 266 of the sampled views fire the clearance push. The
//! third-person pivot's offsets and its drawn placement are `0x007D9DF0`'s and `0x0086E2F0`'s
//! (CAM-01-14); the two pull-in rays' offsets past the eye are a stand-in (CAM-01-14, "Round 69").

use crate::camera::Camera;
use crate::math::Vec3;
use sf_config::{self as cfg, camera};

/// World units per map cell (CAM-01 "Units and conventions").
///
/// **Stays a constant** (`docs/MODS.md` 6.5): the renderer's projection and the simulation's cell
/// math must agree, so a local file must not be able to pull them apart.
pub const CELL_SIZE: f32 = 1.4;
/// World units per raw height unit. Stays a constant for the same reason as [`CELL_SIZE`].
pub const HEIGHT_UNIT: f32 = 0.01;

// The view's tunable numbers (zoom steps, easing, input scales, clearances, clip planes) are
// `sf_config::camera` keys: `docs/CONFIG-REFERENCE.md` lists them with their defaults, and a
// `tuning.conf` may change any of them. Each was this module's `pub const` before round 47; a run
// without a tuning file reads the same value through [`tune`].

/// A camera tuning value: the installed one, else its registry default (the value this module
/// shipped with).
fn tune(key: cfg::Key) -> f32 {
    cfg::f32(key)
}

/// The near clip plane the game's camera uses (`sf_config`'s `camera.near`, CAM-01-08). Public so
/// a caller that builds its own `Camera` (the editor's viewport) uses the engine's plane, which
/// became a tunable in round 47.
pub fn near() -> f32 {
    tune(camera::NEAR)
}

/// The far clip plane the game's camera uses (`sf_config`'s `camera.far`, CAM-01-08).
pub fn far() -> f32 {
    tune(camera::FAR)
}

const ZOOM_EPSILON: f32 = 1.19e-7;
/// The number of zoom steps: the length of `camera.zoom_distance` and `camera.zoom_pitch_degrees`
/// (the registry refuses a list of another length, so the two cannot drift).
pub const STEP_COUNT: usize = 4;
const PI: f32 = std::f32::consts::PI;

/// A game-space point to the renderer's Y-up space.
pub fn to_render(p: Vec3) -> Vec3 {
    Vec3::new(p.x, p.z, p.y)
}

/// Wrap an angle into `[-pi, pi)`, as the engine's angle object does (0x005E6CB0): a value at
/// or above pi loses 2*pi, one below -pi gains it, so +pi becomes -pi and -pi stays -pi.
pub fn wrap_angle(a: f32) -> f32 {
    if !a.is_finite() {
        return 0.0;
    }
    let mut a = a % (2.0 * PI);
    if a >= PI {
        a -= 2.0 * PI;
    } else if a < -PI {
        a += 2.0 * PI;
    }
    a
}

/// The horizontal field of view in radians for a viewport (CAM-01-08).
pub fn horizontal_fov(width: u32, height: u32) -> f32 {
    if height == 0 {
        return 0.8;
    }
    let a = (((width as f32) * 0.5 / height as f32) / 0.647_464).atan();
    (a - 0.8) * 1.6 + 0.8
}

/// The map's height field, row-major, one raw `u16` per cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeightGrid {
    size: u16,
    heights: Vec<u16>,
    /// Per-cell terrain tile id (byte 5 of the engine's 6-byte cell record, MAP-01-02); empty
    /// when the caller has no tile data, in which case every cell counts as tiled (CAM-01-05).
    tiles: Vec<u8>,
    /// Extra raw height a figure stands higher than the terrain, per cell (an object's walkable
    /// surface, [`crate::walk`]); empty when none. The terrain itself ignores it.
    lift: Vec<u16>,
}

impl HeightGrid {
    /// A grid of `size x size` cells; missing heights read as 0.
    pub fn new(size: u16, heights: Vec<u16>) -> Self {
        Self {
            size,
            heights,
            tiles: Vec::new(),
            lift: Vec::new(),
        }
    }

    /// Attach the per-cell terrain tile ids (the cell record's byte 5, MAP-01-02): id 0 is "no
    /// tile" and the camera's terrain smoothing skips those cells (CAM-01-05, MAP-01-05).
    pub fn with_tiles(mut self, tiles: Vec<u8>) -> Self {
        self.tiles = tiles;
        self
    }

    /// A cell's terrain tile id, `None` outside the map or when the grid carries no tile array.
    pub fn tile(&self, x: i32, y: i32) -> Option<u8> {
        let side = i32::from(self.size);
        if x < 0 || y < 0 || x >= side || y >= side {
            return None;
        }
        let index = (y as usize) * usize::from(self.size) + x as usize;
        self.tiles.get(index).copied()
    }

    /// The engine's cell-index mask (`terrain+0x38`): the map side is a power of two, so the mask
    /// is `size - 1`. It folds a coordinate into the grid instead of clamping it (CAM-01-05).
    fn mask(&self) -> i32 {
        i32::from(self.size).wrapping_sub(1)
    }

    /// The extra raw height a figure standing on cell `(x, y)` is lifted by (0 for none).
    pub fn lift_raw(&self, x: u16, y: u16) -> u16 {
        let index = usize::from(y) * usize::from(self.size) + usize::from(x);
        self.lift.get(index).copied().unwrap_or(0)
    }

    /// Lift the figures of cell `(x, y)` by `raw` height units; cells outside the map are
    /// ignored.
    pub fn set_lift(&mut self, x: u16, y: u16, raw: u16) {
        if x >= self.size || y >= self.size {
            return;
        }
        let cells = usize::from(self.size) * usize::from(self.size);
        if self.lift.len() != cells {
            self.lift = vec![0; cells];
        }
        let index = usize::from(y) * usize::from(self.size) + usize::from(x);
        if let Some(slot) = self.lift.get_mut(index) {
            *slot = raw;
        }
    }

    /// A flat grid at one raw height.
    pub fn flat(size: u16, raw: u16) -> Self {
        Self::new(size, vec![raw; usize::from(size) * usize::from(size)])
    }

    /// Move one cell's ground: the engine flattens a building's footprint when it is placed
    /// (0x006D6FB0) and the height field the camera and figures read has to follow. Cells outside
    /// the map are ignored.
    pub fn set_raw(&mut self, x: u16, y: u16, raw: u16) {
        if x >= self.size || y >= self.size {
            return;
        }
        let index = usize::from(y) * usize::from(self.size) + usize::from(x);
        if let Some(slot) = self.heights.get_mut(index) {
            *slot = raw;
        }
    }

    pub fn size(&self) -> u16 {
        self.size
    }

    /// The raw height of a cell, `None` outside the map.
    pub fn raw(&self, x: i32, y: i32) -> Option<u16> {
        let side = i32::from(self.size);
        if x < 0 || y < 0 || x >= side || y >= side {
            return None;
        }
        let index = (y as usize) * usize::from(self.size) + x as usize;
        Some(self.heights.get(index).copied().unwrap_or(0))
    }

    /// The raw height under a grid position, nearest cell, clamped to the map.
    pub fn raw_clamped(&self, gx: f32, gy: f32) -> u16 {
        let max = i32::from(self.size) - 1;
        let x = (gx.round() as i32).clamp(0, max.max(0));
        let y = (gy.round() as i32).clamp(0, max.max(0));
        self.raw(x, y).unwrap_or(0)
    }

    /// The raw height a grid coordinate reads the way the standard camera's eye does (CAM-01-05):
    /// the coordinate is truncated and masked (`trunc(g) & mask`), **not** rounded and clamped, so
    /// a position outside the map folds to the other edge of the grid instead of the nearest edge
    /// cell. This is the clearance and clamp read; the smoothing probe has its own truncated index.
    pub fn raw_masked(&self, gx: f32, gy: f32) -> u16 {
        if self.size == 0 {
            return 0;
        }
        let mask = self.mask();
        let x = (gx as i32) & mask;
        let y = (gy as i32) & mask;
        let index = (y as usize) * usize::from(self.size) + x as usize;
        self.heights.get(index).copied().unwrap_or(0)
    }

    /// The raw terrain height at a grid position (cell units, fractions allowed) on the
    /// triangle mesh the engine draws: each cell is split along its `(0,0)-(1,1)` diagonal when
    /// `x + y` is even and along `(1,0)-(0,1)` when it is odd (the engine's height query,
    /// 0x0087BC50; [`crate::terrain`] builds the same triangles). Positions outside the map clamp
    /// to its edge.
    pub fn surface_raw(&self, gx: f32, gy: f32) -> f32 {
        let max = f32::from(self.size.saturating_sub(1));
        let (gx, gy) = (gx.clamp(0.0, max), gy.clamp(0.0, max));
        let (x0, y0) = (gx.floor(), gy.floor());
        let (fx, fy) = (gx - x0, gy - y0);
        let at = |dx: f32, dy: f32| f32::from(self.raw_clamped(x0 + dx, y0 + dy));
        let even = (x0 as i64 + y0 as i64) & 1 == 0;
        if even {
            if fy < fx {
                // Triangle (0,0), (1,0), (1,1).
                at(0.0, 0.0)
                    + (at(1.0, 0.0) - at(0.0, 0.0)) * fx
                    + (at(1.0, 1.0) - at(1.0, 0.0)) * fy
            } else {
                // Triangle (0,0), (0,1), (1,1).
                at(0.0, 0.0)
                    + (at(1.0, 1.0) - at(0.0, 1.0)) * fx
                    + (at(0.0, 1.0) - at(0.0, 0.0)) * fy
            }
        } else if fx + fy < 1.0 {
            // Triangle (0,0), (1,0), (0,1).
            at(0.0, 0.0) + (at(1.0, 0.0) - at(0.0, 0.0)) * fx + (at(0.0, 1.0) - at(0.0, 0.0)) * fy
        } else {
            // Triangle (1,1), (0,1), (1,0).
            at(1.0, 1.0)
                + (at(0.0, 1.0) - at(1.0, 1.0)) * (1.0 - fx)
                + (at(1.0, 0.0) - at(1.0, 1.0)) * (1.0 - fy)
        }
    }

    /// The terrain height in world units at a world position, bilinear between cell corners (the
    /// renderer's mesh interpolates the same way).
    pub fn world_height(&self, wx: f32, wy: f32) -> f32 {
        let max = f32::from(self.size.saturating_sub(1));
        let gx = (wx / CELL_SIZE).clamp(0.0, max);
        let gy = (wy / CELL_SIZE).clamp(0.0, max);
        let (x0, y0) = (gx.floor(), gy.floor());
        let (fx, fy) = (gx - x0, gy - y0);
        let at = |dx: f32, dy: f32| f32::from(self.raw_clamped(x0 + dx, y0 + dy));
        let top = at(0.0, 0.0) * (1.0 - fx) + at(1.0, 0.0) * fx;
        let bottom = at(0.0, 1.0) * (1.0 - fx) + at(1.0, 1.0) * fx;
        (top * (1.0 - fy) + bottom * fy) * HEIGHT_UNIT
    }
}

/// The eye and the basis it looks with, in game space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub eye: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    /// The scripted cutscene camera's `SetViewAngles(fx, fy)` lens (0x007E9CC0, CAM-01-08), when
    /// the program set one: it replaces the standard camera's field of view for this view.
    pub view_angles: Option<(f32, f32)>,
}

impl View {
    /// The horizontal half-tangent this view projects with: the standard camera's viewport fov,
    /// or the cutscene lens's own angle.
    fn tan_half_h(&self, width: u32, height: u32) -> f32 {
        match self.view_angles {
            // The engine's frustum is `tan(fx/2)` wide and `tan(fy/2)/aspect` tall (0x007E9CC0).
            // A camera has one field of view; the vertical is the one applied (every shipped
            // program sets the pair equal), so the horizontal follows the window aspect.
            Some((_, fy)) => {
                let tan = (fy * 0.5).tan();
                if tan.is_finite() && tan > 1.0e-4 {
                    tan
                } else {
                    (horizontal_fov(width, height) * 0.5).tan()
                }
            }
            None => (horizontal_fov(width, height) * 0.5).tan(),
        }
    }

    /// The renderer camera for this view at a viewport size.
    pub fn render_camera(&self, width: u32, height: u32) -> Camera {
        let aspect = if height > 0 {
            width as f32 / height as f32
        } else {
            4.0 / 3.0
        };
        let tan_half_h = self.tan_half_h(width, height);
        let fov_y = 2.0 * (tan_half_h / aspect.max(1e-3)).atan();
        let eye = to_render(self.eye);
        let mut camera = Camera::look_at(eye, eye + to_render(self.forward), to_render(self.up))
            .with_clip(tune(camera::NEAR), tune(camera::FAR));
        camera.fov_y_degrees = fov_y.to_degrees();
        camera
    }

    /// The pixel (top-left origin) a game-space point shows at, or `None` when it is behind the
    /// eye. The inverse of [`View::pick_ray`].
    pub fn project(&self, point: Vec3, width: u32, height: u32) -> Option<(f32, f32)> {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let d = point - self.eye;
        let depth = d.dot(self.forward);
        if depth <= 1e-4 {
            return None;
        }
        let tan_h = self.tan_half_h(width, height);
        let tan_v = tan_h / (w / h);
        let nx = d.dot(self.right) / (depth * tan_h);
        let ny = d.dot(self.up) / (depth * tan_v);
        Some(((nx + 1.0) * 0.5 * w, (1.0 - ny) * 0.5 * h))
    }

    /// The half tangents of this view's frustum at a viewport size, `(horizontal, vertical)`,
    /// the pair [`View::project`] maps a point with: `|x| <= depth * tan_h`, `|y| <= depth * tan_v`.
    pub fn half_tangents(&self, width: u32, height: u32) -> (f32, f32) {
        let tan_h = self.tan_half_h(width, height);
        let aspect = if height > 0 {
            width as f32 / height as f32
        } else {
            4.0 / 3.0
        };
        (tan_h, tan_h / aspect.max(1e-3))
    }

    /// The world-space ray through a pixel (top-left origin): origin and unit direction.
    pub fn pick_ray(&self, px: f32, py: f32, width: u32, height: u32) -> (Vec3, Vec3) {
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let nx = 2.0 * px / w - 1.0;
        let ny = 1.0 - 2.0 * py / h;
        let tan_h = self.tan_half_h(width, height);
        let tan_v = tan_h / (w / h);
        let dir = self.forward + self.right.scale(nx * tan_h) + self.up.scale(ny * tan_v);
        (self.eye, dir.normalize_or(self.forward))
    }
}

/// The standard camera's state (CAM-01-02).
#[derive(Clone, Debug, PartialEq)]
pub struct StdCamera {
    /// The point orbited, game-space world units (z is unused by the eye).
    pub target: [f32; 2],
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub step: usize,
    pub scroll_speeds: [f32; 2],
    /// `AutoNorth` (CAM-01-04).
    pub auto_north: bool,
    /// Set by the input layer while the user rotates.
    pub rotating: bool,
    /// `FreezeRotation`.
    pub frozen: bool,
    /// `InvertZoomKey`.
    pub invert_zoom: bool,
    /// `InvertMouselook`: flips the pitch of the third-person look.
    pub invert_look: bool,
    /// Third person (the "RPG camera", mode 2): the camera follows a pivot on the hero.
    pub third_person: bool,
    /// Third person: the pitch the user asked for; the view eases to it.
    pub look_pitch: f32,
    /// Third person: the pivot's height, game-space world units.
    pub pivot_z: f32,
    /// The tangent of half the horizontal field of view the last [`StdCamera::set_viewport`]
    /// installed (the engine's `(cos, -sin)` pair at camera +0x1A0): the eye probe's terrain
    /// smoothing measures its footprint with it (CAM-01-05).
    pub half_fov_tan: f32,
}

/// What a zoom input did (CAM-01-03, CAM-01-11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomOutcome {
    /// A step changed or nothing happened.
    Stepped,
    /// The standard camera handed over to the third-person camera.
    EnteredThirdPerson,
    /// The third-person camera handed back to the standard camera.
    LeftThirdPerson,
}

/// Where the hero is, for the hand-over between the two camera modes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeroPose {
    /// Game-space world position.
    pub position: [f32; 2],
    /// The way the hero faces, as a game-plane vector (any length).
    pub facing: [f32; 2],
}

impl StdCamera {
    /// A camera on a world position at the default step, as the game starts (CAM-01-02).
    pub fn new(target: [f32; 2]) -> Self {
        let step = cfg::usize(camera::DEFAULT_ZOOM_STEP).min(STEP_COUNT - 1);
        Self {
            target,
            yaw: 0.0,
            pitch: step_pitch(step),
            distance: step_distance(step),
            step,
            scroll_speeds: cfg::f32_array::<2>(camera::SCROLL_SPEEDS),
            auto_north: true,
            rotating: false,
            frozen: false,
            invert_zoom: false,
            invert_look: false,
            third_person: false,
            look_pitch: tune(camera::THIRD_PITCH_DEGREES).to_radians(),
            pivot_z: tune(camera::THIRD_PIVOT_HEIGHT),
            half_fov_tan: (horizontal_fov(1920, 1080) * 0.5).tan(),
        }
    }

    /// A camera centred on a map cell.
    pub fn at_cell(x: u16, y: u16) -> Self {
        Self::new([f32::from(x) * CELL_SIZE, f32::from(y) * CELL_SIZE])
    }

    /// One zoom input (CAM-01-03): negative zooms in, positive out. Returns `true` when a zoom-in
    /// was refused because the camera is already at the closest step.
    pub fn zoom(&mut self, input: f32) -> bool {
        let z = if self.invert_zoom { -input } else { input };
        if z < -ZOOM_EPSILON {
            if self.step == 0 {
                return true;
            }
            self.step -= 1;
        } else if z > ZOOM_EPSILON {
            self.step = (self.step + 1).min(STEP_COUNT - 1);
        }
        false
    }

    /// A zoom input with the hand-over of CAM-01-11: a zoom-in the closest standard step refuses
    /// switches to third person when the hero is within [`HANDOVER_RANGE`] of the target; a
    /// zoom-out in third person switches back, on the hero's position at distance
    /// [`RETURN_DISTANCE`] (step 0).
    pub fn zoom_with_hero(&mut self, input: f32, hero: Option<HeroPose>) -> ZoomOutcome {
        if self.third_person {
            let z = if self.invert_zoom { -input } else { input };
            if z > ZOOM_EPSILON {
                self.leave_third_person(hero.map(|h| h.position));
                return ZoomOutcome::LeftThirdPerson;
            }
            return ZoomOutcome::Stepped;
        }
        if self.zoom(input) {
            if let Some(hero) = hero {
                let near = (hero.position[0] - self.target[0])
                    .hypot(hero.position[1] - self.target[1])
                    < tune(camera::HANDOVER_RANGE);
                if near {
                    self.enter_third_person(hero);
                    return ZoomOutcome::EnteredThirdPerson;
                }
            }
        }
        ZoomOutcome::Stepped
    }

    /// Switch to the third-person camera behind `hero`, looking the way it faces: the distance
    /// and pitch take the mode's values at once (CAM-01-14).
    pub fn enter_third_person(&mut self, hero: HeroPose) {
        let [fx, fy] = hero.facing;
        if fx.hypot(fy) > 1e-6 {
            self.yaw = wrap_angle((-fx).atan2(fy));
        }
        self.third_person = true;
        self.target = hero.position;
        self.distance = tune(camera::THIRD_DISTANCE);
        self.look_pitch = tune(camera::THIRD_PITCH_DEGREES).to_radians();
        self.pitch = self.look_pitch;
        self.rotating = false;
    }

    /// Switch back to the standard camera: step 0 on the hero (when known), distance
    /// [`RETURN_DISTANCE`].
    pub fn leave_third_person(&mut self, hero: Option<[f32; 2]>) {
        self.third_person = false;
        self.step = 0;
        if let Some(position) = hero {
            self.target = position;
        }
        self.distance = tune(camera::RETURN_DISTANCE);
        self.rotating = false;
    }

    /// The standard view a save records (CAM-01-10): the orbit target's x and y (the eye does not
    /// use z, CAM-01-05), the yaw, the roll (always 0, CAM-01-02) and the zoom step.
    pub fn standard_save(&self) -> ([f32; 2], f32, f32, u8) {
        let step = u8::try_from(self.step.min(STEP_COUNT - 1)).unwrap_or(0);
        (self.target, self.yaw, 0.0, step)
    }

    /// Restore the standard view a save carries: the target, the yaw and the zoom step. The
    /// step's distance and pitch apply at once (the engine's activation copy, CAM-01-03), so the
    /// first frame after a load is the saved view instead of easing in from the default.
    pub fn restore_standard(&mut self, target: [f32; 2], yaw: f32, step: u8) {
        self.third_person = false;
        self.target = target;
        self.yaw = wrap_angle(yaw);
        self.step = usize::from(step).min(STEP_COUNT - 1);
        self.distance = step_distance(self.step);
        self.pitch = step_pitch(self.step);
        self.rotating = false;
    }

    /// The dialog camera gives the view back (DIALOG-01-09: 0x007E9E00, 0x007E9770). The mode it
    /// interrupted is activated afresh and then reads its own state back, which holds no current
    /// distance or pitch. The standard mode's activation (0x007E3340) copies them from step 0 when
    /// the dialog's view ray meets the ground and from step 3 when it does not, so the view then
    /// eases to the player's own step (trace T-001: from 70 degrees down back to 42, in about ten
    /// ticks). The third-person mode starts at its table's pitch and eases to the saved one.
    pub fn return_from_dialog(&mut self, grid: &HeightGrid, eye: Vec3, forward: Vec3) {
        if self.third_person {
            self.restore_third_person(self.yaw, self.look_pitch);
            return;
        }
        let to_grid = |v: Vec3| Vec3::new(v.x / CELL_SIZE, v.y / CELL_SIZE, v.z / HEIGHT_UNIT);
        let hit = ray_vs_heightfield(grid, to_grid(eye), to_grid(forward), 0.0).is_some();
        let entry = if hit { 0 } else { STEP_COUNT - 1 };
        self.distance = step_distance(entry);
        self.pitch = step_pitch(entry);
    }

    /// The third-person view a save records (mode 2, CAM-01-10, CAM-01-14): its one zoom step (the
    /// mode never leaves 0), the yaw and the pitch the view eases to.
    pub fn third_person_save(&self) -> (u8, f32, f32) {
        (0, self.yaw, self.look_pitch)
    }

    /// Restore the third-person view a save carries: the yaw and the pitch target. The mode's
    /// step 0 applies at once (distance 8.0 and the pitch table's entry, CAM-01-14); the pivot
    /// follows the hero each frame.
    pub fn restore_third_person(&mut self, yaw: f32, pitch: f32) {
        self.third_person = true;
        self.step = 0;
        self.distance = tune(camera::THIRD_DISTANCE);
        self.yaw = wrap_angle(yaw);
        let low = tune(camera::THIRD_PITCH_LOW);
        let high = tune(camera::THIRD_PITCH_HIGH);
        self.look_pitch = pitch.clamp(low.min(high), low.max(high));
        self.pitch = tune(camera::THIRD_PITCH_DEGREES).to_radians();
        self.rotating = false;
    }

    /// Third person: the pivot follows the hero (CAM-01-14, `0x007D9DF0`).
    ///
    /// `position` is where the hero is drawn, `ground_z` the height it is drawn at there and
    /// `facing` the drawn heading of a hero that has a model: the engine's placement
    /// (`0x0086E2F0`, which reads the figure's drawing object) is that point, and the pivot is
    /// the placement plus **2.0** world units up its own up axis and **0.22** back along its
    /// forward row. The drawn height is the terrain under the drawn point (`0x007DD2E0` ->
    /// `0x0087BC50`), so the pivot does not step when the hero crosses a cell. A figure without a
    /// model gets the position plus 2.0 straight up (`0x007E5230`'s fallback), so `None` adds no
    /// facing offset.
    pub fn follow(&mut self, position: [f32; 2], ground_z: f32, facing: Option<[f32; 2]>) {
        let mut pivot = position;
        if let Some([fx, fy]) = facing {
            let length = fx.hypot(fy);
            if length.is_finite() && length > 1e-6 {
                pivot[0] -= fx / length * THIRD_PIVOT_BACK;
                pivot[1] -= fy / length * THIRD_PIVOT_BACK;
            }
        }
        self.target = pivot;
        self.pivot_z = ground_z + tune(camera::THIRD_PIVOT_HEIGHT);
    }

    /// The pan speed factor for the current distance (CAM-01-06).
    pub fn scroll_speed(&self) -> f32 {
        let zoom = cfg::f32_array::<STEP_COUNT>(camera::ZOOM_DISTANCE);
        let near = zoom.first().copied().unwrap_or(15.0);
        let far = zoom.last().copied().unwrap_or(45.0);
        let span = far - near;
        let [a, b] = self.scroll_speeds;
        a + (self.distance - near) / span * (b - a)
    }

    /// Take a viewport's horizontal field of view, as the engine's resize handler (0x007E8420)
    /// stores its `(cos, -sin)` pair at camera +0x1A0. The shadow of the smoothing follows the
    /// window: a 4:3 window smooths a narrower footprint than a 16:9 one (CAM-01-05, CAM-01-08).
    pub fn set_viewport(&mut self, width: u32, height: u32) {
        let tan = (horizontal_fov(width, height) * 0.5).tan();
        if tan.is_finite() && tan > 1.19e-7 {
            self.half_fov_tan = tan;
        }
    }

    /// `Move(ix, iy, ...)` (mode slot 11, 0x007E7C90): pan in the ground plane along the camera's
    /// right and forward rows, with the slope correction of zoom steps 1 and 2 (CAM-01-06).
    ///
    /// The engine applies the pan before that call's zoom input changes the step byte; here
    /// [`StdCamera::zoom`] is a separate call, so a step change takes effect on the next pan (one
    /// frame later than the engine's same-call order).
    pub fn pan(&mut self, ix: f32, iy: f32, dt: f32, grid: &HeightGrid) {
        let speed = self.scroll_speed();
        let dx = ix * dt * speed;
        let dy = iy * dt * speed;
        let (sin, cos) = self.yaw.sin_cos();
        // The horizontal right and forward rows, the two the engine normalizes with z forced to 0.
        let (rx, ry) = (cos, sin);
        let (fx, fy) = (-sin, cos);
        let (old_x, old_y) = (self.target[0], self.target[1]);
        // The plain move (a slope-corrected step applies it once, in the same place).
        self.target[0] += rx * dx + fx * dy;
        self.target[1] += ry * dx + fy * dy;
        if !matches!(self.step, 1 | 2) {
            return;
        }
        // Two vertical rays from z = 500 world units (0x00896570, direction (0,0,-1), max 500):
        // the ground difference between the old target and the moved one. If either misses, the
        // plain move stands.
        let down = Vec3::new(0.0, 0.0, -1.0);
        let (new_x, new_y) = (self.target[0], self.target[1]);
        let hit0 = terrain_ray_hit(
            grid,
            Vec3::new(old_x, old_y, SLOPE_RAY_HEIGHT),
            down,
            SLOPE_RAY_LENGTH,
        );
        let hit1 = terrain_ray_hit(
            grid,
            Vec3::new(new_x, new_y, SLOPE_RAY_HEIGHT),
            down,
            SLOPE_RAY_LENGTH,
        );
        let (Some(hit0), Some(hit1)) = (hit0, hit1) else {
            return;
        };
        let dz = hit1.z - hit0.z;
        let length = (hit1 - hit0).length();
        let a = if length > 0.0 { dx.abs() / length } else { 0.0 };
        let b = if length > 0.0 { dy.abs() / length } else { 0.0 };
        // The x input's correction runs along **forward** (the engine's +0x88 row), capped at 0.5
        // on a climb steeper than 0.3; a negative dz pushes forward by its magnitude.
        let dzx = if dz > SLOPE_STEP { SLOPE_CLIMB_CAP } else { dz };
        self.target[0] -= fx * (dzx * a);
        self.target[1] -= fy * (dzx * a);
        // The forward input's downhill boost: dy > 0 on a drop steeper than the threshold.
        if dy > 0.0 && dz < -SLOPE_STEP {
            self.target[0] += fx * (SLOPE_DOWNHILL * b);
            self.target[1] += fy * (SLOPE_DOWNHILL * b);
        }
    }

    /// `Rotate(iyaw, ipitch, dt)` (CAM-01-07).
    ///
    /// In third person the pitch input moves the pitch the view eases to, 0.001 rad per unit
    /// (flipped by `InvertMouselook`) and clamped to `camera.third_pitch_low..high` (CAM-01-14).
    pub fn rotate(&mut self, iyaw: f32, ipitch: f32, dt: f32) {
        self.yaw = wrap_angle(self.yaw + iyaw * dt * tune(camera::LOOK_YAW_PER_PIXEL));
        if self.third_person {
            let sign = if self.invert_look { -1.0 } else { 1.0 };
            let low = tune(camera::THIRD_PITCH_LOW);
            let high = tune(camera::THIRD_PITCH_HIGH);
            self.look_pitch = (self.look_pitch
                - sign * ipitch * dt * tune(camera::THIRD_LOOK_PITCH_PER_PIXEL))
            .clamp(low, high);
        } else {
            self.pitch = wrap_angle(self.pitch + ipitch * dt * tune(camera::LOOK_YAW_PER_PIXEL));
        }
    }

    /// The per-frame update: easing towards the step's distance and pitch, then auto-north
    /// (CAM-01-04).
    pub fn update(&mut self, dt: f32) {
        if !(dt.is_finite() && dt > 0.0) {
            return;
        }
        let ease = tune(camera::EASE_SECONDS);
        if self.third_person {
            let t = dt / (dt + ease);
            self.distance = t * tune(camera::THIRD_DISTANCE) + (1.0 - t) * self.distance;
            let t = dt / (dt + tune(camera::THIRD_PITCH_EASE_SECONDS));
            self.pitch = wrap_angle(t * self.look_pitch + (1.0 - t) * self.pitch);
            return;
        }
        let t = dt / (dt + ease);
        self.distance = t * step_distance(self.step) + (1.0 - t) * self.distance;
        self.pitch = wrap_angle(t * step_pitch(self.step) + (1.0 - t) * self.pitch);
        if self.auto_north && !self.rotating && !self.frozen {
            let rate = (2.0 * self.yaw.abs()).clamp(0.0, tune(camera::AUTO_NORTH_MAX_RATE));
            let s = rate * dt;
            self.yaw = if self.yaw + s < 0.0 {
                self.yaw + s
            } else if self.yaw - s <= 0.0 {
                0.0
            } else {
                self.yaw - s
            };
        }
    }

    /// The border-scroll `Move` for a cursor at `(cx, cy)` in a `width x height` window, or
    /// `None` when the cursor is not in the band (CAM-01-06). The caller passes the result to
    /// [`StdCamera::pan`] with the same `dt`.
    pub fn border_input(
        cx: f32,
        cy: f32,
        width: f32,
        height: f32,
        area: f32,
        speed: f32,
        dt: f32,
    ) -> Option<(f32, f32)> {
        let (mut ix, mut iy) = (0.0, 0.0);
        if cx < area {
            ix = -dt * speed;
        } else if cx >= width - area {
            ix = dt * speed;
        }
        if cy < area {
            iy = dt * speed;
        } else if cy >= height - area {
            iy = -dt * speed;
        }
        (ix != 0.0 || iy != 0.0).then_some((ix, iy))
    }

    /// The eye and basis (CAM-01-05), with the terrain smoothing, the truncated eye cell and the
    /// ground clearance applied against `grid`.
    pub fn view(&self, grid: &HeightGrid) -> View {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let forward = Vec3::new(-sy * cp, cy * cp, sp);
        let right = Vec3::new(cy, sy, 0.0);
        let up = Vec3::new(sy * sp, -cy * sp, cp);

        if self.third_person {
            return self.third_person_view(grid, forward, right, up);
        }
        let target = Vec3::new(self.target[0], self.target[1], 0.0);
        let line = 0.5 * self.distance - 7.5;
        let probe = target - forward.scale(line);
        let (probe_x, probe_y) = (probe.x / CELL_SIZE, probe.y / CELL_SIZE);
        // The probe's smoothing is skipped outside the map square, where the base height stays the
        // 0.3 raw the engine starts with; `lrint(0.3)` is 0 (CAM-01-05).
        let side = f32::from(grid.size());
        let base_raw = if (0.0..side).contains(&probe_x) && (0.0..side).contains(&probe_y) {
            self.smooth_height(grid, probe_x, probe_y)
        } else {
            0.3
        };
        // The engine's lrint (0x00A75E00) with the default MXCSR mode: nearest, ties to even.
        let base_raw = lrint(base_raw);

        let mut eye = Vec3::new(
            target.x - forward.x * self.distance,
            target.y - forward.y * self.distance,
            base_raw * HEIGHT_UNIT - forward.z * self.distance,
        );
        let floor = |eye: Vec3| {
            f32::from(grid.raw_masked(eye.x / CELL_SIZE, eye.y / CELL_SIZE)) * HEIGHT_UNIT
        };
        let clear = eye.z - floor(eye);
        let clearance = tune(camera::MIN_CLEARANCE);
        if clear < clearance {
            let push = (-self.pitch).sin() * (clearance - clear);
            eye = eye - forward.scale(push);
        }
        // The clamp re-reads the raw height under the **pushed** eye (CAM-01-05).
        eye.z = eye.z.max(floor(eye) + clearance);
        View {
            eye,
            forward,
            right,
            up,
            view_angles: None,
        }
    }

    /// `smooth_height` (0x007E6330, CAM-01-05): the terrain height the eye's z is anchored on.
    /// Average the raw heights in a +/-30-cell box around the probe, skipping cells whose terrain
    /// tile id is 0 ("no tile", MAP-01-05) and weight each by the probe's distance from it:
    /// `w = clamp(cheb / X * k_slope + k_offset, 0, 1)` with `X = tan(half fov) * dist / 1.4` cells,
    /// so the weight is 1 within a fifth of the footprint, falls to 0 at two fifths, and 0 beyond.
    /// Returns raw height units; the sum is over the float probe, not its truncated cell.
    fn smooth_height(&self, grid: &HeightGrid, gx: f32, gy: f32) -> f32 {
        let side = i32::from(grid.size());
        if side == 0 {
            return 0.0;
        }
        let centre = f32::from(grid.raw_masked(gx, gy));
        let (cell_x, cell_y) = (gx as i32, gy as i32);
        let span = self.half_fov_tan * self.distance / CELL_SIZE;
        if !(span.is_finite() && span > 1.19e-7) {
            return centre;
        }
        let (k_slope, k_offset) = (
            tune(camera::TERRAIN_K_SLOPE),
            tune(camera::TERRAIN_K_OFFSET),
        );
        let x0 = (cell_x - SMOOTH_BOX).max(0);
        let x1 = (cell_x + SMOOTH_BOX).min(side - 1);
        let y0 = (cell_y - SMOOTH_BOX).max(0);
        let y1 = (cell_y + SMOOTH_BOX).min(side - 1);
        // The engine's loops run x outside, y inside; the float sums keep that order.
        let (mut sum_w, mut sum_dh) = (0.0f32, 0.0f32);
        for cx in x0..=x1 {
            for cy in y0..=y1 {
                if grid.tile(cx, cy) == Some(0) {
                    continue;
                }
                let cheb = ((cx as f32) - gx).abs().max(((cy as f32) - gy).abs());
                let w = smooth_weight(cheb, span, k_slope, k_offset);
                sum_w += w;
                sum_dh += w * (f32::from(grid.raw(cx, cy).unwrap_or(0)) - centre);
            }
        }
        if sum_w.abs() > 1.19e-7 {
            centre + sum_dh / sum_w
        } else {
            centre
        }
    }
}

impl StdCamera {
    /// The third-person eye (CAM-01-14, 0x007E5230): behind the pivot along the view ray, at the
    /// smaller of the mode's distance and the distance to the first terrain hit of two rays from
    /// the pivot (0x00896570). The original aims them at the eye shifted by two offsets in the
    /// camera basis (which two it reads from a matrix this port has not traced); here they are the
    /// near plane's two bottom corners (ours, unread), so the eye's near plane clears the ground
    /// too. Only while the distance is outside +/-0.5. Terrain only: the original has no object
    /// test. The result is never closer than the near plane (ours).
    fn third_person_view(&self, grid: &HeightGrid, forward: Vec3, right: Vec3, up: Vec3) -> View {
        let pivot = Vec3::new(self.target[0], self.target[1], self.pivot_z);
        let wanted = self.distance;
        let mut distance = wanted;
        if wanted.abs() > 0.5 {
            let eye = pivot - forward.scale(wanted);
            let near = NEAR_PLANE_DISTANCE;
            let half = near * (horizontal_fov(1920, 1080) * 0.5).tan();
            let half_v = half / (16.0 / 9.0);
            for side in [-1.0f32, 1.0] {
                let end = eye + right.scale(side * half) + forward.scale(near) + up.scale(-half_v);
                if let Some(hit) = terrain_ray_hit(grid, pivot, end - pivot, wanted) {
                    distance = distance.min((hit - pivot).length());
                }
            }
        }
        let distance = distance.max(NEAR_PLANE_DISTANCE.min(wanted));
        let eye = pivot - forward.scale(distance);
        View {
            eye,
            forward,
            right,
            up,
            view_angles: None,
        }
    }
}

/// The engine's near plane distance (CAM-01-08), the offset the third-person pull-in rays aim
/// past the eye by.
const NEAR_PLANE_DISTANCE: f32 = 0.5;

/// How far the third-person pivot sits **behind** the figure's facing, in world units: the model
/// placement `0x007D9DF0` reads sixteen floats of the placement (origin, then the basis rows) and
/// returns `origin + 2.0 * up - 0.22 * forward`. The 2.0 is [`camera::THIRD_PIVOT_HEIGHT`]'s
/// default (`camera.third_pivot_height`).
const THIRD_PIVOT_BACK: f32 = 0.22;

/// A ray against the terrain's triangles, the way the engine's pull-in test walks it (0x00896570,
/// cells tested by 0x008961a0): the origin is clipped into the map, then the grid cells along the
/// ray are tested in order - first the origin's cell, then each step takes whichever of the two
/// axis neighbours has its centre nearer the ray - until one of the cell's two triangles is hit,
/// the walk leaves the map, or it has gone `max_len` world units (plus a cell). Each cell is split
/// along its `(x, y+1)-(x+1, y)` diagonal when `x ^ y` is even and along `(x, y)-(x+1, y+1)`
/// when odd; heights are the raw height times [`HEIGHT_UNIT`] (the engine's cell index is
/// `y * 1024 + x`, so the +y neighbour is the next row). `max_len <= 0` means unlimited. Returns the
/// hit point in world space.
pub fn terrain_ray_hit(grid: &HeightGrid, origin: Vec3, dir: Vec3, max_len: f32) -> Option<Vec3> {
    let size = i32::from(grid.size());
    if size < 2 {
        return None;
    }
    let len = dir.length();
    if !(len.is_finite() && len > 0.0) {
        return None;
    }
    let unit = dir.scale(1.0 / len);
    // The walk's own state is in cell units (the engine divides the world position by 1.4).
    let (mut fx, mut fy) = (origin.x / CELL_SIZE, origin.y / CELL_SIZE);
    let (dx, dy) = (unit.x / CELL_SIZE, unit.y / CELL_SIZE);
    let last = (size - 1) as f32;
    // Clip the origin into the map square along the ray (an axis with no travel is left alone).
    if dx.abs() > 1.19e-7 {
        if fx < 0.0 {
            fy -= dy / dx * fx;
            fx = 0.0;
        } else if fx >= last {
            fy -= dy / dx * (fx - (last - 1.0));
            fx = last - 1.0;
        }
    }
    if dy.abs() > 1.19e-7 {
        if fy < 0.0 {
            fx -= dx / dy * fy;
            fy = 0.0;
        } else if fy >= last {
            fx -= dx / dy * (fy - (last - 1.0));
            fy = last - 1.0;
        }
    }
    let flat = (dx * dx + dy * dy).sqrt();
    let reach = if max_len.abs() > 1.19e-7 {
        max_len / CELL_SIZE
    } else {
        5000.0
    };
    let mut cell = (fx.floor() as i32, fy.floor() as i32);
    // A purely vertical ray outside the map has no cell to start on (the engine returns no hit);
    // a ray with horizontal travel was clipped into the square above.
    if cell.0 < 0 || cell.0 >= size || cell.1 < 0 || cell.1 >= size {
        return None;
    }
    let hit_in = |c: (i32, i32)| cell_hit(grid, c.0, c.1, origin, unit);
    if let Some(t) = hit_in(cell) {
        return Some(origin + unit.scale(t));
    }
    loop {
        // The neighbour (one axis step) whose centre lies nearest the ray, under 1.4 cells.
        let mut best = CELL_SIZE;
        let mut next = None;
        for axis in 0..2 {
            let step = if axis == 0 {
                (if dx >= 0.0 { 1 } else { -1 }, 0)
            } else {
                (0, if dy >= 0.0 { 1 } else { -1 })
            };
            let cand = (cell.0 + step.0, cell.1 + step.1);
            let (ox, oy) = (cand.0 as f32 + 0.5 - fx, cand.1 as f32 + 0.5 - fy);
            let off = if flat > 0.0 {
                ((dx * oy - dy * ox) / flat).abs()
            } else {
                (ox * ox + oy * oy).sqrt()
            };
            if best - off > 1.19e-7 {
                best = off;
                next = Some(cand);
            }
        }
        let cand = next?;
        if cand.0 < 0 || cand.0 >= size || cand.1 < 0 || cand.1 >= size {
            return None;
        }
        if let Some(t) = hit_in(cand) {
            return Some(origin + unit.scale(t));
        }
        let (ex, ey) = (cand.1 as f32 - fy, cand.0 as f32 - fx);
        cell = cand;
        if reach + CELL_SIZE <= (ex * ex + ey * ey).sqrt() {
            return None;
        }
    }
}

/// One cell's two terrain triangles against a unit ray (0x008961a0); the ray parameter of the
/// nearest hit in front of the origin.
fn cell_hit(grid: &HeightGrid, x: i32, y: i32, origin: Vec3, unit: Vec3) -> Option<f32> {
    let h = |gx: i32, gy: i32| f32::from(grid.raw_clamped(gx as f32, gy as f32)) * HEIGHT_UNIT;
    let p = |gx: i32, gy: i32| Vec3::new(gx as f32 * CELL_SIZE, gy as f32 * CELL_SIZE, h(gx, gy));
    let (a, b, c, d) = (p(x, y + 1), p(x + 1, y + 1), p(x, y), p(x + 1, y));
    let tris = if (x ^ y) & 1 == 0 {
        [(a, d, c), (a, b, d)]
    } else {
        [(a, b, c), (c, b, d)]
    };
    tris.iter()
        .filter_map(|&(v0, v1, v2)| ray_triangle(origin, unit, v0, v1, v2))
        .reduce(f32::min)
}

/// Moller-Trumbore, two-sided: the ray parameter in front of the origin, if the ray crosses.
fn ray_triangle(origin: Vec3, dir: Vec3, v0: Vec3, v1: Vec3, v2: Vec3) -> Option<f32> {
    let (e1, e2) = (v1 - v0, v2 - v0);
    let pvec = cross(dir, e2);
    let det = e1.dot(pvec);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let tvec = origin - v0;
    let u = tvec.dot(pvec) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qvec = cross(tvec, e1);
    let v = dir.dot(qvec) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(qvec) * inv;
    (t > 1.19e-7).then_some(t)
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    )
}

/// The engine's `lrint` (0x00A75E00) with the default MXCSR mode: nearest, ties to even
/// (CAM-01-05). Rust's `round` rounds half away from zero, which differs on an exact raw .5.
fn lrint(x: f32) -> f32 {
    x.round_ties_even()
}

/// The half-width of `smooth_height`'s loop box, in cells (CAM-01-05, 0x007E6330). The weighted
/// falloff ends well inside it; the box only bounds the loop.
const SMOOTH_BOX: i32 = 30;

/// One cell's weight in `smooth_height` (CAM-01-05): `k_slope`/`k_offset` are the mode's -5/+2,
/// and `span` is `tan(half fov) * distance / 1.4` cells.
fn smooth_weight(cheb: f32, span: f32, k_slope: f32, k_offset: f32) -> f32 {
    ((cheb / span) * k_slope + k_offset).clamp(0.0, 1.0)
}

/// `Move`'s slope probe: the vertical rays start at this world height and may travel this far
/// down (CAM-01-06: z = 500, max length 500 in 0x00896570).
const SLOPE_RAY_HEIGHT: f32 = 500.0;
const SLOPE_RAY_LENGTH: f32 = 500.0;
/// The ground difference `Move` treats as steep: above it a climb is capped at 0.5, below its
/// negative a forward move gets the 1.5 factor (CAM-01-06).
const SLOPE_STEP: f32 = 0.3;
/// The cap `Move` puts on an uphill x-correction (CAM-01-06).
const SLOPE_CLIMB_CAP: f32 = 0.5;
/// The downhill forward factor of `Move` (CAM-01-06).
const SLOPE_DOWNHILL: f32 = 1.5;

fn step_distance(step: usize) -> f32 {
    let zoom = cfg::f32_array::<STEP_COUNT>(camera::ZOOM_DISTANCE);
    zoom.get(step)
        .copied()
        .unwrap_or_else(|| zoom.last().copied().unwrap_or(45.0))
}

fn step_pitch(step: usize) -> f32 {
    let pitches = cfg::f32_array::<STEP_COUNT>(camera::ZOOM_PITCH_DEGREES);
    pitches.get(step).copied().unwrap_or(-42.0).to_radians()
}

/// The ray march of CAM-01-09, in **grid space** (x, y in cells, z in raw height units): the ray is
/// clipped to the map square, then walked so the dominant horizontal axis advances one cell per
/// step with z half a step ahead. A cell is hit when the terrain there is above the ray. Returns
/// the cell, or `None` when the ray leaves the map or goes `max_len` cells without a hit
/// (`max_len <= 0` means unlimited).
pub fn ray_vs_heightfield(
    grid: &HeightGrid,
    origin: Vec3,
    dir: Vec3,
    max_len: f32,
) -> Option<(u16, u16)> {
    let side = i32::from(grid.size());
    if side == 0 || !origin.is_finite() || !dir.is_finite() {
        return None;
    }
    let max = (side - 1) as f32;
    let dominant = dir.x.abs().max(dir.y.abs());
    if dominant < 1e-9 {
        let (x, y) = (origin.x.round() as i32, origin.y.round() as i32);
        grid.raw(x, y)?;
        return Some((x as u16, y as u16));
    }
    let step = dir.scale(1.0 / dominant);
    // Clip to [0, max] on x and y, in step units.
    let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
    for (o, s) in [(origin.x, step.x), (origin.y, step.y)] {
        if s.abs() < 1e-9 {
            if o < 0.0 || o > max {
                return None;
            }
            continue;
        }
        let (a, b) = ((0.0 - o) / s, (max - o) / s);
        let (near, far) = if a < b { (a, b) } else { (b, a) };
        t0 = t0.max(near);
        t1 = t1.min(far);
    }
    if t0 > t1 {
        return None;
    }
    let limit_sq = if max_len > 0.0 {
        max_len * max_len
    } else {
        1e16
    };
    let steps = (4 * side) as usize + 8;
    let mut t = t0.ceil().max(0.0);
    for _ in 0..steps {
        if t > t1 {
            return None;
        }
        let p = origin + step.scale(t);
        if (p.x - origin.x).powi(2) + (p.y - origin.y).powi(2) > limit_sq {
            return None;
        }
        let (cx, cy) = (p.x.round() as i32, p.y.round() as i32);
        let ray_z = origin.z + step.z * (t + 0.5);
        if let Some(raw) = grid.raw(cx, cy) {
            if f32::from(raw) - ray_z.round() > 0.0 {
                return Some((cx as u16, cy as u16));
            }
        }
        t += 1.0;
    }
    None
}

/// Pick the terrain cell under a pixel: a world ray from the view, into grid space, then the march.
pub fn pick_terrain(
    view: &View,
    grid: &HeightGrid,
    px: f32,
    py: f32,
    width: u32,
    height: u32,
) -> Option<(u16, u16)> {
    let (origin, dir) = view.pick_ray(px, py, width, height);
    let to_grid = |v: Vec3| Vec3::new(v.x / CELL_SIZE, v.y / CELL_SIZE, v.z / HEIGHT_UNIT);
    ray_vs_heightfield(grid, to_grid(origin), to_grid(dir), 0.0)
}

/// Where the ray through a pixel meets the horizontal plane at game-space height `z`, or `None`
/// when the ray points at or above the horizon.
pub fn point_on_plane(
    view: &View,
    px: f32,
    py: f32,
    width: u32,
    height: u32,
    z: f32,
) -> Option<Vec3> {
    let (origin, dir) = view.pick_ray(px, py, width, height);
    if dir.z > -1e-4 {
        return None;
    }
    let t = (z - origin.z) / dir.z;
    (t.is_finite() && t >= 0.0).then(|| origin + dir.scale(t))
}

/// The point on the terrain under a pixel in game-space world units: the picked cell's ground
/// height, and the exact point of the ray on the plane at that height. The anchor of an anchored
/// drag (INPUT-01-19).
pub fn pick_ground_point(
    view: &View,
    grid: &HeightGrid,
    px: f32,
    py: f32,
    width: u32,
    height: u32,
) -> Option<Vec3> {
    let (cx, cy) = pick_terrain(view, grid, px, py, width, height)?;
    let z = grid.world_height(f32::from(cx) * CELL_SIZE, f32::from(cy) * CELL_SIZE);
    point_on_plane(view, px, py, width, height, z)
}

/// The height field and cell tiles of Greyfell, for the live CAM-01-05 checks.
#[cfg(test)]
fn greyfell_grid() -> Option<HeightGrid> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)?;
    let path = root.join("map/campaign/000_Greyfell.map");
    if !path.is_file() {
        return None;
    }
    let world = crate::world_from_map_file(&path).ok()?;
    Some(crate::live::height_grid(&world))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_cell_reads_its_new_raw_height() {
        let mut grid = HeightGrid::flat(4, 100);
        assert_eq!(grid.raw(1, 2), Some(100));
        grid.set_raw(1, 2, 150);
        assert_eq!(grid.raw(1, 2), Some(150));
        // Outside the map nothing happens.
        grid.set_raw(9, 9, 1);
        assert_eq!(grid.raw(1, 2), Some(150));
    }

    #[test]
    fn the_view_after_a_dialog_eases_from_the_entry_step_to_the_players_own() {
        let mut cam = StdCamera::at_cell(20, 20);
        cam.yaw = 0.5;
        cam.step = 1;
        let grid = HeightGrid::flat(64, 0);
        let eye = Vec3::new(20.0, 20.0, 5.0);
        // The dialog's eye looks at the ground: step 0. It looks over it: step 3.
        cam.return_from_dialog(&grid, eye, Vec3::new(1.0, 0.0, -1.0));
        assert_eq!((cam.distance, cam.pitch), (step_distance(0), step_pitch(0)));
        cam.return_from_dialog(&grid, eye, Vec3::new(1.0, 0.0, 0.1));
        assert_eq!((cam.distance, cam.pitch), (step_distance(3), step_pitch(3)));
        assert_eq!(
            (cam.yaw, cam.step),
            (0.5, 1),
            "the player's own view is kept"
        );
        cam.update(0.1);
        assert!(cam.pitch > step_pitch(3) && cam.pitch < step_pitch(1));
        cam.update(100.0);
        assert!((cam.distance - step_distance(1)).abs() < 0.1);
    }

    /// Trace T-001: the Captain's dialog ends at tick 3845 with the standard mode at step 2. Its
    /// first samples look 64.5, 58.2 and 53.7 degrees down on the way from step 3's 70 to 42.
    #[test]
    fn the_captains_dialog_returns_through_step_three() {
        let Some(grid) = greyfell_grid() else {
            eprintln!("skipped: no SPELLFORCE_CORPUS");
            return;
        };
        let mut cam = StdCamera::at_cell(66, 154);
        assert_eq!(cam.step, 2);
        cam.return_from_dialog(
            &grid,
            Vec3::new(90.618, 216.716, 32.096),
            Vec3::new(0.6519, -0.7565, -0.0522),
        );
        assert!((cam.pitch.to_degrees() + 70.0).abs() < 1e-3);
        // The switch falls inside the first tick; the later samples shrink by 0.72 a tick, i.e.
        // 0.117 s of the 0.3 s ease.
        for (dt, traced) in [
            (0.073, -0.9027f32),
            (0.117, -0.8503),
            (0.117, -0.8062),
            (0.117, -0.7714),
        ] {
            cam.update(dt);
            assert!(
                (cam.pitch.sin() - traced).abs() < 0.002,
                "{}",
                cam.pitch.sin()
            );
        }
    }

    #[test]
    fn a_saved_standard_view_restores_the_target_yaw_and_step_at_once() {
        let mut cam = StdCamera::at_cell(0, 0);
        let (target, yaw, roll, step) = cam.standard_save();
        assert_eq!(target, [0.0, 0.0]);
        assert_eq!(yaw, 0.0);
        assert_eq!(
            roll, 0.0,
            "the standard mode's roll is always 0 (CAM-01-02)"
        );
        assert_eq!(
            step, 2,
            "a new camera starts at the default step (CAM-01-02)"
        );
        cam.restore_standard([123.5, 456.25], 1.2, 3);
        assert_eq!(cam.target, [123.5, 456.25]);
        assert!((cam.yaw - 1.2).abs() < 1e-6);
        assert_eq!(cam.step, 3);
        // The step's distance and pitch apply at once, not after the 0.3 s ease (CAM-01-03).
        assert!((cam.distance - 45.0).abs() < 1e-6);
        assert!((cam.pitch - (-70.0f32).to_radians()).abs() < 1e-6);
        assert!(!cam.third_person);
        // A corrupt step byte cannot index past the table.
        cam.restore_standard([1.0, 2.0], 0.0, 200);
        assert_eq!(cam.step, 3);
        // The yaw is wrapped as the engine's angle setter does (0x005E6CB0).
        cam.restore_standard([0.0, 0.0], 4.0, 0);
        assert!((cam.yaw - (4.0 - std::f32::consts::TAU)).abs() < 1e-5);
    }

    #[test]
    fn an_angle_wraps_into_minus_pi_inclusive_pi_exclusive() {
        use std::f32::consts::{PI, TAU};
        // The engine's angle setter (0x005E6CB0): +pi becomes -pi, -pi stays -pi.
        assert_eq!(wrap_angle(PI), -PI);
        assert_eq!(wrap_angle(-PI), -PI);
        assert!((wrap_angle(0.5) - 0.5).abs() < 1e-6);
        assert!((wrap_angle(TAU + 0.5) - 0.5).abs() < 1e-5);
        // A value just under pi stays positive; one just over flips to the negative side.
        assert!(wrap_angle(PI - 1e-4) > 0.0);
        assert!(wrap_angle(PI + 1e-4) < 0.0);
        // Every result lies in [-pi, pi), also after whole turns.
        for a in [3.0 * PI, -3.0 * PI, 100.0, -100.0, TAU, -TAU] {
            let w = wrap_angle(a);
            assert!((-PI..PI).contains(&w), "{a} -> {w}");
        }
    }

    #[test]
    fn a_saved_third_person_view_restores_the_look_and_the_mode_step() {
        let mut cam = StdCamera::at_cell(10, 20);
        cam.restore_third_person(1.25, 0.2);
        assert!(cam.third_person);
        assert_eq!(cam.step, 0);
        assert!((cam.distance - tune(camera::THIRD_DISTANCE)).abs() < 1e-6);
        assert!((cam.yaw - 1.25).abs() < 1e-6);
        assert!((cam.look_pitch - 0.2).abs() < 1e-6);
        // The current pitch takes the mode's table entry; the view eases to the saved target
        // (0x007E73E0, CAM-01-14).
        assert!((cam.pitch - tune(camera::THIRD_PITCH_DEGREES).to_radians()).abs() < 1e-6);
        let (step, yaw, pitch) = cam.third_person_save();
        assert_eq!(step, 0);
        assert_eq!(yaw, 1.25);
        assert_eq!(pitch, 0.2);
        // The saved pitch target is clamped to the mode's limits (0x007E9A30).
        cam.restore_third_person(0.0, 2.0);
        assert!(cam.look_pitch <= tune(camera::THIRD_PITCH_HIGH) + 1e-6);
    }

    #[test]
    fn the_zoom_table_matches_the_spec() {
        let defaults = cfg::Config::defaults();
        assert_eq!(
            defaults.f32_array::<4>(camera::ZOOM_DISTANCE),
            Some([15.0, 30.0, 45.0, 45.0])
        );
        assert_eq!(
            defaults.f32_array::<4>(camera::ZOOM_PITCH_DEGREES),
            Some([-27.0, -39.0, -42.0, -70.0])
        );
        let cam = StdCamera::at_cell(10, 20);
        assert_eq!(cam.step, 2);
        assert_eq!(cam.distance, 45.0);
        assert!((cam.pitch - (-42.0f32).to_radians()).abs() < 1e-6);
        assert_eq!(cam.target, [14.0, 28.0]);
    }

    #[test]
    fn zoom_steps_clamp_and_the_closest_refuses() {
        let mut cam = StdCamera::at_cell(0, 0);
        assert!(!cam.zoom(-1.8));
        assert_eq!(cam.step, 1);
        assert!(!cam.zoom(-1.8));
        assert_eq!(cam.step, 0);
        assert!(cam.zoom(-1.8), "zoom in at step 0 is refused");
        assert_eq!(cam.step, 0);
        for _ in 0..6 {
            cam.zoom(1.0);
        }
        assert_eq!(cam.step, 3);
        assert!(!cam.zoom(0.0));
        assert_eq!(cam.step, 3);
    }

    #[test]
    fn easing_is_dt_over_dt_plus_k() {
        let mut cam = StdCamera::at_cell(0, 0);
        cam.step = 0;
        cam.update(0.1);
        // t = 0.1 / 0.4 = 0.25
        assert!((cam.distance - (0.25 * 15.0 + 0.75 * 45.0)).abs() < 1e-4);
        // At 60 fps six frames shrink the gap by about the trace's 0.7225 per 0.1 s.
        let mut cam = StdCamera::at_cell(0, 0);
        cam.step = 1;
        let start_gap = cam.distance - 30.0;
        for _ in 0..6 {
            cam.update(1.0 / 60.0);
        }
        let ratio = (cam.distance - 30.0) / start_gap;
        assert!((ratio - 0.7225).abs() < 0.005, "{ratio}");
    }

    #[test]
    fn auto_north_turns_at_twice_the_angle_capped_at_two_rad_per_second() {
        let mut cam = StdCamera::at_cell(0, 0);
        cam.yaw = -1.5;
        cam.update(0.1);
        assert!((cam.yaw - (-1.3)).abs() < 1e-5, "{}", cam.yaw);
        let mut cam = StdCamera::at_cell(0, 0);
        cam.yaw = -0.005;
        cam.update(0.1);
        assert!((cam.yaw - (-0.004)).abs() < 1e-6, "{}", cam.yaw);
        // Positive yaw decays towards zero and stops there.
        let mut cam = StdCamera::at_cell(0, 0);
        cam.yaw = 0.01;
        for _ in 0..200 {
            cam.update(0.1);
        }
        assert!(cam.yaw >= 0.0 && cam.yaw < 1e-3);
        // Not while the user rotates, frozen, or with auto-north off.
        for tweak in 0..3 {
            let mut cam = StdCamera::at_cell(0, 0);
            cam.yaw = 1.0;
            match tweak {
                0 => cam.rotating = true,
                1 => cam.frozen = true,
                _ => cam.auto_north = false,
            }
            cam.update(0.1);
            assert_eq!(cam.yaw, 1.0);
        }
    }

    #[test]
    fn key_pan_speed_follows_the_distance() {
        let grid = HeightGrid::flat(128, 1000);
        let mut cam = StdCamera::at_cell(0, 0);
        cam.step = 3;
        cam.distance = 45.0;
        let before = cam.target;
        cam.pan(tune(camera::KEY_PAN_INPUT), 0.0, 1.0, &grid);
        assert!((cam.target[0] - before[0] - 37.5).abs() < 1e-4);
        cam.distance = 15.0;
        let before = cam.target;
        cam.pan(0.0, tune(camera::KEY_PAN_INPUT), 1.0, &grid);
        assert!((cam.target[1] - before[1] - 12.5).abs() < 1e-4);
    }

    #[test]
    fn border_scroll_inputs_depend_on_the_band() {
        let i = StdCamera::border_input(0.0, 300.0, 800.0, 600.0, 1.0, 815.0, 0.01);
        assert_eq!(i, Some((-8.15, 0.0)));
        let i = StdCamera::border_input(400.0, 599.5, 800.0, 600.0, 1.0, 815.0, 0.01);
        assert_eq!(i, Some((0.0, -8.15)));
        assert_eq!(
            StdCamera::border_input(400.0, 300.0, 800.0, 600.0, 1.0, 815.0, 0.01),
            None
        );
    }

    #[test]
    fn the_fov_is_point_eight_at_four_by_three_and_wider_at_sixteen_by_nine() {
        assert!((horizontal_fov(800, 600) - 0.8).abs() < 0.01);
        assert!((horizontal_fov(1920, 1080) - 1.025).abs() < 0.01);
    }

    #[test]
    fn the_eye_sits_behind_the_target_along_the_view_ray_on_flat_ground() {
        let grid = HeightGrid::flat(128, 1000);
        let cam = StdCamera::at_cell(64, 64);
        let view = cam.view(&grid);
        let pitch = cam.pitch;
        let expect_z = 10.0 - pitch.sin() * 45.0;
        assert!((view.eye.z - expect_z).abs() < 0.02, "{}", view.eye.z);
        assert!((view.eye.y - (64.0 * 1.4 - pitch.cos() * 45.0)).abs() < 1e-3);
        assert!((view.eye.x - 64.0 * 1.4).abs() < 1e-3);
    }

    #[test]
    fn the_smoothing_weight_is_full_inside_a_fifth_of_the_footprint_and_zero_beyond_two_fifths() {
        // The engine's weight (CAM-01-05): w = cheb/X * -5 + 2, clamped to [0, 1].
        let span = 10.0f32;
        assert_eq!(smooth_weight(0.0, span, -5.0, 2.0), 1.0);
        assert_eq!(smooth_weight(2.0, span, -5.0, 2.0), 1.0);
        assert!((smooth_weight(3.0, span, -5.0, 2.0) - 0.5).abs() < 1e-6);
        assert_eq!(smooth_weight(4.0, span, -5.0, 2.0), 0.0);
        assert_eq!(smooth_weight(9.0, span, -5.0, 2.0), 0.0);
        // At the 16:9 fov and distance 45 the full-weight radius is 3.6 cells and the zero at 7.2.
        let cam = StdCamera::at_cell(64, 64);
        let real = cam.half_fov_tan * cam.distance / CELL_SIZE;
        assert!((real - 18.07).abs() < 0.05, "{real}");
        assert_eq!(smooth_weight(0.2 * real, real, -5.0, 2.0), 1.0);
        assert_eq!(smooth_weight(0.4 * real, real, -5.0, 2.0), 0.0);
    }

    #[test]
    fn the_probe_height_skips_cells_whose_terrain_tile_id_is_zero() {
        let mut heights = vec![1000u16; 128 * 128];
        for y in 68..=72 {
            for x in 68..=72 {
                heights[y * 128 + x] = 3000;
            }
        }
        let cam = StdCamera::at_cell(64, 64);
        // Without tile data every cell counts, and the raised block lifts the average.
        let all = HeightGrid::new(128, heights.clone());
        assert!(cam.smooth_height(&all, 64.0, 64.0) > 1000.0);
        // Tile id 0 is "no tile" (MAP-01-05): a block of void cells does not count.
        let mut tiles = vec![1u8; 128 * 128];
        for y in 68..=72 {
            for x in 68..=72 {
                tiles[y * 128 + x] = 0;
            }
        }
        let void = HeightGrid::new(128, heights.clone()).with_tiles(tiles.clone());
        assert_eq!(cam.smooth_height(&void, 64.0, 64.0), 1000.0);
        // One cell of the block with a real tile id (2) counts again: every tiled cell does,
        // water included (CAM-01-05).
        let mut tiled = tiles;
        tiled[68 * 128 + 68] = 2;
        let one = HeightGrid::new(128, heights).with_tiles(tiled);
        let mixed = cam.smooth_height(&one, 64.0, 64.0);
        assert!(mixed > 1000.0 && mixed < 3000.0, "{mixed}");
    }

    #[test]
    fn the_probe_height_is_the_weighted_mean_of_the_thirty_cell_box() {
        // One raised cell at Chebyshev distance 6 from the probe; everything else flat. The mean
        // is `1000 + w(6) * 2000 / W`, with W the weights of the whole +/-30 box (the weight law
        // and the box bound are read back independently).
        let mut heights = vec![1000u16; 128 * 128];
        heights[70 * 128 + 70] = 3000;
        let grid = HeightGrid::new(128, heights);
        let cam = StdCamera::at_cell(64, 64);
        let span = cam.half_fov_tan * cam.distance / CELL_SIZE;
        let (k_slope, k_offset) = (
            tune(camera::TERRAIN_K_SLOPE),
            tune(camera::TERRAIN_K_OFFSET),
        );
        let mut total = 0.0f32;
        for dx in -30i32..=30 {
            for dy in -30i32..=30 {
                let cheb = dx.abs().max(dy.abs()) as f32;
                total += smooth_weight(cheb, span, k_slope, k_offset);
            }
        }
        let w = smooth_weight(6.0, span, k_slope, k_offset);
        let expect = 1000.0 + w * 2000.0 / total;
        let got = cam.smooth_height(&grid, 64.0, 64.0);
        assert!((got - expect).abs() < 0.02, "{got} vs {expect}");
        // A cell outside the box (Chebyshev 31) does not count at all.
        let mut far = vec![1000u16; 128 * 128];
        far[64 * 128 + 95] = 3000;
        let far = HeightGrid::new(128, far);
        assert_eq!(cam.smooth_height(&far, 64.0, 64.0), 1000.0);
        // The weight measures the float probe, not its truncated cell: the raised cell at x = 70
        // is 5.1 cells from x = 64.9 (weight 0.59) but 6.0 from x = 64.0 (weight 0.34), so the
        // same grid pulls harder from the float probe. A truncated probe would read both alike.
        let mut probe = vec![1000u16; 128 * 128];
        probe[64 * 128 + 70] = 3000;
        let probe = HeightGrid::new(128, probe);
        let on_cell = cam.smooth_height(&probe, 64.0, 64.0);
        let inside = cam.smooth_height(&probe, 64.9, 64.0);
        assert!(inside > on_cell + 1.0, "{inside} vs {on_cell}");
    }

    #[test]
    fn the_probe_height_rounds_like_lrint_half_to_even() {
        // lrint (0x00A75E00) with the default MXCSR mode is nearest-even, where Rust's `round`
        // is half away from zero; only an exact .5 differs (CAM-01-05).
        assert_eq!(lrint(2.5), 2.0);
        assert_eq!(lrint(3.5), 4.0);
        assert_eq!(lrint(-2.5), -2.0);
        assert_eq!(lrint(1000.5), 1000.0);
        assert_eq!(lrint(1001.5), 1002.0);
    }

    #[test]
    fn the_eye_reads_the_ground_of_its_truncated_masked_cell() {
        // The eye sits at cell (30.5, 30.5): truncation reads (30, 30), rounding (31, 31). The
        // high ground under (30, 30) puts a wall under the eye so the clearance push fires; with
        // the same high ground under (31, 31) it does not, which a nearest-cell read would flip.
        let mut high_30 = vec![0u16; 128 * 128];
        high_30[30 * 128 + 30] = 10_000;
        let mut high_31 = vec![0u16; 128 * 128];
        high_31[31 * 128 + 31] = 10_000;
        let mut cam = StdCamera::at_cell(0, 0);
        cam.step = 0;
        cam.distance = 15.0;
        cam.pitch = (-27.0f32).to_radians();
        let (sp, cp) = cam.pitch.sin_cos();
        let eye = [30.5 * CELL_SIZE, 30.5 * CELL_SIZE];
        // The eye's xy is `target.xy - forward.xy * distance`, so back the target out from it.
        cam.target = [eye[0], eye[1] + cp * cam.distance];
        let pushed_grid = HeightGrid::new(128, high_30);
        let pushed = cam.view(&pushed_grid);
        let free = cam.view(&HeightGrid::new(128, high_31));
        assert!(
            pushed.eye.z > 20.0,
            "the high ground under the truncated cell pushes the eye: {}",
            pushed.eye.z
        );
        assert!(
            (free.eye.z - (-sp * cam.distance)).abs() < 0.2,
            "no push without high ground under the truncated cell: {}",
            free.eye.z
        );
        // The push moves the eye along the view ray by sin(-pitch) * (5 - clear), which lifts it
        // clear of the wall (the clamp then only keeps it above the ground it lands on, 5.0).
        let base_z = -sp * cam.distance;
        let clear = base_z - 100.0;
        let push = -sp * (5.0 - clear);
        let expect_z = base_z - sp * push;
        assert!(
            (pushed.eye.z - expect_z).abs() < 1e-3,
            "{} vs {expect_z}",
            pushed.eye.z
        );
        let pushed_floor =
            f32::from(pushed_grid.raw_masked(pushed.eye.x / CELL_SIZE, pushed.eye.y / CELL_SIZE))
                * HEIGHT_UNIT;
        assert!(pushed.eye.z >= pushed_floor + 5.0 - 1e-3);
        // The masked read folds an off-map coordinate to the other edge, not to the near one.
        let mut corners = vec![0u16; 128 * 128];
        corners[127 * 128 + 127] = 777;
        corners[0] = 111;
        let corners = HeightGrid::new(128, corners);
        assert_eq!(corners.raw_masked(-1.4, -1.4), 777);
        assert_eq!(corners.raw_masked(128.0, 128.0), 111);
        assert_eq!(corners.raw_masked(0.9, 0.9), 111);
        assert_eq!(corners.raw_clamped(0.9, 0.9), 0);
    }

    #[test]
    fn the_clearance_push_lifts_the_eye_to_five_above_the_ground_under_it() {
        // A wall of high ground (30 world units) right under the eye; the smoothed probe is on
        // the low side, so the base eye is under the wall and the push and clamp fire.
        let mut heights = vec![0u16; 128 * 128];
        for y in 0..60usize {
            for x in 0..128usize {
                heights[y * 128 + x] = 3000;
            }
        }
        let grid = HeightGrid::new(128, heights);
        let mut cam = StdCamera::at_cell(64, 64);
        cam.step = 0;
        cam.distance = 15.0;
        cam.pitch = (-27.0f32).to_radians();
        let view = cam.view(&grid);
        // The pushed eye stands over the high ground and the clamp leaves exactly 5.0 above it.
        let floor = f32::from(grid.raw_masked(view.eye.x / CELL_SIZE, view.eye.y / CELL_SIZE))
            * HEIGHT_UNIT;
        assert!(floor > 10.0, "the eye is over the wall: {floor}");
        assert!(
            (view.eye.z - (floor + 5.0)).abs() < 1e-3,
            "{} vs {}",
            view.eye.z,
            floor + 5.0
        );
        // On flat ground the same view keeps its full sin(-pitch)*distance clearance.
        let flat = HeightGrid::flat(128, 3000);
        let flat_view = cam.view(&flat);
        let sp = cam.pitch.sin();
        assert!((flat_view.eye.z - (30.0 - sp * 15.0)).abs() < 0.02);
        assert!((-sp * 15.0) > 5.0);
    }

    #[test]
    fn a_right_strafe_over_a_slope_drifts_along_forward_at_zoom_step_one() {
        // Height rises 0.1 world per cell east. At step 1 a pure east pan's x correction runs
        // along forward: 0.5 * |dx|/L towards the downhill side (CAM-01-06).
        let heights: Vec<u16> = (0..128 * 128).map(|i| 10 * (i % 128) as u16).collect();
        let grid = HeightGrid::new(128, heights);
        let mut cam = StdCamera::new([64.3 * CELL_SIZE, 64.7 * CELL_SIZE]);
        cam.step = 1;
        cam.distance = 30.0;
        cam.pitch = (-39.0f32).to_radians();
        cam.yaw = 0.0;
        let before = cam.target;
        cam.pan(tune(camera::KEY_PAN_INPUT), 0.0, 1.0, &grid);
        let dx = tune(camera::KEY_PAN_INPUT) * cam.scroll_speed();
        let dz = 0.1 * dx / CELL_SIZE;
        let l = (dx * dx + dz * dz).sqrt();
        let drift = 0.5 * dx.abs() / l;
        assert!(
            (cam.target[0] - before[0] - dx).abs() < 1e-3,
            "the x input moves the target east: {}",
            cam.target[0] - before[0]
        );
        assert!(
            (cam.target[1] - before[1] + drift).abs() < 1e-3,
            "the slope correction runs along forward: {} vs {}",
            cam.target[1] - before[1],
            -drift
        );
    }

    #[test]
    fn a_forward_pan_downhill_gets_the_one_and_a_half_boost_at_zoom_step_two() {
        // Height falls 0.1 world per cell north; a forward (dy > 0) pan at step 2 gets the 1.5x
        // downhill factor on top of the plain move (CAM-01-06).
        let heights: Vec<u16> = (0..128 * 128)
            .map(|i| 10 * (127 - i / 128) as u16)
            .collect();
        let grid = HeightGrid::new(128, heights);
        let mut cam = StdCamera::new([64.3 * CELL_SIZE, 64.7 * CELL_SIZE]);
        cam.step = 2;
        cam.distance = 45.0;
        cam.pitch = (-42.0f32).to_radians();
        cam.yaw = 0.0;
        let before = cam.target;
        cam.pan(0.0, tune(camera::KEY_PAN_INPUT), 1.0, &grid);
        let dy = tune(camera::KEY_PAN_INPUT) * cam.scroll_speed();
        let dz = 0.1 * dy / CELL_SIZE;
        let l = (dy * dy + dz * dz).sqrt();
        let boost = 1.5 * dy.abs() / l;
        assert!(
            (cam.target[1] - before[1] - (dy + boost)).abs() < 1e-3,
            "{} vs {}",
            cam.target[1] - before[1],
            dy + boost
        );
        assert!((cam.target[0] - before[0]).abs() < 1e-6);
    }

    #[test]
    fn the_plain_move_stands_at_zoom_steps_zero_and_three() {
        let heights: Vec<u16> = (0..128 * 128).map(|i| 10 * (i % 128) as u16).collect();
        let grid = HeightGrid::new(128, heights);
        for step in [0usize, 3] {
            let mut cam = StdCamera::new([64.3 * CELL_SIZE, 64.7 * CELL_SIZE]);
            cam.step = step;
            cam.distance = step_distance(step);
            cam.pitch = step_pitch(step);
            let before = cam.target;
            cam.pan(
                tune(camera::KEY_PAN_INPUT),
                tune(camera::KEY_PAN_INPUT),
                1.0,
                &grid,
            );
            let speed = cam.scroll_speed();
            let d = tune(camera::KEY_PAN_INPUT) * speed;
            assert!(
                (cam.target[0] - before[0] - d).abs() < 1e-3,
                "step {step}: {}",
                cam.target[0] - before[0]
            );
            assert!(
                (cam.target[1] - before[1] - d).abs() < 1e-3,
                "step {step}: {}",
                cam.target[1] - before[1]
            );
        }
    }

    #[test]
    fn the_centre_pixel_picks_the_target_cell_on_flat_ground() {
        let grid = HeightGrid::flat(128, 1000);
        let cam = StdCamera::at_cell(64, 64);
        let view = cam.view(&grid);
        let hit = pick_terrain(&view, &grid, 400.0, 300.0, 800, 600);
        assert_eq!(hit, Some((64, 64)));
        // A pixel to the right of centre picks a cell east of it, same row or further south.
        let right = pick_terrain(&view, &grid, 600.0, 300.0, 800, 600).unwrap();
        assert!(right.0 > 64, "{right:?}");
    }

    #[test]
    fn a_yawed_camera_picks_along_its_own_forward() {
        let grid = HeightGrid::flat(128, 1000);
        let mut cam = StdCamera::at_cell(64, 64);
        cam.yaw = std::f32::consts::FRAC_PI_2;
        let view = cam.view(&grid);
        assert_eq!(
            pick_terrain(&view, &grid, 400.0, 300.0, 800, 600),
            Some((64, 64))
        );
        // Positive yaw turns the view anticlockwise (CAM-01-04 basis): it looks west, so a pixel
        // above the centre is further west.
        let above = pick_terrain(&view, &grid, 400.0, 100.0, 800, 600).unwrap();
        assert!(above.0 < 64 && above.1.abs_diff(64) <= 1, "{above:?}");
    }

    #[test]
    fn a_pixel_above_the_horizon_picks_nothing() {
        let grid = HeightGrid::flat(128, 1000);
        let mut cam = StdCamera::at_cell(64, 64);
        cam.pitch = (-10.0f32).to_radians();
        let view = cam.view(&grid);
        assert_eq!(pick_terrain(&view, &grid, 400.0, 0.0, 800, 600), None);
    }

    #[test]
    fn picking_on_a_slope_agrees_with_a_fine_search_within_a_cell() {
        let side = 128usize;
        let heights: Vec<u16> = (0..side * side)
            .map(|i| 500 + 25 * (i % side) as u16 + 10 * (i / side) as u16)
            .collect();
        let grid = HeightGrid::new(side as u16, heights);
        let cam = StdCamera::at_cell(40, 50);
        let view = cam.view(&grid);
        for (px, py) in [(400.0, 300.0), (250.0, 420.0), (600.0, 380.0)] {
            let (o, d) = view.pick_ray(px, py, 800, 600);
            // Fine search along the ray for the first point under the surface.
            let mut found = None;
            let mut s = 0.0f32;
            while s < 400.0 {
                let p = o + d.scale(s);
                if p.z <= grid.world_height(p.x, p.y) {
                    found = Some(p);
                    break;
                }
                s += 0.02;
            }
            let p = found.expect("the ray reaches the slope");
            let want = ((p.x / 1.4).round() as i32, (p.y / 1.4).round() as i32);
            let got = pick_terrain(&view, &grid, px, py, 800, 600).unwrap();
            assert!(
                (i32::from(got.0) - want.0).abs() <= 1 && (i32::from(got.1) - want.1).abs() <= 1,
                "pixel ({px},{py}): march {got:?} vs fine {want:?}"
            );
        }
    }

    #[test]
    fn a_vertical_ray_returns_the_cell_below_the_origin() {
        let grid = HeightGrid::flat(16, 100);
        let hit = ray_vs_heightfield(
            &grid,
            Vec3::new(5.2, 7.7, 5000.0),
            Vec3::new(0.0, 0.0, -1.0),
            0.0,
        );
        assert_eq!(hit, Some((5, 8)));
        let off = ray_vs_heightfield(
            &grid,
            Vec3::new(50.0, 7.7, 5000.0),
            Vec3::new(0.0, 0.0, -1.0),
            0.0,
        );
        assert_eq!(off, None);
    }

    #[test]
    fn the_render_camera_looks_north_for_yaw_zero() {
        let grid = HeightGrid::flat(64, 0);
        let view = StdCamera::at_cell(32, 32).view(&grid);
        let cam = view.render_camera(800, 600);
        // Renderer space is (x, z-up, y-north): forward has a positive render-z component.
        assert!(cam.target.z > cam.eye.z);
        assert!(cam.target.y < cam.eye.y, "looks down");
        assert!(cam.validate().is_ok());
    }

    fn hero_at(x: f32, y: f32) -> HeroPose {
        HeroPose {
            position: [x, y],
            facing: [0.0, 1.0],
        }
    }

    #[test]
    fn zooming_in_at_the_closest_step_hands_over_to_third_person_only_near_the_hero() {
        let mut cam = StdCamera::new([100.0, 100.0]);
        cam.step = 0;
        let far = hero_at(109.0, 100.0);
        assert_eq!(cam.zoom_with_hero(-1.8, Some(far)), ZoomOutcome::Stepped);
        assert!(!cam.third_person);
        assert_eq!(cam.zoom_with_hero(-1.8, None), ZoomOutcome::Stepped);
        let near = hero_at(107.0, 100.0);
        assert_eq!(
            cam.zoom_with_hero(-1.8, Some(near)),
            ZoomOutcome::EnteredThirdPerson
        );
        assert!(cam.third_person);
        assert_eq!(cam.target, [107.0, 100.0]);
        // The distance and pitch of the mode apply at once; the hero faces +y so the view looks +y.
        assert_eq!(cam.distance, 8.0);
        assert!((cam.pitch - (-5.0f32).to_radians()).abs() < 1e-6);
        assert!(cam.yaw.abs() < 1e-6);
    }

    #[test]
    fn third_person_has_one_zoom_step_and_zooming_out_returns_to_the_standard_camera() {
        let mut cam = StdCamera::new([0.0, 0.0]);
        cam.enter_third_person(hero_at(50.0, 60.0));
        assert_eq!(
            cam.zoom_with_hero(-1.8, Some(hero_at(50.0, 60.0))),
            ZoomOutcome::Stepped
        );
        assert!(cam.third_person);
        assert_eq!(
            cam.zoom_with_hero(1.8, Some(hero_at(52.0, 61.0))),
            ZoomOutcome::LeftThirdPerson
        );
        assert!(!cam.third_person);
        assert_eq!((cam.step, cam.distance), (0, 15.0));
        assert_eq!(cam.target, [52.0, 61.0]);
    }

    #[test]
    fn a_hero_facing_east_gives_a_view_looking_east() {
        let mut cam = StdCamera::new([0.0, 0.0]);
        cam.enter_third_person(HeroPose {
            position: [10.0, 10.0],
            facing: [1.0, 0.0],
        });
        let view = cam.view(&HeightGrid::flat(64, 0));
        assert!(
            view.forward.x > 0.99 && view.forward.y.abs() < 1e-3,
            "{view:?}"
        );
    }

    #[test]
    fn the_third_person_eye_sits_behind_the_pivot_and_the_pitch_keeps_the_look() {
        let grid = HeightGrid::flat(64, 0);
        let mut cam = StdCamera::new([0.0, 0.0]);
        cam.enter_third_person(hero_at(30.0, 30.0));
        cam.follow([30.0, 30.0], 0.0, None);
        let view = cam.view(&grid);
        // Eight units behind the pivot, which is two units above the ground.
        let pivot = Vec3::new(30.0, 30.0, 2.0);
        let back = (view.eye - pivot).length();
        assert!((back - 8.0).abs() < 1e-3, "{back}");
        assert!(view.eye.y < 30.0, "behind a hero that faces +y");
        // Looking up with the mouse: the pitch eases to the new target and then stays there.
        cam.rotate(0.0, -100.0, 1.0);
        for _ in 0..120 {
            cam.update(1.0 / 60.0);
        }
        assert!((cam.pitch - cam.look_pitch).abs() < 1e-3);
        assert!(cam.pitch > (-5.0f32).to_radians());
    }

    /// `0x007D9DF0`: the pivot is the figure's placement plus `2.0 * up - 0.22 * forward`; the
    /// mode's fallback for a figure without a model is the position plus 2.0 straight up
    /// (`0x007E5230`). The base is the terrain of the figure's **cell**, not the drawn ground.
    #[test]
    fn the_third_person_pivot_sits_two_above_the_cell_ground_and_behind_the_facing() {
        let grid = HeightGrid::flat(64, 0);
        let mut cam = StdCamera::new([0.0, 0.0]);
        cam.enter_third_person(hero_at(30.0, 30.0));
        // A hero with a model, drawn at (30, 30), standing on a cell whose raw height is 3.5 world
        // units, facing north: the pivot moves 0.22 back along the facing.
        cam.follow([30.0, 30.0], 3.5, Some([0.0, 1.0]));
        assert_eq!(cam.target[0], 30.0);
        assert!(
            (cam.target[1] - (30.0 - 0.22)).abs() < 1e-5,
            "{:?}",
            cam.target
        );
        assert!((cam.pivot_z - 5.5).abs() < 1e-6, "{}", cam.pivot_z);
        let view = cam.view(&grid);
        let pivot = Vec3::new(30.0, 29.78, 5.5);
        let back = (view.eye - pivot).length();
        assert!((back - 8.0).abs() < 1e-3, "{back}");
        // A figure without a model: no facing offset, the same height.
        cam.follow([30.0, 30.0], 3.5, None);
        assert_eq!(cam.target, [30.0, 30.0]);
        assert!((cam.pivot_z - 5.5).abs() < 1e-6, "{}", cam.pivot_z);
        // A zero facing has no direction to lean along; the pivot stays on the position.
        cam.follow([30.0, 30.0], 3.5, Some([0.0, 0.0]));
        assert_eq!(cam.target, [30.0, 30.0]);
    }

    #[test]
    fn the_third_person_eye_is_pulled_in_to_the_first_terrain_hit_of_the_pivot_ray() {
        // A hill (6 world units high) behind the hero. The engine's pull-in puts the eye where
        // the ray from the pivot meets the hill's face - on the surface, not a clearance above
        // it as the old height test did (which left it 0.6 above the ground).
        let mut heights = vec![0u16; 64 * 64];
        for y in 0..28usize {
            for x in 0..64usize {
                heights[y * 64 + x] = 600;
            }
        }
        let grid = HeightGrid::new(64, heights);
        let mut cam = StdCamera::new([0.0, 0.0]);
        cam.enter_third_person(hero_at(40.0, 40.0));
        cam.follow([40.0, 40.0], 0.0, None);
        let view = cam.view(&grid);
        let pivot = Vec3::new(40.0, 40.0, 2.0);
        let pulled = (view.eye - pivot).length();
        assert!(pulled < 8.0 - 0.5, "the eye was not pulled in: {pulled}");
        // The centre ray's own first hit, found by stepping, bounds the pull from above.
        let back = (view.eye - pivot).scale(1.0 / pulled);
        let mut hit = 0.0;
        while hit < 8.0 {
            let p = pivot + back.scale(hit);
            if p.z < grid.surface_raw(p.x / CELL_SIZE, p.y / CELL_SIZE) * HEIGHT_UNIT {
                break;
            }
            hit += 0.001;
        }
        assert!(pulled <= hit + 0.01, "pulled {pulled}, hill face at {hit}");
        let ground = grid.surface_raw(view.eye.x / CELL_SIZE, view.eye.y / CELL_SIZE) * HEIGHT_UNIT;
        assert!(
            (-0.6..0.3).contains(&(view.eye.z - ground)),
            "the eye sits {} above the hill's surface",
            view.eye.z - ground
        );
    }

    #[test]
    fn the_terrain_ray_walks_cells_and_finds_a_ramp() {
        // A ramp rising in +x: raw height 100 per cell. A level ray at z=5.5 from x=0 meets the
        // surface where 100 * x / 1.4 * 0.01 = 5.5, i.e. x = 7.7 (world).
        let mut heights = vec![0u16; 16 * 16];
        for y in 0..16usize {
            for x in 0..16usize {
                heights[y * 16 + x] = (x * 100) as u16;
            }
        }
        let grid = HeightGrid::new(16, heights);
        let hit = terrain_ray_hit(
            &grid,
            Vec3::new(0.5, 7.0, 5.5),
            Vec3::new(1.0, 0.0, 0.0),
            0.0,
        )
        .unwrap();
        assert!((hit.x - 7.7).abs() < 0.05, "{hit:?}");
        // The same ray capped short of the ramp finds nothing.
        assert!(terrain_ray_hit(
            &grid,
            Vec3::new(0.5, 7.0, 5.5),
            Vec3::new(1.0, 0.0, 0.0),
            1.0
        )
        .is_none());
        // A ray pointing away from the ground never meets it.
        assert!(terrain_ray_hit(
            &grid,
            Vec3::new(0.5, 7.0, 5.5),
            Vec3::new(1.0, 0.0, 1.0),
            0.0
        )
        .is_none());
    }

    #[test]
    fn a_world_point_projects_to_the_pixel_that_picks_it() {
        let grid = HeightGrid::flat(128, 1000);
        let view = StdCamera::at_cell(64, 64).view(&grid);
        let point = Vec3::new(64.0 * 1.4 + 6.0, 64.0 * 1.4 + 9.0, 10.0);
        let (px, py) = view.project(point, 800, 600).unwrap();
        let (origin, dir) = view.pick_ray(px, py, 800, 600);
        // The ray through the projected pixel passes through the point.
        let t = (point - origin).dot(dir);
        assert!((origin + dir.scale(t) - point).length() < 1e-2);
        // A point behind the eye has no pixel.
        assert!(view
            .project(view.eye - view.forward.scale(5.0), 800, 600)
            .is_none());
    }

    /// `SetViewAngles(fx, fy)` (0x007E9CC0, CAM-01-08): the scripted lens replaces the standard
    /// viewport fov. The engine's frustum is `tan(fx/2)` wide and `tan(fy/2)/aspect` tall; our
    /// camera has one field of view, the vertical, so the horizontal comes out as `fy`.
    #[test]
    fn a_cutscene_lens_replaces_the_standard_field_of_view() {
        let view = |angles| View {
            eye: Vec3::ZERO,
            forward: Vec3::new(0.0, 1.0, 0.0),
            right: Vec3::new(1.0, 0.0, 0.0),
            up: Vec3::new(0.0, 0.0, 1.0),
            view_angles: angles,
        };
        let standard = view(None).render_camera(1280, 720);
        let tan_h = (horizontal_fov(1280, 720) * 0.5).tan();
        let expected = 2.0 * (tan_h / (1280.0 / 720.0)).atan().to_degrees();
        assert!((standard.fov_y_degrees - expected).abs() < 1e-3);
        // The script's usual pair: the horizontal angle is the same at every window shape, the
        // vertical is it divided by the aspect.
        for (w, h) in [(1024u32, 768u32), (1280, 720), (2560, 1080)] {
            let camera = view(Some((0.8, 0.8))).render_camera(w, h);
            let aspect = w as f32 / h as f32;
            let tan_v = (camera.fov_y_degrees.to_radians() * 0.5).tan();
            assert!(
                (tan_v * aspect - 0.4f32.tan()).abs() < 1e-4,
                "{w}x{h}: horizontal half-tangent {} != {}",
                tan_v * aspect,
                0.4f32.tan()
            );
            assert!(camera.validate().is_ok());
        }
        // At 4:3 the default lens IS the standard camera (its fov formula is 0.8 there).
        let standard = view(None).render_camera(1024, 768);
        let lens = view(Some((0.8, 0.8))).render_camera(1024, 768);
        assert!((standard.fov_y_degrees - lens.fov_y_degrees).abs() < 0.05);
        // A lens of no angle (a program that passed nothing) keeps the standard view.
        let bad = view(Some((0.8, 0.0))).render_camera(1280, 720);
        assert!(
            (bad.fov_y_degrees - view(None).render_camera(1280, 720).fov_y_degrees).abs() < 1e-3
        );
        // Picking follows the same lens: the centre ray of the projected point returns it.
        let lens = view(Some((0.6, 0.6)));
        let point = Vec3::new(0.0, 10.0, 3.0);
        let (px, py) = lens.project(point, 800, 600).unwrap();
        let (origin, dir) = lens.pick_ray(px, py, 800, 600);
        let t = (point - origin).dot(dir);
        assert!((origin + dir.scale(t) - point).length() < 1e-2);
    }

    /// The live check of CAM-01-05 on a real map: the probe height, the eye's rounded base, the
    /// clearance push and the clamp, measured over Greyfell's slopes. T-001 carries no heights, so
    /// this is what closes "the numbers on a map are unchecked" (`std_camera.rs`'s module note).
    /// Skips without the corpus.
    ///
    /// Per sampled cell and zoom step: the eye's xy lies on the view ray at `distance` or further
    /// back (the clearance push only moves it towards the target, CAM-01-05); the eye keeps at
    /// least 5.0 world units of clearance over the raw height of its own (truncated, masked) cell;
    /// where the clamp did not fire the base `(eye.z + fwd.z*s)/0.01` is an integer raw unit (the
    /// `lrint` anchor the trace T-001 confirmed); and the probe height is a weighted mean of the
    /// +/-30-cell box, so it stays inside the box's raw range.
    #[test]
    fn the_standard_eye_on_greyfells_slopes_keeps_the_engines_probe_and_clearance() {
        let Some(grid) = greyfell_grid() else {
            eprintln!("skipped: no SPELLFORCE_CORPUS");
            return;
        };
        let side = i32::from(grid.size());
        let mut sampled = 0usize;
        let mut pushed = 0usize;
        let mut largest_push = 0.0f32;
        for step in [0usize, 2, 3] {
            for y in (8..side - 8).step_by(11) {
                for x in (8..side - 8).step_by(11) {
                    let mut cam = StdCamera::at_cell(0, 0);
                    let cell = [
                        f32::from(x as u16) * CELL_SIZE,
                        f32::from(y as u16) * CELL_SIZE,
                    ];
                    cam.restore_standard(cell, 0.0, step as u8);
                    cam.set_viewport(1920, 1080);
                    let view = cam.view(&grid);
                    sampled += 1;
                    let forward = view.forward;
                    // The distance along the ray from the target to the eye: the requested one, or
                    // further back by the push (the eye's xy is target - fwd.xy * s). In f64 so the
                    // reconstruction is not what f32 s rounding is measured against.
                    let s = ((f64::from(cell[1]) - f64::from(view.eye.y)) / f64::from(forward.y))
                        as f32;
                    let push = s - cam.distance;
                    assert!(
                        push > -2e-3,
                        "eye closer to the target than the distance ({push}) at ({x},{y}) step {step}"
                    );
                    assert!(
                        (cell[0] - view.eye.x - forward.x * s).abs() < 2e-3,
                        "eye off the view ray at ({x},{y}) step {step}"
                    );
                    if push > 2e-3 {
                        pushed += 1;
                        largest_push = largest_push.max(push);
                    }
                    let floor =
                        f32::from(grid.raw_masked(view.eye.x / CELL_SIZE, view.eye.y / CELL_SIZE))
                            * HEIGHT_UNIT;
                    let lift = view.eye.z - floor;
                    assert!(
                        lift >= tune(camera::MIN_CLEARANCE) - 2e-3,
                        "clearance {lift} at ({x},{y}) step {step}"
                    );
                    // Above the clamp's own value the z is the base's: a rounded raw unit under the
                    // ray (the clamp only ever writes exactly floor + 5.0).
                    if lift > tune(camera::MIN_CLEARANCE) + 2e-3 {
                        let base = (view.eye.z + forward.z * s) / HEIGHT_UNIT;
                        assert!(
                            (base - base.round()).abs() < 0.05,
                            "eye base {base} at ({x},{y}) step {step} is not a rounded raw unit"
                        );
                    }
                    // The probe is the smoothed height of the box around the ray point: a weighted
                    // mean with the engine's falloff (CAM-01-05), computed here from the spec's
                    // formula and compared with the implementation.
                    let probe = [
                        (cell[0] - forward.x * (0.5 * cam.distance - 7.5)) / CELL_SIZE,
                        (cell[1] - forward.y * (0.5 * cam.distance - 7.5)) / CELL_SIZE,
                    ];
                    let (probe_x, probe_y) = (probe[0] as i32, probe[1] as i32);
                    if (0..side).contains(&probe_x) && (0..side).contains(&probe_y) {
                        let span = cam.half_fov_tan * cam.distance / CELL_SIZE;
                        let centre = f32::from(grid.raw_masked(probe[0], probe[1]));
                        let (mut sum_w, mut sum_dh) = (0.0f32, 0.0f32);
                        for cy in (probe_y - 30).max(0)..=(probe_y + 30).min(side - 1) {
                            for cx in (probe_x - 30).max(0)..=(probe_x + 30).min(side - 1) {
                                if grid.tile(cx, cy) == Some(0) {
                                    continue;
                                }
                                let cheb = ((cx as f32) - probe[0])
                                    .abs()
                                    .max(((cy as f32) - probe[1]).abs());
                                let w = smooth_weight(
                                    cheb,
                                    span,
                                    tune(camera::TERRAIN_K_SLOPE),
                                    tune(camera::TERRAIN_K_OFFSET),
                                );
                                sum_w += w;
                                sum_dh += w * (f32::from(grid.raw(cx, cy).unwrap_or(0)) - centre);
                            }
                        }
                        let expected = if sum_w.abs() > 1.19e-7 {
                            centre + sum_dh / sum_w
                        } else {
                            centre
                        };
                        let probe_height = cam.smooth_height(&grid, probe[0], probe[1]);
                        assert!(
                            (probe_height - expected).abs() <= 1e-3 * expected.abs().max(1.0),
                            "probe {probe_height} != {expected} at ({x},{y}) step {step}"
                        );
                    }
                }
            }
        }
        assert!(sampled > 2000, "only {sampled} spots sampled");
        eprintln!(
            "Greyfell {side}x{side}: {sampled} standard views, {pushed} clearance pushes \
             (largest {largest_push:.3})"
        );
        // Greyfell's slopes must exercise the push, or the check above proved nothing.
        assert!(pushed > 0, "no clearance push on the whole map sample");
    }

    /// The steepest cell of a real map, and the eye numbers there (a spot for a capture). Skip
    /// without the corpus.
    #[test]
    fn the_steepest_slope_of_greyfell_shows_the_probe_and_clearance_numbers() {
        let Some(grid) = greyfell_grid() else {
            eprintln!("skipped: no SPELLFORCE_CORPUS");
            return;
        };
        let side = i32::from(grid.size());
        let mut best = (0i32, 0i32, 0i32);
        let mut ridge = Vec::new();
        for y in 4..side - 4 {
            for x in 4..side - 4 {
                let Some(here) = grid.raw(x, y) else { continue };
                // The largest 2-cell height step in the 8 neighbours, in raw units.
                let mut relief = 0i32;
                for (dx, dy) in [(2, 0), (-2, 0), (0, 2), (0, -2), (2, 2), (-2, -2)] {
                    if let Some(there) = grid.raw(x + dx, y + dy) {
                        relief = relief.max((i32::from(here) - i32::from(there)).abs());
                    }
                }
                if relief > best.2 {
                    best = (x, y, relief);
                }
                ridge.push((relief, x, y));
            }
        }
        ridge.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        // Greyfell's steepest ground is a cliff of more than ten world units over two cells: the
        // numbers below are only a check if the map has such a slope.
        assert!(best.2 > 1000, "the steepest relief is {} raw", best.2);
        eprintln!(
            "steepest: cell ({}, {}) relief {} raw",
            best.0, best.1, best.2
        );
        for (relief, x, y) in ridge.iter().take(8) {
            eprintln!("  ({x}, {y}) relief {relief} raw");
        }
        // The best slopes near the campaign's start cell (69, 265): a spot a scenario can reach
        // without a long walk, for the third-person capture pair.
        let near: Vec<_> = ridge
            .iter()
            .filter(|(relief, x, y)| {
                *relief >= 120 && (x - 69).abs() <= 70 && (y - 265).abs() <= 70
            })
            .take(8)
            .collect();
        for (relief, x, y) in near {
            eprintln!("  near the start: ({x}, {y}) relief {relief} raw");
        }
        // A coarse picture of the ridge near the start: rows are y (north up), columns x; the
        // digits are the raw height in tenths of the local range.
        let (x0, y0) = (64i32, 258i32);
        let mut low = u16::MAX;
        let mut high = 0u16;
        for y in y0..y0 + 32 {
            for x in x0..x0 + 32 {
                if let Some(raw) = grid.raw(x, y) {
                    low = low.min(raw);
                    high = high.max(raw);
                }
            }
        }
        eprintln!(
            "heights ({x0}..{}, {y0}..{}): {low}..{high} raw",
            x0 + 32,
            y0 + 32
        );
        for y in (y0..y0 + 32).rev() {
            let mut row = String::new();
            for x in x0..x0 + 32 {
                let raw = grid.raw(x, y).unwrap_or(0);
                let t = (f32::from(raw) - f32::from(low)) / (f32::from(high - low).max(1.0));
                row.push(char::from(b" .:-=+*#%@"[(t * 10.0).min(9.9) as usize]));
            }
            eprintln!("{y:4} {row}");
        }
        let (x, y) = (best.0 as u16, best.1 as u16);
        for step in [0usize, 1, 2, 3] {
            let mut cam = StdCamera::at_cell(0, 0);
            cam.restore_standard(
                [f32::from(x) * CELL_SIZE, f32::from(y) * CELL_SIZE],
                0.0,
                step as u8,
            );
            cam.set_viewport(1920, 1080);
            // The eased distance is the step's value at once after `restore_standard`; the pitch
            // is the step's table value.
            let view = cam.view(&grid);
            let forward = view.forward;
            let probe = [
                f32::from(x) * CELL_SIZE - forward.x * (0.5 * cam.distance - 7.5),
                f32::from(y) * CELL_SIZE - forward.y * (0.5 * cam.distance - 7.5),
            ];
            let base = (view.eye.z + forward.z * cam.distance) / HEIGHT_UNIT;
            let ground = f32::from(grid.raw_masked(view.eye.x / CELL_SIZE, view.eye.y / CELL_SIZE))
                * HEIGHT_UNIT;
            assert!(
                view.eye.z - ground >= tune(camera::MIN_CLEARANCE) - 1e-3,
                "step {step}: the eye is {} above the ground it stands over",
                view.eye.z - ground
            );
            eprintln!(
                "step {step}: target ({}, {}) dist {:.1} probe ({:.2}, {:.2}) base {:.1} raw \
                 eye ({:.2}, {:.2}, {:.2}) clear {:.2}",
                x,
                y,
                cam.distance,
                probe[0] / CELL_SIZE,
                probe[1] / CELL_SIZE,
                base,
                view.eye.x,
                view.eye.y,
                view.eye.z,
                view.eye.z - ground
            );
        }
    }
}

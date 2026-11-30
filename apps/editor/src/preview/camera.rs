// SPDX-License-Identifier: GPL-3.0-or-later
//! The unit preview's camera: an orbit around a standing model, zoomed by the wheel.
//!
//! The preview is the editor's own view of a figure, so the camera is ours (the plan's
//! "live 3D preview from `sf-render`", `docs/EDITOR-PLAN.md` §4.2): the game's own detail view
//! (`CUiDetailView`, UI-01-86) frames a bust from a fixed side, and this one has to turn. The
//! arithmetic is plain functions so it can be tested without a GPU or an install.

use sf_render::math::Vec3;
use sf_render::Camera;

/// The yaw the model is posed with: its meshes face game +y, and the camera's rest position is on
/// the model's -z side (the creation screen's rule, `sf_render::hero_preview` `FACING`).
pub const FACING: f32 = -std::f32::consts::FRAC_PI_2;

/// How much of the picture's height the figure fills (the creation preview's 0.92, a little
/// airier so the head and the feet are not cut by the orbit).
const FILL: f32 = 0.8;

/// The closest and farthest the wheel may take the eye, as a multiple of the framing distance.
pub const MIN_ZOOM: f32 = 0.35;
pub const MAX_ZOOM: f32 = 3.5;
/// The lowest and highest the drag may tilt the eye, radians (-0.35 is slightly below the model's
/// middle, 1.25 is almost straight down).
pub const MIN_PITCH: f32 = -0.35;
pub const MAX_PITCH: f32 = 1.25;
/// How far one pixel of drag turns the eye, radians.
const RADIANS_PER_PIXEL: f32 = 0.01;
/// How much one wheel notch changes the framing distance (a notch is about 50 units of
/// `raw_scroll_delta`).
const ZOOM_PER_SCROLL: f32 = 0.0015;

/// The portrait's side, pixels: the detail window, `DETAIL_WINDOW = (4, 597, 166, 166)` on the
/// game's 1024x768 canvas (`crates/sf-ui/src/hud.rs:299`), which is what the HUD draws a selected
/// figure's rendered portrait into (UI-01-86).
pub const PORTRAIT: u32 = 166;

/// Where the preview's eye sits around the model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    /// Around the vertical axis, radians (0 = in front of the model, the side its meshes face).
    pub yaw: f32,
    /// Above the model's middle, radians.
    pub pitch: f32,
    /// The framing distance as a multiple of the fitted one: below 1 is closer.
    pub zoom: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Orbit {
            yaw: 0.0,
            pitch: 0.12,
            zoom: 1.0,
        }
    }
}

impl Orbit {
    /// The orbit after a drag of `(dx, dy)` pixels.
    pub fn dragged(self, dx: f32, dy: f32) -> Orbit {
        let yaw = wrap_angle(self.yaw + dx * RADIANS_PER_PIXEL);
        let pitch = (self.pitch + dy * RADIANS_PER_PIXEL).clamp(MIN_PITCH, MAX_PITCH);
        Orbit { yaw, pitch, ..self }
    }

    /// The orbit after `scroll` units of the wheel (positive is a notch up, which comes closer).
    pub fn zoomed(self, scroll: f32) -> Orbit {
        let zoom = (self.zoom * (1.0 - scroll * ZOOM_PER_SCROLL)).clamp(MIN_ZOOM, MAX_ZOOM);
        Orbit { zoom, ..self }
    }
}

/// An angle in `(-pi, pi]`, so a long drag does not lose its sine to a huge argument.
pub fn wrap_angle(angle: f32) -> f32 {
    let two_pi = std::f32::consts::TAU;
    let wrapped = (angle + std::f32::consts::PI).rem_euclid(two_pi) - std::f32::consts::PI;
    if wrapped <= -std::f32::consts::PI {
        wrapped + two_pi
    } else {
        wrapped
    }
}

/// The distance the eye stands from the model's centre when the figure just fills the picture:
/// half the height over the tangent of half the vertical field of view, over the fill share.
pub fn framing_distance(height: f32) -> f32 {
    let fov = Camera::look_at(Vec3::ZERO, Vec3::Y, Vec3::Y).fov_y_radians();
    let height = height.max(0.1);
    (height * 0.5 / FILL) / (fov * 0.5).tan()
}

/// The preview's camera: the eye on the orbit around `centre`, looking at it, with a clip range
/// that follows the distance so a zoomed-in face keeps its depth precision.
pub fn camera(centre: Vec3, height: f32, orbit: Orbit) -> Camera {
    let distance = framing_distance(height) * orbit.zoom;
    let (sin_pitch, cos_pitch) = orbit.pitch.sin_cos();
    let eye = Vec3::new(
        centre.x + distance * cos_pitch * orbit.yaw.sin(),
        centre.y + distance * sin_pitch,
        centre.z - distance * cos_pitch * orbit.yaw.cos(),
    );
    Camera::look_at(eye, centre, Vec3::Y).with_clip((distance * 0.02).max(0.02), distance * 8.0)
}

/// The picture's width over its height: the panel draws the preview 1.15 times taller than wide.
pub const PREVIEW_ASPECT: f32 = 1.0 / 1.15;

/// The vertical and horizontal half-angles of the preview's picture.
pub fn half_angles() -> (f32, f32) {
    let fov = Camera::look_at(Vec3::ZERO, Vec3::Y, Vec3::Y).fov_y_radians();
    let half_v = fov * 0.5;
    let half_h = (PREVIEW_ASPECT * half_v.tan()).atan();
    (half_v, half_h)
}

/// The distance at which a model that reaches `half_width` off the view's axis and is
/// `half_height` tall fits the picture, with 15 % of air so the orbit never cuts a corner.
///
/// A figure is framed by its height alone ([`camera`]): it stands upright and is narrow. A
/// building or an object is not - a hut is wider than it is tall - so framing it by height puts
/// the eye inside its walls (round 56: the "Iron Armory" preview was a wall of wooden planks).
pub fn fit_distance(half_width: f32, half_height: f32) -> f32 {
    let (half_v, half_h) = half_angles();
    let across = half_width.max(0.05) / half_h.tan();
    let up = half_height.max(0.05) / half_v.tan();
    across.max(up) * 1.15
}

/// The orbit camera for a model of `(half_width, half_height)` about `centre`: the eye stands far
/// enough that the whole box fits the picture in both directions.
pub fn fit_camera(centre: Vec3, half_width: f32, half_height: f32, orbit: Orbit) -> Camera {
    let distance = fit_distance(half_width, half_height) * orbit.zoom;
    let (sin_pitch, cos_pitch) = orbit.pitch.sin_cos();
    let eye = Vec3::new(
        centre.x + distance * cos_pitch * orbit.yaw.sin(),
        centre.y + distance * sin_pitch,
        centre.z - distance * cos_pitch * orbit.yaw.cos(),
    );
    Camera::look_at(eye, centre, Vec3::Y).with_clip((distance * 0.02).max(0.02), distance * 8.0)
}

/// The game's detail-window view: the top quarter of a figure's height is framed in the portrait
/// (`DETAIL_VIEW = 0.25`, `apps/openforce/src/ingame/windows.rs:735`, the value the HUD passes to
/// `sf_ui::bust::Bust::framing`).
pub const DETAIL_VIEW: f32 = 0.25;

/// The height below which a figure has no head in the detail window (`DETAIL_WINDOW_BOTTOM` in
/// `sf_ui::bust`, UI-01-86): such a figure is framed whole.
const DETAIL_WINDOW_BOTTOM: f32 = 1.285;

/// The bounds of `positions`, or `None` for no vertex.
fn bounds(positions: &[[f32; 3]]) -> Option<([f32; 3], [f32; 3])> {
    positions.first()?;
    let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in positions {
        for ((lo, hi), v) in min.iter_mut().zip(max.iter_mut()).zip(p) {
            *lo = lo.min(*v);
            *hi = hi.max(*v);
        }
    }
    Some((min, max))
}

/// The fraction of a model's height a square portrait frames: the rule of
/// `sf_ui::bust::Bust::framing(1.0, close)` (`bust.rs:397`, the engine's detail camera). A figure
/// that does not reach the window's bottom, or whose width across x is over 0.6 of its height, is
/// framed whole (the wider of its width and depth, over the height, times 1.1, at least 1.05);
/// any other figure gets `close`. Kept in step with `Bust::framing` by hand: the editor does not
/// depend on `sf-ui`, so the one call that would share the rule cannot be made from here.
pub fn bust_framing(positions: &[[f32; 3]], close: f32) -> Option<f32> {
    let (min, max) = bounds(positions)?;
    let height = (max[1] - min[1]).max(0.0);
    let width = (max[0] - min[0]).max(0.0);
    let depth = (max[2] - min[2]).max(0.0);
    let low = height < DETAIL_WINDOW_BOTTOM;
    let across = if low { width.max(depth) } else { width };
    Some(if low || across > height * 0.6 {
        (across.max(height) / height.max(1e-3) * 1.1).max(1.05)
    } else {
        close
    })
}

/// The portrait camera of a posed model: the game's bust framing (`bust_framing` with
/// [`DETAIL_VIEW`]), drawn the way `sf_ui::bust::Bust::render` lays its picture out. The view's
/// height is `height * view`; its top sits 4% of that above the model's top; the picture centres
/// on the head's x (the mean x of the vertices in the top tenth; the box's middle for a model with
/// no head) and on the model's middle z. The eye stands on the model's -z side turned by `yaw`
/// (the orbit's yaw), level, at the distance where the vertical field holds exactly the view.
pub fn portrait_camera(positions: &[[f32; 3]], yaw: f32) -> Option<Camera> {
    let (min, max) = bounds(positions)?;
    let view = bust_framing(positions, DETAIL_VIEW)?;
    let height = (max[1] - min[1]).max(0.0);
    let view_h = (height * view).max(1e-3);
    let head_floor = max[1] - height * 0.1;
    let (mut sum, mut n) = (0.0_f32, 0_u32);
    for p in positions {
        if p[1] >= head_floor {
            sum += p[0];
            n += 1;
        }
    }
    let cx = if n > 0 {
        sum / n as f32
    } else {
        (min[0] + max[0]) * 0.5
    };
    let top = max[1] + view_h * 0.04;
    let target = Vec3::new(cx, top - view_h * 0.5, (min[2] + max[2]) * 0.5);
    let fov = Camera::look_at(Vec3::ZERO, Vec3::Y, Vec3::Y).fov_y_radians();
    let distance = (view_h * 0.5) / (fov * 0.5).tan();
    let eye = Vec3::new(
        target.x + distance * yaw.sin(),
        target.y,
        target.z - distance * yaw.cos(),
    );
    Some(
        Camera::look_at(eye, target, Vec3::Y)
            .with_clip((distance * 0.02).max(0.02), distance * 8.0),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn centre() -> Vec3 {
        Vec3::new(1.0, 1.1, -2.0)
    }

    /// Rest orbit: the eye is in front of the model (its -z side), level with a slight raise, and
    /// looks at the centre.
    #[test]
    fn the_rest_orbit_looks_at_the_model_from_the_front() {
        let orbit = Orbit {
            pitch: 0.0,
            ..Orbit::default()
        };
        let camera = camera(centre(), 2.0, orbit);
        assert!((camera.eye.z - (centre().z - framing_distance(2.0))).abs() < 1e-3);
        assert!((camera.eye.x - centre().x).abs() < 1e-4);
        assert!((camera.eye.y - centre().y).abs() < 1e-4);
        assert!((camera.target - centre()).length() < 1e-5);
    }

    /// The figure fits: half its height at the centre's distance is within the vertical field.
    #[test]
    fn the_figure_fits_the_picture() {
        for height in [0.8_f32, 2.0, 4.5] {
            let distance = framing_distance(height);
            let half_angle = (height * 0.5 / distance).atan();
            let fov = Camera::look_at(Vec3::ZERO, Vec3::Y, Vec3::Y).fov_y_radians();
            assert!(
                half_angle < fov * 0.5,
                "a {height} m figure overflows the {fov} rad field"
            );
        }
    }

    /// A quarter turn moves the eye from -z to +x, and a higher pitch lifts it.
    #[test]
    fn the_orbit_moves_around_and_above() {
        let rest = camera(centre(), 2.0, Orbit::default());
        let turned = camera(
            centre(),
            2.0,
            Orbit {
                yaw: std::f32::consts::FRAC_PI_2,
                pitch: 0.0,
                zoom: 1.0,
            },
        );
        assert!(turned.eye.x > centre().x + 1.0);
        assert!((turned.eye.z - centre().z).abs() < 1e-3);
        let raised = camera(
            centre(),
            2.0,
            Orbit {
                pitch: 0.6,
                ..Orbit::default()
            },
        );
        assert!(raised.eye.y > rest.eye.y);
    }

    /// A wide, flat model (a building) fits the picture in both directions: the horizontal is the
    /// narrow one in a portrait picture, and framing by height alone used to put the eye inside
    /// the walls (round 56).
    #[test]
    fn a_wide_model_fits_the_picture_across_and_up() {
        let (half_v, half_h) = half_angles();
        assert!(half_h < half_v, "a portrait picture is narrower across");
        let (half_width, half_height) = (8.0_f32, 3.0_f32);
        let distance = fit_distance(half_width, half_height);
        let across = (half_width / distance).atan();
        let up = (half_height / distance).atan();
        assert!(across <= half_h, "{across} > {half_h}");
        assert!(up <= half_v, "{up} > {half_v}");
        assert!(across > half_h * 0.6, "the model is framed close enough");
        // A tall, narrow model is framed by its height instead.
        let tall = fit_distance(0.5, 4.0);
        assert!((tall - 4.0 / half_v.tan() * 1.15).abs() < 1e-3, "{tall}");
        // The fit camera stands farther than the figure framing and looks at the centre.
        let orbit = Orbit::default();
        let camera = fit_camera(centre(), half_width, half_height, orbit);
        assert!((camera.target - centre()).length() < 1e-4);
        assert!((camera.eye - centre()).length() > framing_distance(2.0));
    }

    /// A drag turns and tilts, the tilt stops at its bounds and the yaw stays wrapped.
    #[test]
    fn a_drag_turns_and_tilts_within_bounds() {
        let start = Orbit::default();
        let turned = start.dragged(100.0, -50.0);
        assert!(turned.yaw > start.yaw);
        assert!(turned.pitch < start.pitch);
        let far_up = start.dragged(0.0, 10_000.0);
        assert_eq!(far_up.pitch, MAX_PITCH);
        let far_down = start.dragged(0.0, -10_000.0);
        assert_eq!(far_down.pitch, MIN_PITCH);
        let spun = start.dragged(1_000_000.0, 0.0);
        assert!(spun.yaw > -std::f32::consts::PI && spun.yaw <= std::f32::consts::PI);
    }

    /// The wheel comes closer on a notch up and stops at the bounds.
    #[test]
    fn the_wheel_zooms_within_bounds() {
        let start = Orbit::default();
        assert!(start.zoomed(50.0).zoom < start.zoom);
        assert!(start.zoomed(-50.0).zoom > start.zoom);
        assert_eq!(start.zoomed(1_000_000.0).zoom, MIN_ZOOM);
        assert_eq!(start.zoomed(-1_000_000.0).zoom, MAX_ZOOM);
        // A zoomed-in eye is closer to the model.
        let near = camera(centre(), 2.0, start.zoomed(1000.0));
        let far = camera(centre(), 2.0, start);
        assert!((near.eye - centre()).length() < (far.eye - centre()).length());
    }

    /// A portrait is the detail window's square.
    #[test]
    fn the_portrait_is_the_detail_windows_side() {
        assert_eq!(PORTRAIT, 166);
    }

    /// A column of vertices from `feet` to `head` metres, `width` across x.
    fn figure(feet: f32, head: f32, width: f32) -> Vec<[f32; 3]> {
        let mut points = Vec::new();
        for i in 0..=10 {
            let t = i as f32 / 10.0;
            points.push([0.0, feet + (head - feet) * t, 0.0]);
        }
        points.push([width, head, 0.0]);
        points.push([-width, feet, 0.0]);
        points
    }

    /// The framing is the bust's rule: an upright figure of 2 m that is 0.8 m across is framed
    /// head and shoulders (the close value), a figure under the window's bottom is framed whole,
    /// and a wide figure (across over 0.6 of its height) is framed whole too.
    #[test]
    fn the_framing_is_the_busts_rule() {
        let upright = figure(0.0, 2.0, 0.4);
        assert_eq!(bust_framing(&upright, DETAIL_VIEW), Some(DETAIL_VIEW));
        let low = figure(0.0, 1.0, 0.4);
        let whole = bust_framing(&low, DETAIL_VIEW).unwrap();
        assert!((whole - (1.0_f32 * 1.1).max(1.05)).abs() < 1e-5, "{whole}");
        let wide = figure(0.0, 2.0, 1.5);
        let framed = bust_framing(&wide, DETAIL_VIEW).unwrap();
        assert!((framed - (3.0_f32 / 2.0 * 1.1)).abs() < 1e-5, "{framed}");
    }

    /// The portrait camera holds the framed view exactly: the vertical field at the eye's
    /// distance is the view's height, the model's top sits 4% of the view below the picture's top
    /// and the picture is centred on the head.
    #[test]
    fn the_portrait_camera_is_the_framing() {
        let positions = figure(0.0, 2.0, 0.4);
        let camera = portrait_camera(&positions, 0.0).unwrap();
        let view_h = 2.0 * DETAIL_VIEW;
        let distance = (camera.eye - camera.target).length();
        let fov = Camera::look_at(Vec3::ZERO, Vec3::Y, Vec3::Y).fov_y_radians();
        assert!((distance * (fov * 0.5).tan() - view_h * 0.5).abs() < 1e-4);
        assert!((camera.target.y - (2.0 + view_h * 0.04 - view_h * 0.5)).abs() < 1e-5);
        // The head is the vertices in the top tenth (y >= 1.8): (0, 1.8), (0, 2.0), (0.4, 2.0).
        // The picture centres on their mean x.
        assert!(
            (camera.target.x - 0.4 / 3.0).abs() < 1e-5,
            "{}",
            camera.target.x
        );
        assert!((camera.eye.z - (camera.target.z - distance)).abs() < 1e-5);
    }

    /// A portrait with no vertices has no camera.
    #[test]
    fn a_model_without_vertices_has_no_portrait() {
        assert!(portrait_camera(&[], 0.0).is_none());
        assert!(bust_framing(&[], DETAIL_VIEW).is_none());
    }
}

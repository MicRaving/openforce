// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutscene camera in the window: the placement the world reports, built as the renderer's
//! camera (`SF2-CUT-CAMERA`, `SF2-CUT-STILL`, `SF2-CUT-HANDOVER`).
//!
//! The world samples its camera track once per tick (`sf2_game::cutscene::CameraTrack::tick`):
//! the active take's eye, look-at point, field of view and up angle, or the still camera's eye
//! and look-at point. This module builds the renderer camera from that placement and drops it the
//! moment the track reports none, so the player's own rig draws again. Nothing happens
//! automatically in the original: the scene's script sends `CameraTrackClear` and `CameraStop`
//! (`SF2-CUT-HANDOVER`).
//!
//! Nothing is blended: the engine cuts from one take to the next (`src: 0x007477D0 [decomp]`), so
//! a placement is built from the frame it is handed and never eased from the last one.
//!
//! Space: a take's `Position` is SF2 `(x, height, z)` with `y` up, which is the renderer's own
//! `(x, y, z)` order, so the values are used as they are (`SF2-CUT-TAKE-SPACE`).

use sf2_game::cutscene::{Camera as Placement, CameraFrame};
use sf_render::std_camera::{far, near};
use sf_render::{Camera, Vec3};

/// The picture camera of one frame: what the window draws with instead of the player's rig.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// The renderer camera: the placement's eye and look-at point, the take's field of view, and
    /// an up vector rolled by the take's up angle.
    pub camera: Camera,
    /// The active take's file name (the name the script passed, completed by the file layer's
    /// camera parameter); `None` when the still camera draws instead.
    pub take: Option<String>,
    /// Whether the source is `CameraSet`'s still camera (`SF2-CUT-STILL`) rather than a take.
    pub still: bool,
}

/// The picture the world's frame asks for, or `None` when the player's rig draws
/// (`SF2-CUT-HANDOVER`).
///
/// `still_fov_degrees` is the projection a still camera keeps: it has no field of view of its
/// own (`SF2-CUT-STILL`), so the client's own is used. A take's field of view replaces it.
#[must_use]
pub fn picture(frame: &CameraFrame, still_fov_degrees: f32) -> Option<Picture> {
    let placement = frame.placement_or_still()?;
    let from_take = frame.placement.is_some();
    Some(Picture {
        camera: camera_of(&placement, still_fov_degrees),
        take: if from_take { frame.take.clone() } else { None },
        still: !from_take,
    })
}

/// The renderer camera one placement describes (`SF2-CUT-CAMERA`).
///
/// Eye and look-at point are the take's own values; forward is `normalize(look - eye)`, right is
/// `normalize(up * forward)` and up is `forward * right` (the engine's left-handed basis). The
/// take's up angle rolls that up vector about forward, and its field of view (radians) is the
/// vertical one.
#[must_use]
pub fn camera_of(placement: &Placement, still_fov_degrees: f32) -> Camera {
    let eye = render_point(placement.position);
    let mut target = render_point(placement.look_at);
    // Two tracks on the same point have no direction; look one unit forward so the matrix stays
    // finite. No take of the corpus does this.
    if (target - eye).length() < 1e-4 {
        target = eye + Vec3::new(0.0, 0.0, 1.0);
    }
    let forward = (target - eye).normalize_or(Vec3::new(0.0, 0.0, 1.0));
    // A camera looking straight up or down cannot roll about the world's up: use the forward
    // axis's own perpendicular.
    let reference = if forward.dot(Vec3::Y).abs() > 0.999 {
        Vec3::new(0.0, 0.0, 1.0)
    } else {
        Vec3::Y
    };
    let up = rolled(reference, forward, placement.up as f32).normalize_or(Vec3::Y);
    let mut camera = Camera::look_at(eye, target, up).with_clip(near(), far());
    camera.fov_y_degrees = if placement.fov.is_finite() && placement.fov > 0.0 {
        (placement.fov as f32).to_degrees()
    } else {
        still_fov_degrees
    };
    camera
}

/// The SF2 point `(x, height, z)` in the renderer's Y-up space (the same three values).
fn render_point(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

/// `v` rotated about the unit `axis` by `angle` radians (Rodrigues' formula).
///
/// The take's up angle has no measured sign in the corpus (`UpVector` is 0 in every p301 take);
/// a positive angle leans the top of the picture to the camera's right, which is OpenForce's
/// reading (`SF2-CUT-CAMERA`).
fn rolled(v: Vec3, axis: Vec3, angle: f32) -> Vec3 {
    if !angle.is_finite() || angle == 0.0 {
        return v;
    }
    let (sin, cos) = angle.sin_cos();
    v.scale(cos) + axis.cross(v).scale(sin) + axis.scale(axis.dot(v) * (1.0 - cos))
}

/// The pixel (top-left origin) a point at SF2 `(x, height, z)` shows at under `camera`, or `None`
/// behind the eye. The projection is the take's own, not the standard camera's formula.
#[must_use]
pub fn project(camera: &Camera, point: [f32; 3], viewport: (u32, u32)) -> Option<(f32, f32)> {
    let (width, height) = viewport;
    if width == 0 || height == 0 {
        return None;
    }
    let aspect = width as f32 / height as f32;
    let clip = camera
        .view_projection(aspect)
        .transform_point4(Vec3::new(point[0], point[1], point[2]));
    let [x, y, _, w] = clip;
    if !w.is_finite() || w <= 1e-4 {
        return None;
    }
    Some((
        ((x / w) + 1.0) * 0.5 * width as f32,
        (1.0 - (y / w)) * 0.5 * height as f32,
    ))
}

/// The ray through a pixel, as the renderer-space `(origin, unit direction)` of `(x, height, z)`
/// coordinates: the inverse of [`project`] under the take's own field of view.
#[must_use]
pub fn ray(camera: &Camera, pixel: (f32, f32), viewport: (u32, u32)) -> (Vec3, Vec3) {
    let (width, height) = (viewport.0.max(1) as f32, viewport.1.max(1) as f32);
    let forward = (camera.target - camera.eye).normalize_or(Vec3::new(0.0, 0.0, 1.0));
    let right = camera
        .up
        .cross(forward)
        .normalize_or(Vec3::new(1.0, 0.0, 0.0));
    let up = forward.cross(right);
    let tan_v = (camera.fov_y_radians() * 0.5).tan();
    let tan_h = tan_v * (width / height);
    let nx = (pixel.0 / width) * 2.0 - 1.0;
    let ny = 1.0 - (pixel.1 / height) * 2.0;
    let direction =
        (forward + right.scale(nx * tan_h) + up.scale(ny * tan_v)).normalize_or(forward);
    (camera.eye, direction)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;
    use sf2_game::cutscene::StillCamera;

    fn placement(position: [f64; 3], look_at: [f64; 3]) -> Placement {
        Placement {
            position,
            look_at,
            fov: 0.8,
            up: 0.0,
        }
    }

    fn frame(take: Option<&str>, placement: Option<Placement>) -> CameraFrame {
        CameraFrame {
            take: take.map(str::to_string),
            placement,
            still: None,
            playing: take.is_some(),
        }
    }

    #[test]
    fn a_take_placement_is_the_renderer_camera() {
        let take = placement([174.55, 20.82, 323.88], [175.63, 20.39, 326.64]);
        let camera = camera_of(&take, 60.0);
        assert_eq!(camera.eye, Vec3::new(174.55, 20.82, 323.88));
        assert_eq!(camera.target, Vec3::new(175.63, 20.39, 326.64));
        // The take's field of view is the vertical one, in degrees.
        assert!((camera.fov_y_degrees - 0.8f32.to_degrees()).abs() < 1e-4);
        assert!((camera.up - Vec3::Y).length() < 1e-5, "{:?}", camera.up);
        assert!(camera.validate().is_ok());
    }

    #[test]
    fn a_still_camera_keeps_the_clients_projection() {
        let still = Placement {
            position: [10.0, 20.0, 30.0],
            look_at: [11.0, 20.0, 31.0],
            fov: 0.0,
            up: 0.0,
        };
        let camera = camera_of(&still, 55.0);
        assert!((camera.fov_y_degrees - 55.0).abs() < 1e-5);
        // `picture` marks it as the still camera, with no take name.
        let mut frame = frame(None, None);
        frame.still = Some(StillCamera {
            position: [10.0, 20.0, 30.0],
            look_at: [11.0, 20.0, 31.0],
        });
        let picture = picture(&frame, 55.0).unwrap();
        assert!(picture.still);
        assert!(picture.take.is_none());
        assert!((picture.camera.fov_y_degrees - 55.0).abs() < 1e-5);
    }

    #[test]
    fn the_up_angle_rolls_about_the_forward_axis() {
        let mut take = placement([0.0, 0.0, 0.0], [0.0, 0.0, 10.0]);
        take.up = 0.3;
        let camera = camera_of(&take, 60.0);
        let forward = (camera.target - camera.eye).normalize_or(Vec3::new(0.0, 0.0, 1.0));
        assert!((camera.up.dot(forward)).abs() < 1e-5, "up stays square");
        assert!(
            (camera.up - Vec3::Y).length() > 0.01,
            "the up angle tilted it"
        );
        assert!((camera.up.length() - 1.0).abs() < 1e-5);
        // And a rotation of zero leaves the world's up exactly.
        take.up = 0.0;
        assert!((camera_of(&take, 60.0).up - Vec3::Y).length() < 1e-6);
    }

    #[test]
    fn two_takes_cut_without_a_blend() {
        let first = picture(
            &frame(
                Some("A.tak"),
                Some(placement([0.0, 1.0, 0.0], [0.0, 1.0, 10.0])),
            ),
            60.0,
        )
        .unwrap();
        let second = picture(
            &frame(
                Some("B.tak"),
                Some(placement([90.0, 5.0, 90.0], [90.0, 5.0, 100.0])),
            ),
            60.0,
        )
        .unwrap();
        assert_eq!(first.take.as_deref(), Some("A.tak"));
        assert_eq!(second.take.as_deref(), Some("B.tak"));
        // The second is built from its own placement alone: nothing of the first is carried.
        assert_eq!(second.camera.eye, Vec3::new(90.0, 5.0, 90.0));
        assert_eq!(first.camera.eye, Vec3::new(0.0, 1.0, 0.0));
    }

    #[test]
    fn no_placement_is_no_picture() {
        assert!(picture(&frame(None, None), 60.0).is_none());
    }

    #[test]
    fn a_projected_point_lies_on_its_ray() {
        let camera = camera_of(
            &placement([174.55, 20.82, 323.88], [175.63, 20.39, 326.64]),
            60.0,
        );
        let viewport = (1280, 720);
        // A point on the shot's own line of sight: the middle of the picture, by the take's fov.
        let target = Vec3::new(175.63, 20.39, 326.64);
        let pixel = project(&camera, target.to_array(), viewport).unwrap();
        assert!(
            (600.0..680.0).contains(&pixel.0) && (330.0..390.0).contains(&pixel.1),
            "{pixel:?}"
        );
        let (origin, direction) = ray(&camera, pixel, viewport);
        let along = target - origin;
        assert!(along.dot(direction) > 0.0, "in front of the eye");
        assert!(
            along.cross(direction).length() < 0.05,
            "off the ray by {}",
            along.cross(direction).length()
        );
    }
}

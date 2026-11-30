// SPDX-License-Identifier: GPL-3.0-or-later
//! Cameras: a resolution-independent view, and the named spec a capture records.
//!
//! The camera is deliberately **not** part of the simulated world: the sim owns cells and
//! entities, the renderer owns the eye (`docs/ARCHITECTURE.md` §4). A [`Camera`] therefore
//! carries no aspect ratio — aspect follows the capture resolution, so the same camera spec
//! reproduces the same view at any size.

use crate::error::{err, ErrorKind, R};
use crate::math::{Mat4, Vec3};
use serde::{Deserialize, Serialize};

/// The default vertical field of view.
pub const DEFAULT_FOV_Y_DEGREES: f32 = 45.0;

/// A camera: an eye, a target, an up vector, a field of view and a clip range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_y_degrees: f32,
    pub near: f32,
    pub far: f32,
}

impl Camera {
    /// A camera looking from `eye` to `target` with the default field of view and clip range.
    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Self {
        Self {
            eye,
            target,
            up,
            fov_y_degrees: DEFAULT_FOV_Y_DEGREES,
            near: 0.05,
            far: 10_000.0,
        }
    }

    /// The same camera with an explicit clip range.
    pub fn with_clip(mut self, near: f32, far: f32) -> Self {
        self.near = near;
        self.far = far;
        self
    }

    /// A camera that frames a bounding box, looking down the left-handed forward axis.
    ///
    /// This is the renderer's own framing rule, not the original game's camera: no camera
    /// behaviour is claimed (`docs/PARITY.md` §4 makes camera semantics a later obligation).
    pub fn frame_bounds(min: Vec3, max: Vec3) -> Self {
        let center = (min + max).scale(0.5);
        let extent = max - min;
        let radius = (extent.length() * 0.5).max(1.0);
        let fov = self::fov_radians(DEFAULT_FOV_Y_DEGREES);
        let distance = radius / (fov * 0.5).tan() * 1.2;
        let eye = Vec3::new(center.x, center.y + radius * 0.75, center.z - distance);
        Camera::look_at(eye, center, Vec3::Y)
            .with_clip((radius * 0.01).max(0.05), distance + radius * 4.0)
    }

    pub fn view(&self) -> Mat4 {
        Mat4::look_at(self.eye, self.target, self.up)
    }

    pub fn projection(&self, aspect: f32) -> Mat4 {
        Mat4::perspective_lh(self.fov_y_radians(), aspect, self.near, self.far)
    }

    pub fn fov_y_radians(&self) -> f32 {
        fov_radians(self.fov_y_degrees)
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view()
    }

    pub fn is_finite(&self) -> bool {
        self.eye.is_finite()
            && self.target.is_finite()
            && self.up.is_finite()
            && self.fov_y_degrees.is_finite()
            && self.near.is_finite()
            && self.far.is_finite()
    }

    /// Refuse a camera that would produce a NaN matrix or an inverted frustum.
    pub fn validate(&self) -> R<()> {
        if !self.is_finite() {
            return Err(err(ErrorKind::Schema, "camera has a non-finite field"));
        }
        if (self.eye - self.target).length() < 1e-4 {
            return Err(err(
                ErrorKind::Schema,
                "camera eye and target coincide; the view direction is undefined",
            ));
        }
        if !(self.fov_y_degrees > 0.0 && self.fov_y_degrees < 180.0) {
            return Err(err(
                ErrorKind::Schema,
                format!("camera fov {0}° is not in (0, 180)", self.fov_y_degrees),
            ));
        }
        if !(self.near > 0.0 && self.far > self.near) {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "camera clip range [{0}, {1}] is not near > 0 and far > near",
                    self.near, self.far
                ),
            ));
        }
        Ok(())
    }
}

fn fov_radians(degrees: f32) -> f32 {
    degrees * std::f32::consts::PI / 180.0
}

/// A named camera: what a capture records in its metadata and what a review sheet cites.
///
/// Every field but `eye` and `target` has a default, so a review-sheet spec can name a camera in
/// three lines (`{"name": …, "eye": …, "target": …}`) — the same defaults
/// [`CameraSpec::from_json`] applies. The defaults do not change serialisation: a written sidecar
/// still carries every field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraSpec {
    /// The name the capture records, e.g. `auto` or `overview`.
    #[serde(default = "default_camera_name")]
    pub name: String,
    pub eye: [f32; 3],
    pub target: [f32; 3],
    #[serde(default = "default_up")]
    pub up: [f32; 3],
    #[serde(default = "default_fov_y_degrees")]
    pub fov_y_degrees: f32,
    #[serde(default = "default_near")]
    pub near: f32,
    #[serde(default = "default_far")]
    pub far: f32,
}

fn default_camera_name() -> String {
    "capture".to_string()
}

fn default_up() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

fn default_fov_y_degrees() -> f32 {
    DEFAULT_FOV_Y_DEGREES
}

fn default_near() -> f32 {
    0.05
}

fn default_far() -> f32 {
    10_000.0
}

impl CameraSpec {
    /// Name a camera.
    pub fn named(name: impl Into<String>, camera: Camera) -> Self {
        Self {
            name: name.into(),
            eye: camera.eye.to_array(),
            target: camera.target.to_array(),
            up: camera.up.to_array(),
            fov_y_degrees: camera.fov_y_degrees,
            near: camera.near,
            far: camera.far,
        }
    }

    pub fn to_camera(&self) -> Camera {
        Camera {
            eye: Vec3::from_array(self.eye),
            target: Vec3::from_array(self.target),
            up: Vec3::from_array(self.up),
            fov_y_degrees: self.fov_y_degrees,
            near: self.near,
            far: self.far,
        }
    }

    /// Parse a `render.capture` `camera` parameter: `{"name"?, "eye", "target", "up"?, "fov_y"?,
    /// "near"?, "far"?}`. Every field is optional except `eye` and `target`.
    pub fn from_json(value: &serde_json::Value) -> R<CameraSpec> {
        let obj = value
            .as_object()
            .ok_or_else(|| err(ErrorKind::Schema, "camera must be a JSON object"))?;
        let eye = json_vec3(obj.get("eye"), "camera.eye")?;
        let target = json_vec3(obj.get("target"), "camera.target")?;
        let up = match obj.get("up") {
            Some(v) => json_vec3(Some(v), "camera.up")?,
            None => Vec3::Y,
        };
        let fov = match obj.get("fov_y").and_then(|v| v.as_f64()) {
            Some(v) => v as f32,
            None => DEFAULT_FOV_Y_DEGREES,
        };
        let near = match obj.get("near").and_then(|v| v.as_f64()) {
            Some(v) => v as f32,
            None => 0.05,
        };
        let far = match obj.get("far").and_then(|v| v.as_f64()) {
            Some(v) => v as f32,
            None => 10_000.0,
        };
        let name = obj
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("capture")
            .to_string();
        let camera = Camera {
            eye,
            target,
            up,
            fov_y_degrees: fov,
            near,
            far,
        };
        camera.validate()?;
        Ok(CameraSpec::named(name, camera))
    }
}

fn json_vec3(value: Option<&serde_json::Value>, field: &str) -> R<Vec3> {
    let arr = value.and_then(|v| v.as_array()).ok_or_else(|| {
        err(
            ErrorKind::Schema,
            format!("{field} must be an array of three numbers"),
        )
    })?;
    if arr.len() != 3 {
        return Err(err(
            ErrorKind::Schema,
            format!("{field} must have three numbers, got {}", arr.len()),
        ));
    }
    let mut out = [0f32; 3];
    for (slot, v) in out.iter_mut().zip(arr) {
        let n = v
            .as_f64()
            .ok_or_else(|| err(ErrorKind::Schema, format!("{field} has a non-number")))?;
        *slot = n as f32;
    }
    let v = Vec3::from_array(out);
    if !v.is_finite() {
        return Err(err(ErrorKind::Schema, format!("{field} is not finite")));
    }
    Ok(v)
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
    fn frame_bounds_produces_a_valid_camera_for_any_extent() {
        let c = Camera::frame_bounds(Vec3::new(-10.0, 0.0, -10.0), Vec3::new(10.0, 5.0, 10.0));
        c.validate().unwrap();
        assert!((c.eye - c.target).length() > 1.0);
    }

    #[test]
    fn a_degenerate_camera_is_refused() {
        let mut c = Camera::look_at(Vec3::ZERO, Vec3::ZERO, Vec3::Y);
        assert!(c.validate().is_err());
        c = Camera::look_at(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, Vec3::Y);
        c.far = c.near;
        assert!(c.validate().is_err());
    }

    #[test]
    fn a_camera_spec_round_trips_through_json() {
        let spec = CameraSpec::named(
            "overview",
            Camera::look_at(Vec3::new(1.0, 2.0, -3.0), Vec3::ZERO, Vec3::Y),
        );
        let value = serde_json::to_value(&spec).unwrap();
        let parsed = CameraSpec::from_json(&value).unwrap();
        assert_eq!(parsed, spec);
    }
}

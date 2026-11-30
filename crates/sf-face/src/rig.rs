// SPDX-License-Identifier: GPL-3.0-or-later
//! The face rig of one head mesh (FACE-01-02): the face frame, the landmarks in bind space and
//! texture space, and the tuning of the procedural shapes. Stored as JSON, `<stem>.facerig`, in
//! `<gamedata>/faces/rigs/`. A rig is small (about 2 KB) and mesh-independent within one head:
//! the shapes are functions of a bind-space position ([`crate::shapes`]), so the same rig drives
//! the original mesh and its subdivided HD twin (`models_hd/`, same bind space).

use serde::{Deserialize, Serialize};
use sf_core::error::{Error, ErrorKind, R};

/// The rig format version this crate writes and reads.
pub const RIG_VERSION: u32 = 1;

/// One landmark: where it is on the bind-pose mesh, where it is on the face texture, and how
/// sure the finder was.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Landmark {
    pub pos: [f32; 3],
    /// Texture coordinate on the face texture (`None` when the point is not on a textured face
    /// triangle, e.g. the jaw pivot inside the head).
    pub uv: Option<[f32; 2]>,
    /// 0..1: 1 = found in the texture and the geometry agreeing, 0 = default proportions.
    pub confidence: f32,
}

/// The landmarks a rig names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Landmarks {
    pub nose_tip: Landmark,
    pub chin: Landmark,
    /// Centre of the lip line (the gap between the lips).
    pub mouth_centre: Landmark,
    pub mouth_left: Landmark,
    pub mouth_right: Landmark,
    pub upper_lip: Landmark,
    pub lower_lip: Landmark,
    pub eye_left: Landmark,
    pub eye_right: Landmark,
    /// The jaw's hinge, inside the head below the ears.
    pub jaw_pivot: Landmark,
}

/// The face's own frame in bind space: `forward` points out of the face, `up` to the crown,
/// `right` to the character's left as seen from the front (the picture's right).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceFrame {
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub forward: [f32; 3],
}

/// Texture-space overlays the face shader paints (FACE-01-06): the mouth's inside when the jaw
/// opens, and the eyelids when the eyes close.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Overlays {
    /// The lip line in UV: centre, half-extent along the line (to each corner), and the UV
    /// direction of "down" across the line (unit in UV space), scaled to the lip thickness.
    pub mouth_uv_centre: [f32; 2],
    pub mouth_uv_half_width: [f32; 2],
    pub mouth_uv_down: [f32; 2],
    /// Eye centres and radii in UV.
    pub eye_left_uv: [f32; 3],
    pub eye_right_uv: [f32; 3],
    /// The skin colour just above the eyes (the eyelid's paint), linear RGB 0..1.
    pub lid_colour: [f32; 3],
    /// The lips' colour (the darkened inner mouth is derived from it), linear RGB 0..1.
    pub lip_colour: [f32; 3],
}

/// Per-shape strength multipliers (1 = the procedural default). Hand-tuned rigs edit these.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tuning {
    /// Jaw rotation at `jaw_open = 1`, degrees.
    pub jaw_degrees: f32,
    pub wide: f32,
    pub round: f32,
    pub close: f32,
    pub tuck: f32,
    pub brow: f32,
}

impl Default for Tuning {
    fn default() -> Self {
        // Ours: a speaking jaw opens up to 15-20 degrees; the lipsync jaw channel rarely passes
        // 0.6, so 18 at full weight gives 5-11 degrees in speech. Lip moves are a few millimetres
        // on a 0.15-unit-wide head.
        Self {
            jaw_degrees: 18.0,
            wide: 1.0,
            round: 1.0,
            close: 1.0,
            tuck: 1.0,
            brow: 1.0,
        }
    }
}

/// A face rig.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceRig {
    pub version: u32,
    /// The mesh stem the rig belongs to (`figure_hero_male_head_bald`).
    pub mesh: String,
    /// FNV-1a 64 of the `.msb` bytes the rig was found on.
    pub source_hash: u64,
    /// The submesh carrying the face texture.
    pub face_submesh: usize,
    pub face_texture: Option<String>,
    pub frame: FaceFrame,
    /// The head's width across the ears (bind units): the scale of every falloff.
    pub head_width: f32,
    pub landmarks: Landmarks,
    pub overlays: Option<Overlays>,
    pub tuning: Tuning,
    /// Version of the finder that wrote the rig, so the converter re-runs when it improves.
    pub finder_version: u32,
}

impl FaceRig {
    /// JSON text.
    pub fn to_json(&self) -> R<String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| Error::new(ErrorKind::Internal).context(format!("facerig: {e}")))
    }

    /// Parse a `.facerig` file. Rigs of another version are refused (the converter rewrites).
    pub fn from_json(text: &str) -> R<Self> {
        let rig: FaceRig = serde_json::from_str(text)
            .map_err(|e| Error::new(ErrorKind::Parse).context(format!("facerig: {e}")))?;
        if rig.version != RIG_VERSION {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "facerig: version {}, this build reads {RIG_VERSION}",
                rig.version
            )));
        }
        let finite = |p: [f32; 3]| p.iter().all(|v| v.is_finite());
        let l = &rig.landmarks;
        let all = [
            l.nose_tip,
            l.chin,
            l.mouth_centre,
            l.mouth_left,
            l.mouth_right,
            l.upper_lip,
            l.lower_lip,
            l.eye_left,
            l.eye_right,
            l.jaw_pivot,
        ];
        if !all.iter().all(|m| finite(m.pos))
            || !(rig.head_width.is_finite() && rig.head_width > 0.0)
        {
            return Err(Error::new(ErrorKind::Schema).context("facerig: non-finite landmark"));
        }
        Ok(rig)
    }
}

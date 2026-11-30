// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-mesh manual fixes (FACE-01-13, WP-F6): a rig found by the finder can be rejected, forced,
//! have landmarks moved and its tuning changed without touching the finder. Two layers, the
//! second over the first:
//!
//! 1. the built-in list, `data/overrides.json` of this crate (stem -> override): what the
//!    review of the contact sheets found;
//! 2. the player's (or a modder's) `<gamedata>/faces/overrides/<stem>.json`, for fixes of their own.
//!
//! ```json
//! {
//!   "reject": true,                        // no rig for this mesh
//!   "include": true,                       // a rig although the name rules say it does not speak
//!   "reason": "full helmet",               // shown in the conversion report
//!   "mouth_overlay": false,                // no mouth lens (the jaw still moves)
//!   "landmarks": { "mouth_centre": { "pos": [0.0, 1.62, 0.07], "uv": [0.5, 0.7] } },
//!   "tuning": { "jaw_degrees": 12.0, "wide": 0.8 }
//! }
//! ```
//! Every key is optional; a landmark edit replaces only the fields it names. A moved landmark
//! needs the overlay recomputed only when its UV matters (`uv` is replaced as given).

use crate::rig::{FaceRig, Landmark};
use serde::{Deserialize, Serialize};
use sf_core::error::{Error, ErrorKind, R};
use std::collections::BTreeMap;

const BUILT_IN: &str = include_str!("../data/overrides.json");

/// An edit of one landmark: only the named fields change.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LandmarkEdit {
    pub pos: Option<[f32; 3]>,
    pub uv: Option<[f32; 2]>,
    pub confidence: Option<f32>,
}

/// An edit of the tuning: only the named fields change.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TuningEdit {
    pub jaw_degrees: Option<f32>,
    pub wide: Option<f32>,
    pub round: Option<f32>,
    pub close: Option<f32>,
    pub tuck: Option<f32>,
    pub brow: Option<f32>,
}

/// The placement of one eyeball unit of a face insert (FACE-02-22), fixed instead of searched:
/// how far it sits back along the face's forward axis and toward the nose, in head widths, and
/// its scale about its centre. Only the named fields are fixed; the others keep their defaults
/// (0, 0, 1), and the fitter does not search when any is named.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EyeballEdit {
    pub back: Option<f32>,
    pub medial: Option<f32>,
    pub scale: Option<f32>,
}

impl EyeballEdit {
    /// Is any field named?
    pub fn is_set(&self) -> bool {
        self.back.is_some() || self.medial.is_some() || self.scale.is_some()
    }
}

/// The eyeball keys of [`Override::eyeballs`]: the insert's left and right eyeball units (the
/// template's sides, as its parts `eyeball_l`/`eyeball_r`).
pub const EYEBALL_SIDES: [&str; 2] = ["left", "right"];

/// One mesh's override.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Override {
    pub reject: Option<bool>,
    pub include: Option<bool>,
    pub reason: Option<String>,
    /// `false` turns the mouth lens off (the jaw still moves): for a head whose mouth UVs the
    /// finder cannot place, where the lens would paint across the cheek.
    pub mouth_overlay: Option<bool>,
    pub landmarks: BTreeMap<String, LandmarkEdit>,
    pub tuning: TuningEdit,
    /// The face insert's eyeball units (FACE-02-22), by [`EYEBALL_SIDES`]: for a head whose
    /// eyeballs the fitter's search cannot keep inside the skin.
    pub eyeballs: BTreeMap<String, EyeballEdit>,
}

impl Override {
    /// Parse an override file.
    pub fn from_json(text: &str) -> R<Self> {
        serde_json::from_str(text)
            .map_err(|e| Error::new(ErrorKind::Parse).context(format!("face override: {e}")))
    }

    /// Lay `other` over `self`: what `other` names wins.
    pub fn merge(&mut self, other: &Override) {
        if other.reject.is_some() {
            self.reject = other.reject;
        }
        if other.include.is_some() {
            self.include = other.include;
        }
        if other.reason.is_some() {
            self.reason.clone_from(&other.reason);
        }
        if other.mouth_overlay.is_some() {
            self.mouth_overlay = other.mouth_overlay;
        }
        for (name, e) in &other.landmarks {
            let mine = self.landmarks.entry(name.clone()).or_default();
            mine.pos = e.pos.or(mine.pos);
            mine.uv = e.uv.or(mine.uv);
            mine.confidence = e.confidence.or(mine.confidence);
        }
        let (t, o) = (&mut self.tuning, &other.tuning);
        t.jaw_degrees = o.jaw_degrees.or(t.jaw_degrees);
        t.wide = o.wide.or(t.wide);
        t.round = o.round.or(t.round);
        t.close = o.close.or(t.close);
        t.tuck = o.tuck.or(t.tuck);
        t.brow = o.brow.or(t.brow);
        for (side, e) in &other.eyeballs {
            let mine = self.eyeballs.entry(side.clone()).or_default();
            mine.back = e.back.or(mine.back);
            mine.medial = e.medial.or(mine.medial);
            mine.scale = e.scale.or(mine.scale);
        }
    }

    /// The eyeball edit of side `k` (0 left, 1 right; [`EYEBALL_SIDES`]) when it names a
    /// field.
    pub fn eyeball(&self, k: usize) -> Option<EyeballEdit> {
        EYEBALL_SIDES
            .get(k)
            .and_then(|s| self.eyeballs.get(*s))
            .copied()
            .filter(EyeballEdit::is_set)
    }

    /// Check the eyeball edits (FACE-02-22): a known side ([`EYEBALL_SIDES`]), finite numbers,
    /// a scale in 0.5..=1.5 and offsets within half a head width.
    pub fn check_eyeballs(&self) -> R<()> {
        for (side, e) in &self.eyeballs {
            let ok = EYEBALL_SIDES.contains(&side.as_str())
                && [e.back, e.medial]
                    .iter()
                    .flatten()
                    .all(|x| x.is_finite() && x.abs() <= 0.5)
                && e.scale
                    .is_none_or(|s| s.is_finite() && (0.5..=1.5).contains(&s));
            if !ok {
                return Err(Error::new(ErrorKind::Schema)
                    .context(format!("face override: bad eyeball edit {side:?}")));
            }
        }
        Ok(())
    }

    /// The rig edits alone (landmarks): an override without its tuning, mouth-lens and
    /// eyeball parts, for a caller that has its own use of those (the face insert).
    pub fn landmarks_only(&self) -> Override {
        Override {
            landmarks: self.landmarks.clone(),
            ..Override::default()
        }
    }

    /// Is the mesh rejected (`reject: true`)?
    pub fn rejected(&self) -> bool {
        self.reject == Some(true)
    }

    /// Is a rig forced although the name rules say the mesh does not speak?
    pub fn included(&self) -> bool {
        self.include == Some(true)
    }

    /// Apply the landmark and tuning edits to a rig. An unknown landmark name or a non-finite
    /// number is an error; the rig is unchanged then.
    pub fn apply(&self, rig: &mut FaceRig) -> R<()> {
        let mut edited = rig.clone();
        for (name, e) in &self.landmarks {
            let l = &mut edited.landmarks;
            let slot: &mut Landmark = match name.as_str() {
                "nose_tip" => &mut l.nose_tip,
                "chin" => &mut l.chin,
                "mouth_centre" => &mut l.mouth_centre,
                "mouth_left" => &mut l.mouth_left,
                "mouth_right" => &mut l.mouth_right,
                "upper_lip" => &mut l.upper_lip,
                "lower_lip" => &mut l.lower_lip,
                "eye_left" => &mut l.eye_left,
                "eye_right" => &mut l.eye_right,
                "jaw_pivot" => &mut l.jaw_pivot,
                other => {
                    return Err(Error::new(ErrorKind::Schema)
                        .context(format!("face override: unknown landmark {other:?}")))
                }
            };
            if let Some(p) = e.pos {
                slot.pos = p;
            }
            if let Some(uv) = e.uv {
                slot.uv = Some(uv);
            }
            if let Some(c) = e.confidence {
                slot.confidence = c.clamp(0.0, 1.0);
            }
        }
        let (t, o) = (&mut edited.tuning, &self.tuning);
        t.jaw_degrees = o.jaw_degrees.unwrap_or(t.jaw_degrees);
        t.wide = o.wide.unwrap_or(t.wide);
        t.round = o.round.unwrap_or(t.round);
        t.close = o.close.unwrap_or(t.close);
        t.tuck = o.tuck.unwrap_or(t.tuck);
        t.brow = o.brow.unwrap_or(t.brow);
        // FACE-02-22: eyeball edits are checked here too; the rig itself does not use them.
        self.check_eyeballs()?;
        if self.mouth_overlay == Some(false) {
            if let Some(o) = &mut edited.overlays {
                o.mouth_uv_half_width = [0.0, 0.0];
            }
        }
        // Re-check what `FaceRig::from_json` checks: finite landmarks.
        FaceRig::from_json(&edited.to_json()?)?;
        *rig = edited;
        Ok(())
    }
}

/// The built-in override of a stem, if the review gave it one.
pub fn built_in(stem: &str) -> R<Option<Override>> {
    let all: BTreeMap<String, Override> = serde_json::from_str(BUILT_IN)
        .map_err(|e| Error::new(ErrorKind::Parse).context(format!("built-in overrides: {e}")))?;
    Ok(all.get(stem).cloned())
}

/// The override of a stem: the built-in one with the user's file text (if any) laid over it.
pub fn resolve(stem: &str, user: Option<&str>) -> R<Override> {
    let mut o = built_in(stem)?.unwrap_or_default();
    if let Some(text) = user {
        o.merge(&Override::from_json(text)?);
    }
    Ok(o)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn built_in_list_parses_and_is_consistent() {
        let all: BTreeMap<String, Override> = serde_json::from_str(BUILT_IN).unwrap();
        assert!(!all.is_empty());
        for (stem, o) in &all {
            assert!(stem.starts_with("figure_"), "{stem}");
            assert!(
                !(o.rejected() && o.included()),
                "{stem}: rejected and included"
            );
            assert!(o.reason.is_some(), "{stem}: every override says why");
        }
    }

    /// FACE-02-22: eyeball edits merge field by field, are read by side, and a bad one (an
    /// unknown side, a scale out of range) is refused by `apply`.
    #[test]
    fn eyeball_edits_merge_by_field_and_are_checked() {
        let mut o = Override::from_json(r#"{"eyeballs": {"left": {"back": 0.01}}}"#).unwrap();
        o.merge(&Override::from_json(r#"{"eyeballs": {"left": {"scale": 0.9}}}"#).unwrap());
        let e = o.eyeball(0).unwrap();
        assert_eq!((e.back, e.medial, e.scale), (Some(0.01), None, Some(0.9)));
        assert!(o.eyeball(1).is_none());
        assert!(o.landmarks_only().eyeballs.is_empty());
        assert!(o.check_eyeballs().is_ok());
        for bad in [
            r#"{"eyeballs": {"middle": {"back": 0.01}}}"#,
            r#"{"eyeballs": {"right": {"scale": 3.0}}}"#,
        ] {
            let o = Override::from_json(bad).unwrap();
            assert!(o.check_eyeballs().is_err(), "{bad}");
        }
    }

    #[test]
    fn user_layer_wins_and_unknown_keys_are_refused() {
        let o = resolve(
            "figure_x",
            Some(r#"{ "reject": true, "reason": "helmet", "tuning": { "wide": 0.5 } }"#),
        )
        .unwrap();
        assert!(o.rejected());
        assert_eq!(o.tuning.wide, Some(0.5));
        let again = resolve("figure_x", Some(r#"{ "reject": false }"#)).unwrap();
        assert!(!again.rejected());
        assert!(Override::from_json(r#"{ "rejekt": true }"#).is_err());
    }

    #[test]
    fn merge_replaces_only_named_fields() {
        let mut a = Override::from_json(
            r#"{ "landmarks": { "chin": { "pos": [0.0, 0.0, 0.0], "confidence": 0.9 } } }"#,
        )
        .unwrap();
        let b =
            Override::from_json(r#"{ "landmarks": { "chin": { "confidence": 0.2 } } }"#).unwrap();
        a.merge(&b);
        let chin = &a.landmarks["chin"];
        assert_eq!(chin.pos, Some([0.0; 3]));
        assert_eq!(chin.confidence, Some(0.2));
    }
}

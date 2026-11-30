// SPDX-License-Identifier: GPL-3.0-or-later
//! FACE-01's rig, checked before a fit and repaired when it is not a face (FACE-02-15).
//! Everything here is **ours**.
//!
//! FACE-01's finder works on the front picture of everything the head bone carries. A hood or
//! a mask in another submesh (the elf ranger, the elf wanderer), neck spikes under the chin
//! (`figure_hero_female_head_blacktail2`: its nose was found on the chin, its eyes on the mouth
//! corners, and the template went in upside down) or heavy eye paint (eyeshadow, the
//! enchanter's eye corners, blond hair streaks) fool it. Two measures catch every gross case
//! of the 166 rigged heads and none of the clean ones: the **eye span** and how far the **chin
//! lies behind the nose tip**. A rig that fails is found again on the face submesh alone, then
//! without the head's lowest part (the neck), and its eyes are searched again as a level,
//! symmetric pair of painted eyes about the nose.

use sf_face::head::HeadMesh;
use sf_face::landmarks::find_rig;
use sf_face::rig::{FaceRig, Landmark};
use sf_face::v3::{self, V3};

use crate::host::Image;
use crate::surface::{Surface, TriGrid};

/// Widest plausible distance between the eye centres, head widths (ours: the 166 heads'
/// median is 0.49; every rig above 0.70 had its eyes on the outer eye corners, on painted
/// eyeshadow or in the hair).
pub const MAX_EYE_SPAN: f32 = 0.70;
/// Narrowest plausible eye span, head widths (ours: the narrowest clean rig is 0.26).
pub const MIN_EYE_SPAN: f32 = 0.2;
/// How far the chin may lie behind the nose tip along forward, head widths (ours: median
/// 0.16, 90th percentile 0.24; the elf ranger's chin was at the back of its hood, 1.5,
/// blacktail2's on the neck, 0.63, the enchanter's 0.53 with its nose on the moustache).
pub const MAX_CHIN_BEHIND_NOSE: f32 = 0.45;
/// A plausible rig whose mouth moves more than this (head widths) when it is found on the face
/// submesh alone takes the face submesh's rig (ours, FACE-02-21: a lip thickness).
pub const MAX_SUBMESH_MOUTH_SHIFT: f32 = 0.03;
/// The share of the head's height cut from below for the neck-free retry (ours).
pub const NECK_CROP: f32 = 0.18;

/// Which head FACE-01's finder looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RigSource {
    /// Everything the head bone carries (FACE-01 as it is).
    #[default]
    Whole,
    /// The face submesh alone.
    FaceSubmesh,
    /// The face submesh (or the whole head) without its lowest [`NECK_CROP`].
    NeckCrop,
}

/// How the rig used for the fit was obtained.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RigRepair {
    pub source: RigSource,
    /// The eyes were searched again as a painted pair (nose, mouth and chin kept).
    pub eye_pair: bool,
    /// Nothing passed the check: FACE-01's rig is used and the head is flagged.
    pub failed: bool,
}

impl RigRepair {
    /// FACE-01's rig passed the check unchanged.
    pub fn untouched(&self) -> bool {
        *self == Self::default()
    }

    /// FACE-02-34: the check again after a review override's landmark edits (`edited`: the
    /// override names a landmark). The override is a repair: a rig that now passes is no
    /// longer failed (`red_beardstepped`: FACE-01's eyes 0.725 head widths apart, the placed
    /// ones 0.57, still flagged because the flag was set before the edit). An edit that leaves
    /// the rig implausible flags it.
    pub fn after_override(self, shape: RigShape, edited: bool) -> Self {
        if !edited {
            return self;
        }
        Self {
            failed: !shape.plausible(),
            ..self
        }
    }

    pub fn label(&self) -> String {
        if self.failed {
            return "rig-FAILED".into();
        }
        let source = match self.source {
            RigSource::Whole => "rig",
            RigSource::FaceSubmesh => "rig-face-submesh",
            RigSource::NeckCrop => "rig-neck-crop",
        };
        match (self.untouched(), self.eye_pair) {
            (true, _) => "rig-ok".into(),
            (false, true) => format!("{source}+eye-pair"),
            (false, false) => source.into(),
        }
    }
}

/// The two measures of a rig, head widths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RigShape {
    pub eye_span: f32,
    pub chin_behind_nose: f32,
}

impl RigShape {
    pub fn of(rig: &FaceRig) -> Self {
        let hw = rig.head_width.max(1e-6);
        let l = &rig.landmarks;
        let f = v3::normalize(rig.frame.forward);
        Self {
            eye_span: v3::len(v3::sub(l.eye_left.pos, l.eye_right.pos)) / hw,
            chin_behind_nose: v3::dot(v3::sub(l.nose_tip.pos, l.chin.pos), f) / hw,
        }
    }

    pub fn eyes_ok(&self) -> bool {
        (MIN_EYE_SPAN..=MAX_EYE_SPAN).contains(&self.eye_span)
    }

    pub fn chin_ok(&self) -> bool {
        self.chin_behind_nose <= MAX_CHIN_BEHIND_NOSE
    }

    pub fn plausible(&self) -> bool {
        self.eyes_ok() && self.chin_ok()
    }
}

/// Check `rig` and repair it when it fails. `surface` is the face surface (for the eye-pair
/// search), `texture` the face texture.
pub fn checked(
    stem: &str,
    source_hash: u64,
    head: &HeadMesh,
    texture: Option<&Image>,
    surface: &Surface,
    rig: FaceRig,
) -> (FaceRig, RigRepair) {
    let view = texture.map(Image::view);
    let find = |mesh: &HeadMesh| find_rig(stem, source_hash, mesh, view.as_ref()).ok();
    let face_only = face_submesh_only(head);
    if RigShape::of(&rig).plausible() {
        // FACE-02-21: other submeshes can only fool the finder (the paint is on the face
        // submesh). When they move the mouth, the face submesh's own rig is taken: the elf
        // ranger's hood put its mouth line on the lower lip's lower edge (0.06 head widths
        // low), hidden until FACE-02-21 because its hood-chin failed the check above.
        let own = face_only.as_ref().and_then(find).filter(|r| {
            let hw = rig.head_width.max(1e-6);
            let shift = v3::len(v3::sub(
                r.landmarks.mouth_centre.pos,
                rig.landmarks.mouth_centre.pos,
            ));
            RigShape::of(r).plausible() && shift > MAX_SUBMESH_MOUTH_SHIFT * hw
        });
        if let Some(r) = own {
            let repair = RigRepair {
                source: RigSource::FaceSubmesh,
                eye_pair: false,
                failed: false,
            };
            return (r, repair);
        }
        return (rig, RigRepair::default());
    }
    // In order: the face submesh, the neck-free head, FACE-01's own. A rig's eyes are the
    // part paint fools most (an eye-shadowed corner, a headband's pattern), so every candidate
    // whose chin is right takes the painted pair when one stands out; else its own eyes.
    let mut candidates: Vec<(FaceRig, RigSource)> = Vec::new();
    if let Some(r) = face_only.as_ref().and_then(find) {
        candidates.push((r, RigSource::FaceSubmesh));
    }
    if let Some(r) = find(&neck_cropped(face_only.as_ref().unwrap_or(head))) {
        candidates.push((r, RigSource::NeckCrop));
    }
    candidates.push((rig.clone(), RigSource::Whole));
    for (candidate, source) in candidates {
        if !RigShape::of(&candidate).chin_ok() {
            continue;
        }
        let paired = texture.and_then(|image| with_eye_pair(&candidate, surface, image));
        if let Some(p) = paired.filter(|p| RigShape::of(p).plausible()) {
            let repair = RigRepair {
                source,
                eye_pair: true,
                failed: false,
            };
            return (p, repair);
        }
        if RigShape::of(&candidate).plausible() && source != RigSource::Whole {
            let repair = RigRepair {
                source,
                eye_pair: false,
                failed: false,
            };
            return (candidate, repair);
        }
    }
    let failed = RigRepair {
        failed: true,
        ..RigRepair::default()
    };
    (rig, failed)
}

/// The head with every vertex outside the face submesh off the head bone (`None` when the
/// head has a single submesh).
fn face_submesh_only(head: &HeadMesh) -> Option<HeadMesh> {
    if head.submeshes.len() < 2 {
        return None;
    }
    let (_, first, count) = *head
        .submeshes
        .iter()
        .find(|s| Some(s.0) == head.face_submesh)?;
    let mut m = head.clone();
    for (i, w) in m.head_weight.iter_mut().enumerate() {
        if !(first..first + count).contains(&(i as u32)) {
            *w = 0.0;
        }
    }
    Some(m)
}

/// The head without its lowest [`NECK_CROP`] (by height).
fn neck_cropped(head: &HeadMesh) -> HeadMesh {
    let mut m = head.clone();
    let Some((lo, hi)) = head.head_box() else {
        return m;
    };
    let cut = lo[2] + NECK_CROP * (hi[2] - lo[2]);
    for (w, p) in m.head_weight.iter_mut().zip(&head.positions) {
        if p[2] < cut {
            *w = 0.0;
        }
    }
    m
}

/// The eye-pair search area above the nose tip, head widths (ours: clean rigs put the eyes
/// 0.09-0.45 above the nose tip; blond hair streaks sit higher).
const PAIR_UP: (f32, f32) = (0.06, 0.45);
/// Half the eye span searched, head widths (ours: spans 0.26-0.64).
const PAIR_HALF: (f32, f32) = (0.13, 0.32);
/// How far the pair's middle may sit beside the nose tip, head widths (ours).
const PAIR_CENTRE: f32 = 0.03;
const STEP: f32 = 0.004;
/// The painted-eye window's half-size, head widths (as `features`).
const WINDOW: f32 = 0.028;
/// A pair is taken when both eyes score at least this many times the area's median (ours,
/// as `fit::MIN_EYE_CONFIDENCE`).
const MIN_PAIR_CONFIDENCE: f32 = 2.0;

/// The painted-eye score of a window: both much brighter (sclera) and much darker (iris,
/// lashes) paint than the skin (FACE-02-10 rule 2).
pub fn eye_score(window: impl Iterator<Item = f32>, skin: f32) -> f32 {
    let (mut hi, mut lo) = (f32::MIN, f32::MAX);
    for l in window.filter(|l| l.is_finite()) {
        hi = hi.max(l);
        lo = lo.min(l);
    }
    if hi < lo {
        return 0.0;
    }
    (hi - skin).max(0.0) * (skin - lo).max(0.0)
}

/// The best level pair on a score map (`nx` columns, symmetric about column `centre`):
/// `(row, left column, right column, the weaker eye's score)`.
pub fn best_pair(
    scores: &[f32],
    nx: usize,
    centre: usize,
    half: (usize, usize),
    shift: usize,
) -> Option<(usize, usize, usize, f32)> {
    let ny = scores.len() / nx.max(1);
    let mut best: Option<(usize, usize, usize, f32)> = None;
    for j in 0..ny {
        for c in centre.saturating_sub(shift)..=centre + shift {
            for h in half.0..=half.1 {
                let (Some(l), r) = (c.checked_sub(h), c + h) else {
                    continue;
                };
                if r >= nx {
                    continue;
                }
                let (sl, sr) = (scores[j * nx + l], scores[j * nx + r]);
                let s = sl.min(sr);
                if s > 0.0 && best.is_none_or(|b| s > b.3) {
                    best = Some((j, l, r, s));
                }
            }
        }
    }
    best
}

fn luminance(image: &Image, uv: [f32; 2]) -> f32 {
    let c = image.sample_bilinear(uv[0], uv[1]);
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// `rig` with its eyes on the best level, symmetric painted-eye pair above its nose tip, and
/// its mouth corners held to 0.28-0.5 of the new eye span from the mouth centre (FACE-01's
/// rule for them). `None` when no pair stands out.
fn with_eye_pair(rig: &FaceRig, surface: &Surface, image: &Image) -> Option<FaceRig> {
    let hw = rig.head_width.max(1e-6);
    let f = &rig.frame;
    let fwd = v3::normalize(f.forward);
    let up = v3::normalize(v3::sub(f.up, v3::scale(fwd, v3::dot(f.up, fwd))));
    let side = v3::normalize(v3::cross(fwd, up));
    let grid = TriGrid::new(&surface.positions, &surface.triangles);
    let nose = rig.landmarks.nose_tip.pos;
    let reach = PAIR_HALF.1 + PAIR_CENTRE + WINDOW;
    let (u0, u1) = (PAIR_UP.0 - WINDOW, PAIR_UP.1 + WINDOW);
    let nx = (2.0 * reach / STEP) as usize + 1;
    let ny = ((u1 - u0) / STEP) as usize + 1;
    let mut lum = vec![f32::NAN; nx * ny];
    let mut hits: Vec<Option<(V3, [f32; 2])>> = vec![None; nx * ny];
    for j in 0..ny {
        for i in 0..nx {
            let p = v3::add(
                v3::add(nose, v3::scale(side, (i as f32 * STEP - reach) * hw)),
                v3::add(
                    v3::scale(up, (u1 - j as f32 * STEP) * hw),
                    v3::scale(fwd, hw),
                ),
            );
            if let Some(h) = grid.ray_ahead(p, v3::scale(fwd, -1.0), 2.0 * hw) {
                let uv = surface.uv_at(h.triangle, h.bary);
                lum[j * nx + i] = luminance(image, uv);
                hits[j * nx + i] = Some((h.point, uv));
            }
        }
    }
    let mut sorted: Vec<f32> = lum.iter().copied().filter(|l| l.is_finite()).collect();
    if sorted.len() < 64 {
        return None;
    }
    sorted.sort_by(f32::total_cmp);
    let skin = sorted[sorted.len() / 2];
    let r = (WINDOW / STEP) as usize;
    let mut scores = vec![0.0f32; nx * ny];
    for j in r..ny - r {
        for i in r..nx - r {
            let window = (j - r..=j + r)
                .flat_map(|jj| (i - r..=i + r).map(move |ii| (jj, ii)))
                .map(|(jj, ii)| lum[jj * nx + ii]);
            scores[j * nx + i] = eye_score(window, skin);
        }
    }
    let mut valid: Vec<f32> = scores.iter().copied().filter(|s| *s > 0.0).collect();
    valid.sort_by(f32::total_cmp);
    let median = valid.get(valid.len() / 2).copied().unwrap_or(0.0).max(1e-6);
    // Rows outside PAIR_UP carry no candidates.
    let first_row = ((u1 - PAIR_UP.1) / STEP) as usize;
    let last_row = ((u1 - PAIR_UP.0) / STEP) as usize;
    for (k, s) in scores.iter_mut().enumerate() {
        let j = k / nx;
        if j < first_row || j > last_row {
            *s = 0.0;
        }
    }
    let centre = (reach / STEP) as usize;
    let half = ((PAIR_HALF.0 / STEP) as usize, (PAIR_HALF.1 / STEP) as usize);
    let (j, il, ir, s) = best_pair(&scores, nx, centre, half, (PAIR_CENTRE / STEP) as usize)?;
    if s < MIN_PAIR_CONFIDENCE * median {
        return None;
    }
    let (pl, ul) = hits[j * nx + il]?;
    let (pr, ur) = hits[j * nx + ir]?;
    let mut out = rig.clone();
    // FACE-01's left eye is the one on `frame.right`'s side.
    let right_axis = v3::normalize(f.right);
    let ((a, ua), (b, ub)) = if v3::dot(v3::sub(pl, pr), right_axis) >= 0.0 {
        ((pl, ul), (pr, ur))
    } else {
        ((pr, ur), (pl, ul))
    };
    let conf = out.landmarks.eye_left.confidence;
    out.landmarks.eye_left = Landmark {
        pos: a,
        uv: Some(ua),
        confidence: conf,
    };
    out.landmarks.eye_right = Landmark {
        pos: b,
        uv: Some(ub),
        confidence: conf,
    };
    // The mouth corners FACE-01 placed by the old span.
    let span = v3::len(v3::sub(a, b));
    let m = out.landmarks.mouth_centre.pos;
    for corner in [
        &mut out.landmarks.mouth_left,
        &mut out.landmarks.mouth_right,
    ] {
        let d = v3::sub(corner.pos, m);
        let across = v3::dot(d, right_axis);
        let held = across.abs().clamp(0.28 * span, 0.5 * span) * across.signum();
        corner.pos = v3::add(corner.pos, v3::scale(right_axis, held - across));
        corner.uv = None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_eye_window_needs_both_brighter_and_darker_paint() {
        assert_eq!(eye_score([0.5, 0.2, 0.4].into_iter(), 0.5), 0.0);
        assert_eq!(eye_score([0.5, 0.9, 0.6].into_iter(), 0.5), 0.0);
        let s = eye_score([0.5, 0.9, 0.1, f32::NAN].into_iter(), 0.5);
        assert!((s - 0.16).abs() < 1e-6);
    }

    #[test]
    fn the_pair_is_level_and_symmetric_about_the_nose() {
        // 21 columns, centre 10; a strong lone blob at (row 0, col 1), a weaker level pair
        // at row 2, columns 6 and 14.
        let nx = 21;
        let mut s = vec![0.0f32; nx * 3];
        s[1] = 9.0;
        s[2 * nx + 6] = 2.0;
        s[2 * nx + 14] = 3.0;
        let best = best_pair(&s, nx, 10, (2, 9), 1);
        assert_eq!(best, Some((2, 6, 14, 2.0)));
    }

    #[test]
    fn the_measures_flag_wide_eyes_and_a_chin_behind_the_face() {
        let ok = RigShape {
            eye_span: 0.49,
            chin_behind_nose: 0.16,
        };
        assert!(ok.plausible());
        let wide = RigShape {
            eye_span: 0.79,
            ..ok
        };
        assert!(!wide.plausible() && wide.chin_ok());
        let chin = RigShape {
            chin_behind_nose: 0.63,
            ..ok
        };
        assert!(!chin.plausible() && chin.eyes_ok());
    }

    /// FACE-02-34: an override's landmark edits are checked again; without edits the flag
    /// stands.
    #[test]
    fn an_override_that_repairs_the_rig_clears_the_flag() {
        let failed = RigRepair {
            failed: true,
            ..RigRepair::default()
        };
        let placed = RigShape {
            eye_span: 0.57,
            chin_behind_nose: 0.16,
        };
        assert!(!failed.after_override(placed, true).failed);
        assert!(failed.after_override(placed, false).failed);
        let wide = RigShape {
            eye_span: 0.75,
            ..placed
        };
        assert!(RigRepair::default().after_override(wide, true).failed);
    }
}

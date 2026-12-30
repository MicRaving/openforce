// SPDX-License-Identifier: GPL-3.0-or-later
//! Fitting the template to a host head (`FACE-02-02` steps 2-4, as settled in `FACE-02-10`).
//!
//! The template keeps its own anatomy; the fit only changes its proportions:
//!
//! 1. **Frame.** The rotation comes from FACE-01's face frame (ICT's +x left, +y up, +z forward
//!    onto the rig's right, up and forward), not from a landmark solve, so it cannot flip.
//! 2. **Scale, position and identity**, one linear least-squares problem: the rig's landmarks
//!    (hard) and point-to-plane distances from sampled skin vertices to the host's smooth
//!    surface (soft), with a Gaussian prior on the 100 identity coefficients. Six rounds of
//!    closest points.
//! 3. **Proportion field**: a smooth displacement field (Gaussian RBF, [`Field`]) fitted to the
//!    landmarks and to the surface distances beyond a dead zone. It is low-frequency by
//!    construction, so the host's facets never print into the face.
//! 4. **Rim field**: a narrow field that puts the insert's outer border exactly on the host's
//!    smooth surface and fades out a few rings inside, so the stitch has no gap and no step.
//!
//! Every template vertex (skin and inner parts alike) goes through the same maps, so teeth,
//! tongue and eyeballs stay where the skin around them puts them.

use sf_face::landmarks::{chin_on_profile, ChinRows};
use sf_face::v3::{self, V3};

use crate::features;
use crate::field::{mul_m, mul_v, scale_m, Field, M3};
use crate::host::Host;
use crate::ict::{boundary_loops, rings_from, Template, LANDMARK_68, NARROW_VERTICES};
use crate::surface::{orient, vertex_normals, Surface, TriGrid};

/// The tuning of a fit. Every value is ours (FACE-02 is ours); lengths are in host head widths.
#[derive(Clone, Debug)]
pub struct FitOptions {
    /// Weight of the identity prior (per coefficient, against landmark residuals measured in
    /// head widths).
    pub identity_prior: f32,
    /// Total weight of the surface terms against one landmark.
    pub surface_weight: f32,
    /// Distances to the host below this are not corrected (the host is a low-poly stylisation;
    /// a few millimetres of difference are its facets, not the character's proportions).
    pub tolerance: f32,
    /// Kernel width of the proportion field.
    pub field_sigma: f32,
    /// Ridge term of the field's surface points (landmarks use a hundredth of it).
    pub field_softness: f32,
    /// How much longer the proportion field's kernel is along the face's forward axis (ours:
    /// 4, so inner parts move with the skin in front of them).
    pub depth_stretch: f32,
    /// Ring count over which the rim field fades out.
    pub rim_rings: u32,
    /// Closest points further than this are not used.
    pub max_distance: f32,
}

impl Default for FitOptions {
    fn default() -> Self {
        Self {
            identity_prior: 2e-3,
            surface_weight: 4.0,
            tolerance: 0.012,
            field_sigma: 0.20,
            field_softness: 0.5,
            depth_stretch: 4.0,
            rim_rings: 5,
            max_distance: 0.15,
        }
    }
}

/// One landmark correspondence: the mean of some template vertices against a host point.
#[derive(Clone, Debug)]
pub struct Landmark {
    pub name: &'static str,
    pub ict: Vec<u32>,
    pub target: V3,
    pub weight: f32,
}

/// The fit's quality numbers, in head widths.
#[derive(Clone, Copy, Debug, Default)]
pub struct Residuals {
    pub landmark_rms: f32,
    pub landmark_max: f32,
    /// Distance of the narrow face skin to the host's smooth surface.
    pub surface_mean: f32,
    pub surface_p95: f32,
    pub surface_max: f32,
    /// The outer border's largest distance to the host surface before and after the rim field.
    pub rim_before: f32,
    pub rim_after: f32,
    /// The largest identity coefficient.
    pub beta_max: f32,
    /// The proportion field's smallest Jacobian determinant along the jaw's path, plain and
    /// as used (anchored when the plain one is under [`SWEEP_DET_MIN`]; FACE-02-15).
    pub sweep_fold_plain: f32,
    pub sweep_fold: f32,
    /// The rim snap's smallest Jacobian determinant along the jaw's path, plain and as used
    /// (anchored when the plain one is under [`SWEEP_DET_MIN`]; FACE-02-22).
    pub rim_fold_plain: f32,
    pub rim_fold: f32,
    /// The rim map's smallest Jacobian determinant at rest over the band it moves (rings up
    /// to `rim_rings + 1`), plain and as used (FACE-02-25).
    pub rim_rest_fold_plain: f32,
    pub rim_rest_fold: f32,
    /// The band's skin crossings through the fit's map (rest, made by the jaw), before and
    /// after the rest untangling; measured only where the band folds at rest (FACE-02-25).
    pub band_crossings_plain: Option<(usize, usize)>,
    pub band_crossings: Option<(usize, usize)>,
    /// The rest untangling's snap is used.
    pub untangled: bool,
    /// The outer border's largest distance to the host face surface before the rim snap, in
    /// border spacings (FACE-02-33).
    pub border_reach: f32,
    /// Template skin vertices cut where the host face has no surface (FACE-02-33).
    pub trimmed: usize,
}

/// A fitted template.
#[derive(Clone, Debug)]
pub struct Fit {
    /// ICT axes (cm) to host axes and units: `y = scale * rotation * x + translation`.
    pub rotation: M3,
    pub scale: f32,
    pub translation: V3,
    pub beta: Vec<f32>,
    pub field: Field,
    pub rim: Field,
    /// The border's fine snap (FACE-02-18), evaluated with `rim`.
    pub rim_fine: Field,
    /// Every template vertex after the similarity and the identity modes (host space).
    pub identity: Vec<V3>,
    /// Every template vertex after the proportion field (where the rim field is evaluated).
    pub proportioned: Vec<V3>,
    /// The fitted neutral of every template vertex.
    pub positions: Vec<V3>,
    pub landmarks: Vec<Landmark>,
    pub residuals: Residuals,
    pub head_width: f32,
    /// The narrow face area's outer border (position indices, in order).
    pub outer_loop: Vec<u32>,
    /// Ring distance of each position from the outer border (`u32::MAX` beyond `rim_rings*3`).
    pub rings: Vec<u32>,
    /// The narrow face area's triangles (position indices), without the trimmed ones.
    pub narrow_triangles: Vec<[u32; 3]>,
    /// Per position: cut from the skin where the host face has no surface (FACE-02-33; all
    /// false on most heads). A skin triangle with a trimmed corner is not drawn.
    pub trimmed: Vec<bool>,
    /// The painted-eye search for each eye (plus side first).
    pub eyes: Vec<features::Eye>,
}

impl Fit {
    /// The rim's offset at a proportioned point: the snap and the border's fine snap.
    pub fn rim_at(&self, z: V3) -> V3 {
        v3::add(self.rim.at(z), self.rim_fine.at(z))
    }

    /// The Jacobian of `z + rim_at(z)`.
    pub fn rim_jacobian(&self, z: V3) -> M3 {
        let a = self.rim.jacobian(z);
        let b = self.rim_fine.jacobian(z);
        let mut m = a;
        for (r, row) in m.iter_mut().enumerate() {
            for (c, x) in row.iter_mut().enumerate() {
                *x += b[r][c] - if r == c { 1.0 } else { 0.0 };
            }
        }
        m
    }

    /// The local linear map that carries a template delta at vertex `v` to host space.
    pub fn linear_map(&self, v: usize) -> M3 {
        let sr = scale_m(&self.rotation, self.scale);
        let (Some(y), Some(z)) = (self.identity.get(v), self.proportioned.get(v)) else {
            return sr;
        };
        mul_m(
            &self.rim_jacobian(*z),
            &mul_m(&self.field.jacobian(*y), &sr),
        )
    }

    /// Where vertex `v` goes when its template position (identity applied) moves by `delta`
    /// (ICT axes, cm): the whole fit applied to the moved point, so every part of the template
    /// goes through the same smooth map at every pose.
    ///
    /// (FACE-02-15: carrying the rim field's offset with the vertex instead, measured on 4
    /// heads, folded the under-jaw border on two that were clean and cleared one; the field is
    /// sampled at the moved point.)
    pub fn moved(&self, v: usize, delta: V3) -> V3 {
        let Some(y) = self.identity.get(v) else {
            return [0.0; 3];
        };
        let y = v3::add(*y, v3::scale(mul_v(&self.rotation, delta), self.scale));
        let z = v3::add(y, self.field.at(y));
        v3::add(z, self.rim_at(z))
    }

    /// Map a template position (ICT axes, cm, identity applied by the caller) through the fit.
    pub fn map_point(&self, x: V3) -> V3 {
        let y = v3::add(
            v3::scale(mul_v(&self.rotation, x), self.scale),
            self.translation,
        );
        let z = v3::add(y, self.field.at(y));
        v3::add(z, self.rim_at(z))
    }
}

/// The rotation from ICT's axes (+x left, +y up, +z forward) onto the rig's face frame.
pub fn frame_rotation(host: &Host) -> M3 {
    let f = &host.rig.frame;
    let fwd = v3::normalize(f.forward);
    let up = v3::normalize(v3::sub(f.up, v3::scale(fwd, v3::dot(f.up, fwd))));
    // ICT is right-handed with x = y cross z; the rig's `right` only decides nothing here (it
    // is the same direction when the frame is right-handed, checked by a test).
    let left = v3::cross(up, fwd);
    // Columns: where ICT's x, y, z go.
    [
        [left[0], up[0], fwd[0]],
        [left[1], up[1], fwd[1]],
        [left[2], up[2], fwd[2]],
    ]
}

fn mean_of(points: &[V3], ids: &[u32]) -> V3 {
    let mut s = [0.0f32; 3];
    for i in ids {
        s = v3::add(s, points.get(*i as usize).copied().unwrap_or([0.0; 3]));
    }
    v3::scale(s, 1.0 / ids.len().max(1) as f32)
}

/// The template's midline profile step, cm (ours: a tenth of the lip-to-jaw-bottom span).
const TEMPLATE_PROFILE_STEP_CM: f32 = 0.25;

/// The template's chin vertex (FACE-02-21): its midline profile from the lower lip's edge
/// (landmark 57) to the menton (landmark 8), sampled every `TEMPLATE_PROFILE_STEP_CM` (the
/// most forward narrow-face vertex within 1.5 steps of the midline and a step's band), read by
/// FACE-01's own rule ([`chin_on_profile`]); the chin is that band's most forward vertex.
/// `x` is the template neutral in ICT axes (cm, +y up, +z forward).
pub fn template_chin(x: &[V3]) -> Option<u32> {
    let at = |i: usize| x.get(*LANDMARK_68.get(i)? as usize).copied();
    let (lip, menton) = (at(57)?[1], at(8)?[1]);
    let step = TEMPLATE_PROFILE_STEP_CM;
    let bands = ((lip - menton) / step).floor().max(0.0) as usize + 1;
    let band_vertex = |k: usize| -> Option<u32> {
        let y = lip - k as f32 * step;
        (0..NARROW_VERTICES.min(x.len()) as u32)
            .filter(|v| {
                let p = x[*v as usize];
                p[0].abs() < 0.3 && (p[1] - y).abs() <= 0.8 * step
            })
            .max_by(|a, b| x[*a as usize][2].total_cmp(&x[*b as usize][2]))
    };
    let vertices: Vec<Option<u32>> = (0..bands).map(band_vertex).collect();
    let nearness: Vec<Option<f32>> = vertices
        .iter()
        .map(|v| v.map(|v| x[v as usize][2]))
        .collect();
    let rows = ChinRows {
        drop: f32::INFINITY,
        min_rows: usize::MAX,
        straight: 0.0,
    };
    let k = chin_on_profile(&nearness, &rows)?;
    vertices.get(k).copied().flatten()
}

/// The landmark correspondences between the rig and the template.
pub fn landmarks(
    template: &Template,
    host: &Host,
    rotation: &M3,
    grid: &TriGrid,
    refined: &mut Vec<features::Eye>,
) -> Vec<Landmark> {
    let l = &host.rig.landmarks;
    let lm = |i: usize| LANDMARK_68[i];
    let x = template.neutral();
    // Which ICT side is the rig's which: compare along the frame's sideways axis.
    let side = [rotation[0][0], rotation[1][0], rotation[2][0]];
    let ict_left_eye: Vec<u32> = (42..48).map(lm).collect();
    let ict_right_eye: Vec<u32> = (36..42).map(lm).collect();
    let ict_left_is_plus_x = mean_of(x, &ict_left_eye)[0] > mean_of(x, &ict_right_eye)[0];
    // FACE-02-22: an eye the mesh's override places is taken as it is, not refined from the
    // paint (Rohan undead: the search went into the brow paint from the moved eye).
    let placed = |name: &str| {
        host.overrides
            .landmarks
            .get(name)
            .is_some_and(|e| e.pos.is_some())
    };
    let ((eye_plus, plus_placed), (eye_minus, minus_placed)) =
        if v3::dot(l.eye_left.pos, side) >= v3::dot(l.eye_right.pos, side) {
            (
                (l.eye_left.pos, placed("eye_left")),
                (l.eye_right.pos, placed("eye_right")),
            )
        } else {
            (
                (l.eye_right.pos, placed("eye_right")),
                (l.eye_left.pos, placed("eye_left")),
            )
        };
    let (mouth_plus, mouth_minus) =
        if v3::dot(l.mouth_left.pos, side) >= v3::dot(l.mouth_right.pos, side) {
            (l.mouth_left.pos, l.mouth_right.pos)
        } else {
            (l.mouth_right.pos, l.mouth_left.pos)
        };
    // The painted eyes, where they can be found more exactly than FACE-01's guess.
    let mut refine = |guess: V3, placed: bool| -> V3 {
        match features::refine_eye(host, grid, guess) {
            Some(e) => {
                refined.push(e);
                if e.confidence >= MIN_EYE_CONFIDENCE && !placed {
                    e.position
                } else {
                    guess
                }
            }
            None => guess,
        }
    };
    let mut eye_plus = refine(eye_plus, plus_placed);
    let mut eye_minus = refine(eye_minus, minus_placed);
    // FACE-02-53: both eyes found together are the painted eyes; what follows mends finds made
    // one eye at a time.
    let pair =
        features::find_pair(host, grid).filter(|p| p.sure() || !(plus_placed || minus_placed));
    if let Some(p) = &pair {
        let hw = host.rig.head_width.max(1e-6);
        *refined = [(p.eyes[0], eye_plus), (p.eyes[1], eye_minus)]
            .map(|(position, guess)| features::Eye {
                position,
                shift: v3::len(v3::sub(position, guess)) / hw,
                confidence: f32::INFINITY,
                paired: true,
            })
            .to_vec();
        [eye_plus, eye_minus] = p.eyes;
    }
    let any_placed = plus_placed || minus_placed || pair.is_some();
    // Painted eyes are level (FACE-02-12, ours): a head is painted upright and nearly
    // symmetric, so when the two finds differ in height by more than 2.5 % of a head width the
    // weaker find (Kathai's: confidence 6 against 22, 0.044 head widths high) takes the stronger
    // one's height.
    if let [a, b] = refined.as_mut_slice() {
        let up = v3::normalize(host.rig.frame.up);
        let hw = host.rig.head_width.max(1e-6);
        let dy = v3::dot(v3::sub(a.position, b.position), up);
        let forward = v3::normalize(host.rig.frame.forward);
        // Back onto the host's surface along the face's forward axis.
        let onto = |p: V3| grid.ray(p, forward, 0.2 * hw).map_or(p, |h| h.point);
        if !any_placed
            && a.confidence >= MIN_EYE_CONFIDENCE
            && b.confidence >= MIN_EYE_CONFIDENCE
            && dy.abs() > EYE_LEVEL_TOLERANCE * hw
        {
            // `a` is the plus eye, `b` the minus eye (refined in that order).
            if a.confidence < b.confidence {
                a.position = onto(v3::sub(a.position, v3::scale(up, dy)));
                eye_plus = a.position;
            } else {
                b.position = onto(v3::add(b.position, v3::scale(up, dy)));
                eye_minus = b.position;
            }
        }
    }
    // FACE-02-24: eyes found beside the nose's base. On the dwarves (a long beak nose) and the
    // mentalist FACE-01's eyes and their refined finds sit on the dark shading by the nostril
    // wings; the template's eyes then go there and the whole face is squeezed under the host's
    // real eyes. Eyes that low over the nose tip are searched again from a guess raised to the
    // median proportion; a sure find replaces them.
    if !any_placed {
        let up = v3::normalize(host.rig.frame.up);
        let hw = host.rig.head_width.max(1e-6);
        let forward = v3::normalize(host.rig.frame.forward);
        let nose = l.nose_tip.pos;
        let drop = v3::dot(v3::sub(nose, l.mouth_centre.pos), up);
        let rise = |p: V3| v3::dot(v3::sub(p, nose), up);
        let ratio = 0.5 * (rise(eye_plus) + rise(eye_minus)) / drop.max(1e-6);
        if drop > 0.0 && ratio < LOW_EYES_RATIO {
            let lift = (MEDIAN_EYES_RATIO - ratio) * drop;
            let find = |p: V3| {
                let g = v3::add(p, v3::scale(up, lift));
                let g = grid.ray(g, forward, 0.3 * hw).map_or(g, |h| h.point);
                features::refine_eye(host, grid, g)
                    .filter(|e| e.confidence >= MIN_EYE_CONFIDENCE)
                    .filter(|e| rise(e.position) / drop >= LOW_EYES_RATIO)
            };
            if let (Some(a), Some(b)) = (find(eye_plus), find(eye_minus)) {
                eye_plus = a.position;
                eye_minus = b.position;
                *refined = vec![a, b];
            }
        }
    }
    // FACE-02-18: eye targets on one point (the rig of a low-poly host whose eye paint the
    // finder could not split) give the fit no scale to start from. They are spread about
    // their middle, along the face's side axis, to the median eye span, and put back onto the
    // surface; the gate then judges the result like any other.
    {
        let hw = host.rig.head_width.max(1e-6);
        let finite = |p: V3| p.iter().all(|c| c.is_finite());
        if finite(eye_plus)
            && finite(eye_minus)
            && v3::len(v3::sub(eye_plus, eye_minus)) < COINCIDENT_EYES_HW * hw
        {
            let mid = v3::scale(v3::add(eye_plus, eye_minus), 0.5);
            let forward = v3::normalize(host.rig.frame.forward);
            let s = v3::normalize(v3::sub(side, v3::scale(forward, v3::dot(side, forward))));
            // The first surface met coming from in front of the face.
            let onto = |p: V3| {
                let front = v3::add(p, v3::scale(forward, 0.4 * hw));
                grid.ray_ahead(front, v3::scale(forward, -1.0), 0.8 * hw)
                    .map_or(p, |h| h.point)
            };
            eye_plus = onto(v3::add(mid, v3::scale(s, 0.5 * MEDIAN_EYE_SPAN_HW * hw)));
            eye_minus = onto(v3::sub(mid, v3::scale(s, 0.5 * MEDIAN_EYE_SPAN_HW * hw)));
        }
    }
    let (plus_eye, minus_eye, plus_corner, minus_corner) = if ict_left_is_plus_x {
        (ict_left_eye, ict_right_eye, lm(54), lm(48))
    } else {
        (ict_right_eye, ict_left_eye, lm(48), lm(54))
    };
    // The chin the rig finds is the chin bump below the sulcus (FACE-02-21): on the template,
    // the same rule on its own midline profile.
    let chin = template_chin(x).unwrap_or(lm(8));
    vec![
        Landmark {
            name: "nose_tip",
            ict: vec![lm(30)],
            target: l.nose_tip.pos,
            weight: 1.0,
        },
        Landmark {
            name: "chin",
            ict: vec![chin],
            target: l.chin.pos,
            weight: 0.7,
        },
        Landmark {
            name: "mouth_centre",
            ict: vec![lm(62), lm(66)],
            target: l.mouth_centre.pos,
            weight: 1.5,
        },
        Landmark {
            name: "mouth_plus",
            ict: vec![plus_corner],
            target: mouth_plus,
            weight: 1.0,
        },
        Landmark {
            name: "mouth_minus",
            ict: vec![minus_corner],
            target: mouth_minus,
            weight: 1.0,
        },
        // The rig's lip points sit a lip thickness off the line: half way to the vermilion
        // edge on the template; soft, the painted lips are only roughly that thick.
        Landmark {
            name: "upper_lip",
            ict: vec![lm(62), lm(51)],
            target: l.upper_lip.pos,
            weight: 0.3,
        },
        Landmark {
            name: "lower_lip",
            ict: vec![lm(66), lm(57)],
            target: l.lower_lip.pos,
            weight: 0.3,
        },
        Landmark {
            name: "eye_plus",
            ict: plus_eye,
            target: eye_plus,
            weight: 1.5,
        },
        Landmark {
            name: "eye_minus",
            ict: minus_eye,
            target: eye_minus,
            weight: 1.5,
        },
    ]
}

/// A refined eye is used when its window scores this many times the median window (ours).
pub const MIN_EYE_CONFIDENCE: f32 = 2.0;
/// How far apart in height two painted-eye finds may be before the weaker is levelled to the
/// stronger, head widths (ours, FACE-02-12).
pub const EYE_LEVEL_TOLERANCE: f32 = 0.025;

/// Eyes whose height over the nose tip is under this share of the nose tip's height over the
/// mouth are searched again (ours, FACE-02-24: the dwarves 0.38, the halite chief 0.45, the
/// mentalist 0.32; the lowest head with its eyes on the paint 0.69, the 166's median 1.58).
pub const LOW_EYES_RATIO: f32 = 0.55;
/// The guess of that search is raised to this share (ours: the 166's median).
pub const MEDIAN_EYES_RATIO: f32 = 1.58;

/// The shape whose swept space anchors the proportion field (FACE-02-15).
pub const SWEEP_SHAPE: &str = "jawOpen";
/// Every this many field samples is swept (ours: every 16th narrow vertex, ~200 moving).
pub const SWEEP_STEP: usize = 2;
/// Vertices the shape moves less than this (template cm) are not swept (ours).
pub const SWEEP_MIN_CM: f32 = 0.5;
/// The shape's weights the swept points are taken at (ours).
pub const SWEEP_AT: [f32; 3] = [0.4, 0.7, 1.0];
/// A swept point's ridge term against a surface sample's, tried in order until the path no
/// longer folds (ours: 4 gives way to the face and cleared the battlemaster; the enchanter
/// needed stiffer anchors).
pub const SWEEP_SOFTNESS: [f32; 3] = [4.0, 1.0, 0.25];

/// The plain field is anchored when its Jacobian determinant along the jaw's path falls
/// under this (ours: a fold is 0; at 0.25 a skin sheet is already squeezed to a quarter).
pub const SWEEP_DET_MIN: f32 = 0.25;
/// Eye targets closer than this (head widths) are one point (ours: the pipeline's
/// `MIN_EYE_DISTANCE_HW`; the real spans are 0.26-0.64).
pub const COINCIDENT_EYES_HW: f32 = 0.05;
/// The median eye span of the 166 rigged heads (FACE-02-15 `RigShape`), head widths.
pub const MEDIAN_EYE_SPAN_HW: f32 = 0.49;

/// The fine rim field's kernel, in border spacings (ours, FACE-02-18). The narrow face area's
/// border is a zig-zag: on the temples and the forehead's sides its vertices lie alternately in
/// front of and behind the host, and the snap field (a ring and a half wide) cannot express a
/// change from one vertex to the next - 40 % of the snap was missing on the elf warder. At 0.6
/// a vertex's neighbour feels a quarter of its kernel, so the alternation is well posed.
pub const RIM_FINE_SIGMA: f32 = 0.6;
/// Re-measure passes of the fine field (ours): each pass adds the miss where a border vertex
/// landed to its target.
pub const RIM_FINE_PASSES: u32 = 3;
/// A border vertex this close to the host (head widths) asks for nothing more (ours: a fifth
/// of the gate's 0.005).
pub const RIM_FINE_TOLERANCE_HW: f32 = 0.001;
/// The fine field holds still from this ring in (ours).
pub const RIM_FINE_STILL_RING: u32 = 2;

/// The second, narrow snap of the border onto the host (FACE-02-18): fitted to what the snap
/// field `rim` left over at every border vertex of `rim_loop`, still at ring
/// `RIM_FINE_STILL_RING`, evaluated like `rim` at the proportioned positions.
fn fine_rim(
    grid: &TriGrid,
    proportioned: &[V3],
    rim: &Field,
    rim_loop: &[u32],
    rings: &[u32],
    spacing: f32,
    hw: f32,
) -> Field {
    let mut pts: Vec<V3> = Vec::new();
    for &v in rim_loop {
        if let Some(z) = proportioned.get(v as usize) {
            pts.push(*z);
        }
    }
    let border = pts.len();
    let mut tgt = vec![[0.0f32; 3]; border];
    for (v, &r) in rings.iter().enumerate().take(NARROW_VERTICES) {
        if r == RIM_FINE_STILL_RING {
            if let Some(z) = proportioned.get(v) {
                pts.push(*z);
                tgt.push([0.0; 3]);
            }
        }
    }
    let soft = vec![1e-3f32; pts.len()];
    let sigma = RIM_FINE_SIGMA * spacing.max(1e-6);
    let mut fine = Field::zero();
    for _ in 0..RIM_FINE_PASSES {
        let mut changed = false;
        for (z, t) in pts.iter().zip(tgt.iter_mut()).take(border) {
            let p = v3::add(v3::add(*z, rim.at(*z)), fine.at(*z));
            if let Some(hit) = grid.nearest(p, f32::MAX) {
                if hit.distance > RIM_FINE_TOLERANCE_HW * hw {
                    *t = v3::add(*t, v3::sub(hit.point, p));
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
        match Field::fit(&pts, &tgt, &soft, sigma) {
            Ok(f) => fine = f,
            Err(_) => break,
        }
    }
    fine
}
/// Steps along the path the fold is measured at (ours: tenths).
const SWEEP_PATH_STEPS: u32 = 10;

/// Vertices the jaw moves less than this (template cm) are not swept through the rim snap
/// (ours: the snap is a ring and a half wide, so short paths matter too).
pub const RIM_SWEEP_MIN_CM: f32 = 0.1;

/// The jaw's paths through the proportioned space: for every narrow vertex `jaw` moves at
/// least [`RIM_SWEEP_MIN_CM`], its proportioned position at each tenth of the shape.
fn rim_paths(
    field: &Field,
    jaw: &[V3],
    identity: &[V3],
    rotation: &M3,
    scale: f32,
) -> Vec<(u32, Vec<V3>)> {
    let mut out = Vec::new();
    for v in 0..NARROW_VERTICES.min(jaw.len()).min(identity.len()) {
        let (Some(d), Some(y)) = (jaw.get(v), identity.get(v)) else {
            continue;
        };
        if v3::len(*d) < RIM_SWEEP_MIN_CM {
            continue;
        }
        let step = v3::scale(mul_v(rotation, *d), scale);
        let path = (1..=SWEEP_PATH_STEPS)
            .map(|k| {
                let y = v3::add(*y, v3::scale(step, k as f32 / SWEEP_PATH_STEPS as f32));
                v3::add(y, field.at(y))
            })
            .collect();
        out.push((v as u32, path));
    }
    out
}

/// The rim map's (the snap `rim` and the border's fine snap `fine`) smallest Jacobian
/// determinant over `paths` (FACE-02-22).
fn rim_fold(rim: &Field, fine: &Field, paths: &[(u32, Vec<V3>)]) -> f32 {
    paths
        .iter()
        .flat_map(|(_, path)| path.iter())
        .map(|z| {
            let mut j = rim.jacobian(*z);
            let b = fine.jacobian(*z);
            for (r, row) in j.iter_mut().enumerate() {
                for (c, x) in row.iter_mut().enumerate() {
                    *x += b[r][c] - if r == c { 1.0 } else { 0.0 };
                }
            }
            crate::field::det(&j)
        })
        .fold(f32::MAX, f32::min)
}

/// The rim map's smallest Jacobian determinant at rest, at every proportioned vertex of the
/// band `rings` <= `max_ring` (FACE-02-25).
fn rim_rest_fold(
    rim: &Field,
    fine: &Field,
    proportioned: &[V3],
    rings: &[u32],
    max_ring: u32,
) -> f32 {
    let points: Vec<(u32, Vec<V3>)> = rings
        .iter()
        .zip(proportioned)
        .take(NARROW_VERTICES)
        .filter(|(r, _)| **r <= max_ring)
        .map(|(_, z)| (0, vec![*z]))
        .collect();
    rim_fold(rim, fine, &points)
}

/// The band's skin crossings through the fit's map (FACE-02-25): at rest, and the pairs the
/// jaw makes at 0.6 and 1 that do not cross at rest. `map` carries an identity-space point
/// (after the proportion field) to the fitted surface; `jaw_paths` gives each moved vertex's
/// proportioned position at tenths of the shape.
pub struct BandCrossings {
    pub rest: usize,
    pub jaw: usize,
}

fn band_crossings(
    proportioned: &[V3],
    rings: &[u32],
    narrow_triangles: &[[u32; 3]],
    max_ring: u32,
    paths: &[(u32, Vec<V3>)],
    rim_at: &dyn Fn(V3) -> V3,
) -> BandCrossings {
    let tris: Vec<[u32; 3]> = narrow_triangles
        .iter()
        .filter(|t| {
            t.iter()
                .any(|v| rings.get(*v as usize).is_some_and(|r| *r <= max_ring))
        })
        .copied()
        .collect();
    let at = |z: V3| v3::add(z, rim_at(z));
    let rest_pos: Vec<V3> = proportioned.iter().map(|z| at(*z)).collect();
    let same = |v: u32| v;
    let rest: std::collections::BTreeSet<(usize, usize)> =
        crate::check::crossing_pairs(&rest_pos, &tris, None, &same)
            .into_iter()
            .collect();
    // The insert carries the whole shape's delta and scales it by the weight
    // (`transfer::transfer_all`), so jaw 0.6 is 0.6 of the delta at jaw 1.
    let full: Vec<(usize, V3)> = paths
        .iter()
        .filter_map(|(v, path)| {
            let v = *v as usize;
            let rest = rest_pos.get(v)?;
            Some((v, v3::sub(at(*path.last()?), *rest)))
        })
        .collect();
    let mut jaw = 0;
    for weight in [0.6f32, 1.0] {
        let mut posed = rest_pos.clone();
        for (v, d) in &full {
            if let Some(slot) = posed.get_mut(*v) {
                *slot = v3::add(*slot, v3::scale(*d, weight));
            }
        }
        jaw += crate::check::crossing_pairs(&posed, &tris, None, &same)
            .into_iter()
            .filter(|p| !rest.contains(p))
            .count();
    }
    BandCrossings {
        rest: rest.len(),
        jaw,
    }
}

/// Band vertices this many border spacings (plus a spacing per ring) from a point where the
/// band folds at rest take the membrane's snap (ours: two kernel widths of the snap).
pub const REST_FOLD_REACH_SPACINGS: f32 = 3.0;
/// Gauss-Seidel sweeps of the band's membrane blend (ours: the band is five rings deep, so
/// the blend settles in a few dozen; this many leaves no visible change).
const REST_MEMBRANE_SWEEPS: usize = 200;
/// The untangled snap's ridge terms (ours: the jaw refit's, FACE-02-22, and one softer; the
/// fine snap puts the border back on the host).
pub const REST_SOFTNESS: [f32; 5] = [1e-3, 1e-2, 3e-2, 1e-1, 3e-1];

/// The rest untangling of the rim band (FACE-02-25). The snap's kernel is a ring and a half
/// wide and only the border and the still rings ask for anything, so a border snap of more
/// than about 2.5 border spacings outruns the rings inside it: at the temple behind the face
/// (`shorthair_blond`: border snaps of 2.5-3.6 spacings, forward on one vertex and sideways on
/// the next) the border folds over rings 1-3 at rest, and the jaw's small hinge motion adds
/// new pairs. Near the points where the band folds at rest, every ring between the border
/// and the still ring asks for the **membrane** (harmonic) blend of the border's snap and the
/// still ring's zero over the band's own mesh, so the snap tapers over the rings instead of
/// within a kernel width.
struct RestUntangle<'a> {
    proportioned: &'a [V3],
    narrow_triangles: &'a [[u32; 3]],
    rings: &'a [u32],
    rim_loop: &'a [u32],
    rim_pts: &'a [V3],
    rim_tgt: &'a [V3],
    spacing: f32,
    rim_rings: u32,
    grid: &'a TriGrid,
    /// How far past twice its nearest distance a border vertex looks along its normal.
    reach: f32,
    forward: V3,
}

/// One untangled snap: the snap, its fine snap and its band crossings.
struct Untangled {
    rim: Field,
    fine: Field,
    crossings: BandCrossings,
}

impl RestUntangle<'_> {
    /// The membrane's snap for every band vertex inside the border and before the still ring
    /// (zero elsewhere), from the border's targets.
    fn membrane(&self, border: &[V3]) -> Vec<V3> {
        let n = self
            .proportioned
            .len()
            .min(NARROW_VERTICES)
            .min(self.rings.len());
        let inner = |v: usize| {
            self.rings
                .get(v)
                .is_some_and(|r| *r >= 1 && *r < self.rim_rings)
        };
        let mut neighbours: Vec<Vec<u32>> = vec![Vec::new(); n];
        for t in self.narrow_triangles {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                for (from, to) in [(a, b), (b, a)] {
                    let (from_i, to_i) = (from as usize, to as usize);
                    if from_i < n && to_i < n && inner(from_i) {
                        if let Some(list) = neighbours.get_mut(from_i) {
                            if !list.contains(&to) {
                                list.push(to);
                            }
                        }
                    }
                }
            }
        }
        let mut value = vec![[0.0f32; 3]; n];
        for (&v, t) in self.rim_loop.iter().zip(border) {
            if let Some(slot) = value.get_mut(v as usize) {
                *slot = *t;
            }
        }
        for _ in 0..REST_MEMBRANE_SWEEPS {
            for v in 0..n {
                let Some(nb) = neighbours.get(v).filter(|nb| !nb.is_empty()) else {
                    continue;
                };
                let mut s = [0.0f32; 3];
                for u in nb {
                    s = v3::add(s, value.get(*u as usize).copied().unwrap_or_default());
                }
                let mean = v3::scale(s, 1.0 / nb.len() as f32);
                if let Some(slot) = value.get_mut(v) {
                    *slot = mean;
                }
            }
        }
        value
    }

    /// The untangled snaps tried (one per [`REST_SOFTNESS`]); empty when nothing folds at rest.
    fn candidates(
        &self,
        rim: &Field,
        fine: &Field,
        fine_of: &dyn Fn(&Field) -> Field,
        paths: &[(u32, Vec<V3>)],
    ) -> Vec<Untangled> {
        let band = self.rim_rings + 1;
        let folds: Vec<V3> = self
            .rings
            .iter()
            .zip(self.proportioned)
            .take(NARROW_VERTICES)
            .filter(|(r, z)| **r <= band && rim_fold(rim, fine, &[(0, vec![**z])]) < SWEEP_DET_MIN)
            .map(|(_, z)| *z)
            .collect();
        if folds.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for border in [
            self.rim_tgt.to_vec(),
            self.ray_targets(&folds),
            self.smoothed_targets(&folds),
        ] {
            out.extend(self.fitted(&border, &folds, fine_of, paths));
        }
        out
    }

    /// The border's targets with the border near `folds` taking its snap along the surface
    /// normal (the jaw refit's rule, FACE-02-22) where the host lies within reach.
    fn ray_targets(&self, folds: &[V3]) -> Vec<V3> {
        let near = REST_FOLD_REACH_SPACINGS * self.spacing;
        let mut normals = vertex_normals(self.proportioned, self.narrow_triangles);
        orient(&mut normals, self.proportioned, |_| self.forward);
        let mut tgt = self.rim_tgt.to_vec();
        for (&v, t) in self.rim_loop.iter().zip(tgt.iter_mut()) {
            let (Some(z), Some(n)) = (self.proportioned.get(v as usize), normals.get(v as usize))
            else {
                continue;
            };
            if !folds.iter().any(|f| v3::len(v3::sub(*f, *z)) <= near) {
                continue;
            }
            let d = v3::len(*t);
            if let Some(hit) = self.grid.ray(*z, *n, RIM_NORMAL_REACH * d + self.reach) {
                *t = v3::sub(hit.point, *z);
            }
        }
        tgt
    }

    /// The border's targets with the border near `folds` taking the mean of its neighbours'
    /// along the loop (weights 1 2 3 2 1), put back on the host by the nearest point: where
    /// nearest points jump between two sides of a corner (the temple), neighbours keep a
    /// common direction.
    fn smoothed_targets(&self, folds: &[V3]) -> Vec<V3> {
        let near = REST_FOLD_REACH_SPACINGS * self.spacing;
        let n = self.rim_loop.len().min(self.rim_tgt.len());
        let mut tgt = self.rim_tgt.to_vec();
        if n < 5 {
            return tgt;
        }
        for k in 0..n {
            let v = self.rim_loop[k] as usize;
            let Some(z) = self.proportioned.get(v) else {
                continue;
            };
            if !folds.iter().any(|f| v3::len(v3::sub(*f, *z)) <= near) {
                continue;
            }
            let mut s = [0.0f32; 3];
            for (off, w) in [(n - 2, 1.0f32), (n - 1, 2.0), (0, 3.0), (1, 2.0), (2, 1.0)] {
                s = v3::add(s, v3::scale(self.rim_tgt[(k + off) % n], w));
            }
            let p = v3::add(*z, v3::scale(s, 1.0 / 9.0));
            if let Some(hit) = self.grid.nearest(p, f32::MAX) {
                tgt[k] = v3::sub(hit.point, *z);
            }
        }
        tgt
    }

    /// The snaps (one per [`REST_SOFTNESS`]) fitted to the border's targets `border` (in
    /// `rim_loop` order), the still rings and the membrane near `folds`.
    fn fitted(
        &self,
        border: &[V3],
        folds: &[V3],
        fine_of: &dyn Fn(&Field) -> Field,
        paths: &[(u32, Vec<V3>)],
    ) -> Vec<Untangled> {
        let band = self.rim_rings + 1;
        let membrane = self.membrane(border);
        let mut pts = self.rim_pts.to_vec();
        let mut tgt = self.rim_tgt.to_vec();
        for (slot, t) in tgt.iter_mut().zip(border) {
            *slot = *t;
        }
        for (v, m) in membrane.iter().enumerate() {
            let (Some(&r), Some(&z)) = (self.rings.get(v), self.proportioned.get(v)) else {
                continue;
            };
            if r == 0 || r >= self.rim_rings {
                continue;
            }
            let reach = (REST_FOLD_REACH_SPACINGS + r as f32) * self.spacing;
            if folds.iter().any(|f| v3::len(v3::sub(*f, z)) <= reach) {
                pts.push(z);
                tgt.push(*m);
            }
        }
        let sigma = 1.5 * self.spacing;
        REST_SOFTNESS
            .iter()
            .filter_map(|softness| {
                let soft = vec![*softness; pts.len()];
                let f = Field::fit(&pts, &tgt, &soft, sigma).ok()?;
                let fine = fine_of(&f);
                let crossings = band_crossings(
                    self.proportioned,
                    self.rings,
                    self.narrow_triangles,
                    band + 2,
                    paths,
                    &|z| v3::add(f.at(z), fine.at(z)),
                );
                Some(Untangled {
                    rim: f,
                    fine,
                    crossings,
                })
            })
            .collect()
    }
}

/// The snap's ridge terms tried, in order, when the plain snap folds the jaw's path (ours,
/// FACE-02-22). The plain snap's 1e-3 nearly interpolates a Gaussian 1.5 border spacings wide,
/// which rings off its data: where the jaw carried the skin past the throat's border it
/// reached 3.6 spacings sideways on `old_white` (no border target there is over 1.8). A softer
/// snap is smooth, and the fine snap puts the border back on the host.
pub const RIM_SOFTNESS: [f32; 4] = [1e-3, 1e-2, 3e-2, 1e-1];
/// A re-fitted snap is kept only when it lifts the path's smallest determinant by this much
/// (ours: the fold threshold [`SWEEP_DET_MIN`] itself).
pub const RIM_MIN_GAIN: f32 = SWEEP_DET_MIN;

/// A border vertex's snap along its normal is taken when the host lies within this many
/// times its nearest distance along the normal line (ours).
pub const RIM_NORMAL_REACH: f32 = 2.0;

/// The smallest determinant of `field`'s Jacobian along the paths the swept shape moves the
/// field samples on (template positions `identity`, the fit's `rotation` and `scale`).
pub fn sweep_fold(
    field: &Field,
    shape: &[V3],
    identity: &[V3],
    rotation: &M3,
    scale: f32,
    samples: &[u32],
) -> f32 {
    let mut worst = f32::MAX;
    for &v in samples {
        let (Some(d), Some(y)) = (shape.get(v as usize), identity.get(v as usize)) else {
            continue;
        };
        if v3::len(*d) < SWEEP_MIN_CM {
            continue;
        }
        let step = v3::scale(mul_v(rotation, *d), scale);
        for k in 1..=SWEEP_PATH_STEPS {
            let t = k as f32 / SWEEP_PATH_STEPS as f32;
            let j = field.jacobian(v3::add(*y, v3::scale(step, t)));
            worst = worst.min(crate::field::det(&j));
        }
    }
    worst
}

/// The dead zone: distances under `tol` count as zero, larger ones shrink by `tol`.
fn dead_zone(d: f32, tol: f32) -> f32 {
    d.signum() * (d.abs() - tol).max(0.0)
}

/// Fit `template` to `host`.
pub fn fit(template: &Template, host: &Host, options: &FitOptions) -> Fit {
    let hw = host.rig.head_width.max(1e-3);
    let rotation = frame_rotation(host);
    let grid = TriGrid::new(&host.fit.positions, &host.fit.triangles);
    let mut eyes = Vec::new();
    let lms = landmarks(template, host, &rotation, &grid, &mut eyes);
    let x0 = template.neutral();
    let nv = x0.len();
    let narrow_triangles = template.position_triangles(|v| (v as usize) < NARROW_VERTICES);
    // Skin samples for the surface terms: every 7th narrow vertex (ours: ~950 points).
    let samples: Vec<u32> = (0..NARROW_VERTICES as u32).step_by(7).collect();
    let modes = template.identities.len();
    let unknowns = 4 + modes;

    // --- 2. scale, position, identity -----------------------------------------------------
    let mut scale = {
        // Start: the eye distance.
        let a = mean_of(x0, &lms[7].ict);
        let b = mean_of(x0, &lms[8].ict);
        v3::len(v3::sub(lms[7].target, lms[8].target)) / v3::len(v3::sub(a, b)).max(1e-6)
    };
    let mut beta = vec![0.0f32; modes];
    let shape_of = |beta: &[f32], v: usize| -> V3 {
        let mut p = x0[v];
        for (k, b) in beta.iter().enumerate() {
            if *b != 0.0 {
                p = v3::add(p, v3::scale(template.identities[k][v], *b));
            }
        }
        p
    };
    let mut translation = {
        // Translation start: landmark centroids.
        let mut a = [0.0f32; 3];
        let mut b = [0.0f32; 3];
        for l in &lms {
            a = v3::add(a, mul_v(&rotation, mean_of(x0, &l.ict)));
            b = v3::add(b, l.target);
        }
        let n = lms.len() as f32;
        v3::sub(v3::scale(b, 1.0 / n), v3::scale(a, scale / n))
    };
    let to_host = |p: V3, scale: f32, t: V3| v3::add(v3::scale(mul_v(&rotation, p), scale), t);
    let mut template_normals = vertex_normals(x0, &narrow_triangles);
    // ICT faces +z.
    orient(&mut template_normals, x0, |_| [0.0, 0.0, 1.0]);
    for _round in 0..6 {
        let mut ata = vec![0.0f64; unknowns * unknowns];
        let mut atb = vec![0.0f64; unknowns];
        let mut add_row = |row: &[f64], rhs: f64, w: f64| {
            for i in 0..unknowns {
                if row[i] == 0.0 {
                    continue;
                }
                atb[i] += w * row[i] * rhs;
                for j in 0..unknowns {
                    ata[i * unknowns + j] += w * row[i] * row[j];
                }
            }
        };
        let inv_hw = 1.0 / f64::from(hw);
        // Landmarks: three rows each.
        for l in &lms {
            let n = l.ict.len().max(1) as f32;
            let base = mul_v(&rotation, mean_of(x0, &l.ict));
            for c in 0..3 {
                let mut row = vec![0.0f64; unknowns];
                row[0] = f64::from(base[c]) * inv_hw;
                row[1 + c] = inv_hw;
                for k in 0..modes {
                    let mut d = [0.0f32; 3];
                    for v in &l.ict {
                        d = v3::add(d, template.identities[k][*v as usize]);
                    }
                    row[4 + k] = f64::from(mul_v(&rotation, v3::scale(d, 1.0 / n))[c]) * inv_hw;
                }
                add_row(&row, f64::from(l.target[c]) * inv_hw, f64::from(l.weight));
            }
        }
        // Surface: point-to-plane rows.
        let mut used = 0usize;
        let mut rows: Vec<(Vec<f64>, f64)> = Vec::new();
        for &v in &samples {
            let p = to_host(shape_of(&beta, v as usize), scale, translation);
            let Some(hit) = grid.nearest(p, options.max_distance * hw) else {
                continue;
            };
            let hn = host.fit.normal_at(hit.triangle, hit.bary);
            let tn = mul_v(&rotation, template_normals[v as usize]);
            if v3::dot(hn, tn) < 0.5 {
                continue;
            }
            let base = mul_v(&rotation, x0[v as usize]);
            let mut row = vec![0.0f64; unknowns];
            row[0] = f64::from(v3::dot(hn, base)) * inv_hw;
            for c in 0..3 {
                row[1 + c] = f64::from(hn[c]) * inv_hw;
            }
            for k in 0..modes {
                let d = mul_v(&rotation, template.identities[k][v as usize]);
                row[4 + k] = f64::from(v3::dot(hn, d)) * inv_hw;
            }
            rows.push((row, f64::from(v3::dot(hn, hit.point)) * inv_hw));
            used += 1;
        }
        let w = f64::from(options.surface_weight) / used.max(1) as f64;
        for (row, rhs) in &rows {
            add_row(row, *rhs, w);
        }
        // The identity prior on beta = gamma / scale.
        let prior = f64::from(options.identity_prior) / f64::from(scale * scale).max(1e-20)
            * inv_hw
            * inv_hw
            * f64::from(hw * hw);
        for k in 0..modes {
            ata[(4 + k) * unknowns + 4 + k] += prior;
        }
        let Ok(sol) = crate::solve::cholesky_solve(unknowns, &ata, &atb) else {
            break;
        };
        let new_scale = sol[0] as f32;
        if !(new_scale.is_finite() && new_scale > 0.0) {
            break;
        }
        scale = new_scale;
        translation = [sol[1] as f32, sol[2] as f32, sol[3] as f32];
        for k in 0..modes {
            beta[k] = sol[4 + k] as f32 / scale;
        }
    }
    let identity: Vec<V3> = (0..nv)
        .map(|v| to_host(shape_of(&beta, v), scale, translation))
        .collect();

    // --- 3. the proportion field ----------------------------------------------------------
    let mut identity_normals = vertex_normals(&identity, &narrow_triangles);
    let forward = v3::normalize(host.rig.frame.forward);
    orient(&mut identity_normals, &identity, |_| forward);
    let field_samples: Vec<u32> = (0..NARROW_VERTICES as u32).step_by(8).collect();
    let sweep = template.shapes.get(SWEEP_SHAPE);
    let fit_field = |anchor: Option<f32>| -> Field {
        let mut field = Field::zero();
        for _round in 0..2 {
            let mut pts = Vec::new();
            let mut tgt = Vec::new();
            let mut soft = Vec::new();
            for &v in &field_samples {
                let y = identity[v as usize];
                let now = field.at(y);
                let z = v3::add(y, now);
                let Some(hit) = grid.nearest(z, options.max_distance * hw) else {
                    continue;
                };
                let hn = host.fit.normal_at(hit.triangle, hit.bary);
                if v3::dot(hn, identity_normals[v as usize]) < 0.5 {
                    continue;
                }
                let along = v3::dot(hn, v3::sub(hit.point, z));
                let step = dead_zone(along, options.tolerance * hw);
                pts.push(y);
                tgt.push(v3::add(now, v3::scale(hn, step)));
                soft.push(options.field_softness);
            }
            for l in &lms {
                let y = mean_of(&identity, &l.ict);
                pts.push(y);
                tgt.push(v3::sub(l.target, y));
                soft.push(options.field_softness * 0.01 / l.weight.max(0.1));
            }
            // FACE-02-15: the space the jaw sweeps moves as the skin that sweeps it. Unanchored,
            // the field (near-interpolating the chin landmark) folded there - its Jacobian
            // determinant reached -0.33 on the dark-elf battlemaster - and `jawOpen`, carried
            // through it, rolled the lower lip into the chin. Each swept point asks for its
            // vertex's own displacement at rest, softly.
            if let (Some(jaw), Some(anchor_softness)) = (sweep, anchor) {
                for &v in field_samples.iter().step_by(SWEEP_STEP) {
                    let Some(d) = jaw.get(v as usize) else {
                        continue;
                    };
                    if v3::len(*d) < SWEEP_MIN_CM {
                        continue;
                    }
                    let y = identity[v as usize];
                    let own = field.at(y);
                    for t in SWEEP_AT {
                        let p = v3::add(y, v3::scale(mul_v(&rotation, *d), scale * t));
                        pts.push(p);
                        tgt.push(own);
                        soft.push(options.field_softness * anchor_softness);
                    }
                }
            }
            match Field::fit_stretched(
                &pts,
                &tgt,
                &soft,
                options.field_sigma * hw,
                forward,
                options.depth_stretch,
            ) {
                Ok(f) => field = f,
                Err(_) => break,
            }
        }
        field
    };
    // Anchored only where the plain field folds the jaw's path: anchoring a clean field
    // changed nothing that mattered on most heads and put new folds under the chin on a few
    // (FACE-02-15).
    let mut field = fit_field(None);
    let fold_before = sweep.map_or(f32::MAX, |jaw| {
        sweep_fold(&field, jaw, &identity, &rotation, scale, &field_samples)
    });
    let mut fold_after = fold_before;
    // Softest first; stiffer while the path still folds.
    for softness in SWEEP_SOFTNESS {
        if fold_after >= SWEEP_DET_MIN {
            break;
        }
        field = fit_field(Some(softness));
        fold_after = sweep.map_or(f32::MAX, |jaw| {
            sweep_fold(&field, jaw, &identity, &rotation, scale, &field_samples)
        });
    }
    let proportioned: Vec<V3> = identity.iter().map(|y| v3::add(*y, field.at(*y))).collect();

    // --- 4. the rim field -----------------------------------------------------------------
    // FACE-02-33: where the host face ends far inside the template's border (under a cap,
    // over a bare throat behind the beard) the skin there is cut, so the border lies where the
    // host has surface and its snap stays short.
    let (trimmed, border_reach) = {
        let loops = boundary_loops(&narrow_triangles);
        let outer = loops.first().cloned().unwrap_or_default();
        let mut spacing = 0.0f32;
        for (k, &v) in outer.iter().enumerate() {
            let next = outer[(k + 1) % outer.len()];
            spacing += v3::len(v3::sub(
                proportioned[next as usize],
                proportioned[v as usize],
            ));
        }
        spacing /= outer.len().max(1) as f32;
        let protected: Vec<u32> = lms.iter().flat_map(|l| l.ict.iter().copied()).collect();
        let mut normals = vertex_normals(&proportioned, &narrow_triangles);
        orient(&mut normals, &proportioned, |_| forward);
        let (cut, reach) = trim_bare(
            (&grid, &host.fit),
            &proportioned,
            &normals,
            &narrow_triangles,
            &outer,
            spacing,
            &protected,
        );
        let mut trimmed = vec![false; nv];
        for (t, c) in trimmed.iter_mut().zip(&cut) {
            *t = *c;
        }
        (trimmed, reach)
    };
    let narrow_triangles: Vec<[u32; 3]> = narrow_triangles
        .into_iter()
        .filter(|t| t.iter().all(|v| !trimmed[*v as usize]))
        .collect();
    let loops = boundary_loops(&narrow_triangles);
    let outer_loop = loops.first().cloned().unwrap_or_default();
    let rings = rings_from(&outer_loop, &narrow_triangles, nv, options.rim_rings * 3);
    let mut rim_pts = Vec::new();
    let mut rim_tgt = Vec::new();
    // The border vertex behind each of the first targets.
    let mut rim_loop = Vec::new();
    let mut rim_before = 0.0f32;
    let mut spacing = 0.0f32;
    for (k, &v) in outer_loop.iter().enumerate() {
        let z = proportioned[v as usize];
        let next = proportioned[outer_loop[(k + 1) % outer_loop.len()] as usize];
        spacing += v3::len(v3::sub(next, z));
        if let Some(hit) = grid.nearest(z, f32::MAX) {
            rim_before = rim_before.max(hit.distance);
            rim_pts.push(z);
            rim_tgt.push(v3::sub(hit.point, z));
            rim_loop.push(v);
        }
    }
    spacing /= outer_loop.len().max(1) as f32;
    for v in 0..NARROW_VERTICES {
        if rings[v] == options.rim_rings || rings[v] == options.rim_rings + 1 {
            rim_pts.push(proportioned[v]);
            rim_tgt.push([0.0; 3]);
        }
    }
    let rim_soft = vec![1e-3f32; rim_pts.len()];
    // Ours: the kernel is a ring and a half wide, so the snap fades out over `rim_rings`.
    let rim_sigma = 1.5 * spacing.max(1e-6);
    let rim_plain =
        Field::fit(&rim_pts, &rim_tgt, &rim_soft, rim_sigma).unwrap_or_else(|_| Field::zero());
    let fine_of = |rim: &Field| fine_rim(&grid, &proportioned, rim, &rim_loop, &rings, spacing, hw);
    let mut paths = sweep.map_or_else(Vec::new, |jaw| {
        rim_paths(&field, jaw, &identity, &rotation, scale)
    });
    paths.retain(|(v, _)| !trimmed[*v as usize]);
    let fine_plain = fine_of(&rim_plain);
    let rim_fold_plain = rim_fold(&rim_plain, &fine_plain, &paths);
    let band = options.rim_rings + 1;
    let rest_fold_of =
        |rim: &Field, fine: &Field| rim_rest_fold(rim, fine, &proportioned, &rings, band);
    let rim_rest_fold_plain = rest_fold_of(&rim_plain, &fine_plain);
    let (mut rim, mut rim_fine) = (rim_plain.clone(), fine_plain.clone());
    let mut rim_fold_after = rim_fold_plain;
    // FACE-02-22: only where the plain snap folds the jaw's path (like the proportion field's
    // anchors), so a clean head keeps its fit.
    if rim_fold_plain < SWEEP_DET_MIN {
        let mut normals = vertex_normals(&proportioned, &narrow_triangles);
        orient(&mut normals, &proportioned, |_| forward);
        let mut tgt = rim_tgt.clone();
        for (k, &v) in rim_loop.iter().enumerate() {
            // Only the border the jaw moves: elsewhere (the temples) the nearest point
            // stays, and the eyes keep their fit.
            let moved = sweep
                .and_then(|jaw| jaw.get(v as usize))
                .is_some_and(|d| v3::len(*d) >= RIM_SWEEP_MIN_CM);
            let (Some(z), Some(n), Some(t), true) = (
                proportioned.get(v as usize),
                normals.get(v as usize),
                tgt.get_mut(k),
                moved,
            ) else {
                continue;
            };
            let near = v3::len(*t);
            if let Some(hit) = grid.ray(*z, *n, RIM_NORMAL_REACH * near + options.tolerance * hw) {
                *t = v3::sub(hit.point, *z);
            }
        }
        // The targets along the normals, then ever softer snaps (the fine snap takes what a
        // softer one leaves at the border): the first whose path no longer folds is taken,
        // else the least folding one that improves on the plain snap.
        for softness in RIM_SOFTNESS {
            let soft = vec![softness; rim_pts.len()];
            let Ok(f) = Field::fit(&rim_pts, &tgt, &soft, rim_sigma) else {
                continue;
            };
            let fine = fine_of(&f);
            let after = rim_fold(&f, &fine, &paths);
            if after > rim_fold_after {
                rim_fold_after = after;
                rim = f;
                rim_fine = fine;
            }
            if rim_fold_after >= SWEEP_DET_MIN {
                break;
            }
        }
        // A small gain is churn, not a fix: measured, the two heads it cost (`blacktail`
        // 0.14 -> 0.20, `warlock_fire` -0.47 -> -0.34) gained less than this; every head it
        // cleared, 0.36 or more.
        if rim_fold_after - rim_fold_plain < RIM_MIN_GAIN {
            rim = rim_plain;
            rim_fine = fine_plain;
            rim_fold_after = rim_fold_plain;
        }
    }
    // FACE-02-25: the band folded at rest (the jaw only nudges such folds over the gate).
    // Only where the band folds at rest; a candidate is kept when it has fewer band crossings
    // and neither the rest nor the jaw's count grows.
    let mut rim_rest_fold_after = rest_fold_of(&rim, &rim_fine);
    let mut band_before = None;
    let mut band_after = None;
    if rim_rest_fold_after < SWEEP_DET_MIN {
        let used = band_crossings(
            &proportioned,
            &rings,
            &narrow_triangles,
            band + 2,
            &paths,
            &|z| v3::add(rim.at(z), rim_fine.at(z)),
        );
        if used.rest + used.jaw > 0 {
            let untangle = RestUntangle {
                proportioned: &proportioned,
                narrow_triangles: &narrow_triangles,
                rings: &rings,
                rim_loop: &rim_loop,
                rim_pts: &rim_pts,
                rim_tgt: &rim_tgt,
                spacing,
                rim_rings: options.rim_rings,
                grid: &grid,
                reach: options.tolerance * hw,
                forward,
            };
            let best = untangle
                .candidates(&rim, &rim_fine, &fine_of, &paths)
                .into_iter()
                .filter(|c| {
                    c.crossings.rest <= used.rest
                        && c.crossings.jaw <= used.jaw
                        && c.crossings.rest + c.crossings.jaw < used.rest + used.jaw
                })
                .min_by_key(|c| (c.crossings.rest + c.crossings.jaw, c.crossings.jaw));
            if let Some(c) = best {
                band_after = Some((c.crossings.rest, c.crossings.jaw));
                rim_rest_fold_after = rest_fold_of(&c.rim, &c.fine);
                rim_fold_after = rim_fold(&c.rim, &c.fine, &paths);
                rim = c.rim;
                rim_fine = c.fine;
            }
        }
        band_before = Some((used.rest, used.jaw));
    }
    let positions: Vec<V3> = proportioned
        .iter()
        .map(|z| v3::add(v3::add(*z, rim.at(*z)), rim_fine.at(*z)))
        .collect();

    // --- residuals ------------------------------------------------------------------------
    let mut residuals = Residuals {
        rim_before: rim_before / hw,
        sweep_fold_plain: fold_before,
        sweep_fold: fold_after,
        rim_fold_plain,
        rim_fold: rim_fold_after,
        rim_rest_fold_plain,
        rim_rest_fold: rim_rest_fold_after,
        band_crossings_plain: band_before,
        band_crossings: band_after.or(band_before),
        untangled: band_after.is_some(),
        border_reach,
        trimmed: trimmed.iter().filter(|t| **t).count(),
        ..Residuals::default()
    };
    let mut sq = 0.0f32;
    for l in &lms {
        let d = v3::len(v3::sub(mean_of(&positions, &l.ict), l.target)) / hw;
        sq += d * d;
        residuals.landmark_max = residuals.landmark_max.max(d);
    }
    residuals.landmark_rms = (sq / lms.len().max(1) as f32).sqrt();
    let mut dists: Vec<f32> = (0..NARROW_VERTICES)
        .filter(|v| !trimmed[*v])
        .filter_map(|v| {
            grid.nearest(positions[v], f32::MAX)
                .map(|h| h.distance / hw)
        })
        .collect();
    dists.sort_by(f32::total_cmp);
    if !dists.is_empty() {
        residuals.surface_mean = dists.iter().sum::<f32>() / dists.len() as f32;
        residuals.surface_p95 = dists[dists.len() * 95 / 100];
        residuals.surface_max = dists[dists.len() - 1];
    }
    for &v in &outer_loop {
        if let Some(h) = grid.nearest(positions[v as usize], f32::MAX) {
            residuals.rim_after = residuals.rim_after.max(h.distance / hw);
        }
    }
    residuals.beta_max = beta.iter().fold(0.0f32, |m, b| m.max(b.abs()));
    Fit {
        rotation,
        scale,
        translation,
        beta,
        field,
        rim,
        rim_fine,
        identity,
        proportioned,
        positions,
        landmarks: lms,
        residuals,
        head_width: hw,
        outer_loop,
        rings,
        narrow_triangles,
        trimmed,
        eyes,
    }
}

/// The outer border is trimmed only when some of it lies farther than this from the host face
/// surface, in border spacings (FACE-02-33; measured over the 166: every head that passes
/// reaches 6.3 or less, the dwarves under a cap or over a bare throat 8-13).
pub const TRIM_TRIGGER_SPACINGS: f32 = 7.0;
/// Skin vertices farther than this from the host face surface (border spacings), joined to the
/// outer border through such vertices, are cut (FACE-02-33).
pub const TRIM_KEEP_SPACINGS: f32 = 2.0;
/// The cut reaches at most this many rings in from the outer border.
pub const TRIM_MAX_RINGS: u32 = 24;

/// FACE-02-33: the template's skin where the host face has no surface. Returns the cut
/// vertices (empty when nothing is cut) and the outer border's largest distance to the host
/// face (border spacings). `protected` vertices (the landmarks) are never cut. The cut is
/// cleaned so the skin stays a disc with its holes: corners where two cut fronts meet and
/// lone spikes go too; a cut that changes the number of boundary loops is refused.
fn trim_bare(
    host: (&TriGrid, &Surface),
    proportioned: &[V3],
    normals: &[V3],
    triangles: &[[u32; 3]],
    outer: &[u32],
    spacing: f32,
    protected: &[u32],
) -> (Vec<bool>, f32) {
    let (grid, surface) = host;
    let nv = proportioned.len();
    let dist = |v: u32| {
        proportioned
            .get(v as usize)
            .and_then(|p| grid.nearest(*p, f32::MAX))
            .map_or(0.0, |h| h.distance / spacing.max(1e-9))
    };
    // Host surface the skin can lie on: near, and facing the skin's way (the fit's own
    // surface rule, dot >= 0.5). A ledge where the face mesh turns in under a cap is not.
    let bare = |v: u32| {
        let (Some(p), Some(n)) = (proportioned.get(v as usize), normals.get(v as usize)) else {
            return false;
        };
        grid.nearest(*p, f32::MAX).is_none_or(|h| {
            h.distance / spacing.max(1e-9) > TRIM_KEEP_SPACINGS
                || v3::dot(surface.normal_at(h.triangle, h.bary), *n) < 0.5
        })
    };
    let reach = outer.iter().map(|v| dist(*v)).fold(0.0f32, f32::max);
    if reach <= TRIM_TRIGGER_SPACINGS {
        return (Vec::new(), reach);
    }
    let rings = rings_from(outer, triangles, nv, TRIM_MAX_RINGS);
    let mut adj: Vec<Vec<u32>> = vec![Vec::new(); nv];
    for t in triangles {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            adj[a as usize].push(b);
            adj[b as usize].push(a);
        }
    }
    let mut far = vec![false; nv];
    for v in 0..nv {
        far[v] = rings[v] <= TRIM_MAX_RINGS && bare(v as u32);
    }
    for &v in protected {
        if let Some(f) = far.get_mut(v as usize) {
            *f = false;
        }
    }
    let mut cut = vec![false; nv];
    let mut stack: Vec<u32> = outer.iter().copied().filter(|v| far[*v as usize]).collect();
    while let Some(v) = stack.pop() {
        if std::mem::replace(&mut cut[v as usize], true) {
            continue;
        }
        for &w in &adj[v as usize] {
            if far[w as usize] && !cut[w as usize] {
                stack.push(w);
            }
        }
    }
    // Clean the cut's edge: a kept vertex with more than two boundary edges (two fronts
    // meeting) or in a single kept triangle (a spike) is cut too, until none is left.
    for _ in 0..32 {
        let kept: Vec<[u32; 3]> = triangles
            .iter()
            .filter(|t| t.iter().all(|v| !cut[*v as usize]))
            .copied()
            .collect();
        let mut edges: std::collections::BTreeMap<(u32, u32), u32> = Default::default();
        let mut used = vec![0u32; nv];
        for t in &kept {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
                used[t[k] as usize] += 1;
            }
        }
        let mut boundary = vec![0u32; nv];
        for ((a, b), n) in &edges {
            if *n == 1 {
                boundary[*a as usize] += 1;
                boundary[*b as usize] += 1;
            }
        }
        let mut changed = false;
        for v in 0..nv {
            if cut[v] || used[v] == 0 || protected.contains(&(v as u32)) {
                continue;
            }
            // Only along the cut: a vertex with a cut neighbour.
            if !adj[v].iter().any(|w| cut[*w as usize]) {
                continue;
            }
            if boundary[v] > 2 || used[v] == 1 {
                cut[v] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Kept pieces the cut cut off (not joined to the landmarks over kept triangles) go too.
    let mut joined = vec![false; nv];
    let mut stack: Vec<u32> = protected
        .iter()
        .copied()
        .filter(|v| (*v as usize) < nv && !cut[*v as usize])
        .collect();
    while let Some(v) = stack.pop() {
        if std::mem::replace(&mut joined[v as usize], true) {
            continue;
        }
        for &w in &adj[v as usize] {
            if !cut[w as usize] && !joined[w as usize] {
                stack.push(w);
            }
        }
    }
    for t in triangles {
        if t.iter().any(|v| !joined[*v as usize]) {
            for v in t {
                if !joined[*v as usize] {
                    cut[*v as usize] = true;
                }
            }
        }
    }
    let kept: Vec<[u32; 3]> = triangles
        .iter()
        .filter(|t| t.iter().all(|v| !cut[*v as usize]))
        .copied()
        .collect();
    if boundary_loops(&kept).len() != boundary_loops(triangles).len() {
        return (Vec::new(), reach);
    }
    (cut, reach)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic, clippy::indexing_slicing)]
    use super::*;

    /// FACE-02-22: no snap does not fold; a snap that nearly interpolates large, varying
    /// targets rings off its data and folds a path there, a softer one folds it less.
    #[test]
    fn a_softer_snap_folds_the_jaw_path_less_than_a_near_interpolating_one() {
        let paths: Vec<(u32, Vec<V3>)> = (0..20)
            .map(|i| {
                let x = i as f32 * 0.5;
                (i, (1..=10).map(|k| [x, -0.2 * k as f32, 0.0]).collect())
            })
            .collect();
        let zero = Field::zero();
        assert!((rim_fold(&zero, &zero, &paths) - 1.0).abs() < 1e-6);
        // A border along x (spacing 1) whose snaps alternate in size and point along -y.
        let pts: Vec<V3> = (0..12).map(|i| [i as f32, 0.0, 0.0]).collect();
        let tgt: Vec<V3> = (0..12)
            .map(|i| [0.0, if i % 2 == 0 { -3.0 } else { -1.0 }, 0.0])
            .collect();
        let fold_at = |soft: f32| {
            let f = Field::fit(&pts, &tgt, &vec![soft; pts.len()], 1.5).unwrap_or_default();
            rim_fold(&f, &zero, &paths)
        };
        let (plain, softer) = (fold_at(1e-3), fold_at(1e-1));
        assert!(plain < SWEEP_DET_MIN, "plain {plain}");
        assert!(softer > plain, "plain {plain} softer {softer}");
    }

    /// A flat grid of unit squares, x in `x0..=x1`, y in `0..=rows`, at z = 0.
    fn sheet(x0: u32, x1: u32, rows: u32, shift: f32) -> (Vec<V3>, Vec<[u32; 3]>) {
        let cols = x1 - x0 + 1;
        let id = |c: u32, r: u32| r * cols + c;
        let positions: Vec<V3> = (0..=rows)
            .flat_map(|r| (0..cols).map(move |c| [(x0 + c) as f32 + shift, r as f32, 0.0]))
            .collect();
        let mut triangles = Vec::new();
        for r in 0..rows {
            for c in 0..cols - 1 {
                triangles.push([id(c, r), id(c + 1, r), id(c + 1, r + 1)]);
                triangles.push([id(c, r), id(c + 1, r + 1), id(c, r + 1)]);
            }
        }
        (positions, triangles)
    }

    /// FACE-02-33: the host face covers x <= 10 of a 30-wide skin sheet facing the same way,
    /// then x 10.5..15 facing sideways (a ledge), then nothing: the skin is cut from x = 11 on
    /// (the ledge and the bare part), stays whole up to x = 10, and keeps one border loop.
    #[test]
    fn the_skin_is_cut_where_the_host_has_no_surface_facing_it() {
        let rows = 12;
        let (skin, skin_tris) = sheet(0, 30, rows, 0.0);
        let (mut host, mut host_tris) = sheet(0, 10, rows, 0.0);
        let (ledge, ledge_tris) = sheet(10, 14, rows, 0.5);
        let base = host.len() as u32;
        host.extend(&ledge);
        host_tris.extend(ledge_tris.iter().map(|t| t.map(|v| v + base)));
        let uvs = vec![[0.0f32; 2]; host.len()];
        let mut surface = Surface::weld(&host, &uvs, &host_tris, 1e-5);
        let p = surface.positions.clone();
        orient(&mut surface.normals, &p, |q| {
            if q[0] > 10.25 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 0.0, 1.0]
            }
        });
        for (n, q) in surface.normals.iter_mut().zip(&p) {
            *n = if q[0] > 10.25 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 0.0, 1.0]
            };
        }
        let grid = TriGrid::new(&surface.positions, &surface.triangles);
        let normals = vec![[0.0f32, 0.0, 1.0]; skin.len()];
        let outer = boundary_loops(&skin_tris).remove(0);
        let middle = 6 * 31 + 5;
        let (cut, reach) = trim_bare(
            (&grid, &surface),
            &skin,
            &normals,
            &skin_tris,
            &outer,
            1.0,
            &[middle],
        );
        assert!(reach > TRIM_TRIGGER_SPACINGS, "reach {reach}");
        assert_eq!(cut.len(), skin.len());
        for (v, q) in skin.iter().enumerate() {
            // The corner (10, 0) is left in one triangle, a spike, and goes too.
            let corner = q[0] == 10.0 && q[1] == 0.0;
            assert_eq!(cut[v], q[0] >= 11.0 || corner, "vertex at {q:?}");
        }
        let kept: Vec<[u32; 3]> = skin_tris
            .iter()
            .filter(|t| t.iter().all(|v| !cut[*v as usize]))
            .copied()
            .collect();
        assert_eq!(boundary_loops(&kept).len(), 1);
        // A skin lying on the host everywhere is not cut.
        let (on, on_tris) = sheet(0, 10, rows, 0.0);
        let on_outer = boundary_loops(&on_tris).remove(0);
        let (cut, reach) = trim_bare(
            (&grid, &surface),
            &on,
            &normals,
            &on_tris,
            &on_outer,
            1.0,
            &[],
        );
        assert!(cut.is_empty() && reach < 1e-3);
    }

    /// FACE-02-25: on a strip whose row 0 is the border (snapped 3.5 spacings into the band)
    /// and rows 5-6 hold still, the membrane tapers the snap linearly over the rows, and the
    /// snap fitted to it no longer folds the band at rest where the plain snap does.
    #[test]
    fn the_membrane_tapers_a_large_border_snap_and_unfolds_the_band() {
        let (cols, rows) = (12u32, 9u32);
        let id = |c: u32, r: u32| r * cols + c;
        let positions: Vec<V3> = (0..rows)
            .flat_map(|r| (0..cols).map(move |c| [c as f32, r as f32, 0.0]))
            .collect();
        let mut triangles = Vec::new();
        for r in 0..rows - 1 {
            for c in 0..cols - 1 {
                triangles.push([id(c, r), id(c + 1, r), id(c + 1, r + 1)]);
                triangles.push([id(c, r), id(c + 1, r + 1), id(c, r + 1)]);
            }
        }
        let rings: Vec<u32> = (0..rows).flat_map(|r| (0..cols).map(move |_| r)).collect();
        let rim_loop: Vec<u32> = (0..cols).map(|c| id(c, 0)).collect();
        let snap = [0.0, 3.5, 0.0];
        let mut rim_pts: Vec<V3> = rim_loop.iter().map(|v| positions[*v as usize]).collect();
        let mut rim_tgt = vec![snap; rim_pts.len()];
        for r in [5, 6] {
            for c in 0..cols {
                rim_pts.push(positions[id(c, r) as usize]);
                rim_tgt.push([0.0; 3]);
            }
        }
        let grid = TriGrid::new(&positions, &triangles);
        let untangle = RestUntangle {
            proportioned: &positions,
            narrow_triangles: &triangles,
            rings: &rings,
            rim_loop: &rim_loop,
            rim_pts: &rim_pts,
            rim_tgt: &rim_tgt,
            spacing: 1.0,
            rim_rings: 5,
            grid: &grid,
            reach: 0.01,
            forward: [0.0, 0.0, 1.0],
        };
        let membrane = untangle.membrane(&rim_tgt);
        for r in 1..5u32 {
            let want = 3.5 * (1.0 - r as f32 / 5.0);
            let got = membrane[id(cols / 2, r) as usize][1];
            assert!((got - want).abs() < 0.05, "row {r}: {got} vs {want}");
        }
        let zero = Field::zero();
        let plain =
            Field::fit(&rim_pts, &rim_tgt, &vec![1e-3; rim_pts.len()], 1.5).unwrap_or_default();
        let plain_fold = rim_rest_fold(&plain, &zero, &positions, &rings, 6);
        assert!(plain_fold < 0.0, "plain {plain_fold}");
        let fine_of = |_: &Field| Field::zero();
        let best = untangle
            .candidates(&plain, &zero, &fine_of, &[])
            .iter()
            .map(|c| rim_rest_fold(&c.rim, &c.fine, &positions, &rings, 6))
            .fold(f32::MIN, f32::max);
        assert!(
            best > 0.0 && best > plain_fold + RIM_MIN_GAIN,
            "plain {plain_fold} best {best}"
        );
    }

    #[test]
    fn the_dead_zone_ignores_small_distances_and_shrinks_large_ones() {
        assert_eq!(dead_zone(0.005, 0.01), 0.0);
        assert!((dead_zone(0.03, 0.01) - 0.02).abs() < 1e-6);
        assert!((dead_zone(-0.03, 0.01) + 0.02).abs() < 1e-6);
    }

    /// FACE-02-21: the template's chin is its chin bump, a third of the way from the sulcus to
    /// the menton (`sf_face::landmarks::CHIN_FRACTION`), not the lower lip's underside. Reads
    /// the owner's read-only ICT-FaceKit clone; skips without it.
    #[test]
    fn the_template_chin_is_the_chin_bump_at_the_finder_s_fraction() {
        let dir = std::env::var_os("ICT_FACEKIT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(crate::host::ict_dir);
        if !dir.join("generic_neutral_mesh.obj").exists() {
            eprintln!("skip: no ICT-FaceKit at {}", dir.display());
            return;
        }
        let Ok(t) = Template::load(&dir, &[]) else {
            panic!("the template does not load");
        };
        let x = t.neutral();
        let Some(chin) = template_chin(x) else {
            panic!("no chin on the template");
        };
        let y = |v: u32| x[v as usize][1];
        let (lip, menton) = (y(LANDMARK_68[57]), y(LANDMARK_68[8]));
        let from_lip = (lip - y(chin)) / (lip - menton);
        // The lower lip's underside lies within the top fifth; the chin bump at about 0.5 of
        // the lip-to-menton span (0.32 of sulcus-to-menton).
        assert!((0.4..0.65).contains(&from_lip), "chin at {from_lip:.2}");
        // The sulcus: the deepest band above it; the chin's fraction from there.
        let sulcus = (0..NARROW_VERTICES as u32)
            .filter(|v| {
                let p = x[*v as usize];
                p[0].abs() < 0.3 && p[1] < lip && p[1] > y(chin)
            })
            .map(|v| (y(v), x[v as usize][2]))
            .fold((lip, f32::MAX), |m, p| if p.1 < m.1 { p } else { m });
        let fraction = (sulcus.0 - y(chin)) / (sulcus.0 - menton);
        assert!(
            (fraction - sf_face::landmarks::CHIN_FRACTION).abs() < 0.08,
            "fraction {fraction:.2}"
        );
    }
}

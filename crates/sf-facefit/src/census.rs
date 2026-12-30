// SPDX-License-Identifier: GPL-3.0-or-later
//! The modelled-head census (lane facefit65, ours): for every shipped head asset, how far its
//! modelled eye centres and mouth centre sit from the paint on the shipped face, and how far its
//! face skin stands off that face before and after FACE-02-45's rest fit.
//!
//! The painted features are taken in texture space first (the brief allows it): the rig's own UV
//! of the landmark (the eye centre, the lip line's centre; FACE-01's finder read them from the
//! paint) is projected onto the shipped surface - the surface point whose texture coordinate is
//! that UV, on the triangle nearest the landmark's 3D position where a mirrored UV occurs twice.
//! Without a UV, the fitter's own painted-eye search ([`crate::features::refine_eye`], FACE-02-02
//! step 1: a window of bright sclera beside a dark iris, searched from FACE-01's guess) is used,
//! then the landmark itself. The eye search is independent of any override, so a head whose rig
//! guess sits on the brow still measures against the paint.
//!
//! The modelled eye is the centroid of its eyeball vertices, the modelled mouth the centroid of
//! the face skin's rim round the mouth (the lip line - the mouth's inside is a pocket behind it).
//! The offsets are measured in the face's plane (the frame's side and up axes): an eyeball's
//! centre lies behind the paint by its radius and the mouth's inside behind the lips, so only the
//! sideways and vertical placement says whether they sit on the paint. The depth behind is
//! reported too.
//!
//! The rest fit is FACE-02-45's rule (`crates/sf-render/src/face_head.rs`, `rest_offsets`): a
//! face-skin part whose median distance to the shipped face is at most [`ON_FACE_MEDIAN`] takes
//! that face's shape, wholly from [`RIM_SNAP`] off the openings' rims and not at all within
//! [`RIM_KEEP`]; the constants are mirrored here because this crate sits below the renderer.
//! The residual is each vertex's distance times one minus that smoothstep, i.e. what the rest
//! fit leaves of it.

use crate::eyepaint::{self, MIN_IRIS, MIN_WHITES};
use crate::features;
use crate::host::Host;
use crate::surface::{Surface, TriGrid};
use sf_face::head_asset::{HeadAsset, PartKind};
use sf_face::v3::{self, V3};

/// A modelled eye or mouth further than this from its paint is misplaced (metres; the brief's
/// tolerance, ours: 3 mm on a head about 160 mm wide).
pub const TOLERANCE: f32 = 0.003;

// FACE-02-45's rest-fit constants (`crates/sf-render/src/face_head.rs`), mirrored: this crate is
// below the renderer and cannot call it.
const ON_FACE_MEDIAN: f32 = 0.005;
const RIM_NEAR: f32 = 0.004;
const RIM_KEEP: f32 = 0.004;
const RIM_SNAP: f32 = 0.016;

/// One head's census row.
#[derive(Clone, Debug, Default)]
pub struct HeadMeasure {
    /// The painted eye each modelled eye is measured from (index 0 the rig's `eye_left`, 1 its
    /// `eye_right`), and the modelled eye opening's centre (the face skin's rim round it).
    pub painted_eye: [Option<V3>; 2],
    pub modelled_eye: [Option<V3>; 2],
    /// The same paint seen the other ways: the fitter's own find from the rig guess, and the
    /// rig's landmark position.
    pub found_eye: [Option<V3>; 2],
    pub landmark_eye: [V3; 2],
    /// The iris centre the paint search found round each eye (the bake's classifier), and the
    /// white samples it counted at the landmark's and the find's centre.
    pub paint_eye: [Option<V3>; 2],
    /// The two painted eyes' colours as the insert reads them, both as a pair (irispaint71).
    pub eye_paint: Option<[eyepaint::EyePaint; 2]>,
    pub paint_whites: [[usize; 2]; 2],
    pub paint_between: [[bool; 2]; 2],
    /// The modelled eyeball's centre (behind the opening).
    pub eyeball: [Option<V3>; 2],
    /// How each painted eye was found: `uv`, `find` or `landmark`.
    pub eye_source: [&'static str; 2],
    /// The painted-eye find's confidence where it was run.
    pub eye_confidence: [f32; 2],
    /// In-plane offset of each modelled eye from its painted eye (metres): from the reference
    /// [`HeadMeasure::painted_eye`], and from the two other readings of the paint (the rig's
    /// landmark UV and the fitter's find).
    pub eye: [Option<f32>; 2],
    pub eye_landmark: [Option<f32>; 2],
    pub eye_find: [Option<f32>; 2],
    /// How far each modelled eye's centre lies behind the painted eye along the face's forward
    /// axis (metres, positive is behind).
    pub eye_depth: [Option<f32>; 2],
    /// The painted lip line's centre and the modelled lip rim's centre.
    pub painted_mouth: Option<V3>,
    pub modelled_mouth: Option<V3>,
    /// In-plane offset of the modelled mouth from the painted lip line.
    pub mouth: Option<f32>,
    /// How far the modelled mouth's centre lies behind the painted lip line (positive behind).
    pub mouth_depth: Option<f32>,
    /// Distance of the face skin to the shipped face before the rest fit: median and largest.
    pub skin_median: f32,
    pub skin_max: f32,
    /// What the rest fit leaves of it: median and largest.
    pub rest_median: f32,
    pub rest_max: f32,
}

impl HeadMeasure {
    /// The worst eye offset.
    pub fn worst_eye(&self) -> Option<f32> {
        self.eye
            .iter()
            .flatten()
            .copied()
            .fold(None, |a: Option<f32>, b| Some(a.map_or(b, |a| a.max(b))))
    }

    /// The eyes are over the tolerance.
    pub fn eyes_flagged(&self) -> bool {
        self.worst_eye().is_some_and(|d| d > TOLERANCE)
    }

    /// The mouth is over the tolerance.
    pub fn mouth_flagged(&self) -> bool {
        self.mouth.is_some_and(|d| d > TOLERANCE)
    }

    /// The verdict word for the CSV.
    pub fn verdict(&self) -> &'static str {
        match (self.eyes_flagged(), self.mouth_flagged()) {
            (true, true) => "EYES+MOUTH",
            (true, false) => "EYES",
            (false, true) => "MOUTH",
            (false, false) => "ok",
        }
    }
}

/// The face's forward, up and side axes: up made square to forward, side across it.
fn face_axes(host: &Host) -> (V3, V3, V3) {
    let forward = v3::normalize(host.rig.frame.forward);
    let up = v3::normalize(v3::sub(
        host.rig.frame.up,
        v3::scale(forward, v3::dot(host.rig.frame.up, forward)),
    ));
    let side = v3::cross(up, forward);
    (forward, up, side)
}

/// The in-plane part of `d` (sideways and up).
fn in_plane(d: V3, side: V3, up: V3) -> f32 {
    (v3::dot(d, side).powi(2) + v3::dot(d, up).powi(2)).sqrt()
}

fn mean(points: &[V3]) -> Option<V3> {
    if points.is_empty() {
        return None;
    }
    let sum = points
        .iter()
        .fold([0.0f32; 3], |a, p| [a[0] + p[0], a[1] + p[1], a[2] + p[2]]);
    Some(sum.map(|s| s / points.len() as f32))
}

fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

fn max_of(v: &[f32]) -> f32 {
    v.iter().copied().fold(0.0f32, f32::max)
}

/// The surface point at texture coordinate `uv`, on the triangle nearest `near` when the UV
/// occurs more than once (a mirrored eye shares its paint): `(point, distance to near)`.
fn at_uv(surface: &Surface, uv: [f32; 2], near: V3) -> Option<(V3, f32)> {
    let mut best: Option<(V3, f32)> = None;
    for (t, tri) in surface.triangles.iter().enumerate() {
        let corner = |k: usize| {
            let p = surface.positions.get(tri.get(k).copied()? as usize)?;
            let u = surface.corner_uv.get(t * 3 + k)?;
            Some((*p, *u))
        };
        let (Some(a), Some(b), Some(c)) = (corner(0), corner(1), corner(2)) else {
            continue;
        };
        let (ab, ac) = (
            [b.1[0] - a.1[0], b.1[1] - a.1[1]],
            [c.1[0] - a.1[0], c.1[1] - a.1[1]],
        );
        let den = ab[0] * ac[1] - ab[1] * ac[0];
        if den.abs() < 1e-12 {
            continue;
        }
        let w = [uv[0] - a.1[0], uv[1] - a.1[1]];
        let (bw, cw) = (
            (w[0] * ac[1] - w[1] * ac[0]) / den,
            (ab[0] * w[1] - ab[1] * w[0]) / den,
        );
        if bw < -0.05 || cw < -0.05 || bw + cw > 1.05 {
            continue;
        }
        let q = [
            a.0[0] + (b.0[0] - a.0[0]) * bw + (c.0[0] - a.0[0]) * cw,
            a.0[1] + (b.0[1] - a.0[1]) * bw + (c.0[1] - a.0[1]) * cw,
            a.0[2] + (b.0[2] - a.0[2]) * bw + (c.0[2] - a.0[2]) * cw,
        ];
        let dist = v3::len(v3::sub(q, near));
        if best.is_none_or(|b| dist < b.1) {
            best = Some((q, dist));
        }
    }
    best
}

/// The painted eye read round `centre` by the bake's own classifier ([`eyepaint`]): the iris
/// disc it finds (a point in bind space) and its white samples.
struct PaintRead {
    iris: V3,
    whites: usize,
    iris_samples: usize,
    between: bool,
    /// The full read, for the eye colour (irispaint71).
    paint: eyepaint::EyePaint,
    /// The skin beside the eye the read was made against.
    skin: [f32; 3],
}

/// [`eyepaint`]'s read of the shipped face round `centre`: a grid of paint samples at `radius`
/// (eye radii), each the texture where a ray from the face hits the surface.
fn paint_read(
    host: &Host,
    grid: &TriGrid,
    axes: (V3, V3, V3),
    centre: V3,
    radius: f32,
) -> Option<PaintRead> {
    let (forward, up, side) = axes;
    let texture = host.texture.as_ref()?;
    let paint_at = |p: V3| -> Option<[f32; 3]> {
        let h = grid.ray(p, forward, 0.25 * host.rig.head_width)?;
        let uv = host.fit.uv_at(h.triangle, h.bary);
        Some(texture.sample_bilinear(uv[0], uv[1]))
    };
    let samples = eyepaint::EyeSamples::sample(|x, y| {
        paint_at(v3::add(
            centre,
            v3::add(v3::scale(side, x * radius), v3::scale(up, y * radius)),
        ))
    });
    let skin = [0.6, 0.45, 0.36];
    let read = eyepaint::read(samples, skin, [0.30, 0.22, 0.15]);
    let iris = v3::add(
        centre,
        v3::add(
            v3::scale(side, read.pupil[0] * radius),
            v3::scale(up, read.pupil[1] * radius),
        ),
    );
    Some(PaintRead {
        iris,
        whites: read.whites,
        iris_samples: read.iris_count,
        between: read.between,
        paint: read,
        skin,
    })
}

/// The painted eye's radius in metres: the rig's overlay radius (UV) measured on the surface
/// near `centre`, else a share of the head width.
fn painted_eye_radius(host: &Host, surface: &Surface, centre: V3) -> f32 {
    let fallback = 0.07 * host.rig.head_width.max(1e-3);
    let Some(o) = host.rig.overlays.as_ref() else {
        return fallback;
    };
    let near = |uv: [f32; 3]| {
        at_uv(surface, [uv[0], uv[1]], centre)
            .map_or(f32::INFINITY, |(p, _)| v3::len(v3::sub(p, centre)))
    };
    let overlay = if near(o.eye_left_uv) <= near(o.eye_right_uv) {
        o.eye_left_uv
    } else {
        o.eye_right_uv
    };
    let base = at_uv(surface, [overlay[0], overlay[1]], centre).map(|(p, _)| p);
    let Some(base) = base else {
        return fallback;
    };
    let edge = [
        [overlay[0] + overlay[2], overlay[1]],
        [overlay[0], overlay[1] + overlay[2]],
    ]
    .into_iter()
    .filter_map(|uv| at_uv(surface, uv, base).map(|(p, _)| v3::len(v3::sub(p, base))))
    .fold(0.0f32, f32::max);
    if edge > 0.0 {
        edge
    } else {
        fallback
    }
}

/// The vertices on a border of the triangle list `indices`: those of an edge only one triangle
/// uses (FACE-02-45's `border_vertices`).
fn border_vertices(indices: &[u32]) -> Vec<u32> {
    let mut edges = std::collections::BTreeMap::<(u32, u32), u32>::new();
    for t in indices.as_chunks::<3>().0 {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
        }
    }
    let mut out: Vec<u32> = edges
        .into_iter()
        .filter(|(_, n)| *n == 1)
        .flat_map(|((a, b), _)| [a, b])
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Measure one head asset against its shipped host.
pub fn measure(host: &Host, asset: &HeadAsset) -> HeadMeasure {
    let mut m = HeadMeasure::default();
    let (forward, up, side) = face_axes(host);
    let l = &host.rig.landmarks;
    // The surface the paint is read from is the fit's: on an HD host it is denser than the drawn
    // one (FACE-02-40), so a triangle found on one names another place on the other (lane face166).
    let grid = TriGrid::new(&host.fit.positions, &host.fit.triangles);

    // The painted eyes, four ways: the rig's UV projected onto the surface, the fitter's own
    // find from the rig's guess, the iris centre the bake's classifier finds round each of them
    // (the reference when it finds an eye there), and the guess itself.
    let mid = mean(&[l.eye_left.pos, l.eye_right.pos]).unwrap_or(l.eye_left.pos);
    let radius = painted_eye_radius(host, &host.smooth, mid);
    let mut picked: [Option<(eyepaint::EyePaint, [f32; 3])>; 2] = [None, None];
    // FACE-02-53: the pair, where the paint shows one; each eye takes the nearer member.
    let pair = features::find_pair(host, &grid);
    for (k, landmark) in [l.eye_left, l.eye_right].into_iter().enumerate() {
        let guess = landmark.pos;
        if let Some(slot) = m.landmark_eye.get_mut(k) {
            *slot = guess;
        }
        let from_uv = landmark
            .uv
            .and_then(|uv| at_uv(&host.smooth, uv, guess).map(|(p, _)| p));
        let paired = pair.and_then(|p| {
            let near = |e: &V3| v3::len(v3::sub(*e, guess));
            p.eyes
                .into_iter()
                .min_by(|a, b| near(a).total_cmp(&near(b)))
        });
        let find = match paired {
            Some(position) => Some(features::Eye {
                position,
                shift: v3::len(v3::sub(position, guess)) / host.rig.head_width.max(1e-6),
                confidence: f32::INFINITY,
                paired: true,
            }),
            None => features::refine_eye(host, &grid, guess),
        };
        if let Some(slot) = m.found_eye.get_mut(k) {
            *slot = find.map(|e| e.position);
        }
        // The paint round each candidate: the one with more white samples is the eye.
        let candidates = [
            paired.or(from_uv).unwrap_or(guess),
            find.map_or(guess, |e| e.position),
        ];
        let reads: Vec<Option<PaintRead>> = candidates
            .iter()
            .map(|c| paint_read(host, &grid, (forward, up, side), *c, radius))
            .collect();
        if let Some(slot) = m.paint_whites.get_mut(k) {
            *slot = [0, 1].map(|i| {
                reads
                    .get(i)
                    .and_then(|r| r.as_ref())
                    .map_or(0, |r| r.whites)
            });
        }
        if let Some(slot) = m.paint_between.get_mut(k) {
            *slot = [0, 1].map(|i| {
                reads
                    .get(i)
                    .and_then(|r| r.as_ref())
                    .is_some_and(|r| r.between)
            });
        }
        // The paint read round both candidates, kept for the table: the disc between whites is
        // the iris when the classifier finds one there.
        let best = reads
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.as_ref().map(|r| (i, r)))
            .max_by(|a, b| {
                a.1.between
                    .cmp(&b.1.between)
                    .then(a.1.whites.cmp(&b.1.whites))
                    .then(a.0.cmp(&b.0))
            });
        if let Some((_, r)) =
            best.filter(|(_, r)| r.between && r.whites >= MIN_WHITES && r.iris_samples >= MIN_IRIS)
        {
            if let Some(slot) = m.paint_eye.get_mut(k) {
                *slot = Some(r.iris);
            }
        }
        if let Some((_, r)) = best {
            picked[k] = Some((r.paint.clone(), r.skin));
        }
        if let Some(slot) = m.eye_confidence.get_mut(k) {
            *slot = find.map_or(0.0, |e| e.confidence);
        }
    }
    // Both eyes as a pair, read exactly as the insert reads them (FACE-02-34): the colour
    // the eyeballs are drawn in (irispaint71).
    if let [Some((a, skin_a)), Some((b, skin_b))] = picked {
        m.eye_paint = Some(eyepaint::read_pair(
            [a.samples.clone(), b.samples.clone()],
            [skin_a, skin_b],
            [a.legacy, b.legacy],
        ));
    }

    // The modelled eyeball centres and the face skin's rims round the eyes and the mouth,
    // split on the face's side axis about the eyes' middle.
    let side_of = |p: V3| usize::from(v3::dot(v3::sub(p, mid), side) >= 0.0);
    let mut ball: [Vec<V3>; 2] = [Vec::new(), Vec::new()];
    for p in asset
        .primitives
        .iter()
        .filter(|p| p.part == PartKind::Eye)
        .flat_map(|p| p.positions.iter().copied())
    {
        if let Some(points) = ball.get_mut(side_of(p)) {
            points.push(p);
        }
    }
    for (k, points) in ball.iter().enumerate() {
        if let Some(slot) = m.eyeball.get_mut(k) {
            *slot = mean(points);
        }
    }
    let face_skin = asset
        .primitives
        .iter()
        .filter(|p| p.part == PartKind::Skin)
        .max_by_key(|p| p.positions.len());
    let mut eye_rim: [Vec<V3>; 2] = [Vec::new(), Vec::new()];
    let mut mouth_rim: Vec<V3> = Vec::new();
    if let Some(skin) = face_skin {
        let of = |kinds: [PartKind; 2]| -> Vec<V3> {
            asset
                .primitives
                .iter()
                .filter(|p| kinds.contains(&p.part))
                .flat_map(|p| p.positions.iter().copied())
                .collect()
        };
        let eye_parts = of([PartKind::Eye, PartKind::Cornea]);
        let mouth_parts = of([PartKind::Mouth, PartKind::Teeth]);
        for v in border_vertices(&skin.indices) {
            let Some(p) = skin.positions.get(v as usize).copied() else {
                continue;
            };
            if eye_parts
                .iter()
                .any(|f| v3::len(v3::sub(*f, p)) <= RIM_NEAR)
            {
                if let Some(rim) = eye_rim.get_mut(side_of(p)) {
                    rim.push(p);
                }
            } else if mouth_parts
                .iter()
                .any(|f| v3::len(v3::sub(*f, p)) <= RIM_NEAR)
            {
                mouth_rim.push(p);
            }
        }
    }
    // The eye opening's centre (its rim, else the eyeball) against its painted eye: the offset
    // from both readings of the paint, and the nearer one as the head's (a head is off the
    // paint only when both say so; at a tie, the find).
    for k in 0..2 {
        let uv = m.landmark_eye.get(k).copied().unwrap_or(mid);
        // The eyeball fallback is the one on the landmark's side too: `eyeball` is indexed by
        // side, not by landmark (the two used to be paired by index, which measured each
        // painted eye against the other eye's ball - raith read 80.9 mm instead of 2).
        let modelled = eye_rim
            .get(side_of(uv))
            .and_then(|rim| mean(rim))
            .or_else(|| m.eyeball.get(side_of(uv)).copied().flatten());
        let Some(c) = modelled else {
            continue;
        };
        if let Some(slot) = m.modelled_eye.get_mut(k) {
            *slot = Some(c);
        }
        let off = |paint: V3| in_plane(v3::sub(c, paint), side, up);
        if let Some(slot) = m.eye_landmark.get_mut(k) {
            *slot = Some(off(uv));
        }
        let find = m.found_eye.get(k).copied().flatten();
        if let Some(slot) = m.eye_find.get_mut(k) {
            *slot = find.map(off);
        }
        let (paint, source, offset) = match find {
            // FACE-02-53: a pair is the painted eyes, not one reading among others.
            Some(f) if pair.is_some() || off(f) <= off(uv) => (f, "find", off(f)),
            _ => (uv, "uv", off(uv)),
        };
        if let Some(slot) = m.painted_eye.get_mut(k) {
            *slot = Some(paint);
        }
        if let Some(slot) = m.eye_source.get_mut(k) {
            *slot = source;
        }
        if let Some(slot) = m.eye.get_mut(k) {
            *slot = Some(offset);
        }
        if let Some(slot) = m.eye_depth.get_mut(k) {
            *slot = Some(v3::dot(v3::sub(c, paint), forward));
        }
    }
    // The modelled lip line: the face skin's rim round the mouth, else the mouth's inside.
    m.modelled_mouth = mean(&mouth_rim).or_else(|| {
        mean(
            &asset
                .primitives
                .iter()
                .filter(|p| p.part == PartKind::Mouth)
                .flat_map(|p| p.positions.iter().copied())
                .collect::<Vec<_>>(),
        )
    });
    // The painted lip line: where an override places the mouth, where the paint's own line or its
    // row of bared teeth lies off the rig's mouth (FACE-02-55, -38), else the overlay's UV, else
    // the landmark's, else the landmark. The rig's readings know a straight line by its guess only.
    let read = if host.overrides.landmarks.contains_key("mouth_centre") {
        Some(l.mouth_centre.pos)
    } else {
        crate::lipline::placed(host)
            .map(|(h, _)| h)
            .or_else(|| crate::orc::bare_painted_mouth(host))
            .map(|h| h.rig.landmarks.mouth_centre.pos)
    };
    let mouth_uv = host
        .rig
        .overlays
        .as_ref()
        .map(|o| o.mouth_uv_centre)
        .or(l.mouth_centre.uv);
    m.painted_mouth = read
        .or_else(|| {
            mouth_uv.and_then(|uv| at_uv(&host.smooth, uv, l.mouth_centre.pos).map(|(p, _)| p))
        })
        .or(Some(l.mouth_centre.pos));
    if let (Some(c), Some(paint)) = (m.modelled_mouth, m.painted_mouth) {
        let d = v3::sub(c, paint);
        m.mouth = Some(in_plane(d, side, up));
        m.mouth_depth = Some(v3::dot(d, forward));
    }

    // The face skin against the shipped face, and what the rest fit leaves.
    let Some(skin) = face_skin else {
        return m;
    };
    let distances: Vec<f32> = skin
        .positions
        .iter()
        .map(|p| grid.nearest(*p, 1.0).map_or(f32::INFINITY, |h| h.distance))
        .collect();
    let finite: Vec<f32> = distances
        .iter()
        .copied()
        .filter(|d| d.is_finite())
        .collect();
    m.skin_median = median(finite.clone());
    m.skin_max = max_of(&finite);
    if m.skin_median > ON_FACE_MEDIAN {
        // Not on the face: the rest fit leaves this part as it is.
        m.rest_median = m.skin_median;
        m.rest_max = m.skin_max;
        return m;
    }
    // The rims: the face skin's border vertices within RIM_NEAR of another part's vertices.
    let features: Vec<V3> = asset
        .primitives
        .iter()
        .filter(|p| !std::ptr::eq(*p, skin))
        .flat_map(|p| p.positions.iter().copied())
        .collect();
    let rims: Vec<V3> = border_vertices(&skin.indices)
        .into_iter()
        .filter_map(|v| skin.positions.get(v as usize).copied())
        .filter(|p| {
            features
                .iter()
                .any(|f| v3::len(v3::sub(*f, *p)) <= RIM_NEAR)
        })
        .collect();
    let residual: Vec<f32> = skin
        .positions
        .iter()
        .zip(&distances)
        .map(|(p, d)| {
            let to_rim = rims
                .iter()
                .map(|r| v3::len(v3::sub(*r, *p)))
                .fold(f32::INFINITY, f32::min);
            let t = ((to_rim - RIM_KEEP) / (RIM_SNAP - RIM_KEEP)).clamp(0.0, 1.0);
            let keep = t * t * (3.0 - 2.0 * t);
            d * (1.0 - keep)
        })
        .filter(|d| d.is_finite())
        .collect();
    m.rest_median = median(residual.clone());
    m.rest_max = max_of(&residual);
    m
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The orc and troll variant of the face insert (FACE-02-27, stage S5). All of it is ours.
//!
//! The ICT template is a human face. An orc head differs in ways the template's landmarks and
//! identity modes cannot reach: the mouth is a painted band of fangs far below a broad flat
//! nose (FACE-01's mouth finder lands on the nostrils or under the teeth), the lower jaw
//! protrudes, and tusks stand up from the jaw as separate pieces of geometry. This module
//! measures those things on the host - nothing here is modelled by hand:
//!
//! - [`is_orcish`]: which meshes take the variant (the race in the mesh stem).
//! - [`FangBand`]: the painted fang band, placed by the mesh's measured mouth landmarks; the
//!   teeth carry it ([`paint_teeth`]) and the lips part over it ([`part_lips`]).
//! - [`tusks`]: the tusk pieces - small connected pieces of the face region standing off the
//!   skin beside the mouth.

use crate::host::Host;
use crate::ict::{Part, Template, LANDMARK_68};
use crate::insert::{Insert, Wrap};
use crate::surface::TriGrid;
use crate::v3::{self, V3};

/// Does the mesh `stem` take the orc variant? The race is the stem's first word after
/// `figure_` (`figure_orc_worker_cold2`, `figure_troll_*`), as the coverage rule names it
/// (`sf_face::coverage`, FACE-01-13); NPCs dressed as orcs carry `orc` after `npc`.
pub fn is_orcish(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    let mut words = lower.split('_');
    if words.next() != Some("figure") {
        return false;
    }
    match words.next() {
        Some("orc" | "troll") => true,
        Some("npc") => matches!(words.next(), Some("orc" | "troll")),
        _ => false,
    }
}

/// The face's frame from the rig: unit `side` (the picture's right), `up`, `forward`, and the
/// head width.
#[derive(Clone, Copy, Debug)]
pub struct Axes {
    pub side: V3,
    pub up: V3,
    pub forward: V3,
    pub hw: f32,
}

impl Axes {
    pub fn of(host: &Host) -> Axes {
        let f = &host.rig.frame;
        let forward = v3::normalize(f.forward);
        let up = v3::normalize(f.up);
        let side = v3::normalize(v3::cross(up, forward));
        Axes {
            side,
            up,
            forward,
            hw: host.rig.head_width.max(1e-6),
        }
    }

    /// `p - origin` in (side, up, forward), head widths.
    pub fn local(&self, origin: V3, p: V3) -> V3 {
        let d = v3::sub(p, origin);
        [
            v3::dot(d, self.side) / self.hw,
            v3::dot(d, self.up) / self.hw,
            v3::dot(d, self.forward) / self.hw,
        ]
    }

    /// The point `origin + (s, u, f) * hw`.
    pub fn at(&self, origin: V3, s: f32, u: f32, f: f32) -> V3 {
        let p = v3::add(origin, v3::scale(self.side, s * self.hw));
        let p = v3::add(p, v3::scale(self.up, u * self.hw));
        v3::add(p, v3::scale(self.forward, f * self.hw))
    }
}

/// One sample of the host seen from the front: the first surface along `-forward`.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub point: V3,
    /// Depth over the nose tip's plane, head widths (positive = in front).
    pub depth: f32,
    pub rgb: [f32; 3],
}

/// Luminance of an sRGB-coded colour (the texture's numbers; only compared with each other).
pub fn luminance(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// The host seen from the front at `(s, u)` head widths from the nose tip.
pub fn sample_front(host: &Host, grid: &TriGrid, axes: &Axes, s: f32, u: f32) -> Option<Sample> {
    let nose = host.rig.landmarks.nose_tip.pos;
    let from = axes.at(nose, s, u, 0.6);
    let hit = grid.ray_ahead(from, v3::scale(axes.forward, -1.0), 1.6 * axes.hw)?;
    let uv = host.smooth.uv_at(hit.triangle, hit.bary);
    let rgb = host.texture.as_ref()?.sample_bilinear(uv[0], uv[1]);
    Some(Sample {
        point: hit.point,
        depth: axes.local(nose, hit.point)[2],
        rgb,
    })
}

/// A face's proportions in its own landmark frame, every length over the eye span (the
/// distance of the two eye centres): what the variant template is warped to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Proportions {
    /// Mouth corner to mouth corner.
    pub mouth_width: f32,
    /// Eye midpoint down to the nose tip.
    pub nose_drop: f32,
    /// Nose tip down to the lip line.
    pub lip_drop: f32,
    /// Lip line down to the lower lip's edge.
    pub lower_lip: f32,
    /// How far the lower lip stands in front of the upper lip (an underbite is positive).
    pub lip_step: f32,
    /// How far the nose tip stands in front of the lip line.
    pub nose_out: f32,
}

/// The landmark frame of a face from its eye centres, nose tip and lip line: `side` along the
/// eyes (toward `eye_plus`), `up` from the lip line to the eyes, `forward` out of the face.
fn landmark_frame(eye_plus: V3, eye_minus: V3, nose: V3, lip: V3) -> (V3, V3, V3) {
    let side = v3::normalize(v3::sub(eye_plus, eye_minus));
    let mid = v3::scale(v3::add(eye_plus, eye_minus), 0.5);
    let raw_up = v3::sub(mid, lip);
    let up = v3::normalize(v3::sub(raw_up, v3::scale(side, v3::dot(raw_up, side))));
    let mut forward = v3::cross(side, up);
    if v3::dot(v3::sub(nose, mid), forward) < 0.0 {
        forward = v3::scale(forward, -1.0);
    }
    (side, up, forward)
}

/// The landmark positions [`Proportions`] are measured on.
#[derive(Clone, Copy, Debug)]
pub struct FacePoints {
    pub eye_plus: V3,
    pub eye_minus: V3,
    pub nose: V3,
    pub lip: V3,
    pub upper_lip: V3,
    pub lower_lip: V3,
    pub corner_plus: V3,
    pub corner_minus: V3,
}

impl FacePoints {
    /// The host's rig landmarks (with its overrides applied).
    pub fn of_host(host: &Host) -> FacePoints {
        let l = &host.rig.landmarks;
        FacePoints {
            eye_plus: l.eye_left.pos,
            eye_minus: l.eye_right.pos,
            nose: l.nose_tip.pos,
            lip: l.mouth_centre.pos,
            upper_lip: l.upper_lip.pos,
            lower_lip: l.lower_lip.pos,
            corner_plus: l.mouth_left.pos,
            corner_minus: l.mouth_right.pos,
        }
        .sided()
    }

    /// The targets the fit pairs with the template (`crate::fit::landmarks`): the rig's points
    /// with the eyes refined on the paint.
    pub fn of_fit_targets(template: &Template, host: &Host) -> FacePoints {
        let rotation = crate::fit::frame_rotation(host);
        let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
        let lms = crate::fit::landmarks(template, host, &rotation, &grid, &mut Vec::new());
        let mut out = FacePoints::of_host(host);
        for l in &lms {
            match l.name {
                "eye_plus" => out.eye_plus = l.target,
                "eye_minus" => out.eye_minus = l.target,
                _ => {}
            }
        }
        out.sided()
    }

    /// The template's: the Multi-PIE landmarks as [`crate::fit::landmarks`] pairs them with the
    /// rig (eyes 36..47, nose 30, lip line 62/66, lips 51/57, corners 48/54).
    pub fn of_template(x: &[V3]) -> FacePoints {
        let lm = |i: usize| x[LANDMARK_68[i] as usize];
        let mean = |r: std::ops::Range<usize>| {
            let n = r.len() as f32;
            v3::scale(r.map(lm).fold([0.0; 3], v3::add), 1.0 / n)
        };
        FacePoints {
            eye_plus: mean(42..48),
            eye_minus: mean(36..42),
            nose: lm(30),
            lip: v3::scale(v3::add(lm(62), lm(66)), 0.5),
            upper_lip: v3::scale(v3::add(lm(62), lm(51)), 0.5),
            lower_lip: v3::scale(v3::add(lm(66), lm(57)), 0.5),
            corner_plus: lm(54),
            corner_minus: lm(48),
        }
        .sided()
    }

    /// The same points with `corner_plus` on `eye_plus`'s side.
    fn sided(self) -> FacePoints {
        let side = v3::sub(self.eye_plus, self.eye_minus);
        if v3::dot(v3::sub(self.corner_plus, self.corner_minus), side) >= 0.0 {
            self
        } else {
            FacePoints {
                corner_plus: self.corner_minus,
                corner_minus: self.corner_plus,
                ..self
            }
        }
    }

    /// The frame and the eye span.
    pub fn frame(&self) -> ((V3, V3, V3), f32) {
        (
            landmark_frame(self.eye_plus, self.eye_minus, self.nose, self.lip),
            v3::len(v3::sub(self.eye_plus, self.eye_minus)).max(1e-9),
        )
    }

    pub fn proportions(&self) -> Proportions {
        let ((side, up, forward), span) = self.frame();
        let mid = v3::scale(v3::add(self.eye_plus, self.eye_minus), 0.5);
        let along = |a: V3, b: V3, axis: V3| v3::dot(v3::sub(a, b), axis) / span;
        Proportions {
            mouth_width: along(self.corner_plus, self.corner_minus, side),
            nose_drop: along(mid, self.nose, up),
            lip_drop: along(self.nose, self.lip, up),
            lower_lip: along(self.lip, self.lower_lip, up),
            lip_step: along(self.lower_lip, self.upper_lip, forward),
            nose_out: along(self.nose, self.lip, forward),
        }
    }
}

/// The orc proportions the variant is warped to: per measure the median over the three
/// speaking orc faces (`worker_advanced_cold2`, `worker_cold2`, `totem_warm`, with their
/// measured mouth landmarks; `examples/orc.rs`, FACE-02-27). The firemaster wears a skull mask
/// and is not measured. The ICT template measures 0.78 / 0.62 / 0.47 / 0.08 / -0.07 / 0.43;
/// four human hero heads 0.56-0.77 / 0.51-0.85 / 0.33-0.60 / 0.04-0.06 / -0.27..-0.03 / 0.20-0.47.
pub const ORC: Proportions = Proportions {
    mouth_width: 1.075,
    nose_drop: 0.677,
    lip_drop: 0.835,
    lower_lip: 0.284,
    lip_step: 0.014,
    nose_out: 0.403,
};

/// Kernel width of the warp, template centimetres (ours: about a lip's height; the mouth's
/// landmarks are 0.5-1.5 cm apart).
pub const WARP_SIGMA_CM: f32 = 1.6;

/// Landmark groups of the Multi-PIE 68 (indices into [`LANDMARK_68`]).
const MOUTH: std::ops::Range<usize> = 48..68;
const LOWER_OUTER: [usize; 5] = [55, 56, 57, 58, 59];

/// The displacement of each of the 68 landmarks that takes the template's proportions to
/// `to`, in template units. Brows, the nose's bridge and the eyes stay; the nose base drops
/// with the nose; the mouth drops to the lip line and widens about its centre; the lower lip
/// (outer contour) drops to its height and steps forward, taking the chin and the jaw's front
/// with it (the jaw's sides half, its back not at all).
pub fn landmark_moves(x: &[V3], to: &Proportions) -> Vec<(u32, V3)> {
    landmark_moves_with(x, to, true)
}

/// [`landmark_moves`], with the mouth's widening (`widen`) or without it: the mouth's inside
/// (socket, gums, tongue, teeth) keeps the template's width - an orc's wide lip line sits on a
/// jaw whose sides fall back steeply, and a socket widened with the lips stood out through the
/// cheeks behind the mouth corners (FACE-02-27).
pub fn landmark_moves_with(x: &[V3], to: &Proportions, widen_mouth: bool) -> Vec<(u32, V3)> {
    let t = FacePoints::of_template(x);
    let from = t.proportions();
    let ((side, up, forward), span) = t.frame();
    let lm = |i: usize| x[LANDMARK_68[i] as usize];
    let nose_down = (to.nose_drop - from.nose_drop) * span;
    let mouth_down = nose_down + (to.lip_drop - from.lip_drop) * span;
    // The lower-lip landmark is the mean of the line (66) and the outer contour (57), so the
    // outer contour moves twice the change of either measure.
    let lip_extra = 2.0 * (to.lower_lip - from.lower_lip) * span;
    let step = 2.0 * (to.lip_step - from.lip_step) * span;
    let nose_back = (from.nose_out - to.nose_out) * span;
    let widen = if widen_mouth {
        to.mouth_width / from.mouth_width.max(1e-6)
    } else {
        1.0
    };
    let move_by = |ds: f32, du: f32, df: f32| {
        v3::add(
            v3::add(v3::scale(side, ds), v3::scale(up, du)),
            v3::scale(forward, df),
        )
    };
    let mut out = Vec::with_capacity(68);
    for i in 0..68usize {
        let p = lm(i);
        let d = if MOUTH.contains(&i) {
            let lateral = v3::dot(v3::sub(p, t.lip), side) * (widen - 1.0);
            if LOWER_OUTER.contains(&i) {
                move_by(lateral, -(mouth_down + lip_extra), step)
            } else {
                move_by(lateral, -mouth_down, 0.0)
            }
        } else if (6..=10).contains(&i) {
            move_by(0.0, -(mouth_down + lip_extra), step)
        } else if (3..=5).contains(&i) || (11..=13).contains(&i) {
            move_by(0.0, -0.5 * (mouth_down + lip_extra), 0.5 * step)
        } else if i == 30 {
            move_by(0.0, -nose_down, -nose_back)
        } else if (31..=35).contains(&i) {
            move_by(0.0, -nose_down, 0.0)
        } else {
            [0.0; 3]
        };
        out.push((LANDMARK_68[i], d));
    }
    out
}

/// A smooth displacement field through given point moves: Gaussian radial basis functions
/// (one per point, width `sigma`) whose weights reproduce the moves exactly.
#[derive(Clone, Debug)]
pub struct Warp {
    centres: Vec<V3>,
    weights: Vec<V3>,
    sigma: f32,
}

impl Warp {
    pub fn through(moves: &[(V3, V3)], sigma: f32) -> Warp {
        let n = moves.len();
        let k = |a: V3, b: V3| {
            let d = v3::sub(a, b);
            (-v3::dot(d, d) / (2.0 * sigma * sigma)).exp()
        };
        // Dense solve K w = d (n is 68): Gauss-Jordan with partial pivoting.
        let mut m: Vec<Vec<f32>> = (0..n)
            .map(|i| {
                let mut row: Vec<f32> = (0..n).map(|j| k(moves[i].0, moves[j].0)).collect();
                row[i] += 1e-5;
                row.extend_from_slice(&moves[i].1);
                row
            })
            .collect();
        for c in 0..n {
            let pivot = (c..n)
                .max_by(|a, b| m[*a][c].abs().total_cmp(&m[*b][c].abs()))
                .unwrap_or(c);
            m.swap(c, pivot);
            let p = m[c][c];
            if p.abs() < 1e-12 {
                continue;
            }
            for v in m[c].iter_mut() {
                *v /= p;
            }
            let pivot_row = m[c].clone();
            for (r, row) in m.iter_mut().enumerate() {
                if r != c {
                    let f = row[c];
                    if f != 0.0 {
                        for (v, q) in row.iter_mut().zip(&pivot_row) {
                            *v -= f * q;
                        }
                    }
                }
            }
        }
        Warp {
            centres: moves.iter().map(|m| m.0).collect(),
            weights: m.iter().map(|r| [r[n], r[n + 1], r[n + 2]]).collect(),
            sigma,
        }
    }

    /// The displacement at `p`.
    pub fn at(&self, p: V3) -> V3 {
        let s2 = 2.0 * self.sigma * self.sigma;
        let mut d = [0.0f32; 3];
        for (c, w) in self.centres.iter().zip(&self.weights) {
            let e = v3::sub(p, *c);
            let r2 = v3::dot(e, e);
            if r2 < 25.0 * s2 {
                d = v3::add(d, v3::scale(*w, (-r2 / s2).exp()));
            }
        }
        d
    }
}

/// The orc variant of `template`: its neutral warped to `to` by [`landmark_moves`] and a
/// [`Warp`] of width [`WARP_SIGMA_CM`]; every identity and expression delta `d` at `x`
/// becomes `W(x + d) - W(x)`, so the shapes move the warped face as they moved the original.
/// Topology, parts and landmark indices are the template's.
pub fn variant(template: &Template, to: &Proportions) -> Template {
    let x = template.neutral();
    let warp_of = |widen: bool| {
        let moves: Vec<(V3, V3)> = landmark_moves_with(x, to, widen)
            .into_iter()
            .map(|(v, d)| (x[v as usize], d))
            .collect();
        Warp::through(&moves, WARP_SIGMA_CM)
    };
    let (outer, inner) = (warp_of(true), warp_of(false));
    let warp_for = |v: usize| {
        if matches!(
            Part::of_vertex(v as u32),
            Part::MouthSocket | Part::GumsTongue | Part::Teeth
        ) {
            &inner
        } else {
            &outer
        }
    };
    let base: Vec<V3> = x
        .iter()
        .enumerate()
        .map(|(v, p)| warp_for(v).at(*p))
        .collect();
    let carry = |deltas: &[V3]| -> Vec<V3> {
        deltas
            .iter()
            .zip(x)
            .zip(&base)
            .enumerate()
            .map(|(v, ((d, p), b))| {
                if *d == [0.0; 3] {
                    *d
                } else {
                    v3::add(*d, v3::sub(warp_for(v).at(v3::add(*p, *d)), *b))
                }
            })
            .collect()
    };
    let mut out = template.clone();
    out.identities = template.identities.iter().map(|d| carry(d)).collect();
    out.shapes = template
        .shapes
        .iter()
        .map(|(k, d)| (k.clone(), carry(d)))
        .collect();
    for (p, b) in out.mesh.positions.iter_mut().zip(&base) {
        *p = v3::add(*p, *b);
    }
    out
}

/// A tusk island holds at most this share of the face region's triangles (ours: the two
/// workers' tusks are 14 of 523-551, 2.7 %; the smallest other island near the mouth, the
/// jaw's side, 24 and crosses the midline).
pub const TUSK_MAX_SHARE: f32 = 0.05;
/// ... lies wholly this far beside the face's midline, head widths (ours: tusks 0.29-0.41).
pub const TUSK_SIDE_HW: (f32, f32) = (0.15, 0.6);
/// ... below the nose tip, no further than this, head widths (ours: tusks reach down to 0.47
/// and 0.61; the chin ends 0.65-0.8 below; the lip line FACE-01 finds is not trusted here).
pub const TUSK_REACH_HW: f32 = 0.9;
/// ... and no further back than this from the nose tip, head widths (ours: tusks -0.39..-0.19;
/// the face's back islands lie behind -1).
pub const TUSK_BACK_HW: f32 = 0.6;

/// The host's tusks: [`uv_islands`] that are small, wholly beside the midline, below the nose
/// tip (piece extents are over the nose tip) and at the face's front (FACE-02-27). The two orc workers have one each side (14 triangles);
/// the totem's fangs are painted, not modelled.
pub fn tusks(host: &Host) -> Vec<Piece> {
    let total = host.smooth.triangles.len() as f32;
    uv_islands(host)
        .into_iter()
        .filter(|p| p.triangles.len() >= 2)
        .filter(|p| (p.triangles.len() as f32) <= TUSK_MAX_SHARE * total)
        .filter(|p| {
            let (near, far) = if p.lo[0] >= 0.0 {
                (p.lo[0], p.hi[0])
            } else if p.hi[0] <= 0.0 {
                (-p.hi[0], -p.lo[0])
            } else {
                return false;
            };
            near >= TUSK_SIDE_HW.0 && far <= TUSK_SIDE_HW.1
        })
        .filter(|p| p.lo[1] >= -TUSK_REACH_HW && p.hi[1] <= 0.0)
        .filter(|p| p.lo[2] >= -TUSK_BACK_HW)
        .collect()
}

/// Keep the host's tusks and carry them rigidly with the jaw skin they stand in: every triangle
/// of a tusk that the insert's patch holds is kept (the stitch's cut through a tusk shredded
/// it), and every vertex of it follows, with full weight, the insert's skin at the tusk's base:
/// the mean of the skin vertex nearest its ring (the tusk's vertices that face triangles also
/// use) and the one nearest the ring's mirror image across the midline. The tusk moves as one
/// rigid piece down and back as the jaw's skin around its base does, without the skin's
/// sideways slide (the mirrored pair cancels it; a jaw hinges about the side axis), FACE-02-29.
/// Tried: the outer midline jaw point nearest in height (FACE-02-27) moved 2x down and 5x back
/// of the skin beside the tusk (the chin swings, the jaw's side hardly) and the tusks floated
/// below the jaw; the nearest skin point alone slid them 0.07-0.09 head widths inward into the
/// cheek; barycentrics over three midline points stretched them.
/// A vertex a triangle outside the patch also uses stays (the game draws that triangle).
/// Returns the number of tusks attached.
pub fn attach_tusks(host: &Host, ins: &mut Insert) -> usize {
    let found = tusks(host);
    if found.is_empty() {
        return 0;
    }
    let Some(skin) = ins.parts.first() else {
        return 0;
    };
    let skin_grid = crate::surface::TriGrid::new(&ins.positions, &skin.triangles);
    let skin_triangles = skin.triangles.clone();
    let axes = Axes::of(host);
    let surface = &ins.surface;
    let patched = |o: u32| ins.patched.get(o as usize).copied().unwrap_or(false);
    // Surface vertices a triangle outside the patch uses stay still.
    let mut pinned = vec![false; surface.positions.len()];
    for (t, tri) in surface.triangles.iter().enumerate() {
        if !surface.origin.get(t).is_some_and(|o| patched(*o)) {
            for v in tri {
                if let Some(p) = pinned.get_mut(*v as usize) {
                    *p = true;
                }
            }
        }
    }
    let mut kept: std::collections::BTreeSet<usize> = ins.stitch.kept.iter().copied().collect();
    let mut attached = 0;
    for tusk in &found {
        let own: std::collections::BTreeSet<u32> =
            tusk.triangles.iter().map(|t| *t as u32).collect();
        let tris: Vec<usize> = (0..surface.triangles.len())
            .filter(|t| {
                surface
                    .origin
                    .get(*t)
                    .is_some_and(|o| own.contains(o) && patched(*o))
            })
            .collect();
        if tris.is_empty() {
            continue;
        }
        let mut verts: Vec<u32> = tris.iter().flat_map(|t| surface.triangles[*t]).collect();
        verts.sort_unstable();
        verts.dedup();
        // The tusk's base: its ring, the vertices the face's own triangles also use.
        let mut face_verts = std::collections::BTreeSet::new();
        for (t, tri) in surface.triangles.iter().enumerate() {
            if !surface.origin.get(t).is_some_and(|o| own.contains(o)) {
                face_verts.extend(tri.iter().copied());
            }
        }
        let ring: Vec<V3> = verts
            .iter()
            .filter(|v| face_verts.contains(*v))
            .map(|v| surface.positions[*v as usize])
            .collect();
        if ring.is_empty() {
            continue;
        }
        let base = v3::scale(
            ring.iter().fold([0.0; 3], |a, p| v3::add(a, *p)),
            1.0 / ring.len() as f32,
        );
        // The skin vertex nearest the base, and the one nearest its mirror image across the
        // face's midline.
        let nearest_vertex = |p: V3| {
            let hit = skin_grid.nearest(p, f32::MAX)?;
            let tri = skin_triangles.get(hit.triangle)?;
            let k = (0..3).max_by(|a, b| hit.bary[*a].total_cmp(&hit.bary[*b]))?;
            tri.get(k).copied()
        };
        let off = v3::dot(v3::sub(base, ins.mouth), axes.side);
        let mirror = v3::sub(base, v3::scale(axes.side, 2.0 * off));
        let (Some(near), Some(far)) = (nearest_vertex(base), nearest_vertex(mirror)) else {
            continue;
        };
        let corners = [near, far, near];
        let bary = [0.5, 0.5, 0.0];
        kept.extend(tris.iter().copied());
        for v in verts {
            if pinned[v as usize] {
                continue;
            }
            ins.wraps.retain(|w| w.vertex != v);
            ins.wraps.push(Wrap {
                vertex: v,
                corners,
                bary,
                weight: 1.0,
            });
        }
        attached += 1;
    }
    // The face's own host triangles around a tusk that the stitch kept standing off the skin
    // (the orc's jaw is wider than the insert's there) go where the insert's skin lies right
    // behind them: they are skin, not hair, and tore at jawOpen (FACE-02-29).
    let nose = host.rig.landmarks.nose_tip.pos;
    let tusk_of: std::collections::BTreeSet<u32> = found
        .iter()
        .flat_map(|t| t.triangles.iter().map(|x| *x as u32))
        .collect();
    let near_tusk = |q: V3| {
        found.iter().any(|t| {
            (0..3).all(|i| q[i] >= t.lo[i] - TUSK_CLEAR_HW && q[i] <= t.hi[i] + TUSK_CLEAR_HW)
        })
    };
    let covered = |k: usize| -> bool {
        let Some(o) = surface.origin.get(k) else {
            return false;
        };
        if tusk_of.contains(o) || !patched(*o) {
            return false;
        }
        let Some(tri) = surface.triangles.get(k) else {
            return false;
        };
        let p = tri.map(|v| surface.positions[v as usize]);
        let c = v3::scale(v3::add(v3::add(p[0], p[1]), p[2]), 1.0 / 3.0);
        if !near_tusk(axes.local(nose, c)) {
            return false;
        }
        let n = v3::cross(v3::sub(p[1], p[0]), v3::sub(p[2], p[0]));
        skin_grid.ray(c, n, TUSK_CLEAR_SKIN_HW * axes.hw).is_some()
    };
    kept.retain(|k| attached == 0 || !covered(*k));
    ins.stitch.kept = kept.into_iter().collect();
    attached
}

/// What an orc's insert takes from its host after the build (FACE-02-29, FACE-02-35): the tusks
/// ([`attach_tusks`]), the painted eyes ([`paint_eyes`]) and the painted teeth
/// ([`paint_teeth`]; the build has parted the lips over them, [`part_lips`]). Called for the
/// orc variant only.
pub fn adapt(host: &Host, ins: &mut Insert) {
    attach_tusks(host, ins);
    paint_eyes(host, ins);
    paint_teeth(host, ins);
}

/// The band's ends lie this far beyond the mouth corners, over the corner's distance from the
/// middle (ours: worker_cold2's painted teeth reach ~0.03 head widths past its right corner).
pub const FANG_BAND_REACH: f32 = 1.1;
/// The band keeps its height towards the corners as a superellipse of this exponent (ours:
/// the painted bands are about as high near the corners as at the middle; 2 is an ellipse).
pub const FANG_BAND_ROUND: f32 = 3.0;
/// A host point this close outside the band, head widths, still counts as band (ours: the
/// paint's soft edge, ~3 texels of the 512 px face texture).
pub const FANG_BAND_MARGIN: f32 = 0.012;

/// An orc's painted mouth, the band of fangs (FACE-02-35), placed by the mesh's mouth
/// landmarks - measured on the paint into `overrides.json` where FACE-01's finder misses an
/// orc mouth (FACE-02-27) - not by colour: worker_cold2's thin yellow teeth could not be told
/// from its skin's pale highlights (FACE-02-29). The mouth line runs through both corners and
/// the mouth centre (a parabola across the face); at the middle the band reaches up to the
/// upper lip's landmark and down to the lower lip's, and it closes towards the corners as a
/// superellipse ([`FANG_BAND_ROUND`]) that ends [`FANG_BAND_REACH`] past them.
#[derive(Clone, Copy, Debug)]
pub struct FangBand {
    pub axes: Axes,
    /// The mouth centre, the origin of the band's `(s, u)` (head widths along `axes`).
    pub centre: V3,
    /// The mouth line `u = a s + b s^2`: `(a, b)`.
    pub line: (f32, f32),
    /// The corners' `s`: the negative one, the positive one.
    pub ends: (f32, f32),
    /// The band's reach above and below the mouth line at the middle, head widths.
    pub top: f32,
    pub bottom: f32,
}

impl FangBand {
    /// The band of `host`'s mouth landmarks; `None` where the corners do not lie either side
    /// of the middle or the lips not either side of the mouth line.
    pub fn of(host: &Host) -> Option<FangBand> {
        let axes = Axes::of(host);
        let l = &host.rig.landmarks;
        let centre = l.mouth_centre.pos;
        let at = |p: V3| {
            let q = axes.local(centre, p);
            (q[0], q[1])
        };
        let (mut neg, mut pos) = (at(l.mouth_right.pos), at(l.mouth_left.pos));
        if neg.0 > pos.0 {
            std::mem::swap(&mut neg, &mut pos);
        }
        if neg.0 > -0.05 || pos.0 < 0.05 {
            return None;
        }
        let det = neg.0 * pos.0 * (pos.0 - neg.0);
        let a = (neg.1 * pos.0 * pos.0 - pos.1 * neg.0 * neg.0) / det;
        let b = (neg.0 * pos.1 - pos.0 * neg.1) / det;
        let line = |s: f32| a * s + b * s * s;
        let (us, uu) = at(l.upper_lip.pos);
        let (ls, lu) = at(l.lower_lip.pos);
        let (top, bottom) = (uu - line(us), line(ls) - lu);
        (top > 0.0 && bottom > 0.0 && det.abs() > 1e-9).then_some(FangBand {
            axes,
            centre,
            line: (a, b),
            ends: (neg.0, pos.0),
            top,
            bottom,
        })
    }

    /// The mouth line's height at `s`.
    pub fn line_at(&self, s: f32) -> f32 {
        self.line.0 * s + self.line.1 * s * s
    }

    /// The share of the band's middle height it keeps at `s`: 1 at the middle, 0 from
    /// [`FANG_BAND_REACH`] past the corner on.
    pub fn reach(&self, s: f32) -> f32 {
        let end = if s < 0.0 { self.ends.0 } else { self.ends.1 };
        let t = (s / (FANG_BAND_REACH * end)).abs();
        if t >= 1.0 {
            0.0
        } else {
            (1.0 - t.powf(FANG_BAND_ROUND)).powf(1.0 / FANG_BAND_ROUND)
        }
    }

    /// Does the band (with [`FANG_BAND_MARGIN`]) hold `p`, seen from the front?
    pub fn covers(&self, p: V3) -> bool {
        self.mirror(p).is_some()
    }

    /// For a point `p` the band holds (with [`FANG_BAND_MARGIN`]): its mirror image across the
    /// band's nearer edge - above its top for the upper half, below its bottom for the lower -
    /// in the mouth centre's plane; `None` outside the band. The lips take the paint there:
    /// the skin's own grain beyond the band (a smooth fill from the neighbours left plain lips).
    pub fn mirror(&self, p: V3) -> Option<V3> {
        let q = self.axes.local(self.centre, p);
        let w = self.reach(q[0]);
        if w <= 0.0 {
            return None;
        }
        let line = self.line_at(q[0]);
        let d = q[1] - line;
        let (top, bottom) = (
            self.top * w + FANG_BAND_MARGIN,
            -(self.bottom * w + FANG_BAND_MARGIN),
        );
        if d > top || d < bottom {
            return None;
        }
        let edge = if d >= 0.0 { top } else { bottom };
        Some(self.axes.at(self.centre, q[0], line + 2.0 * edge - d, 0.0))
    }

    /// The point in the mouth centre's plane at `s` across and `frac` of the band's height
    /// there: 0 on the mouth line, 1 at the band's top, -1 at its bottom.
    pub fn point(&self, s: f32, frac: f32) -> V3 {
        let h = if frac >= 0.0 { self.top } else { self.bottom };
        let u = self.line_at(s) + frac * h * self.reach(s);
        self.axes.at(self.centre, s, u, 0.0)
    }
}

/// A painted tooth is at least this bright against the cheeks beside the nose (ours: the
/// halite chief's teeth 2-3x, skin highlights on the lips under 1.6x).
pub const TEETH_ROW_BRIGHT: f32 = 1.8;
/// ... and no more saturated than this (ivory, not a lit lip or skin).
pub const TEETH_ROW_SATURATION: f32 = 0.45;
/// The gaps between painted teeth are at most this bright against the cheeks.
pub const TEETH_ROW_DARK: f32 = 0.8;
/// A row of painted teeth holds at least this many teeth: bright runs with a dark gap between.
pub const TEETH_ROW_MIN: usize = 5;
/// The rows searched, head widths over the rig's mouth centre (ours: the halite chief's teeth
/// lie 0.1 below the lip line its moustache gives).
pub const TEETH_SEARCH_HW: (f32, f32) = (-0.18, 0.06);
/// Sampling step along and between the rows, head widths.
const TEETH_STEP_HW: f32 = 0.004;

/// A painted row of bared teeth on a face that is no orc (FACE-02-35): rows of the host's paint
/// seen from the front, between the rig's mouth corners and within [`TEETH_SEARCH_HW`] of its
/// mouth centre, that hold at least [`TEETH_ROW_MIN`] teeth - runs of ivory paint (bright,
/// unsaturated) with dark gaps between them. The largest run of such rows is the band: its
/// middle the line, its extent (plus a step) the reach, the rig's corners its ends. `None`
/// when no row qualifies - the gate of the teeth-band hook for every head that is no orc.
pub fn painted_teeth(host: &Host) -> Option<FangBand> {
    let image = host.texture.as_ref()?;
    let axes = Axes::of(host);
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let l = &host.rig.landmarks;
    let nose = l.nose_tip.pos;
    let paint = |s: f32, u: f32, origin: V3| -> Option<[f32; 3]> {
        let p = axes.at(origin, s, u, 0.0);
        let from = v3::add(p, v3::scale(axes.forward, 0.6 * axes.hw));
        let hit = grid.ray_ahead(from, v3::scale(axes.forward, -1.0), 1.2 * axes.hw)?;
        let uv = host.smooth.uv_at(hit.triangle, hit.bary);
        Some(image.sample_bilinear(uv[0], uv[1]))
    };
    let mut cheek: Vec<f32> = Vec::new();
    for s in [-0.22f32, -0.18, -0.14, 0.14, 0.18, 0.22] {
        for u in [0.0f32, 0.05, 0.1] {
            if let Some(c) = paint(s, u, nose) {
                cheek.push(luminance(c));
            }
        }
    }
    cheek.sort_by(f32::total_cmp);
    let skin = cheek.get(cheek.len() / 2).copied()?.max(1e-3);
    let centre = l.mouth_centre.pos;
    let at = |p: V3| axes.local(centre, p)[0];
    let (mut a, mut b) = (at(l.mouth_right.pos), at(l.mouth_left.pos));
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    if a > -0.05 || b < 0.05 {
        return None;
    }
    let teeth_in_row = |u: f32| {
        let (mut teeth, mut in_tooth, mut gap) = (0usize, false, false);
        let mut s = a;
        while s <= b {
            if let Some(c) = paint(s, u, centre) {
                let y = luminance(c) / skin;
                let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
                let sat = if mx > 1e-3 { (mx - mn) / mx } else { 0.0 };
                if y >= TEETH_ROW_BRIGHT && sat <= TEETH_ROW_SATURATION {
                    if !in_tooth && (gap || teeth == 0) {
                        teeth += 1;
                    }
                    in_tooth = true;
                    gap = false;
                } else {
                    in_tooth = false;
                    gap |= y <= TEETH_ROW_DARK;
                }
            }
            s += TEETH_STEP_HW;
        }
        teeth
    };
    // The largest run of rows with a painted row of teeth.
    // (top, bottom) of the best and the current run of rows.
    let mut best: Option<(f32, f32)> = None;
    let mut run: Option<(f32, f32)> = None;
    let mut u = TEETH_SEARCH_HW.1;
    while u >= TEETH_SEARCH_HW.0 {
        if teeth_in_row(u) >= TEETH_ROW_MIN {
            run = Some(run.map_or((u, u), |r| (r.0, u)));
        } else {
            run = None;
        }
        if let Some(r) = run {
            if best.is_none_or(|x| r.0 - r.1 > x.0 - x.1) {
                best = Some(r);
            }
        }
        u -= TEETH_STEP_HW;
    }
    let (hi, lo) = best?;
    let mid = 0.5 * (hi + lo);
    let reach = 0.5 * (hi - lo) + TEETH_STEP_HW;
    // Only a row off the lips the rig measured by more than their own height (upper to lower
    // lip landmark): one at or next to them lies where the insert's lips meet (the bake's lip
    // line takes it, FACE-02-16/31; Rohan undead's, the demolisher's); one further off is baked
    // onto the lip's and chin's skin (the halite chief's, 0.076 head widths under its lower
    // lip, whose moustache gives the lip line).
    let (upper, lower) = (
        axes.local(centre, l.upper_lip.pos)[1],
        axes.local(centre, l.lower_lip.pos)[1],
    );
    let off = if mid < 0.0 {
        lower - (mid + reach)
    } else {
        (mid - reach) - upper
    };
    if off <= upper - lower {
        return None;
    }
    Some(FangBand {
        axes,
        centre: axes.at(centre, 0.0, mid, 0.0),
        line: (0.0, 0.0),
        ends: (a, b),
        top: reach,
        bottom: reach,
    })
}

/// The band [`paint_teeth`] reads: an orc's from its mouth landmarks ([`FangBand::of`]), the
/// painted row a face's mouth was moved onto ([`bare_painted_mouth`]), else another face's
/// painted row of teeth ([`painted_teeth`]).
pub fn teeth_band(host: &Host) -> Option<FangBand> {
    if is_orcish(&host.stem) {
        FangBand::of(host)
    } else {
        host.bared_teeth.or_else(|| painted_teeth(host))
    }
}

/// The override names of the landmarks [`bare_painted_mouth`] moves.
pub(crate) const MOUTH_LANDMARKS: [&str; 6] = [
    "mouth_centre",
    "upper_lip",
    "lower_lip",
    "mouth_left",
    "mouth_right",
    "chin",
];

/// A face whose painted mouth is a row of bared teeth off the rig's lips ([`painted_teeth`])
/// has its mouth there (FACE-02-38, ours): the rig took the lip line from the edge of a
/// moustache over it (the halite chief: 0.10 head widths above the painted row, its chin
/// landmark above the row as well). The mouth's landmarks - centre, lips, corners, chin - move
/// together along the face's `up` by the row's offset from the mouth centre, each keeping its
/// place relative to the others, onto the host's surface seen from the front; the row is kept
/// as [`Host::bared_teeth`], and the lips part over it at rest as an orc's do ([`part_lips`],
/// the teeth carry its paint, [`paint_teeth`]). `None` for an orc, a head without such a row,
/// and a head whose override places a mouth landmark (the measurement wins).
pub fn bare_painted_mouth(host: &Host) -> Option<Host> {
    if is_orcish(&host.stem)
        || MOUTH_LANDMARKS
            .iter()
            .any(|n| host.overrides.landmarks.contains_key(*n))
    {
        return None;
    }
    let band = painted_teeth(host)?;
    let axes = band.axes;
    let shift = v3::dot(
        v3::sub(band.centre, host.rig.landmarks.mouth_centre.pos),
        axes.up,
    );
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let onto = |mark: &mut sf_face::rig::Landmark| {
        let p = v3::add(mark.pos, v3::scale(axes.up, shift));
        let from = v3::add(p, v3::scale(axes.forward, 0.6 * axes.hw));
        match grid.ray_ahead(from, v3::scale(axes.forward, -1.0), 1.2 * axes.hw) {
            Some(hit) => {
                mark.pos = hit.point;
                mark.uv = Some(host.smooth.uv_at(hit.triangle, hit.bary));
            }
            None => mark.pos = p,
        }
    };
    let mut out = host.clone();
    let l = &mut out.rig.landmarks;
    for mark in [
        &mut l.mouth_centre,
        &mut l.upper_lip,
        &mut l.lower_lip,
        &mut l.mouth_left,
        &mut l.mouth_right,
        &mut l.chin,
    ] {
        onto(mark);
    }
    out.bared_teeth = Some(band);
    Some(out)
}

/// The painted fangs are carried onto the template's teeth (FACE-02-29, FACE-02-35). Each teeth
/// texel takes the host's paint seen from the front at the place in the [`FangBand`] that
/// matches its own place on the teeth: across, the teeth arch's width on each side goes to the
/// band's corner; up, the upper teeth's crowns (front teeth, the meeting line to the gum) go to
/// the band's upper half, the lower teeth's to its lower half. Which teeth are lower: the ones
/// `jawOpen` moves. The cavity's darkening with depth behind the lip line is baked in as the
/// export's gradient has it (to a quarter at 0.14 head widths). FACE-02-29 shifted the teeth
/// onto the brightest paint's mean height instead: on worker_cold2 that took the skin's pale
/// highlights and the teeth came out dark. Returns whether the teeth were painted.
pub fn paint_teeth(host: &Host, ins: &mut Insert) -> bool {
    let Some(image) = host.texture.as_ref() else {
        return false;
    };
    let Some(band) = teeth_band(host) else {
        return false;
    };
    let Some(p) = ins.parts.iter().find(|p| p.part == Part::Teeth) else {
        return false;
    };
    let Some(rows) = TeethRows::of(ins, &p.triangles, &band) else {
        return false;
    };
    let axes = band.axes;
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let paint_at = |p: V3| -> Option<[f32; 3]> {
        let from = v3::add(p, v3::scale(axes.forward, 0.5 * axes.hw));
        let hit = grid.ray_ahead(from, v3::scale(axes.forward, -1.0), axes.hw)?;
        let uv = host.smooth.uv_at(hit.triangle, hit.bary);
        Some(image.sample_bilinear(uv[0], uv[1]))
    };
    let normals: Vec<V3> = vec![axes.forward; ins.positions.len()];
    let source = crate::bake::Source {
        surface: &host.smooth,
        grid: &grid,
        image,
    };
    let mouth = ins.mouth;
    let baked = crate::bake::bake(
        &crate::bake::Target {
            positions: &ins.positions,
            uvs: &ins.uvs,
            normals: &normals,
            triangles: &p.triangles,
        },
        &source,
        TEETH_BAKE_SIZE,
        0.0,
        0.0,
        |_, _| None,
        |t| {
            let depth = v3::dot(v3::sub(mouth, t.point), axes.forward) / (0.14 * axes.hw);
            let k = 1.0 - 0.75 * v3::smoothstep(0.0, 1.0, depth.clamp(0.0, 1.0));
            let (s, frac) = rows.place(axes.local(band.centre, t.point));
            let c = paint_at(band.point(s, frac)).unwrap_or([0.86, 0.83, 0.74]);
            crate::bake::Decision::Fill(c.map(|x| x * k))
        },
    );
    ins.teeth = Some(baked);
    true
}

/// The template's teeth in the band's frame: the front teeth's tips (the upper row's lowest
/// point, the lower row's highest), the band's heights the crowns are laid on (one to one at
/// the middle: the lips part to the band's edges, so the crowns show up to there), and how
/// wide the arch is either side.
#[derive(Clone, Copy, Debug)]
struct TeethRows {
    upper_tip: f32,
    lower_tip: f32,
    upper: f32,
    lower: f32,
    half: (f32, f32),
    ends: (f32, f32),
}

/// The front teeth are the ones within this of the middle, head widths (ours: the template's
/// incisors, about 0.08 wide after the fit).
const FRONT_TEETH_HW: f32 = 0.05;

impl TeethRows {
    fn of(ins: &Insert, triangles: &[[u32; 3]], band: &FangBand) -> Option<TeethRows> {
        let jaw = ins.shapes.get("jawOpen")?;
        let mut vertices: Vec<u32> = triangles.iter().flatten().copied().collect();
        vertices.sort_unstable();
        vertices.dedup();
        let (mut upper_tip, mut lower_tip) = (f32::MAX, f32::MIN);
        let mut half = (0.0f32, 0.0f32);
        for v in vertices {
            let q = band
                .axes
                .local(band.centre, *ins.positions.get(v as usize)?);
            half = (half.0.min(q[0]), half.1.max(q[0]));
            let moves = jaw
                .get(v as usize)
                .is_some_and(|d| v3::len(*d) > 0.01 * band.axes.hw);
            if q[0].abs() <= FRONT_TEETH_HW {
                if moves {
                    lower_tip = lower_tip.max(q[1]);
                } else {
                    upper_tip = upper_tip.min(q[1]);
                }
            }
        }
        if upper_tip == f32::MAX || lower_tip == f32::MIN || half.0 >= 0.0 || half.1 <= 0.0 {
            return None;
        }
        Some(TeethRows {
            upper_tip,
            lower_tip,
            upper: band.top,
            lower: band.bottom,
            half,
            ends: band.ends,
        })
    }

    /// A teeth point `q` (band frame) as `(s, frac)` in the band: upper teeth above the tips'
    /// middle (the rows overlap there, the lower incisors behind the upper ones).
    fn place(&self, q: V3) -> (f32, f32) {
        let s = if q[0] < 0.0 {
            q[0] / self.half.0 * self.ends.0
        } else {
            q[0] / self.half.1 * self.ends.1
        };
        let frac = if q[1] >= 0.5 * (self.upper_tip + self.lower_tip) {
            (q[1] - self.upper_tip) / self.upper
        } else {
            (q[1] - self.lower_tip) / self.lower
        };
        (s, frac.clamp(-TEETH_REACH, TEETH_REACH))
    }
}

/// A crown's paint is read at most this far towards the band's edge, in band heights: the
/// crowns beyond it (towards the gums, covered at rest, bared when the lip rises in speech)
/// keep the paint there and stay teeth (ours: read further, they took the green skin beyond
/// the band; at the edge itself lies the lip's shadow).
const TEETH_REACH: f32 = 0.9;

/// How an orc's upper lip was parted at rest ([`part_lips`]).
#[derive(Clone, Copy, Debug)]
pub struct Parted {
    /// The weight of ICT's lip-raise pair.
    pub upper: f32,
    /// The upper half of the [`FangBand`], up to where the raised lip's inner edge now is (the
    /// band's top where the shapes reach it): the paint the upper lip gives up.
    pub bared: FangBand,
}

/// The upper lip parts at rest over the painted band's upper half (FACE-02-35). The band is
/// the orc's bared fangs: the teeth carry it ([`paint_teeth`]) and ICT's own lip shapes
/// `mouthUpperUp_L`/`_R` lift the upper lip's inner edge (template landmark 62) to the band's
/// top, at one weight of at most 1 (the shapes' range), stepped down by [`LIP_PART_STEP`] while
/// the raised lip makes a skin crossing the plain one does not, at rest or as the jaw opens
/// ([`LIP_PART_JAW`]). The weight goes into the rest `positions` (insert vertices, `source` their
/// template vertices, `skin` the skin's triangles) before the skin is baked, so the raised lip
/// takes the paint above the band. The upper lip is the one that stays in view as the jaw
/// opens: painted on it, worker_cold2's fangs stayed on the lip over the open mouth
/// (FACE-02-29). The lower lip keeps the band's lower half and takes it down with the jaw, as
/// on worker_advanced (FACE-02-29, released): lowered as well (`mouthLowerDown_L`/`_R`, at 1
/// still 0.04 head widths short of worker_advanced's band) it folded the chin at `jawOpen` 1
/// (70 crossings) and bared only half its fangs. Every shape keeps its delta. Called by the
/// build for the orc variant only; `None` without a band or the shapes.
pub fn part_lips(
    host: &Host,
    positions: &mut [V3],
    source: &[u32],
    skin: &[[u32; 3]],
    shapes: &mut std::collections::BTreeMap<String, Vec<V3>>,
) -> Option<Parted> {
    // The lips' band, an orc's and a moved mouth's alike (FACE-02-38: the chief's painted row
    // is two sample rows, 0.006 head widths each way; lifted only to it the lip stayed shut).
    let band = FangBand::of(host)?;
    let up = band.axes.up;
    let src = *LANDMARK_68.get(62)?;
    let v = source.iter().position(|s| *s == src)?;
    let per: f32 = LIP_RAISE
        .iter()
        .map(|n| {
            shapes
                .get(*n)
                .and_then(|d| d.get(v))
                .map_or(0.0, |d| v3::dot(*d, up))
        })
        .sum();
    let need = v3::dot(v3::sub(band.point(0.0, 1.0), *positions.get(v)?), up);
    let mut upper = if per > 1e-6 {
        (need / per).clamp(0.0, 1.0)
    } else {
        0.0
    };
    // The rest, posed with the lip's weight and the jaw's opening.
    let posed = |w: f32, jaw: f32| -> Vec<V3> {
        let mut out = positions.to_vec();
        let pairs = [(LIP_RAISE[0], w), (LIP_RAISE[1], w), ("jawOpen", jaw)];
        for (name, w) in pairs {
            if w == 0.0 {
                continue;
            }
            if let Some(d) = shapes.get(name) {
                for (p, d) in out.iter_mut().zip(d) {
                    *p = v3::add(*p, v3::scale(*d, w));
                }
            }
        }
        out
    };
    let same = |v: u32| source.get(v as usize).copied().unwrap_or(v);
    let crossings = |w: f32, jaw: f32| crate::check::crossings(&posed(w, jaw), skin, None, &same);
    let plain: Vec<usize> = LIP_PART_JAW.iter().map(|j| crossings(0.0, *j)).collect();
    let clean = |w: f32| {
        LIP_PART_JAW
            .iter()
            .zip(&plain)
            .all(|(j, n)| crossings(w, *j) <= *n)
    };
    while upper > 0.0 && !clean(upper) {
        upper = (upper - LIP_PART_STEP).max(0.0);
    }
    let parted = posed(upper, 0.0);
    // The bilabials close the raised lip again (as [`open_variant`]'s opening).
    let opening: Vec<V3> = parted
        .iter()
        .zip(positions.iter())
        .map(|(a, b)| v3::sub(*a, *b))
        .collect();
    positions.copy_from_slice(&parted);
    let eye_span = {
        let l = &host.rig.landmarks;
        v3::len(v3::sub(l.eye_left.pos, l.eye_right.pos))
    };
    press_closure(
        shapes,
        positions,
        &opening,
        band.centre,
        band.axes.side,
        PRESS_SPLIT * eye_span,
    );
    let height = |landmark: usize| {
        let src = LANDMARK_68.get(landmark).copied().unwrap_or(0);
        source
            .iter()
            .position(|s| *s == src)
            .and_then(|i| positions.get(i))
            .map_or(0.0, |p| {
                let q = band.axes.local(band.centre, *p);
                q[1] - band.line_at(q[0])
            })
    };
    // Bared: up to the raised lip's inner edge, down to the lower lip's (an open rest's).
    let bared = FangBand {
        top: height(62).clamp(0.0, band.top),
        bottom: (-height(66)).clamp(0.0, band.bottom),
        ..band
    };
    Some(Parted { upper, bared })
}

/// The driver's M/B/P weights of `mouthPress_L` and `_R` (`sf_face::synth`, `data/visemes.json`).
fn press_weights() -> Option<(f32, f32)> {
    let lib = sf_face::synth::PoseLibrary::builtin().ok()?;
    let mbp = lib.class(sf_face::track::Class::Mbp);
    let of = |name: &str| {
        let i = sf_face::synth::SHAPES.iter().position(|s| *s == name)?;
        mbp.shapes.iter().find(|(k, _)| *k == i).map(|(_, w)| *w)
    };
    let w = (of(PRESS[0])?, of(PRESS[1])?);
    (w.0 > 0.0 && w.1 > 0.0).then_some(w)
}

/// The M/B/P pose takes back `opening` (per vertex of `positions`): its inverse goes into
/// `mouthPress_L` and `_R`, split across the midline (`centre`, `side`) over `split` either
/// side by each side's share and scaled by the pose's press weights, so the pose's presses sum
/// to the whole closure. The side `mouthPress_L` presses is the side its own motion lies on.
fn press_closure(
    shapes: &mut std::collections::BTreeMap<String, Vec<V3>>,
    positions: &[V3],
    opening: &[V3],
    centre: V3,
    side: V3,
    split: f32,
) -> Option<(f32, f32)> {
    let press = press_weights()?;
    let lean: f32 = shapes
        .get(PRESS[0])?
        .iter()
        .zip(positions)
        .map(|(d, p)| v3::len(*d) * v3::dot(v3::sub(*p, centre), side))
        .sum();
    let sign = if lean >= 0.0 { 1.0 } else { -1.0 };
    for (k, name) in PRESS.iter().enumerate() {
        let Some(d) = shapes.get_mut(*name) else {
            continue;
        };
        let w = if k == 0 { press.0 } else { press.1 };
        for (v, d) in d.iter_mut().enumerate() {
            let s = positions
                .get(v)
                .map_or(0.0, |p| sign * v3::dot(v3::sub(*p, centre), side));
            let left = v3::smoothstep(-split, split, s);
            let share = if k == 0 { left } else { 1.0 - left };
            let o = opening.get(v).copied().unwrap_or([0.0; 3]);
            *d = v3::sub(*d, v3::scale(o, share / w));
        }
    }
    Some(press)
}

/// The jaw's openings at which the raised lip may make no skin crossing the plain one does
/// not (the gate's: rest, `jawOpen` 0.6 and 1).
pub const LIP_PART_JAW: [f32; 3] = [0.0, 0.6, 1.0];
/// The lip's weight steps down by this while it does (ours).
pub const LIP_PART_STEP: f32 = 0.1;

/// ICT's shapes that raise the upper lip.
const LIP_RAISE: [&str; 2] = ["mouthUpperUp_L", "mouthUpperUp_R"];

/// The teeth picture's size (ours: the teeth's UV island fills about half of it).
const TEETH_BAKE_SIZE: u32 = 512;

/// The painted eye is carried onto the eyeballs (FACE-02-29). An orc's painted eye has no
/// white: the whole opening glows (yellow, orange) around a painted pupil, and the human eye
/// FACE-02-30 draws from it (a white, an iris disc, a pupil) turned it into a human eye. Here
/// each eyeball texel takes the host's paint seen from the front at the same offset, across
/// and up, from the painted eye's centre (the mesh's eye landmark, measured on the paint where
/// FACE-01's finder missed it) as the texel has from its eyeball's centre: the shipped eye's
/// glow and pupil, the size the game painted them. The lids close over it as before; a look
/// turns the painted pupil with the eyeball. Returns the number of eyeballs painted.
pub fn paint_eyes(host: &Host, ins: &mut Insert) -> usize {
    let Some(image) = host.texture.as_ref() else {
        return 0;
    };
    let axes = Axes::of(host);
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let l = &host.rig.landmarks;
    let finds = [l.eye_left.pos, l.eye_right.pos];
    let paint_at = |p: V3| -> Option<[f32; 3]> {
        let from = v3::add(p, v3::scale(axes.forward, 0.5 * axes.hw));
        let hit = grid.ray_ahead(from, v3::scale(axes.forward, -1.0), axes.hw)?;
        let uv = host.smooth.uv_at(hit.triangle, hit.bary);
        Some(image.sample_bilinear(uv[0], uv[1]))
    };
    let mut painted = 0;
    for (k, part) in [Part::EyeballL, Part::EyeballR].into_iter().enumerate() {
        let Some(p) = ins.parts.iter().find(|p| p.part == part) else {
            continue;
        };
        let centre = ins.eye_centres[k];
        let planar = |q: V3| {
            let d = v3::sub(q, centre);
            v3::dot(d, axes.side).hypot(v3::dot(d, axes.up))
        };
        let Some(eye) = finds
            .iter()
            .copied()
            .min_by(|a, b| planar(*a).total_cmp(&planar(*b)))
        else {
            continue;
        };
        // The painted eye's centre in the eyeball's own depth.
        let shift = |q: V3| {
            let d = v3::sub(eye, centre);
            v3::add(
                q,
                v3::add(
                    v3::scale(axes.side, v3::dot(d, axes.side)),
                    v3::scale(axes.up, v3::dot(d, axes.up)),
                ),
            )
        };
        let normals: Vec<V3> = ins
            .positions
            .iter()
            .map(|q| v3::normalize(v3::sub(*q, centre)))
            .collect();
        // Every texel is filled (no host lookup: a reach of 0).
        let source = crate::bake::Source {
            surface: &host.smooth,
            grid: &grid,
            image,
        };
        let baked = crate::bake::bake(
            &crate::bake::Target {
                positions: &ins.positions,
                uvs: &ins.uvs,
                normals: &normals,
                triangles: &p.triangles,
            },
            &source,
            EYE_BAKE_SIZE,
            0.0,
            0.0,
            |_, _| None,
            |t| {
                let c = paint_at(shift(t.point)).unwrap_or(ins.socket_colour);
                crate::bake::Decision::Fill(c)
            },
        );
        ins.eyes[k] = baked;
        painted += 1;
    }
    painted
}

/// The eyeball pictures' size, as the insert bakes them.
const EYE_BAKE_SIZE: u32 = 512;

/// The face's kept host triangles within this of a tusk's extent, head widths, are checked
/// for the skin behind them (ours: the torn pieces around the workers' tusks lie within 0.1).
pub const TUSK_CLEAR_HW: f32 = 0.12;
/// ... and go when the insert's skin lies within this along their normal, head widths (ours:
/// they stand 0.03-0.063 off it; the stitch keeps hair standing 0.1 off).
pub const TUSK_CLEAR_SKIN_HW: f32 = 0.08;

/// The variant's version: part of an orc head's template hash, so the cache refits it when the
/// variant changes and never otherwise.
pub const VARIANT_VERSION: u32 = 4;

/// The orc variant for a mesh that takes it ([`is_orcish`]), else `None`: the template warped
/// to [`ORC`] as far as its jaw carries it ([`carried`]).
pub fn variant_for(stem: &str, template: &Template) -> Option<Template> {
    is_orcish(stem).then(|| variant(template, &carried(template, &ORC)))
}

/// The open rest of [`open_variant`]: the weights of ICT's `jawOpen` and of its lip-raise pair
/// baked into the neutral, and the driver's M/B/P weights of `mouthPress_L`/`_R` the closure
/// was scaled by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpenRest {
    pub jaw: f32,
    pub lift: f32,
    pub press: (f32, f32),
}

/// FACE-02-35: an orc whose painted snarl is an open mouth - its measured lip landmarks lie
/// further off the lip line than closed lips reach - rests with its mouth open as far. The
/// template's neutral takes ICT's own `jawOpen` (the lower lip's landmark, the mean of 66 and
/// 57, down to the host's lower lip below its lip line) and `mouthUpperUp_L`/`_R` (the upper
/// lip's, 62 and 51, up to the host's upper lip), each weight from the shape's own motion of
/// that landmark (eye spans, as [`Proportions`]), at most 1. Speech adds its own `jawOpen` on
/// top. So that the bilabials still close, the opening's inverse goes into `mouthPress_L` and
/// `_R` - the shapes the driver's M/B/P pose (`sf_face::synth`, `data/visemes.json`) holds
/// while the jaw is shut - split across the midline by each side's share and scaled by the
/// pose's weights, so the M/B/P pose takes the lips back to the closed rest plus its own press.
/// Every other shape keeps its delta; blinks and gaze are untouched. `None` when a shape or the
/// M/B/P weights are missing.
pub fn open_variant(host: &Host, template: &Template) -> Option<(Template, OpenRest)> {
    let x = template.neutral();
    let t = FacePoints::of_template(x);
    let ((side, up, _), span) = t.frame();
    let h = FacePoints::of_host(host);
    let ((_, h_up, _), h_span) = h.frame();
    let over = |a: V3, b: V3, axis: V3, span: f32| v3::dot(v3::sub(a, b), axis) / span;
    let need_up = over(h.upper_lip, h.lip, h_up, h_span) - over(t.upper_lip, t.lip, up, span);
    let need_down = over(h.lip, h.lower_lip, h_up, h_span) - over(t.lip, t.lower_lip, up, span);
    // How far a shape at 1 moves a landmark mean along `up`, eye spans.
    let moved = |names: &[&str], at: fn(&FacePoints) -> V3| -> Option<f32> {
        let mut posed = x.to_vec();
        for n in names {
            let d = template.shapes.get(*n)?;
            for (p, d) in posed.iter_mut().zip(d) {
                *p = v3::add(*p, *d);
            }
        }
        Some(over(at(&FacePoints::of_template(&posed)), at(&t), up, span))
    };
    let per_up = moved(&LIP_RAISE, |f| f.upper_lip)?;
    let per_down = -moved(&["jawOpen"], |f| f.lower_lip)?;
    let weight = |need: f32, per: f32| {
        if per > 1e-6 {
            (need / per).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let (lift, jaw) = (weight(need_up, per_up), weight(need_down, per_down));
    let jaw_d = template.shapes.get("jawOpen")?;
    let (ul, ur) = (
        template.shapes.get(LIP_RAISE[0])?,
        template.shapes.get(LIP_RAISE[1])?,
    );
    let opening: Vec<V3> = (0..x.len())
        .map(|v| {
            let at = |d: &Vec<V3>| d.get(v).copied().unwrap_or([0.0; 3]);
            v3::add(
                v3::scale(at(jaw_d), jaw),
                v3::scale(v3::add(at(ul), at(ur)), lift),
            )
        })
        .collect();
    let mut out = template.clone();
    for (p, o) in out.mesh.positions.iter_mut().zip(&opening) {
        *p = v3::add(*p, *o);
    }
    // Speech's jaw opens the rest of ICT's range on top: the shape at 1 takes the jaw from the
    // open rest to ICT's own full opening (beyond it the jaw folded the chin: 171 crossings).
    if let Some(d) = out.shapes.get_mut("jawOpen") {
        for d in d.iter_mut() {
            *d = v3::scale(*d, 1.0 - jaw);
        }
    }
    let press = press_closure(
        &mut out.shapes,
        x,
        &opening,
        t.lip,
        side,
        PRESS_SPLIT * span,
    )?;
    Some((out, OpenRest { jaw, lift, press }))
}

/// The orc's insert: built on `variant` (closed lips); when its fit misses the measured
/// landmarks by more than `max_rms` (the gate's `pipeline::MAX_LANDMARK_RMS`: the snarl is an
/// open mouth the closed lips cannot follow), built again on [`open_variant`]'s open rest, which
/// is kept when it fits better. [`adapt`] runs on the one kept. Returns the insert, and the open
/// variant with its rest when that was kept.
pub fn build(
    variant: &Template,
    host: &Host,
    options: &crate::fit::FitOptions,
    paint: crate::insert::Paint,
    max_rms: f32,
) -> (Insert, Option<(Template, OpenRest)>) {
    let mut ins = crate::insert::build(variant, host, options, paint);
    let mut open = None;
    if ins.stats.fit.landmark_rms > max_rms {
        if let Some((t, rest)) = open_variant(host, variant) {
            let other = crate::insert::build(&t, host, options, paint);
            if other.stats.fit.landmark_rms < ins.stats.fit.landmark_rms {
                ins = other;
                open = Some((t, rest));
            }
        }
    }
    adapt(host, &mut ins);
    (ins, open)
}

/// ICT's lip-press pair, left and right.
const PRESS: [&str; 2] = ["mouthPress_L", "mouthPress_R"];
/// The closure's split between the two presses blends over this either side of the midline,
/// eye spans (ours: a tenth of the mouth's width).
const PRESS_SPLIT: f32 = 0.1;

/// `to` as the template's jaw carries it: the mouth's width, the lip line's and the nose's
/// drop and the nose's depth from `to`; the lower lip's height and step from the template.
/// The ICT jaw opens about a hinge under the ear and does not carry a re-proportioned lower
/// lip: stretched toward an orc's fang band (0.28 eye spans against its own 0.08) its own
/// teeth stand out through its own chin at `jawOpen` 1 from 0.17-0.18 eye spans
/// ([`self_poke`]), and on the three orc hosts the teeth pierced the chin already at 0.19
/// (poke 0.059 head widths on each); the measured step (0.014 against -0.067) folded
/// `worker_advanced`'s skin at jawOpen (26 crossings). The host's own jut is the fit's to
/// follow (FACE-02-27).
pub fn carried(template: &Template, to: &Proportions) -> Proportions {
    let own = FacePoints::of_template(template.neutral()).proportions();
    Proportions {
        lower_lip: own.lower_lip,
        lip_step: own.lip_step,
        ..*to
    }
}

/// How far the mouth's inner parts of `template` warped to `to` stand out through its own skin
/// at rest and at `jawOpen` 1 (the larger), in eye spans; 0 when the template has no `jawOpen`.
pub fn self_poke(template: &Template, to: &Proportions) -> f32 {
    let x = template.neutral();
    let Some(jaw) = template.shapes.get("jawOpen") else {
        return 0.0;
    };
    let span = FacePoints::of_template(x).frame().1;
    let ((_, _, forward), _) = FacePoints::of_template(x).frame();
    let inner_part = |v: usize| {
        matches!(
            Part::of_vertex(v as u32),
            Part::MouthSocket | Part::GumsTongue | Part::Teeth
        )
    };
    let warp_of = |widen: bool| {
        let moves: Vec<(V3, V3)> = landmark_moves_with(x, to, widen)
            .into_iter()
            .map(|(v, d)| (x[v as usize], d))
            .collect();
        Warp::through(&moves, WARP_SIGMA_CM)
    };
    let (outer, inner) = (warp_of(true), warp_of(false));
    let warp_for = |v: usize| if inner_part(v) { &inner } else { &outer };
    let skin = template.position_triangles(|v| Part::of_vertex(v) == Part::Skin);
    let inner_verts: Vec<u32> = (0..x.len() as u32)
        .filter(|v| inner_part(*v as usize))
        .collect();
    let mut worst = 0.0f32;
    for open in [0.0f32, 1.0] {
        let posed: Vec<V3> = x
            .iter()
            .enumerate()
            .map(|(v, p)| {
                let q = v3::add(*p, v3::scale(jaw.get(v).copied().unwrap_or([0.0; 3]), open));
                v3::add(q, warp_for(v).at(q))
            })
            .collect();
        let grid = TriGrid::new(&posed, &skin);
        let depth = crate::insert::poke_depth(
            &posed,
            &grid,
            inner_verts.iter().copied(),
            forward,
            0.6 * span,
        );
        worst = worst.max(depth / span);
    }
    worst
}

/// The template hash a head's cache entry records: the plain template's, or for an orc that
/// combined with [`VARIANT_VERSION`].
pub fn template_hash(stem: &str, template: u64) -> u64 {
    if is_orcish(stem) {
        sf_face::track::fnv1a64(format!("{template:016x} orc {VARIANT_VERSION}").as_bytes())
    } else {
        template
    }
}

/// A connected piece of [`Host::smooth`] (triangles sharing a vertex).
#[derive(Clone, Debug)]
pub struct Piece {
    pub triangles: Vec<usize>,
    /// Centre and extent in the face frame over the nose tip, head widths.
    pub centre: V3,
    pub lo: V3,
    pub hi: V3,
}

fn root(parent: &mut [usize], mut v: usize) -> usize {
    while parent[v] != v {
        parent[v] = parent[parent[v]];
        v = parent[v];
    }
    v
}

/// The texture islands of the host's face surface, largest first: triangles joined across an
/// edge whose two ends carry the same texture coordinates on both sides. A tusk is modelled
/// into the face's mesh (the HD heads are one connected piece) but painted from its own island.
pub fn uv_islands(host: &Host) -> Vec<Piece> {
    let s = &host.smooth;
    let n = s.triangles.len();
    let mut parent: Vec<usize> = (0..n).collect();
    let uv = |t: usize, v: u32| -> Option<[f32; 2]> {
        let k = s.triangles.get(t)?.iter().position(|x| *x == v)?;
        s.corner_uv.get(3 * t + k).copied()
    };
    let mut edges: std::collections::BTreeMap<(u32, u32), Vec<usize>> = Default::default();
    for (t, tri) in s.triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            edges.entry((a.min(b), a.max(b))).or_default().push(t);
        }
    }
    let same = |a: Option<[f32; 2]>, b: Option<[f32; 2]>| match (a, b) {
        (Some(a), Some(b)) => (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4,
        _ => false,
    };
    for ((a, b), ts) in &edges {
        for i in 0..ts.len() {
            for j in i + 1..ts.len() {
                let (t, u) = (ts[i], ts[j]);
                if same(uv(t, *a), uv(u, *a)) && same(uv(t, *b), uv(u, *b)) {
                    let (rt, ru) = (root(&mut parent, t), root(&mut parent, u));
                    if rt != ru {
                        parent[ru] = rt;
                    }
                }
            }
        }
    }
    let mut by_root: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for t in 0..n {
        let r = root(&mut parent, t);
        by_root.entry(r).or_default().push(t);
    }
    describe(host, by_root.into_values().collect())
}

/// The connected pieces of the host's face surface, largest first.
pub fn pieces(host: &Host) -> Vec<Piece> {
    let s = &host.smooth;
    let n = s.positions.len();
    let mut parent: Vec<usize> = (0..n).collect();
    for t in &s.triangles {
        let a = root(&mut parent, t[0] as usize);
        for k in 1..3 {
            let b = root(&mut parent, t[k] as usize);
            if a != b {
                parent[b] = a;
            }
        }
    }
    let mut by_root: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for (i, t) in s.triangles.iter().enumerate() {
        let r = root(&mut parent, t[0] as usize);
        by_root.entry(r).or_default().push(i);
    }
    describe(host, by_root.into_values().collect())
}

/// Triangle sets as [`Piece`]s (centre and extent in the face frame), largest first.
fn describe(host: &Host, sets: Vec<Vec<usize>>) -> Vec<Piece> {
    let s = &host.smooth;
    let axes = Axes::of(host);
    let nose = host.rig.landmarks.nose_tip.pos;
    let mut out: Vec<Piece> = sets
        .into_iter()
        .map(|triangles| {
            let mut lo = [f32::MAX; 3];
            let mut hi = [f32::MIN; 3];
            let mut sum = [0.0f32; 3];
            let mut count = 0.0f32;
            for &t in &triangles {
                for v in s.triangles[t] {
                    let p = axes.local(nose, s.positions[v as usize]);
                    for k in 0..3 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                    sum = v3::add(sum, p);
                    count += 1.0;
                }
            }
            Piece {
                triangles,
                centre: v3::scale(sum, 1.0 / count.max(1.0)),
                lo,
                hi,
            }
        })
        .collect();
    out.sort_by_key(|p| std::cmp::Reverse(p.triangles.len()));
    out
}

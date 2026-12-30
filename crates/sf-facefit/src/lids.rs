// SPDX-License-Identifier: GPL-3.0-or-later
//! The eyes after the fit (FACE-02-12, FACE-02-13): rigid eye units on the painted eyes, rigid
//! eyeballs that stay inside the skin while they turn, and eyelids that close completely over
//! them.
//!
//! The fit's smooth field moves every template vertex, the eyeballs included, so a fitted
//! eyeball is a slightly squashed template eyeball and the lids it carries no longer match it.
//! These are repaired here, per head, with numbers that are **ours**:
//!
//! 0. Each eye region - eyeball, socket, lashes and both lids up to the crease - is the
//!    template's own under one similarity, placed on the painted eye, with its shape deltas
//!    under the same map ([`rigid_eye_regions`]); a small rest closure ([`REST_CLOSURE`] of the
//!    blink) lowers the upper lid to the painted eye's opening.
//! 1. Each eyeball is replaced by the template's own eyeball under the similarity transform
//!    closest to its fitted vertices, then pulled back along the face's forward axis and shrunk
//!    about its centre by the least amount for which no eyeball point pierces the skin (stands
//!    outside it by more than [`PIERCE_TOLERANCE`]) at the sampled gazes. The lid margins
//!    ([`MARGIN_RINGS`] rings of the eye opening) rest on the eyeball by design and do not count.
//! 2. `eyeBlink` is stretched on the lids (the [`LID_RINGS`] rings around the eye opening, with a
//!    falloff) by the least factor for which no eyeball point is seen at `eyeBlink` 1 from the
//!    front or three-quarter cameras. The eye opening's own loop is the lid's inner edge against
//!    the eyeball, not its visible front edge: the blink closes the front skin over it, so the
//!    measure is what a camera sees, not where the loop goes. On the rigid unit the template's
//!    own blink leaves only the crack between the two margins (a 0.2 stretch closes it); no lid
//!    vertex is pushed on its own (FACE-02-12's push left a jagged margin). Smoothing the blink
//!    deltas against the wavy closed edge (FACE-02-16) was dropped: even when no vertex closed
//!    less than before, the full-scene eye check failed on 7 of 166 heads that pass without it.

use std::collections::BTreeMap;

use sf_face::overrides::EyeballEdit;
use sf_face::v3::{self, V3};

use crate::features;
use crate::fit::Fit;
use crate::ict::{boundary_loops, rings_from, Part, Template};
use crate::slant::{LidMap, Opening};
use crate::solve::{apply_similarity, similarity};
use crate::surface::{orient, vertex_normals, TriGrid};

/// Rings from the eye opening over which the blink stretch fades (ours: about the lid's width
/// between margin and crease on the template).
pub const LID_RINGS: u32 = 8;
/// Rings of the eye opening that rest on the eyeball by design (the template's own contact,
/// FACE-02-10: ~1 mm).
pub const MARGIN_RINGS: u32 = 2;
/// How far an eyeball point may stand outside the skin, head widths (ours: ~0.15 mm).
pub const PIERCE_TOLERANCE: f32 = 0.001;
/// The gaze limit the eyeballs must turn to (FACE-02-11 8: the driver clamps to 0.55 rad).
pub const GAZE_LIMIT: f32 = 0.55;
/// The largest blink stretch tried, and its step (ours).
pub const MAX_STRETCH: f32 = 0.6;
pub const STRETCH_STEP: f32 = 0.05;
/// The stretch stops once the three cameras together see at most this many points of one
/// eyeball (ours). A few points at a corner do not go away
/// with more stretch; chasing them doubled the stretch and the closed lid bulged (FACE-02-13).
/// FACE-02-21: 2, not 3. The gate allows 5 points over both eyes and the three cameras
/// (`pipeline::MAX_BLINK_SEEN`), so 3 per eye let a sealed head end at 6 and fail (10 of the
/// 166 heads failed at exactly 6).
pub const SEAL_TOLERANCE: usize = 2;

/// What the eyeball repair did to one eye.
#[derive(Clone, Copy, Debug, Default)]
pub struct EyeballFix {
    /// RMS distance of the fitted eyeball from the rigid one, head widths.
    pub rigid_rms: f32,
    /// How far it was pulled back (head widths) and shrunk (1 = not).
    pub back: f32,
    pub scale: f32,
    /// The deepest eyeball point outside the skin over the gaze samples, before and after
    /// (head widths).
    pub pierce_before: f32,
    pub pierce_after: f32,
}

/// What the lid seal did to one eye.
#[derive(Clone, Copy, Debug, Default)]
pub struct LidSeal {
    /// Eyeball points seen at `eyeBlink` 1 (the three cameras summed), before and after.
    pub seen_before: usize,
    pub seen_after: usize,
    /// The blink stretch on the lids (0 = none).
    pub stretch: f32,
}

/// The gaze samples (yaw, pitch) the eyes are checked at.
pub fn gaze_samples() -> Vec<(f32, f32)> {
    let g = GAZE_LIMIT;
    let d = g * std::f32::consts::FRAC_1_SQRT_2;
    vec![
        (0.0, 0.0),
        (g, 0.0),
        (-g, 0.0),
        (0.0, g),
        (0.0, -g),
        (d, d),
        (d, -d),
        (-d, d),
        (-d, -d),
    ]
}

fn turn(p: V3, centre: V3, up: V3, side: V3, yaw: f32, pitch: f32) -> V3 {
    let q = v3::rotate_about(p, centre, up, yaw);
    v3::rotate_about(q, centre, side, -pitch)
}

/// The three cameras the eyes are checked from (directions from the head to the camera): front
/// and three-quarter to either side.
pub fn eye_cameras(forward: V3, side: V3) -> [V3; 3] {
    [
        forward,
        v3::normalize(v3::add(forward, v3::scale(side, 0.75))),
        v3::normalize(v3::sub(forward, v3::scale(side, 0.75))),
    ]
}

/// How many of `points` (on an eyeball about `centre`) a camera along `towards` sees past
/// `occluders`: each point facing the camera casts a ray toward it.
pub fn seen(points: &[V3], centre: V3, occluders: &TriGrid, towards: V3, hw: f32) -> usize {
    let dir = v3::normalize(towards);
    points
        .iter()
        .filter(|p| v3::dot(v3::normalize(v3::sub(**p, centre)), dir) >= 0.2)
        .filter(|p| {
            occluders
                .ray_ahead(v3::add(**p, v3::scale(dir, 1e-4 * hw)), dir, 0.6 * hw)
                .is_none()
        })
        .count()
}

/// The skin an eyeball must stay inside: positions, the triangles away from the eye openings'
/// margins, outward normals, and which triangles touch the margin region's edge.
struct Skin {
    grid: TriGrid,
    normals: Vec<V3>,
    near_margin: Vec<bool>,
    triangles: Vec<[u32; 3]>,
}

impl Skin {
    fn new(positions: &[V3], triangles: &[[u32; 3]], eye_loops: &[u32], forward: V3) -> Self {
        let rings = rings_from(eye_loops, triangles, positions.len(), MARGIN_RINGS + 2);
        let ring = |v: u32| rings.get(v as usize).copied().unwrap_or(u32::MAX);
        let kept: Vec<[u32; 3]> = triangles
            .iter()
            .filter(|t| t.iter().all(|v| ring(*v) > MARGIN_RINGS))
            .copied()
            .collect();
        let near_margin = kept
            .iter()
            .map(|t| t.iter().any(|v| ring(*v) <= MARGIN_RINGS + 1))
            .collect();
        let mut normals = vertex_normals(positions, triangles);
        orient(&mut normals, positions, |_| forward);
        Self {
            grid: TriGrid::new(positions, &kept),
            normals,
            near_margin,
            triangles: kept,
        }
    }

    /// How far the deepest of `points` stands outside the skin (head widths); points whose
    /// closest skin lies at the margin region's edge are not judged.
    fn pierce(&self, points: impl Iterator<Item = V3>, hw: f32) -> f32 {
        let mut worst = 0.0f32;
        for p in points {
            let Some(h) = self.grid.nearest(p, 0.05 * hw) else {
                continue;
            };
            if self.near_margin.get(h.triangle).copied().unwrap_or(true) {
                continue;
            }
            let Some(t) = self.triangles.get(h.triangle) else {
                continue;
            };
            let mut n = [0.0f32; 3];
            for k in 0..3 {
                n = v3::add(n, v3::scale(self.normals[t[k] as usize], h.bary[k]));
            }
            let out = v3::dot(v3::sub(p, h.point), v3::normalize(n));
            worst = worst.max(out);
        }
        worst / hw
    }
}

/// The eyeball's turning centre: the centre of the sphere through its back half (the sclera;
/// the cornea's bulge and the dense iris would pull a vertex mean forward, and an eye turned
/// about a point in front of its centre swings out of its socket). Falls back to the mean.
pub fn eyeball_centre(points: &[V3], forward: V3) -> V3 {
    let n = points.len().max(1) as f32;
    let mean = v3::scale(points.iter().fold([0.0; 3], |a, p| v3::add(a, *p)), 1.0 / n);
    // The back half's outer points: of two concentric shells (ICT's clear shell over the ball),
    // only the outer one, so the fit sees one sphere.
    let mut back: Vec<V3> = points
        .iter()
        .map(|p| v3::sub(*p, mean))
        .filter(|d| v3::dot(*d, forward) < 0.0)
        .collect();
    let mut radii: Vec<f32> = back.iter().map(|d| v3::len(*d)).collect();
    radii.sort_by(f32::total_cmp);
    let median = radii.get(radii.len() / 2).copied().unwrap_or(0.0);
    back.retain(|d| v3::len(*d) >= median);
    if back.len() < 8 {
        return mean;
    }
    // |p|^2 = 2 c.p + k, least squares in (c, k).
    let mut a = [0.0f64; 16];
    let mut b = [0.0f64; 4];
    for p in &back {
        let row = [
            2.0 * f64::from(p[0]),
            2.0 * f64::from(p[1]),
            2.0 * f64::from(p[2]),
            1.0,
        ];
        let rhs = f64::from(v3::dot(*p, *p));
        for i in 0..4 {
            b[i] += row[i] * rhs;
            for j in 0..4 {
                a[i * 4 + j] += row[i] * row[j];
            }
        }
    }
    match crate::solve::cholesky_solve(4, &a, &b) {
        Ok(x) if x.len() == 4 && x.iter().all(|v| v.is_finite()) => {
            v3::add(mean, [x[0] as f32, x[1] as f32, x[2] as f32])
        }
        _ => mean,
    }
}

/// The rigid eye unit's extent around the eyeball centre, in eye-opening widths in the face
/// plane (ours: the core holds the lids up to the crease and the corners, about half a width
/// out; the brow and the cheek lie in the fade).
pub const REGION_CORE: f32 = 0.62;
pub const REGION_FADE: f32 = 1.15;
/// The unit's scale relative to the global fit is held to this range (ours).
pub const REGION_SCALE: (f32, f32) = (0.85, 1.2);
/// A painted eye further than this from the unit's centre in the face plane is a bad find and
/// is not followed (head widths, ours: a third of an eye's width).
pub const PAINTED_MAX_SHIFT: f32 = 0.06;
/// The share of `eyeBlink` the rest pose holds (ours): ICT's neutral eye is wide open, the
/// painted eyes of the game's heads show the iris under the upper lid with little white above
/// it; the open template eye read as staring (FACE-02-12's sheets).
pub const REST_CLOSURE: f32 = 0.22;
/// The `eyeLookUp` weight at which the rest closure is lifted off the upper lid: the driver's
/// weight at its gaze limit (FACE-02-11 8).
pub const LOOK_UP_FULL: f32 = 0.8;

/// What the rigid eye unit did to one eye.
#[derive(Clone, Copy, Debug, Default)]
pub struct EyeRegion {
    /// The unit's scale over the global fit's (1 = the same).
    pub scale: f32,
    /// How far the unit moved in the face plane onto the painted eye (head widths).
    pub shift: f32,
    /// The template eye opening's width (corner to corner) on the host, head widths.
    pub width: f32,
    /// RMS distance of the fitted core skin from the rigid unit, head widths (how much the
    /// fit's field had bent the eye).
    pub bend_rms: f32,
    /// Vertices in the core / in the fade.
    pub core: usize,
    pub fade: usize,
    /// The share of the blink baked into the rest pose.
    pub rest_closure: f32,
    /// How far the lids are turned to the painted slant (radians, the outer corner up) and drawn
    /// out in length and height ([`crate::slant`]; 0, 0 and 0 on a head without one).
    pub slant: [f32; 3],
}

/// The parts that belong to eye `k` (0 = ICT's left) besides the skin around it.
fn eye_part(k: usize, p: Part) -> bool {
    if k == 0 {
        matches!(
            p,
            Part::EyeballL
                | Part::EyeSocketL
                | Part::LashesL
                | Part::LacrimalL
                | Part::EyeBlendL
                | Part::EyeOcclusionL
        )
    } else {
        matches!(
            p,
            Part::EyeballR
                | Part::EyeSocketR
                | Part::LashesR
                | Part::LacrimalR
                | Part::EyeBlendR
                | Part::EyeOcclusionR
        )
    }
}

/// Step 0 (FACE-02-13): each eye becomes a **rigid unit**. The fit's smooth field bends the
/// template around a coarse host, so the lids it carries no longer match the eyeball they close
/// over (FACE-02-12 had to stretch the blink and push lid vertices out). Instead the eye region
/// (the eyeball, its socket and lashes, and the skin of both lids up to the crease,
/// [`REGION_CORE`] eye widths from the eyeball centre) is the template's own (identity
/// applied) under one similarity: the global fit's rotation, the scale that best matches the
/// fitted skin there, placed on the painted eye's centre in the face plane and at the fitted
/// depth. Its shape deltas are the template's under the same linear map, so `eyeBlink`,
/// `eyeSquint`, `eyeWide` and `eyeLook*` close and follow the eyeball as ICT made them. Out to
/// [`REGION_FADE`] the unit fades into the fitted face (positions and deltas alike), and the
/// skin there absorbs the difference; the outer border's six rings never move.
pub fn rigid_eye_regions(
    template: &Template,
    fit: &mut Fit,
    shapes: &mut BTreeMap<String, Vec<V3>>,
    forward: V3,
    up: V3,
    side: V3,
    slant: Option<&Opening>,
) -> [EyeRegion; 2] {
    let hw = fit.head_width;
    let mut out = [EyeRegion::default(); 2];
    if std::env::var_os("NO_EYE_UNIT").is_some() {
        return out;
    }
    let loops = boundary_loops(&fit.narrow_triangles);
    let linear = crate::field::scale_m(&fit.rotation, fit.scale);
    let n = fit.positions.len().min(fit.identity.len());
    for k in 0..2 {
        let ball_part = if k == 0 {
            Part::EyeballL
        } else {
            Part::EyeballR
        };
        let ball: Vec<V3> = (0..n)
            .filter(|v| Part::of_vertex(*v as u32) == ball_part)
            .map(|v| fit.identity[v])
            .collect();
        if ball.len() < 8 {
            continue;
        }
        let centre = eyeball_centre(&ball, forward);
        let Some(opening) = loops.iter().skip(1).min_by(|a, b| {
            let d = |l: &Vec<u32>| {
                let c = l.iter().fold([0.0; 3], |s, v| {
                    v3::add(
                        s,
                        fit.identity.get(*v as usize).copied().unwrap_or([0.0; 3]),
                    )
                });
                v3::len(v3::sub(v3::scale(c, 1.0 / l.len().max(1) as f32), centre))
            };
            d(a).total_cmp(&d(b))
        }) else {
            continue;
        };
        let across: Vec<f32> = opening
            .iter()
            .filter_map(|v| fit.identity.get(*v as usize))
            .map(|p| v3::dot(*p, side))
            .collect();
        let width = across.iter().copied().fold(f32::MIN, f32::max)
            - across.iter().copied().fold(f32::MAX, f32::min);
        if width.is_nan() || width <= 1e-6 {
            continue;
        }
        // The face-plane distance from the eyeball centre in opening widths.
        let planar = |p: V3| {
            let d = v3::sub(p, centre);
            (v3::dot(d, side).powi(2) + v3::dot(d, up).powi(2)).sqrt() / width
        };
        let rim = |v: usize| {
            fit.rings
                .get(v)
                .map_or(1.0, |r| v3::smoothstep(0.0, 6.0, (*r).min(99) as f32))
        };
        let weight: Vec<f32> = (0..n)
            .map(|v| {
                let part = Part::of_vertex(v as u32);
                if eye_part(k, part) {
                    1.0
                } else if part == Part::Skin {
                    rim(v)
                        * (1.0 - v3::smoothstep(REGION_CORE, REGION_FADE, planar(fit.identity[v])))
                } else {
                    0.0
                }
            })
            .collect();
        // The scale and depth that best match the fitted core skin (uniform scale, the fit's
        // rotation).
        // Without the skin trimmed where the host has none (FACE-02-33): it has no fit.
        let core: Vec<usize> = (0..n)
            .filter(|v| {
                Part::of_vertex(*v as u32) == Part::Skin
                    && !fit.trimmed.get(*v).copied().unwrap_or(false)
                    && planar(fit.identity[*v]) <= REGION_CORE
            })
            .collect();
        if core.len() < 8 {
            continue;
        }
        let mean = |pts: &mut dyn Iterator<Item = V3>| {
            let (mut s, mut c) = ([0.0f32; 3], 0usize);
            for p in pts {
                s = v3::add(s, p);
                c += 1;
            }
            v3::scale(s, 1.0 / c.max(1) as f32)
        };
        let a_mean = mean(&mut core.iter().map(|v| fit.identity[*v]));
        let b_mean = mean(&mut core.iter().map(|v| fit.positions[*v]));
        let (mut num, mut den) = (0.0f32, 0.0f32);
        for v in &core {
            let a = v3::sub(fit.identity[*v], a_mean);
            let b = v3::sub(fit.positions[*v], b_mean);
            num += v3::dot(a, b);
            den += v3::dot(a, a);
        }
        let s = (num / den.max(1e-12)).clamp(REGION_SCALE.0, REGION_SCALE.1);
        // Where the template's eyeball centre lands under the best match.
        let mut target = v3::add(b_mean, v3::scale(v3::sub(centre, a_mean), s));
        // Onto the painted eye, in the face plane.
        let painted = fit
            .eyes
            .iter()
            .min_by(|a, b| {
                v3::len(v3::sub(a.position, target))
                    .total_cmp(&v3::len(v3::sub(b.position, target)))
            })
            .map(|e| {
                let lift = if e.paired {
                    features::PAIR_LIFT * hw
                } else {
                    0.0
                };
                v3::add(e.position, v3::scale(up, lift))
            });
        if let Some(p) = painted.filter(|_| std::env::var_os("NO_ALIGN").is_none()) {
            let d = v3::sub(p, target);
            let shift = v3::add(
                v3::scale(side, v3::dot(d, side)),
                v3::scale(up, v3::dot(d, up)),
            );
            if v3::len(shift) < PAINTED_MAX_SHIFT * hw {
                target = v3::add(target, shift);
                out[k].shift = v3::len(shift) / hw;
            }
        }
        // The painted slant (FACE-02-64): the unit's lids go round the eyeball to the painted
        // corners.
        let map = slant.map(|o| {
            let loop_points: Vec<V3> = opening
                .iter()
                .filter_map(|v| fit.identity.get(*v as usize))
                .map(|p| v3::add(target, v3::scale(v3::sub(*p, centre), s)))
                .collect();
            LidMap::onto(o, &loop_points, target, [forward, up, side], hw)
        });
        if let Some(m) = &map {
            out[k].slant = [m.tilt, m.longer, m.taller];
        }
        let eye_up = map.map_or(up, |m| m.eye_up());
        let rigid = |y: V3| v3::add(target, v3::scale(v3::sub(y, centre), s));
        let mut bend = 0.0f32;
        for v in &core {
            bend += v3::len(v3::sub(rigid(fit.identity[*v]), fit.positions[*v])).powi(2);
        }
        out[k].bend_rms = (bend / core.len() as f32).sqrt() / hw;
        // The deltas: the template's own under the unit's linear map.
        for (name, d) in shapes.iter_mut() {
            let Some(t) = template.shapes.get(name) else {
                continue;
            };
            for (v, x) in d.iter_mut().enumerate().take(n) {
                let w = weight[v];
                if w <= 0.0 {
                    continue;
                }
                let own = t.get(v).copied().unwrap_or([0.0; 3]);
                let r = v3::scale(crate::field::mul_v(&linear, own), s);
                *x = v3::add(*x, v3::scale(v3::sub(r, *x), w));
            }
        }
        for v in 0..n {
            let w = weight[v];
            if w <= 0.0 {
                continue;
            }
            let p = fit.positions[v];
            fit.positions[v] = v3::add(p, v3::scale(v3::sub(rigid(fit.identity[v]), p), w));
            if w >= 1.0 {
                out[k].core += 1;
            } else {
                out[k].fade += 1;
            }
        }
        if let Some(m) = &map {
            // How far a vertex goes along: by its distance from the opening, in its widths; not
            // past the middle between the two eyes.
            let points = |l: &[u32]| -> Vec<V3> {
                l.iter()
                    .filter_map(|v| fit.identity.get(*v as usize))
                    .copied()
                    .collect()
            };
            let rim_points = points(opening);
            let other_ball = if k == 0 {
                Part::EyeballR
            } else {
                Part::EyeballL
            };
            let other: Vec<V3> = (0..n)
                .filter(|v| Part::of_vertex(*v as u32) == other_ball)
                .map(|v| fit.identity[v])
                .collect();
            let other = eyeball_centre(&other, forward);
            let between = v3::len(v3::sub(other, centre)).max(1e-6);
            let toward = v3::scale(v3::sub(other, centre), 1.0 / between);
            let far: Vec<f32> = (0..n)
                .map(|v| match Part::of_vertex(v as u32) {
                    p if p == ball_part => f32::MAX,
                    p if eye_part(k, p) => 0.0,
                    Part::Skin if planar(fit.identity[v]) < 2.0 => rim_points
                        .iter()
                        .map(|q| v3::len(v3::sub(fit.identity[v], *q)) / width)
                        .fold(f32::MAX, f32::min),
                    _ => f32::MAX,
                })
                .collect();
            let hold: Vec<f32> = (0..n)
                .map(|v| {
                    let along = v3::dot(v3::sub(fit.identity[v], centre), toward) / between;
                    rim(v) * (1.0 - v3::smoothstep(0.32, 0.46, along))
                })
                .collect();
            m.turn(fit, shapes, opening, &far, &hold);
        }
        // The rest closure: this eye's own blink (the one that moves its core most), a share
        // of it baked into the rest pose, the rest of it left to the shape, so `eyeBlink` 1
        // still closes exactly as before.
        let travel = |name: &str| -> f32 {
            shapes.get(name).map_or(0.0, |d| {
                core.iter()
                    .map(|v| d.get(*v).map_or(0.0, |x| v3::len(*x)))
                    .sum()
            })
        };
        let blink = if travel("eyeBlink_L") >= travel("eyeBlink_R") {
            "eyeBlink_L"
        } else {
            "eyeBlink_R"
        };
        let mut rest: Vec<V3> = Vec::new();
        if let Some(d) = shapes.get_mut(blink) {
            rest = d.iter().map(|x| v3::scale(*x, REST_CLOSURE)).collect();
            for (v, x) in d.iter_mut().enumerate().take(n) {
                fit.positions[v] = v3::add(fit.positions[v], v3::scale(*x, REST_CLOSURE));
                *x = v3::scale(*x, 1.0 - REST_CLOSURE);
            }
            out[k].rest_closure = REST_CLOSURE;
        }
        // The look up lifts the upper lid with the eye: the rest closure comes off the upper
        // lid as the gaze rises, and as much again above the template's open lid, at the
        // driver's gaze limit (`eyeLookUp` 0.8; ICT's own look-up lift is for a smaller turn
        // than the driver's 0.55 rad, the iris stayed under the lid).
        let look_up = blink.replace("eyeBlink", "eyeLookUp");
        if let Some(d) = shapes.get_mut(&look_up) {
            for (v, x) in d.iter_mut().enumerate().take(n) {
                let Some(r) = rest.get(v) else {
                    continue;
                };
                let height = v3::dot(v3::sub(fit.positions[v], target), eye_up) / width;
                let upper = v3::smoothstep(-0.05, 0.05, height);
                *x = v3::sub(*x, v3::scale(*r, 2.0 * upper / LOOK_UP_FULL));
            }
        }
        out[k].scale = s;
        out[k].width = width * s / hw;
    }
    out
}

/// Step 1: rigid eyeballs inside the skin. Changes the eyeball vertices of `fit.positions`.
/// An eyeball edit of the mesh's override (`edits`, left then right; FACE-02-22) fixes that
/// unit's placement instead of the search: back along `forward`, toward the face's midline
/// (`medial`), both in head widths, and its scale about its centre.
pub fn rigid_eyeballs(
    template: &Template,
    fit: &mut Fit,
    forward: V3,
    up: V3,
    side: V3,
    edits: [Option<EyeballEdit>; 2],
) -> [EyeballFix; 2] {
    let hw = fit.head_width;
    let mut out = [EyeballFix::default(); 2];
    // The face's midline: the landmarks are a symmetric set.
    let midline = {
        let n = fit.landmarks.len().max(1) as f32;
        let sum = fit
            .landmarks
            .iter()
            .fold([0.0f32; 3], |a, l| v3::add(a, l.target));
        v3::scale(sum, 1.0 / n)
    };
    let loops = boundary_loops(&fit.narrow_triangles);
    let eye_loop_vertices: Vec<u32> = loops.iter().skip(1).flatten().copied().collect();
    let skin = Skin::new(
        &fit.positions,
        &fit.narrow_triangles,
        &eye_loop_vertices,
        forward,
    );
    let neutral = template.neutral();
    for (k, part) in [Part::EyeballL, Part::EyeballR].into_iter().enumerate() {
        let ids: Vec<usize> = (0..fit.positions.len())
            .filter(|v| Part::of_vertex(*v as u32) == part)
            .collect();
        if ids.is_empty() {
            continue;
        }
        let from: Vec<V3> = ids.iter().map(|v| neutral[*v]).collect();
        let to: Vec<V3> = ids.iter().map(|v| fit.positions[*v]).collect();
        let Some((s, r, t)) = similarity(&from, &to) else {
            continue;
        };
        let rigid: Vec<V3> = from
            .iter()
            .map(|p| apply_similarity(s, &r, t, *p))
            .collect();
        let rms = (rigid
            .iter()
            .zip(&to)
            .map(|(a, b)| v3::dot(v3::sub(*a, *b), v3::sub(*a, *b)))
            .sum::<f32>()
            / ids.len() as f32)
            .sqrt();
        let centre = eyeball_centre(&rigid, forward);
        let worst = |pts: &[V3]| -> f32 {
            gaze_samples()
                .into_iter()
                .map(|(y, p)| skin.pierce(pts.iter().map(|q| turn(*q, centre, up, side, y, p)), hw))
                .fold(0.0f32, f32::max)
        };
        let before = worst(&to);
        if std::env::var_os("LIDS_DEBUG").is_some() {
            for (y, p) in gaze_samples() {
                let mut list: Vec<(f32, V3)> = rigid
                    .iter()
                    .map(|q| {
                        let t = turn(*q, centre, up, side, y, p);
                        (skin.pierce(std::iter::once(t), hw), t)
                    })
                    .filter(|x| x.0 > PIERCE_TOLERANCE)
                    .collect();
                list.sort_by(|a, b| b.0.total_cmp(&a.0));
                let rel = |t: V3| {
                    let d = v3::sub(t, centre);
                    format!(
                        "s{:.3} u{:.3} f{:.3}",
                        v3::dot(d, side) / hw,
                        v3::dot(d, up) / hw,
                        v3::dot(d, forward) / hw
                    )
                };
                eprintln!(
                    "eye {k} gaze ({y:.2},{p:.2}): {} piercing; worst {}",
                    list.len(),
                    list.iter()
                        .take(4)
                        .map(|(d, t)| format!("{d:.4} at {}", rel(*t)))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
        }
        // Toward the midline along the face's side axis.
        let medial_dir = if v3::dot(v3::sub(midline, centre), side) >= 0.0 {
            side
        } else {
            v3::scale(side, -1.0)
        };
        let place_at = |back: f32, scale: f32, medial: f32| -> Vec<V3> {
            rigid
                .iter()
                .map(|p| {
                    let q = v3::add(centre, v3::scale(v3::sub(*p, centre), scale));
                    let q = v3::add(q, v3::scale(medial_dir, medial * hw));
                    v3::sub(q, v3::scale(forward, back * hw))
                })
                .collect()
        };
        let place = |back: f32, scale: f32| place_at(back, scale, 0.0);
        if let Some(e) = edits.get(k).copied().flatten() {
            let (back, scale) = (e.back.unwrap_or(0.0), e.scale.unwrap_or(1.0));
            let placed = place_at(back, scale, e.medial.unwrap_or(0.0));
            let after = worst(&placed);
            for (v, p) in ids.iter().zip(placed) {
                fit.positions[*v] = p;
            }
            out[k] = EyeballFix {
                rigid_rms: rms / hw,
                back,
                scale,
                pierce_before: before,
                pierce_after: after,
            };
            continue;
        }
        // Ours: back by up to 2 % of a head width, shrink to 91 %; the cheapest that passes
        // (a step back costs like a 2.5 % shrink), else the least piercing.
        let mut best: Option<(f32, f32, f32, f32)> = None; // (cost, back, scale, pierce)
        let mut least = (0.0f32, 1.0f32, f32::MAX);
        for scale in [1.0f32, 0.97, 0.94, 0.91] {
            for step in 0..=10 {
                let back = step as f32 * 0.002;
                let cost = back / 0.002 + (1.0 - scale) / 0.025;
                if best.is_some_and(|b| b.0 <= cost) {
                    continue;
                }
                let w = worst(&place(back, scale));
                if w < least.2 {
                    least = (back, scale, w);
                }
                if w <= PIERCE_TOLERANCE {
                    best = Some((cost, back, scale, w));
                }
            }
        }
        let (back, scale, after) = best.map_or(least, |b| (b.1, b.2, b.3));
        for (v, p) in ids.iter().zip(place(back, scale)) {
            fit.positions[*v] = p;
        }
        out[k] = EyeballFix {
            rigid_rms: rms / hw,
            back,
            scale,
            pierce_before: before,
            pierce_after: after,
        };
    }
    out
}

/// The eye-opening loops of the insert's skin, as insert vertex lists in loop order, matched to
/// the eyes by nearness to `centres` (an empty list when no loop is near).
pub fn eye_loops(
    skin: &[[u32; 3]],
    source: &[u32],
    positions: &[V3],
    centres: [V3; 2],
) -> [Vec<u32>; 2] {
    let welded: Vec<[u32; 3]> = skin
        .iter()
        .map(|t| t.map(|v| source.get(v as usize).copied().unwrap_or(0)))
        .collect();
    let mut first: BTreeMap<u32, u32> = BTreeMap::new();
    for (i, s) in source.iter().enumerate() {
        first.entry(*s).or_insert(i as u32);
    }
    let loops: Vec<Vec<u32>> = boundary_loops(&welded)
        .into_iter()
        .map(|l| l.iter().filter_map(|s| first.get(s).copied()).collect())
        .collect();
    let centroid = |l: &Vec<u32>| {
        v3::scale(
            l.iter()
                .fold([0.0; 3], |a, v| v3::add(a, positions[*v as usize])),
            1.0 / l.len().max(1) as f32,
        )
    };
    let mut out = [Vec::new(), Vec::new()];
    for (k, c) in centres.iter().enumerate() {
        if let Some(l) = loops.iter().skip(1).min_by(|a, b| {
            v3::len(v3::sub(centroid(a), *c)).total_cmp(&v3::len(v3::sub(centroid(b), *c)))
        }) {
            out[k] = l.clone();
        }
    }
    out
}

/// The inputs of the lid seal for one insert.
pub struct Lids<'a> {
    pub positions: &'a [V3],
    pub source: &'a [u32],
    pub skin: &'a [[u32; 3]],
    pub loops: &'a [Vec<u32>; 2],
    pub eyeballs: [&'a [[u32; 3]]; 2],
    pub centres: [V3; 2],
    pub forward: V3,
    pub up: V3,
    pub side: V3,
    pub hw: f32,
}

/// Steps 2 and 3: seal `eyeBlink_L`/`eyeBlink_R` in `shapes` (per insert vertex deltas).
pub fn seal_blinks(lids: &Lids<'_>, shapes: &mut BTreeMap<String, Vec<V3>>) -> [LidSeal; 2] {
    let mut out = [LidSeal::default(); 2];
    let (side, hw) = (lids.side, lids.hw);
    let cameras = eye_cameras(lids.forward, side);
    // Rings from the eye openings over the welded skin (by source), back to insert vertices.
    let welded: Vec<[u32; 3]> = lids
        .skin
        .iter()
        .map(|t| t.map(|v| lids.source[v as usize]))
        .collect();
    let max_source = lids.source.iter().copied().max().unwrap_or(0) as usize + 1;
    for (k, name) in ["eyeBlink_L", "eyeBlink_R"].into_iter().enumerate() {
        let Some(base) = shapes.get(name).cloned() else {
            continue;
        };
        let seeds: Vec<u32> = lids.loops[k]
            .iter()
            .map(|v| lids.source[*v as usize])
            .collect();
        if seeds.len() < 4 {
            continue;
        }
        let rings = rings_from(&seeds, &welded, max_source, LID_RINGS);
        let weight: Vec<f32> = lids
            .source
            .iter()
            .map(|s| match rings.get(*s as usize) {
                Some(r) if *r <= LID_RINGS => {
                    1.0 - v3::smoothstep(0.0, (LID_RINGS + 1) as f32, *r as f32)
                }
                _ => 0.0,
            })
            .collect();
        let ball_ids: Vec<u32> = {
            let mut v: Vec<u32> = lids.eyeballs[k].iter().flatten().copied().collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let centre = lids.centres[k];
        let posed = |d: &[V3]| -> Vec<V3> {
            lids.positions
                .iter()
                .zip(d)
                .map(|(p, x)| v3::add(*p, *x))
                .collect()
        };
        // Seen at `eyeBlink` 1 from the three cameras, the eyeball straight: the driver brings
        // the eyes back to straight as the lid closes (`sf_face::synth::gaze_hold`), because a
        // cornea turned to the gaze limit stands through ICT's own closed lid.
        let count_seen = |d: &[V3]| -> usize {
            let pos = posed(d);
            let grid = TriGrid::new(&pos, lids.skin);
            let ball: Vec<V3> = ball_ids.iter().map(|v| pos[*v as usize]).collect();
            cameras
                .iter()
                .map(|c| seen(&ball, centre, &grid, *c, hw))
                .sum()
        };
        let stretched = |a: f32| -> Vec<V3> {
            base.iter()
                .zip(&weight)
                .map(|(d, w)| v3::scale(*d, 1.0 + a * w))
                .collect()
        };
        out[k].seen_before = count_seen(&base);
        let mut deltas = base.clone();
        if std::env::var_os("NO_SEAL").is_some() {
            out[k].seen_after = out[k].seen_before;
            continue;
        }
        if out[k].seen_before > SEAL_TOLERANCE {
            let steps = (MAX_STRETCH / STRETCH_STEP).round() as u32;
            for i in 1..=steps {
                let a = i as f32 * STRETCH_STEP;
                deltas = stretched(a);
                out[k].stretch = a;
                let n = count_seen(&deltas);
                if std::env::var_os("LIDS_DEBUG").is_some() {
                    eprintln!("seal eye {k}: stretch {a:.2} seen {n}");
                }
                if n <= SEAL_TOLERANCE {
                    break;
                }
            }
        }
        out[k].seen_after = count_seen(&deltas);
        shapes.insert(name.to_string(), deltas);
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Points on a sphere of radius `r` about `c`, in rings.
    fn sphere(c: V3, r: f32) -> Vec<V3> {
        let mut out = Vec::new();
        for i in 1..12 {
            let theta = std::f32::consts::PI * i as f32 / 12.0;
            for j in 0..16 {
                let phi = std::f32::consts::TAU * j as f32 / 16.0;
                out.push(v3::add(
                    c,
                    [
                        r * theta.sin() * phi.cos(),
                        r * theta.sin() * phi.sin(),
                        r * theta.cos(),
                    ],
                ));
            }
        }
        out
    }

    #[test]
    fn the_turning_centre_is_the_outer_spheres_not_the_vertex_mean() {
        let c = [1.0, 2.0, 3.0];
        let forward = [0.0, 0.0, 1.0];
        // An outer shell, a smaller inner ball and a dense cornea cap in front: the mean moves
        // forward, the sphere's centre does not.
        let mut pts = sphere(c, 1.0);
        pts.extend(sphere(c, 0.9));
        for k in 0..200 {
            let a = k as f32 * 0.37;
            pts.push(v3::add(c, [0.3 * a.cos() * 0.5, 0.3 * a.sin() * 0.5, 1.05]));
        }
        let mean = v3::scale(
            pts.iter().fold([0.0; 3], |a, p| v3::add(a, *p)),
            1.0 / pts.len() as f32,
        );
        assert!(mean[2] - c[2] > 0.1, "the cap pulls the mean forward");
        let got = eyeball_centre(&pts, forward);
        assert!(v3::len(v3::sub(got, c)) < 0.02, "{got:?}");
    }
}

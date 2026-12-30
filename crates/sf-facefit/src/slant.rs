// SPDX-License-Identifier: GPL-3.0-or-later
//! The elves' slanted eyes (FACE-02-64, ours; lane elfeyes183).
//!
//! The game paints every elf's eye long and slanted: a low inner corner, a round lower lid, a
//! high outer corner that runs out into the lash line. The template's opening is level, and
//! [`crate::lids::rigid_eye_regions`] only moved and scaled it. Here the painted opening is read
//! from the paint seen from in front (both eyes at once, as mirror images: [`read`]), and the
//! template's lids are turned and drawn out over the eyeball to it ([`LidMap`]). The map keeps
//! every point at its distance from the eyeball's centre, so the lids stay on the ball, and the
//! lid shapes go through the same map, so they close along the slant.

use std::collections::{BTreeMap, BTreeSet};

use sf_face::v3::{self, V3};

use crate::features;
use crate::fit::Fit;
use crate::host::Host;
use crate::ict::Part;
use crate::lids;
use crate::surface::TriGrid;

/// Is the mesh `stem` an elf's or a dark elf's? The race is a word of the name, as for the orcs
/// ([`crate::orc::is_orcish`]). The reading is made for how elves are painted (a dark lash line
/// round an open eye); on other faces it takes brows and lid folds for lids.
pub fn is_elfin(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    let mut words = lower.split('_');
    if words.next() != Some("figure") {
        return false;
    }
    let elfin = |w: Option<&str>| matches!(w, Some("elf" | "darkelf" | "sleepingelf"));
    match words.next() {
        Some("npc") => elfin(words.next()),
        w => elfin(w),
    }
}

/// The painted opening, both eyes alike (lengths in head widths, `tilt` in radians, the outer
/// corner up).
#[derive(Clone, Copy, Debug)]
pub struct Opening {
    /// Each eye's middle between its corners.
    pub centres: [V3; 2],
    pub length: f32,
    /// The largest height over and under the line between the corners.
    pub above: f32,
    pub below: f32,
    pub tilt: f32,
}

/// The picture of one eye: one sample every [`STEP`] head widths round the eye found, the nose
/// on the left.
const STEP: f32 = 0.002;
const HALF: (i32, i32) = (110, 70);
const SIZE: (usize, usize) = ((2 * HALF.0 + 1) as usize, (2 * HALF.1 + 1) as usize);
/// The contour: how many points a lid is sampled at, and how near the corners.
const POINTS: usize = 25;
const REACH: f32 = 0.9;

/// The shape searched for, in pixels: both centres, the length, the heights of the upper and the
/// lower lid, the tilt (degrees), and how far each lid's height leans to the outer corner.
type Shape = [f32; 10];
const FIRST: [f32; 10] = [4.0, 4.0, 4.0, 4.0, 8.0, 4.0, 4.0, 5.0, 0.2, 0.2];
const LEAST: Shape = [84.0, 46.0, 84.0, 46.0, 80.0, 10.0, 6.0, -20.0, -0.5, -0.6];
const MOST: Shape = [136.0, 94.0, 136.0, 94.0, 150.0, 36.0, 34.0, 45.0, 0.5, 0.6];

/// The slope of an eye's brightness, right and down, as shares of its skin's brightness.
struct Slopes {
    across: Vec<f32>,
    down: Vec<f32>,
}

impl Slopes {
    fn of(mut light: Vec<f32>) -> Slopes {
        let (w, h) = SIZE;
        // A 1.5-pixel blur: under a texel, over the bilinear steps.
        let kernel: Vec<f32> = (-5i32..=5).map(|i| (-(i * i) as f32 / 4.5).exp()).collect();
        let sum: f32 = kernel.iter().sum();
        for vertical in [false, true] {
            let from = light.clone();
            for (o, l) in light.iter_mut().enumerate() {
                let (x, y) = ((o % w) as i32, (o / w) as i32);
                *l = kernel
                    .iter()
                    .zip(-5i32..=5)
                    .map(|(k, d)| {
                        let (i, j) = if vertical { (x, y + d) } else { (x + d, y) };
                        let i = i.clamp(0, w as i32 - 1) as usize;
                        let j = j.clamp(0, h as i32 - 1) as usize;
                        k * from[j * w + i]
                    })
                    .sum::<f32>()
                    / sum;
            }
        }
        let mut middle: Vec<f32> = (30..110)
            .flat_map(|y| (40..180).map(move |x| y * w + x))
            .map(|o| light[o])
            .collect();
        middle.sort_by(f32::total_cmp);
        let scale = 1.0 / (middle.get(middle.len() / 2).copied().unwrap_or(0.5) + 0.08);
        let at = |x: usize, y: usize| light[y.min(h - 1) * w + x.min(w - 1)] * scale;
        let (mut across, mut down) = (Vec::with_capacity(w * h), Vec::with_capacity(w * h));
        for y in 0..h {
            for x in 0..w {
                across.push(0.5 * (at(x + 1, y) - at(x.saturating_sub(1), y)));
                down.push(0.5 * (at(x, y + 1) - at(x, y.saturating_sub(1))));
            }
        }
        Slopes { across, down }
    }

    /// The slope at `(x, y)` along `n`.
    fn along(&self, x: f32, y: f32, n: (f32, f32)) -> f32 {
        let (w, h) = SIZE;
        let (x, y) = (x.clamp(0.0, (w - 2) as f32), y.clamp(0.0, (h - 2) as f32));
        let (i, j) = (x as usize, y as usize);
        let (u, v) = (x - i as f32, y - j as f32);
        let at = |list: &[f32]| {
            let o = j * w + i;
            (list[o] * (1.0 - u) + list[o + 1] * u) * (1.0 - v)
                + (list[o + w] * (1.0 - u) + list[o + w + 1] * u) * v
        };
        at(&self.across) * n.0 + at(&self.down) * n.1
    }
}

/// How well a shape lies on both eyes' lids. Going out over the upper lid it grows brighter
/// (from the lash line, or a black eye, to the lid's skin); the lower lid is any edge (white to
/// lashes, iris or black to skin). With weak pulls to a common size and place (ours).
fn agrees(eyes: &[Slopes; 2], p: &Shape) -> f32 {
    let square = |v: f32| v * v;
    let (sin, cos) = p[7].to_radians().sin_cos();
    let half = 0.5 * p[4];
    let mut sum = 0.0f32;
    for (k, eye) in eyes.iter().enumerate() {
        let (cx, cy) = (p[2 * k], p[2 * k + 1]);
        for (height, sign, lean) in [(p[5], 1.0f32, p[8]), (p[6], -1.0, p[9])] {
            let mut lid = 0.0f32;
            for i in 0..POINTS {
                let s = REACH * (2.0 * i as f32 / (POINTS - 1) as f32 - 1.0);
                let x = s * half;
                let y = sign * height * (1.0 - s * s) * (1.0 + lean * s);
                let rise =
                    sign * height * (-2.0 * s * (1.0 + lean * s) + lean * (1.0 - s * s)) / half;
                let n = (1.0 + rise * rise).sqrt();
                let (nx, ny) = (-rise * sign / n, sign / n);
                let slope = eye.along(
                    cx + x * cos - y * sin,
                    cy - (x * sin + y * cos),
                    (nx * cos - ny * sin, -(nx * sin + ny * cos)),
                );
                lid += if sign > 0.0 {
                    slope.clamp(-0.04, 0.08)
                } else {
                    0.9 * slope.abs().min(0.08)
                };
            }
            sum += 0.5 * lid / POINTS as f32;
        }
        sum -= 0.0015 * (square(cx - 110.0) + square(cy - 72.0)) / 144.0;
    }
    sum - 0.003 * square((p[4] - 112.0) / 20.0)
        - 0.003 * square((p[5] + p[6] - 42.0) / 10.0)
        - 0.001 * square((p[7] - 10.0) / 20.0)
        - 0.004 * (square(p[8]) + square(p[9]))
}

/// The best shape: from twelve starts, each changed one number at a time in ever smaller steps.
fn search(eyes: &[Slopes; 2]) -> Shape {
    let mut best: Option<(f32, Shape)> = None;
    for tilt in [-10.0f32, 0.0, 10.0, 20.0, 30.0, 40.0] {
        for cy in [66.0f32, 78.0] {
            let mut p: Shape = [110.0, cy, 110.0, cy, 108.0, 20.0, 20.0, tilt, 0.0, 0.0];
            let mut score = agrees(eyes, &p);
            for finer in [1.0f32, 0.5, 0.25] {
                for _ in 0..40 {
                    let mut changed = false;
                    for i in 0..p.len() {
                        for sign in [1.0f32, -1.0] {
                            let mut q = p;
                            q[i] += sign * FIRST[i] * finer;
                            if q[i] < LEAST[i] || q[i] > MOST[i] {
                                continue;
                            }
                            let s = agrees(eyes, &q);
                            if s > score + 1e-7 {
                                (p, score, changed) = (q, s, true);
                            }
                        }
                    }
                    if !changed {
                        break;
                    }
                }
            }
            if best.is_none_or(|b| score > b.0) {
                best = Some((score, p));
            }
        }
    }
    best.map_or([0.0; 10], |b| b.1)
}

/// The face's side axis pointing away from the nose at `eye`.
pub fn outward(host: &Host, eye: V3, side: V3) -> V3 {
    let d = v3::sub(eye, host.rig.landmarks.nose_tip.pos);
    v3::scale(side, if v3::dot(d, side) < 0.0 { -1.0 } else { 1.0 })
}

/// Read the painted opening round the `eyes` found, in the axes `(forward, up, side)`. `None`
/// without a texture. `grid` is over [`Host::fit`].
pub fn read(host: &Host, grid: &TriGrid, eyes: [V3; 2], axes: [V3; 3]) -> Option<Opening> {
    let image = host.texture.as_ref()?;
    let hw = host.rig.head_width.max(1e-3);
    let [forward, up, side] = axes;
    let (w, h) = SIZE;
    let place = |k: usize, x: f32, y: f32| {
        let out = outward(host, eyes[k], side);
        v3::add(
            eyes[k],
            v3::add(
                v3::scale(out, (x - HALF.0 as f32) * STEP * hw),
                v3::scale(up, (HALF.1 as f32 - y) * STEP * hw),
            ),
        )
    };
    let slopes = [0usize, 1].map(|k| {
        let light: Vec<f32> = (0..w * h)
            .map(|o| {
                let p = place(k, (o % w) as f32, (o / w) as f32);
                let from = v3::add(p, v3::scale(forward, 0.5 * hw));
                grid.ray_ahead(from, v3::scale(forward, -1.0), hw)
                    .map_or(0.0, |hit| {
                        let uv = host.fit.uv_at(hit.triangle, hit.bary);
                        let c = image.sample_bilinear(uv[0], uv[1]);
                        0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
                    })
            })
            .collect();
        Slopes::of(light)
    });
    let p = search(&slopes);
    if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
        eprintln!(
            "painted opening (px of {STEP} hw): tilt {:.0} length {:.0} above {:.0} below {:.0} centres ({:.0}, {:.0}) ({:.0}, {:.0}) lean {:.1} {:.1}",
            p[7], p[4], p[5], p[6], p[0] - 110.0, 70.0 - p[1], p[2] - 110.0, 70.0 - p[3], p[8], p[9]
        );
    }
    Some(Opening {
        centres: [place(0, p[0], p[1]), place(1, p[2], p[3])],
        length: p[4] * STEP,
        above: p[5] * STEP,
        below: p[6] * STEP,
        tilt: p[7].to_radians(),
    })
}

/// The painted opening of an elf's eyes ([`is_elfin`]), read round where the eye units go
/// ([`crate::lids::rigid_eye_regions`]); `None` for every other head.
pub fn opening(host: &Host, fit: &Fit, axes: [V3; 3]) -> Option<Opening> {
    if !is_elfin(&host.stem) {
        return None;
    }
    let [forward, up, side] = axes;
    let eyes = [Part::EyeballL, Part::EyeballR].map(|part| {
        let ball: Vec<V3> = (0..fit.positions.len())
            .filter(|v| Part::of_vertex(*v as u32) == part)
            .map(|v| fit.positions[v])
            .collect();
        let centre = lids::eyeball_centre(&ball, forward);
        let planar = |p: V3| {
            let d = v3::sub(p, centre);
            v3::add(
                v3::scale(side, v3::dot(d, side)),
                v3::scale(up, v3::dot(d, up)),
            )
        };
        fit.eyes
            .iter()
            .map(|e| {
                let lift = if e.paired { features::PAIR_LIFT } else { 0.0 };
                planar(v3::add(e.position, v3::scale(up, lift * fit.head_width)))
            })
            .min_by(|a, b| v3::len(*a).total_cmp(&v3::len(*b)))
            .filter(|d| v3::len(*d) < lids::PAINTED_MAX_SHIFT * fit.head_width)
            .map_or(centre, |d| v3::add(centre, d))
    });
    let grid = TriGrid::new(&host.fit.positions, &host.fit.triangles);
    read(host, &grid, eyes, axes)
}

/// The lids' way round the eyeball: longer and taller by angle, then turned about the axis
/// through the eyeball's centre and the face's front.
#[derive(Clone, Copy, Debug)]
pub struct LidMap {
    pub centre: V3,
    /// Away from the nose, up, forward.
    pub axes: [V3; 3],
    pub tilt: f32,
    pub longer: f32,
    pub taller: f32,
}

/// The contour read runs along the outside of the painted lash line: the shares of its length
/// and height that are the open eye (ours, by eye on six elves).
const INSIDE_LASHES: (f32, f32) = (0.9, 0.7);
/// The share of the painted tilt the lids take (ours): the painted line's rise includes the
/// lashes' wing at the outer corner.
const TILT_SHARE: f32 = 0.8;
/// How much longer and taller than the template's own the lids may get (ours): past it the
/// corners leave the front of the eyeball.
pub const MOST_LONGER: f32 = 1.18;
pub const MOST_TALLER: f32 = 1.15;
/// How the turn fades out with the distance from the opening, and from where to where the skin
/// goes over from the eyeball's distance to the face's own depth (opening widths, ours).
const TURN: (f32, f32) = (0.05, 0.75);
const SLIDE: (f32, f32) = (0.05, 0.30);
/// The temple stays: round the eyeball's centre, outward from straight ahead (degrees, ours).
/// There a step along the face is a long way back, the normals came out uneven and the paint
/// fetched along them zigzagged (the druid's painted strand of hair).
const TEMPLE: (f32, f32) = (55.0, 95.0);
/// How often the depth correction is averaged with the neighbours' (ours).
const SLIDE_ROUNDS: usize = 6;

impl LidMap {
    /// The map from the template's opening (`rim`, placed round `centre`) to the painted one
    /// (head widths `hw`). The unit's place stays the painted eye's (FACE-02-53): moved on to
    /// the painted opening's middle it left the iris's paint, and the brow above it tore.
    pub fn onto(painted: &Opening, rim: &[V3], centre: V3, axes: [V3; 3], hw: f32) -> LidMap {
        let [forward, up, side] = axes;
        let [a, b] = painted.centres;
        let to = |c: V3| v3::len(v3::sub(c, centre));
        let (own, other) = if to(a) <= to(b) { (a, b) } else { (b, a) };
        let away = v3::dot(v3::sub(own, other), side);
        let out = v3::scale(side, if away < 0.0 { -1.0 } else { 1.0 });
        let span = |axis: V3| {
            rim.iter()
                .map(|p| v3::dot(v3::sub(*p, centre), axis))
                .fold((f32::MAX, f32::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)))
        };
        let (inner, outer) = span(out);
        let (low, high) = span(up);
        let radius = rim.iter().map(|p| to(*p)).sum::<f32>() / rim.len().max(1) as f32;
        let angle = |half: f32| (half / radius.max(1e-6)).clamp(0.0, 0.95).asin().max(1e-3);
        let length = painted.length * hw * INSIDE_LASHES.0;
        let height = (painted.above + painted.below) * hw * INSIDE_LASHES.1;
        let map = LidMap {
            centre,
            axes: [out, up, forward],
            tilt: painted.tilt * TILT_SHARE,
            longer: (angle(0.5 * length) / angle(0.5 * (outer - inner))).clamp(1.0, MOST_LONGER),
            taller: (height / ((high - low) * (1.0 - lids::REST_CLOSURE)).max(1e-6))
                .clamp(1.0, MOST_TALLER),
        };
        if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
            eprintln!(
                "lids onto it: tilt {:.0} longer {:.2} taller {:.2}, template {:.3} x {:.3} hw at radius {:.3}",
                map.tilt.to_degrees(), map.longer, map.taller, (outer - inner) / hw, (high - low) / hw, radius / hw
            );
        }
        map
    }

    /// Turn one eye's lids and the skin round them, rest pose and shape deltas alike. `far` is
    /// each vertex's distance from the opening (`rim`, its loop) in opening widths (`MAX`: not
    /// moved), `hold` 0 where the face's border keeps the vertex. The lids keep their distance
    /// from the eyeball; the skin further out slides over the face as it was, so nothing bulges.
    pub fn turn(
        &self,
        fit: &mut Fit,
        shapes: &mut BTreeMap<String, Vec<V3>>,
        rim: &[u32],
        far: &[f32],
        hold: &[f32],
    ) {
        let forward = self.axes[2];
        let share: Vec<f32> = far
            .iter()
            .zip(hold)
            .zip(&fit.positions)
            .map(|((f, h), p)| {
                let d = v3::sub(*p, self.centre);
                let round = v3::dot(d, self.axes[0]).atan2(v3::dot(d, forward));
                let temple = v3::smoothstep(TEMPLE.0, TEMPLE.1, round.to_degrees())
                    * v3::smoothstep(SLIDE.0, SLIDE.1, *f);
                h * (1.0 - v3::smoothstep(TURN.0, TURN.1, *f)) * (1.0 - temple)
            })
            .collect();
        // The face as it was, its opening closed by a cap over the eyeball.
        let mut points = fit.positions.clone();
        let mut triangles = fit.narrow_triangles.clone();
        let radius = rim
            .iter()
            .map(|v| v3::len(v3::sub(points[*v as usize], self.centre)))
            .sum::<f32>()
            / rim.len().max(1) as f32;
        let tip = points.len() as u32;
        points.push(v3::add(self.centre, v3::scale(forward, radius)));
        for (i, a) in rim.iter().enumerate() {
            triangles.push([*a, rim[(i + 1) % rim.len()], tip]);
        }
        let face = TriGrid::new(&points, &triangles);
        // How far each vertex goes back or forth on to the face, evened out along the skin: the
        // depth jumps where the lid's crease hides the skin behind it.
        let mut slide: BTreeMap<usize, f32> = BTreeMap::new();
        for (v, share) in share.iter().enumerate() {
            if *share <= 0.0 {
                continue;
            }
            let p = points[v];
            for d in shapes.values_mut() {
                if let Some(x) = d.get_mut(v) {
                    *x = v3::sub(self.at(v3::add(p, *x), *share), self.at(p, *share));
                }
            }
            let to = self.at(p, *share);
            let loose = v3::smoothstep(SLIDE.0, SLIDE.1, far[v]);
            if loose > 0.0 {
                // As deep under the face there as it was here: a lid's fold keeps its layers.
                let over = |q: V3| {
                    let from = v3::add(q, v3::scale(forward, 2.0 * radius));
                    face.ray_ahead(from, v3::scale(forward, -1.0), 4.0 * radius)
                        .map(|hit| v3::dot(v3::sub(hit.point, q), forward))
                };
                if let (Some(here), Some(there)) = (over(p), over(to)) {
                    slide.insert(v, (there - here) * loose);
                }
            }
            fit.positions[v] = to;
        }
        let mut next: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for t in &fit.narrow_triangles {
            for v in t.map(|v| v as usize) {
                if slide.contains_key(&v) {
                    next.entry(v)
                        .or_default()
                        .extend(t.iter().map(|o| *o as usize));
                }
            }
        }
        for _ in 0..SLIDE_ROUNDS {
            slide = next
                .iter()
                .map(|(v, list)| {
                    let sum: f32 = list
                        .iter()
                        .map(|o| slide.get(o).copied().unwrap_or(0.0))
                        .sum();
                    (*v, sum / list.len().max(1) as f32)
                })
                .collect();
        }
        for (v, d) in &slide {
            fit.positions[*v] = v3::add(fit.positions[*v], v3::scale(forward, *d));
        }
        let turned = unfold(&points, &mut fit.positions, &fit.narrow_triangles, |v| {
            share[v] > 0.0 && far[v] > SLIDE.0
        });
        if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
            eprintln!("lids turned: triangles turned over before and after the unfold {turned:?}");
        }
    }

    /// Up across the slanted slit.
    pub fn eye_up(&self) -> V3 {
        let (st, ct) = self.tilt.sin_cos();
        v3::sub(v3::scale(self.axes[1], ct), v3::scale(self.axes[0], st))
    }

    /// Where `p` goes; `share` 1 on the lids, falling to 0 where the face stays as it is.
    pub fn at(&self, p: V3, share: f32) -> V3 {
        if share <= 0.0 {
            return p;
        }
        let d = v3::sub(p, self.centre);
        let r = v3::len(d);
        if r < 1e-9 {
            return p;
        }
        let [x, y, z] = self.axes.map(|a| v3::dot(d, a));
        let yaw = x.atan2(z) * (1.0 + (self.longer - 1.0) * share);
        let pitch = (y / r).clamp(-1.0, 1.0).asin() * (1.0 + (self.taller - 1.0) * share);
        let (sp, cp) = pitch.sin_cos();
        let (sy, cy) = yaw.sin_cos();
        let (x, y, z) = (r * cp * sy, r * sp, r * cp * cy);
        let (st, ct) = (self.tilt * share).sin_cos();
        let moved = [x * ct - y * st, x * st + y * ct, z];
        self.axes
            .iter()
            .zip(moved)
            .fold(self.centre, |a, (axis, v)| v3::add(a, v3::scale(*axis, v)))
    }
}

/// How often [`unfold`] evens the moves out at most.
const UNFOLD_ROUNDS: usize = 60;

/// Even out how far neighbours moved (`from` to `to`) round every triangle the move turned over,
/// until none is, on the vertices `free` lets go. Returns how many were turned over at first and
/// at the end.
fn unfold(
    from: &[V3],
    to: &mut [V3],
    triangles: &[[u32; 3]],
    free: impl Fn(usize) -> bool,
) -> (usize, usize) {
    let near: Vec<[usize; 3]> = triangles
        .iter()
        .map(|t| t.map(|v| v as usize))
        .filter(|t| t.iter().any(|v| free(*v)))
        .collect();
    let mut next: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for t in &near {
        for v in t {
            next.entry(*v)
                .or_default()
                .extend(t.iter().copied().filter(|o| o != v));
        }
    }
    let normal =
        |p: &[V3], t: &[usize; 3]| v3::cross(v3::sub(p[t[1]], p[t[0]]), v3::sub(p[t[2]], p[t[0]]));
    let over = |to: &[V3]| -> Vec<usize> {
        (0..near.len())
            .filter(|i| {
                let (a, b) = (normal(from, &near[*i]), normal(to, &near[*i]));
                v3::dot(a, b) < 0.2 * v3::len(a) * v3::len(b)
            })
            .collect()
    };
    let mut turned = over(to);
    let first = turned.len();
    for _ in 0..UNFOLD_ROUNDS {
        if turned.is_empty() {
            break;
        }
        let mut round: BTreeSet<usize> = turned.iter().flat_map(|i| near[*i]).collect();
        let ring: Vec<usize> = round
            .iter()
            .filter_map(|v| next.get(v))
            .flatten()
            .copied()
            .collect();
        round.extend(ring);
        let evened: Vec<(usize, V3)> = round
            .iter()
            .filter(|v| free(**v))
            .filter_map(|v| {
                let list = next.get(v)?;
                let sum = list
                    .iter()
                    .fold([0.0f32; 3], |a, o| v3::add(a, v3::sub(to[*o], from[*o])));
                let mean = v3::scale(sum, 1.0 / list.len().max(1) as f32);
                let own = v3::sub(to[*v], from[*v]);
                Some((*v, v3::add(from[*v], v3::scale(v3::add(own, mean), 0.5))))
            })
            .collect();
        for (v, p) in evened {
            to[v] = p;
        }
        turned = over(to);
    }
    (first, turned.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elves_and_dark_elves_only() {
        for (stem, elf) in [
            ("figure_elf_druid_cold2", true),
            ("figure_npc_darkelf_sorcerer_fire", true),
            ("figure_npc_sleepingelf", true),
            ("figure_human_paladin_cold2", false),
            ("figure_animal_wolf_ice", false),
            ("figure_hero_female_head_bald", false),
        ] {
            assert_eq!(is_elfin(stem), elf, "{stem}");
        }
    }

    /// A drawn eye: a dark lash line round white and iris on skin.
    fn drawn(tilt: f32, length: f32) -> Slopes {
        let (w, h) = SIZE;
        let (sin, cos) = tilt.to_radians().sin_cos();
        Slopes::of(
            (0..w * h)
                .map(|o| {
                    let (dx, dy) = ((o % w) as f32 - 112.0, 74.0 - (o / w) as f32);
                    let (x, y) = (dx * cos + dy * sin, dy * cos - dx * sin);
                    let s = 2.0 * x / length;
                    let lid = 21.0 * (1.0 - s * s);
                    match y.abs() {
                        _ if s.abs() >= 1.0 || y.abs() > lid => 0.6,
                        a if a > lid - 5.0 => 0.1,
                        _ if dx.hypot(dy) < 14.0 => 0.3,
                        _ => 0.9,
                    }
                })
                .collect(),
        )
    }

    #[test]
    fn a_slanted_eye_is_read_slanted_and_a_level_one_level() {
        for (tilt, length) in [(30.0f32, 116.0f32), (0.0, 100.0)] {
            let p = search(&[drawn(tilt, length), drawn(tilt, length)]);
            assert!((p[7] - tilt).abs() < 5.0, "tilt {} for {tilt}", p[7]);
            assert!((p[4] - length).abs() < 14.0, "length {} for {length}", p[4]);
        }
    }

    #[test]
    fn a_fold_is_evened_out() {
        // A 9 x 9 sheet; one inner vertex pulled over its neighbours.
        let at = |i: usize| [(i % 9) as f32, (i / 9) as f32, 0.0];
        let from: Vec<V3> = (0..81).map(at).collect();
        let mut triangles = Vec::new();
        for y in 0..8u32 {
            for x in 0..8u32 {
                let a = y * 9 + x;
                triangles.push([a, a + 1, a + 9]);
                triangles.push([a + 1, a + 10, a + 9]);
            }
        }
        let mut to = from.clone();
        to[40][0] += 1.8;
        let rim = |i: usize| [0, 8].contains(&(i % 9)) || [0, 8].contains(&(i / 9));
        let (before, after) = unfold(&from, &mut to, &triangles, |i| !rim(i));
        assert!(before > 0 && after == 0, "{before} -> {after}");
        assert!((0..81).filter(|i| rim(*i)).all(|i| to[i] == from[i]));
    }

    #[test]
    fn the_lid_map_keeps_the_distance_from_the_eyeball() {
        let map = LidMap {
            centre: [0.1, 0.2, 0.3],
            axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            tilt: 0.5,
            longer: 1.2,
            taller: 1.1,
        };
        let corner = v3::add(map.centre, [0.02, 0.0, 0.02]);
        let to = map.at(corner, 1.0);
        let r = |p: V3| v3::len(v3::sub(p, map.centre));
        assert!((r(to) - r(corner)).abs() < 1e-6);
        assert!(to[1] > corner[1] + 0.008, "the outer corner rises: {to:?}");
        assert_eq!(map.at(corner, 0.0), corner);
    }
}

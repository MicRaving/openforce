// SPDX-License-Identifier: GPL-3.0-or-later
//! The shipped head's light creases on the modelled head (FACE-02-65, ours).
//!
//! A shipped head is lit with split normals: along the hairline, down the forehead and at the
//! root of an ear two neighbouring triangles carry different normals on their common edge, and
//! the light steps there in a straight line. The modelled head's vertices take the shipped normal
//! at their nearest point ([`super::shipped_light_normal`]), so a triangle lying across such a
//! crease had corners from both sides and one with a corner on it took either: spikes of light and
//! shade along the whole crease. Two rules: a crease between two replaced triangles is a flat
//! polygon's edge the round head does not have, and its light runs over it ([`rounded`]); a
//! crease that is left, above all along the shipped triangles that stay, is followed: a triangle
//! on the shipped face is cut where it crosses one, and every piece takes its corners' normals
//! from its own side ([`Creases::apply`]).

use super::{closest_point, shipped_light_from, TriGrid};
use crate::face_morph::MorphEntry;
use crate::math::Vec3;
use crate::scene::{SkinVertex, Vertex};
use std::collections::{BTreeMap, HashMap};

/// Normals further apart than this (the cosine of 5 degrees) at one place are a crease.
const CREASE: f32 = 0.9962;
/// Normals up to this far apart (the cosine of 60 degrees) are two flat faces of one round
/// surface; beyond, two surfaces that meet, as an ear's front and back.
const ONE_SURFACE: f32 = 0.5;
/// Only what takes the shipped light whole is cut (metres); further off it fades, and a step in
/// it with it.
const REACH: f32 = super::SHIPPED_LIGHT_NEAR;
/// Two nearest places this close together, or no further apart than the head stands off the
/// shipped face, with a crease as close to them, are its two sides (metres). In a socket or
/// between the lips the nearest place jumps to another part of the face, which is none.
const TOGETHER: f32 = 0.0005;
/// Two shipped triangles are both a corner's own when their distances differ by no more (metres).
const TIE: f32 = 0.0001;
/// An edge is looked at in steps this long, from this far inside its ends (metres).
const STEP: f32 = 0.002;
const INSIDE: f32 = 0.0002;
const STEPS: usize = 64;
/// How often the pieces are looked at again: a triangle may cross more than one crease.
const ROUNDS: usize = 4;

/// A head vertex before it goes into the mesh.
#[derive(Clone, Debug)]
pub(super) struct Corner {
    /// Where it takes its light (the head at rest, before it is tucked under the hair).
    pub at: Vec3,
    /// The normal it was modelled with.
    pub own: [f32; 3],
    /// It lies wholly on the shipped face, whichever way it was modelled.
    pub whole: bool,
    pub vertex: Vertex,
    pub skin: SkinVertex,
    pub morph: Vec<MorphEntry>,
}

/// The shipped face with the creases of its light.
pub(super) struct Creases<'a> {
    shipped: &'a [[Vertex; 3]],
    grid: &'a TriGrid,
    /// The crease edges, as triangles without an area.
    lines: TriGrid,
}

/// The shipped normal on a triangle at the weights `w`.
fn normal_on(t: &[Vertex; 3], w: [f32; 3]) -> Vec3 {
    let [a, b, c] = t.map(|v| Vec3::from_array(v.normal));
    let [wa, wb, wc] = w;
    a.scale(wa) + b.scale(wb) + c.scale(wc)
}

fn mix(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    a.scale(1.0 - t) + b.scale(t)
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    mix(Vec3::from_array(a), Vec3::from_array(b), t).to_array()
}

/// The shipped triangles that light the head, with the light running over the creases between
/// two replaced ones. The bool says whether a triangle stays drawn. The replaced corners at one
/// place that belong to one round surface take their mean. A corner that has its normal in common
/// with a triangle that stays there keeps it and is no part of the mean, so the head meets that
/// triangle as the shipped face did.
pub(super) fn rounded(lights: &[([Vertex; 3], bool)]) -> Vec<[Vertex; 3]> {
    let key = |p: [f32; 3]| p.map(|x| (x * 1.0e5).round() as i64);
    let unit = |v: &Vertex| Vec3::from_array(v.normal).normalize_or(Vec3::Y);
    let mut held: HashMap<[i64; 3], Vec<Vec3>> = HashMap::new();
    for v in lights
        .iter()
        .filter(|(_, stays)| *stays)
        .flat_map(|(t, _)| t)
    {
        held.entry(key(v.position)).or_default().push(unit(v));
    }
    let is_held = |place: &[i64; 3], n: Vec3| {
        held.get(place)
            .is_some_and(|here| here.iter().any(|m| m.dot(n) >= CREASE))
    };
    // At each place the surfaces that meet there, each with its different normals.
    let mut at: HashMap<[i64; 3], Vec<Vec<Vec3>>> = HashMap::new();
    for (t, _) in lights.iter().filter(|(_, stays)| !*stays) {
        for v in t {
            let (place, n) = (key(v.position), unit(v));
            if is_held(&place, n) {
                continue;
            }
            let here = at.entry(place).or_default();
            if here.iter().flatten().any(|m| m.dot(n) >= CREASE) {
                continue;
            }
            let (mut one, other): (Vec<_>, Vec<_>) = std::mem::take(here)
                .into_iter()
                .partition(|s| s.iter().any(|m| m.dot(n) >= ONE_SURFACE));
            one.push(vec![n]);
            *here = other;
            here.push(one.concat());
        }
    }
    let round = |v: Vertex| {
        let (place, own) = (key(v.position), unit(&v));
        if is_held(&place, own) {
            return v;
        }
        let like = |s: &&Vec<Vec3>| s.iter().any(|m| m.dot(own) >= CREASE);
        let Some(surface) = at.get(&place).and_then(|here| here.iter().find(like)) else {
            return v;
        };
        let sum = surface.iter().fold(Vec3::ZERO, |sum, n| sum + *n);
        Vertex {
            normal: sum.normalize_or(own).to_array(),
            ..v
        }
    };
    lights
        .iter()
        .map(|(t, stays)| if *stays { *t } else { t.map(round) })
        .collect()
}

impl<'a> Creases<'a> {
    pub fn of(shipped: &'a [[Vertex; 3]], grid: &'a TriGrid) -> Self {
        type Ends = ([i64; 3], [i64; 3]);
        let key = |p: [f32; 3]| p.map(|x| (x * 1.0e5).round() as i64);
        let mut first: BTreeMap<Ends, (Vec3, Vec3)> = BTreeMap::new();
        let mut lines: BTreeMap<Ends, [Vec3; 3]> = BTreeMap::new();
        for [a, b, c] in shipped {
            for (p, q) in [(a, b), (b, c), (c, a)] {
                let (mut i, mut j) = (p, q);
                if key(i.position) > key(j.position) {
                    std::mem::swap(&mut i, &mut j);
                }
                let ends = (key(i.position), key(j.position));
                let unit = |v: &Vertex| Vec3::from_array(v.normal).normalize_or(Vec3::Y);
                let here = (unit(i), unit(j));
                let there = *first.entry(ends).or_insert(here);
                if ends.0 != ends.1 && here.0.dot(there.0).min(here.1.dot(there.1)) < CREASE {
                    let (i, j) = (Vec3::from_array(i.position), Vec3::from_array(j.position));
                    lines.insert(ends, [i, j, j]);
                }
            }
        }
        let lines: Vec<[Vec3; 3]> = lines.into_values().collect();
        Self {
            shipped,
            grid,
            lines: TriGrid::new(&lines),
        }
    }

    /// Whether a crease comes within `reach` of the box round `points`.
    fn near(&self, points: &[Vec3], reach: f32) -> bool {
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for p in points {
            for ((l, h), x) in lo.iter_mut().zip(hi.iter_mut()).zip(p.to_array()) {
                *l = l.min(x - reach);
                *h = h.max(x + reach);
            }
        }
        self.lines.candidates_box(lo, hi).iter().any(|i| {
            self.lines.tris.get(*i as usize).is_some_and(|[a, b, _]| {
                let ends = a.to_array().into_iter().zip(b.to_array());
                ends.zip(lo.iter().zip(&hi))
                    .all(|((a, b), (l, h))| a.max(b) >= *l && a.min(b) <= *h)
            })
        })
    }

    /// The shipped normal nearest a point, its place and how far away that is.
    fn under(&self, p: Vec3) -> Option<(Vec3, Vec3, f32)> {
        let (i, q, w) = self.grid.nearest(p)?;
        let d = (p - q).length();
        if d > REACH {
            return None;
        }
        Some((
            normal_on(self.shipped.get(i)?, w).normalize_or(Vec3::Y),
            q,
            d,
        ))
    }

    /// Where the way from `a` to `b` crosses a crease first (its share of the way).
    /// `off` is how far the nearer end lies from the shipped face.
    fn crossing(&self, a: Vec3, b: Vec3, off: f32) -> Option<f32> {
        let length = (b - a).length();
        // No point between them lies further off than this, so no crease further away is met.
        let reach = off + length + TOGETHER;
        if length < 4.0 * INSIDE || off > REACH || !self.near(&[a, b], reach.min(REACH)) {
            return None;
        }
        let ends = (INSIDE / length, 1.0 - INSIDE / length);
        let steps = ((length / STEP).ceil() as usize).clamp(1, STEPS);
        let mut before: Option<(f32, (Vec3, Vec3, f32))> = None;
        for k in 0..=steps {
            let t = ends.0 + (ends.1 - ends.0) * k as f32 / steps as f32;
            let here = self.under(mix(a, b, t)).map(|n| (t, n));
            if let (Some((mut lo, mut from)), Some((mut hi, mut to))) = (before, here) {
                while from.0.dot(to.0) < CREASE && (hi - lo) * length > 1.0e-5 {
                    let t = 0.5 * (lo + hi);
                    let n = self.under(mix(a, b, t))?;
                    if from.0.dot(n.0) < n.0.dot(to.0) {
                        (hi, to) = (t, n);
                    } else {
                        (lo, from) = (t, n);
                    }
                }
                let apart = (from.1 - to.1).length();
                let close = from.2.max(to.2).max(TOGETHER);
                let crease = || {
                    let line = self.lines.nearest(from.1);
                    line.is_some_and(|(_, q, _)| (q - from.1).length() <= close)
                };
                if from.0.dot(to.0) < CREASE && apart <= close && crease() {
                    return Some(0.5 * (lo + hi));
                }
            }
            before = here;
        }
        None
    }

    /// The normal of the corner `c` in a triangle whose inside lies towards `inside`: of the
    /// shipped triangles the corner lies on, the one that goes on into the triangle.
    /// `d` is how far the corner lies from the shipped face.
    fn light(&self, c: &Corner, d: f32, inside: Vec3) -> Option<[f32; 3]> {
        if d > REACH || !self.near(&[c.at], d + TOGETHER) {
            return None;
        }
        let (toward, _, _) = self.under(mix(c.at, inside, 0.25))?;
        let r = d + TIE;
        let p = c.at.to_array();
        let mut best: Option<(f32, usize, Vec3, [f32; 3])> = None;
        for i in self.grid.candidates_box(p.map(|x| x - r), p.map(|x| x + r)) {
            let Some([a, b, e]) = self.grid.tris.get(i as usize).copied() else {
                continue;
            };
            let (q, w) = closest_point(c.at, a, b, e);
            let Some(t) = self.shipped.get(i as usize) else {
                continue;
            };
            let like = normal_on(t, w).normalize_or(Vec3::Y).dot(toward);
            if (c.at - q).length() <= r && best.as_ref().is_none_or(|b| like > b.0) {
                best = Some((like, i as usize, q, w));
            }
        }
        let (_, i, q, w) = best?;
        let t = self.shipped.get(i)?;
        let own = if c.whole {
            normal_on(t, w).to_array()
        } else {
            c.own
        };
        Some(shipped_light_from(c.at, own, t, q, w))
    }

    /// Cut the triangles along the creases and light each piece from its own side: `corners`
    /// grows, `triangles` are replaced. Returns how many triangles were added.
    pub fn apply(&self, corners: &mut Vec<Corner>, triangles: &mut Vec<[u32; 3]>) -> usize {
        let before = triangles.len();
        if self.lines.tris.is_empty() {
            return 0;
        }
        let far = |c: &Corner| self.under(c.at).map_or(f32::INFINITY, |(_, _, d)| d);
        let mut off: Vec<f32> = corners.iter().map(far).collect();
        let mut cuts: HashMap<(u32, u32), Option<u32>> = HashMap::new();
        for _ in 0..ROUNDS {
            let mut out = Vec::with_capacity(triangles.len());
            for &[a, b, c] in triangles.iter() {
                let mut cut = |a: u32, b: u32| -> Option<u32> {
                    let (i, j) = (a.min(b), a.max(b));
                    if let Some(known) = cuts.get(&(i, j)) {
                        return *known;
                    }
                    let new = corners
                        .get(i as usize)
                        .zip(corners.get(j as usize))
                        .and_then(|(p, q)| {
                            let d = |i: u32| off.get(i as usize).copied();
                            let t = self.crossing(p.at, q.at, d(i)?.min(d(j)?))?;
                            Some(between(p, q, t))
                        });
                    let new = new.map(|corner| {
                        off.push(far(&corner));
                        corners.push(corner);
                        corners.len() as u32 - 1
                    });
                    cuts.insert((i, j), new);
                    new
                };
                match (cut(a, b), cut(b, c), cut(c, a)) {
                    (None, None, None) => out.push([a, b, c]),
                    (Some(p), None, None) => out.extend([[a, p, c], [p, b, c]]),
                    (None, Some(p), None) => out.extend([[b, p, a], [p, c, a]]),
                    (None, None, Some(p)) => out.extend([[c, p, b], [p, a, b]]),
                    (Some(p), Some(q), None) => out.extend([[p, b, q], [a, p, q], [a, q, c]]),
                    (None, Some(p), Some(q)) => out.extend([[p, c, q], [b, p, q], [b, q, a]]),
                    (Some(q), None, Some(p)) => out.extend([[p, a, q], [c, p, q], [c, q, b]]),
                    (Some(p), Some(q), Some(r)) => {
                        out.extend([[a, p, r], [p, b, q], [r, q, c], [p, q, r]]);
                    }
                }
            }
            let done = out.len() == triangles.len();
            *triangles = out;
            if done {
                break;
            }
        }
        // Each corner's normal from its triangle's side; a second side is a second vertex.
        let mut sides: HashMap<u32, Vec<(Vec3, u32)>> = HashMap::new();
        for t in triangles.iter_mut() {
            let at = t.map(|i| corners.get(i as usize).map(|c| c.at));
            let [Some(a), Some(b), Some(c)] = at else {
                continue;
            };
            let middle = (a + b + c).scale(1.0 / 3.0);
            for i in t.iter_mut() {
                let Some((corner, d)) = corners.get(*i as usize).zip(off.get(*i as usize)) else {
                    continue;
                };
                let Some(normal) = self.light(corner, *d, middle) else {
                    continue;
                };
                let n = Vec3::from_array(normal).normalize_or(Vec3::Y);
                let known = sides.entry(*i).or_default();
                if let Some((_, same)) = known.iter().find(|(m, _)| m.dot(n) >= CREASE) {
                    *i = *same;
                    continue;
                }
                let to = if known.is_empty() {
                    *i
                } else {
                    let copy = corner.clone();
                    corners.push(copy);
                    corners.len() as u32 - 1
                };
                known.push((n, to));
                if let Some(c) = corners.get_mut(to as usize) {
                    c.vertex.normal = normal;
                }
                *i = to;
            }
        }
        triangles.len() - before
    }
}

/// The corner a share `t` of the way from `a` to `b`.
fn between(a: &Corner, b: &Corner, t: f32) -> Corner {
    let mut on: Vec<(u32, f32)> = Vec::new();
    for (s, share) in [(&a.skin, 1.0 - t), (&b.skin, t)] {
        for (bone, w) in s.bone.iter().zip(s.weight) {
            let w = w * share;
            if w <= 0.0 {
                continue;
            }
            match on.iter_mut().find(|(k, _)| k == bone) {
                Some((_, sum)) => *sum += w,
                None => on.push((*bone, w)),
            }
        }
    }
    on.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
    on.truncate(4);
    let total: f32 = on.iter().map(|(_, w)| w).sum();
    let mut skin = SkinVertex::ZERO;
    for ((bone, weight), (k, w)) in skin.bone.iter_mut().zip(&mut skin.weight).zip(&on) {
        *bone = *k;
        *weight = *w / total.max(1.0e-6);
    }
    let mut shapes: BTreeMap<u32, (Vec3, Vec3)> = BTreeMap::new();
    for (list, share) in [(&a.morph, 1.0 - t), (&b.morph, t)] {
        for e in list {
            let sum = shapes.entry(e.shape).or_insert((Vec3::ZERO, Vec3::ZERO));
            sum.0 = sum.0 + Vec3::from_array(e.position).scale(share);
            sum.1 = sum.1 + Vec3::from_array(e.normal).scale(share);
        }
    }
    let [ua, va] = a.vertex.uv;
    let [ub, vb] = b.vertex.uv;
    Corner {
        at: mix(a.at, b.at, t),
        own: mix3(a.own, b.own, t),
        whole: a.whole && b.whole,
        vertex: Vertex {
            position: mix3(a.vertex.position, b.vertex.position, t),
            normal: mix3(a.vertex.normal, b.vertex.normal, t),
            uv: [ua * (1.0 - t) + ub * t, va * (1.0 - t) + vb * t],
        },
        skin,
        morph: shapes
            .into_iter()
            .map(|(shape, (position, normal))| MorphEntry {
                shape,
                position: position.to_array(),
                normal: normal.to_array(),
            })
            .collect(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const LEFT: [f32; 3] = [0.0, 0.0, 1.0];
    const RIGHT: [f32; 3] = [0.6, 0.0, 0.8];

    /// A flat square with a crease of the light down its middle (`x` 0).
    fn shipped() -> Vec<[Vertex; 3]> {
        let v = |x: f32, y: f32, normal| Vertex {
            position: [x, y, 0.0],
            normal,
            uv: [0.0; 2],
        };
        let half = |x: f32, n| {
            [
                [v(0.0, 0.0, n), v(x, 0.0, n), v(x, 0.1, n)],
                [v(0.0, 0.0, n), v(x, 0.1, n), v(0.0, 0.1, n)],
            ]
        };
        [half(-0.1, LEFT), half(0.1, RIGHT)].concat()
    }

    #[test]
    fn the_light_runs_over_a_crease_inside_the_face_and_holds_where_the_shipped_mesh_stays() {
        let s = shipped();
        let normals = |stays: [bool; 4]| {
            let lights: Vec<_> = s.iter().copied().zip(stays).collect();
            rounded(&lights)
                .concat()
                .into_iter()
                .map(|v| (v.position[0], v.normal))
                .collect::<Vec<_>>()
        };
        let mean = (Vec3::from_array(LEFT) + Vec3::from_array(RIGHT)).normalize_or(Vec3::Y);
        let is =
            |n: [f32; 3], m: [f32; 3]| (Vec3::from_array(n) - Vec3::from_array(m)).length() < 1e-5;
        for (x, n) in normals([false; 4]) {
            let want = if x < 0.0 {
                LEFT
            } else if x > 0.0 {
                RIGHT
            } else {
                mean.to_array()
            };
            assert!(is(n, want), "{n:?} at {x}");
        }
        // The right half stays drawn: both keep their light, and the crease stays between them.
        let kept = normals([false, false, true, true]);
        let (left, right) = kept.split_at(6);
        assert!(left.iter().all(|(_, n)| is(*n, LEFT)), "{left:?}");
        assert!(right.iter().all(|(_, n)| is(*n, RIGHT)), "{right:?}");
    }

    /// A head vertex as it comes in: lit from its nearest place, on the crease from the left.
    fn corner(x: f32, y: f32, bone: u32) -> Corner {
        Corner {
            at: Vec3::new(x, y, 0.0),
            own: LEFT,
            whole: true,
            vertex: Vertex {
                position: [x, y, 0.0],
                normal: if x > 0.0 { RIGHT } else { LEFT },
                uv: [x, y],
            },
            skin: SkinVertex {
                bone: [bone, 0, 0, 0],
                weight: [1.0, 0.0, 0.0, 0.0],
            },
            morph: vec![MorphEntry {
                shape: 3,
                position: [0.0, 0.0, x],
                normal: [0.0; 3],
            }],
        }
    }

    #[test]
    fn a_triangle_across_a_crease_is_cut_and_each_side_keeps_its_light() {
        let shipped = shipped();
        let grid = TriGrid::from_vertices(&shipped);
        let creases = Creases::of(&shipped, &grid);
        assert_eq!(creases.lines.tris.len(), 1);
        let mut corners = vec![
            corner(-0.03, 0.02, 1),
            corner(0.03, 0.02, 2),
            corner(-0.03, 0.08, 1),
        ];
        let mut triangles = vec![[0, 1, 2]];
        assert_eq!(creases.apply(&mut corners, &mut triangles), 2);
        let mut area = 0.0;
        for t in &triangles {
            let c = t.map(|i| &corners[i as usize]);
            let side = c.iter().map(|c| c.at.x).sum::<f32>();
            for c in c {
                assert!(
                    c.at.x * side > -1e-6,
                    "a piece on both sides: {triangles:?}"
                );
                let want = if side < 0.0 { LEFT } else { RIGHT };
                let off = Vec3::from_array(c.vertex.normal) - Vec3::from_array(want);
                assert!(off.length() < 1e-4, "{:?} at {side}", c.vertex.normal);
                // Everything else a vertex carries is the way's own.
                assert!((c.vertex.uv[0] - c.at.x).abs() < 1e-6);
                assert!((c.morph[0].position[2] - c.at.x).abs() < 1e-6);
                assert!((c.skin.total_weight() - 1.0).abs() < 1e-5);
            }
            let across = (c[1].at - c[0].at).cross(c[2].at - c[0].at);
            assert!(across.z > 0.0, "turned over");
            area += across.z * 0.5;
        }
        assert!((area - 0.5 * 0.06 * 0.06).abs() < 1e-7, "{area}");
    }

    #[test]
    fn triangles_that_meet_on_a_crease_get_a_vertex_a_side_and_others_stay() {
        let shipped = shipped();
        let grid = TriGrid::from_vertices(&shipped);
        let creases = Creases::of(&shipped, &grid);
        let mut corners = vec![
            corner(0.0, 0.02, 1),
            corner(0.0, 0.08, 1),
            corner(-0.05, 0.05, 1),
            corner(0.05, 0.05, 1),
        ];
        let mut triangles = vec![[0, 1, 2], [1, 0, 3]];
        assert_eq!(creases.apply(&mut corners, &mut triangles), 0);
        assert_eq!(corners.len(), 6, "the two on the crease twice");
        for (t, want) in triangles.iter().zip([LEFT, RIGHT]) {
            for i in t {
                let n = Vec3::from_array(corners[*i as usize].vertex.normal);
                assert!((n - Vec3::from_array(want)).length() < 1e-4, "{n:?}");
            }
        }
        // Where the shipped light does not reach nothing is cut.
        let mut off = vec![
            corner(-0.03, 0.02, 1),
            corner(0.03, 0.02, 2),
            corner(0.0, 0.08, 1),
        ];
        for c in &mut off {
            c.at.z = 0.03;
        }
        let mut triangles = vec![[0, 1, 2]];
        assert_eq!(creases.apply(&mut off, &mut triangles), 0);
        assert_eq!((off.len(), triangles), (3, vec![[0, 1, 2]]));
    }
}

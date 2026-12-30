// SPDX-License-Identifier: GPL-3.0-or-later
//! The smooth surface through a figure's shipped polygons (`docs/spec/FACE-02.md`, FACE-02-71).
//!
//! The polygons of all submeshes are welded by place and every place gets one normal, the average
//! of its faces by their angle there (one per side of a real fold). Each triangle becomes a curved
//! patch over these normals (cubic PN), cut finely; then bends shorter than [`Rule::iron`] metres
//! are ironed out (thin plate energy against the distance from the patches, one sparse system for
//! the figure). Folds and open edges are smooth curves of their own and hold.
//!
//! Every point keeps the file triangle it lies in and its place there
//! ([`sf_assets::gltf::FilePolygons`]), which the cloth follows (RENDER-10).
//!
//! The first version was the Python prototype `tools/headmesh/surface.py`, which the talking faces
//! still read. Both state the same rule and are compared on eleven figures (the spec has the
//! numbers), but for three things only this one has: [`Surface::unfold`]; the moves of
//! [`Surface::rest`] that turn a small triangle over are taken back; and the cotangents reach to
//! 1000 where the prototype cuts them off at 5 ([`cotangents`]). They matter on needle-thin
//! polygons and leave the others where they are.

// All indices are places, corners and triangles this module numbered itself; the file's own are
// checked in `Surface::new`.
#![allow(clippy::indexing_slicing)]
// `for k in 0..3 walks a triangle's corners through several tables at once.
#![allow(clippy::needless_range_loop)]

use std::collections::BTreeMap;

use sf_assets::gltf::{FilePolygons, HdSubMesh, HdVertex, FILE_STEPS};
use sf_assets::msb::SubMesh;

use crate::hd::to_hd_skin;
use crate::near::Tree;
use crate::sparse::Symmetric;
use crate::topology::{blend_influences, resolve_skin, Skin4};

type P = [f64; 3];
const NONE: u32 = u32::MAX;

/// Places closer than this are one (metres).
const WELD: f64 = 1e-4;
/// Triangles whose doubled area is smaller are lines.
const FLAT: f64 = 1e-10;
/// The largest number of file triangles the rule takes on.
const MAX_TRIANGLES: usize = 65_535;
/// The most file triangles on one edge and round one place: the work grows with their square. The
/// game's figures have at most 6 and 34.
const MAX_ON_EDGE: usize = 64;
const MAX_ROUND: u32 = 256;

/// The numbers of the rule. Lengths in metres, angles in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule {
    /// An edge steeper than this folds when the file splits its normals there.
    pub crease: f64,
    /// An edge steeper than this folds in any case.
    pub thin: f64,
    /// How far a patch may leave its corner off the file's edge.
    pub lean: f64,
    /// Bends shorter than this are ironed out, where the file's polygons are small only those
    /// shorter than `soft` of their size: there the artist put detail, a lip, an eyelid.
    pub iron: f64,
    /// How far the light evens out, as a share of the file polygons' size there.
    pub soft: f64,
    /// A fold's line runs smoothly on where the file's turns by at most this.
    pub bend: f64,
    /// How far a side of a fold's line swings out, as a share of its length.
    pub swing: f64,
    /// The share of the file's distance that is left between two sheets close together.
    pub least: f64,
}

impl Default for Rule {
    fn default() -> Rule {
        Rule {
            crease: 80.0,
            thin: 145.0,
            lean: 22.0,
            iron: 0.006,
            soft: 0.12,
            bend: 40.0,
            swing: 0.1,
            least: 0.8,
        }
    }
}

/// The smooth surface of a figure, one part per submesh, or `None` for a mesh the rule cannot
/// handle: no triangles, too many of them (in all, on one edge, round one place), or a system
/// without a solution.
/// `palettes` resolve each submesh's bone numbers; `segments` is 1 to 4 per edge.
pub fn refine(
    parts: &[SubMesh],
    palettes: &[Option<Vec<u32>>],
    segments: u32,
    rule: &Rule,
) -> Option<Vec<HdSubMesh>> {
    let mut s = Surface::new(parts, palettes)?;
    s.fold(rule.crease, rule.thin)?;
    s.curve(segments.clamp(1, 4) as usize, rule.lean);
    s.smooth(rule)?;
    s.apart(rule.least);
    s.unfold();
    s.rest();
    s.pack(parts, rule.soft)
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn mul(a: P, by: f64) -> P {
    a.map(|c| c * by)
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: P, b: P) -> P {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: P) -> f64 {
    dot(a, a).sqrt()
}

fn unit(a: P) -> P {
    mul(a, 1.0 / norm(a).max(1e-15))
}

/// The point at `bary` of the triangle `t`.
fn mix(p: &[P], t: [u32; 3], bary: P) -> P {
    (0..3).fold([0.0; 3], |sum, k| add(sum, mul(p[t[k] as usize], bary[k])))
}

/// A triangle's outward normal, twice its area long. The game's faces turn the other way round
/// (left-handed, `docs/FORMATS.md` §8), so this is what its stored normals point along.
fn outward(p: &[P], t: [u32; 3]) -> P {
    let [a, b, c] = t.map(|i| p[i as usize]);
    cross(sub(c, a), sub(b, a))
}

/// Which of the triangle's corners is `v` (the first when none is).
fn corner_of(t: [u32; 3], v: u32) -> usize {
    t.iter().position(|&x| x == v).unwrap_or(0)
}

/// Every edge of the triangles once, and per triangle side which edge it is.
fn edges(w: &[[u32; 3]]) -> (Vec<[u32; 2]>, Vec<[u32; 3]>) {
    let mut all: Vec<([u32; 2], u32)> = Vec::with_capacity(w.len() * 3);
    for (t, at) in w.iter().zip(0u32..) {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            all.push(([a.min(b), a.max(b)], at * 3 + k as u32));
        }
    }
    all.sort_unstable();
    let (mut list, mut side): (Vec<[u32; 2]>, _) = (Vec::new(), vec![[0u32; 3]; w.len()]);
    for (e, at) in all {
        if list.last() != Some(&e) {
            list.push(e);
        }
        side[at as usize / 3][at as usize % 3] = list.len() as u32 - 1;
    }
    (list, side)
}

/// Groups of things that are one.
struct Groups(Vec<u32>);

impl Groups {
    fn new(n: usize) -> Groups {
        Groups((0..n as u32).collect())
    }

    fn root(&mut self, mut a: u32) -> u32 {
        while self.0[a as usize] != a {
            let up = self.0[self.0[a as usize] as usize];
            self.0[a as usize] = up;
            a = up;
        }
        a
    }

    fn join(&mut self, a: u32, b: u32) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a.max(b) as usize] = a.min(b);
    }

    /// The group of every thing, numbered from 0 in the order of their first members.
    fn numbers(mut self) -> (Vec<u32>, usize) {
        let n = self.0.len();
        let (mut out, mut many) = (vec![0; n], 0);
        for i in 0..n {
            let root = self.root(i as u32) as usize;
            // A root is its group's smallest member, so it has its number already.
            if root == i {
                out[i] = many;
                many += 1;
            } else {
                out[i] = out[root];
            }
        }
        (out, many as usize)
    }
}

/// How a triangle is cut into `n * n`: its points in steps to corner 1 and to corner 2, and the
/// small triangles over them.
struct Cut {
    n: usize,
    grid: Vec<[usize; 2]>,
    small: Vec<[usize; 3]>,
}

impl Cut {
    fn new(n: usize) -> Cut {
        let mut grid = Vec::new();
        for i in 0..=n {
            for j in 0..=n - i {
                grid.push([i, j]);
            }
        }
        // Points before row i: the rows get one shorter each time.
        let at = |i: usize, j: usize| i * (2 * n + 3 - i) / 2 + j;
        let mut small = Vec::new();
        for &[i, j] in &grid {
            if i + j < n {
                small.push([at(i, j), at(i + 1, j), at(i, j + 1)]);
            }
            if i + j + 1 < n {
                small.push([at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
        Cut { n, grid, small }
    }

    /// The steps of grid point `k` towards each corner; they add up to `n`.
    fn steps(&self, k: usize) -> [usize; 3] {
        let [i, j] = self.grid[k];
        [self.n - i - j, i, j]
    }

    fn weights(&self, k: usize) -> P {
        self.steps(k).map(|s| s as f64 / self.n as f64)
    }

    /// The grid points of every triangle over `count` numbered corners: one per corner, per step
    /// along a shared edge, and per place inside. Returns their numbers and how many there are.
    fn points(&self, ids: &[[u32; 3]], count: usize) -> (Vec<Vec<u32>>, usize) {
        let n = self.n;
        let (e, side) = edges(ids);
        let mut next = count + e.len() * (n - 1);
        let mut out = Vec::with_capacity(ids.len());
        for (t, side) in ids.iter().zip(&side) {
            let mut row = Vec::with_capacity(self.grid.len());
            for k in 0..self.grid.len() {
                let s = self.steps(k);
                let id = if let Some(c) = s.iter().position(|&x| x == n) {
                    t[c]
                } else if let Some(c) = s.iter().position(|&x| x == 0) {
                    // On the side opposite corner c, which runs from corner c + 1 to c + 2.
                    let (a, b) = ((c + 1) % 3, (c + 2) % 3);
                    let step = if t[a] > t[b] { s[a] } else { s[b] };
                    (count + side[a] as usize * (n - 1) + step - 1) as u32
                } else {
                    next += 1;
                    next as u32 - 1
                };
                row.push(id);
            }
            out.push(row);
        }
        (out, next)
    }
}

/// How far every point is held back to the file's polygons (0: not at all, 1: on them).
struct Hold {
    e: Vec<[u32; 2]>,
    by: Vec<f64>,
}

impl Hold {
    fn new(w: &[[u32; 3]], points: usize) -> Hold {
        Hold {
            e: edges(w).0,
            by: vec![0.0; points],
        }
    }

    /// Takes `more` of what is left of every point's way, fading out along the sheet.
    fn more(&mut self, more: &[f64]) {
        for (h, m) in self.by.iter_mut().zip(more) {
            *h += (1.0 - *h) * m;
        }
        for _ in 0..5 {
            let before = self.by.clone();
            for &[a, b] in &self.e {
                let (a, b) = (a as usize, b as usize);
                self.by[a] = self.by[a].max(before[b] - 0.2);
                self.by[b] = self.by[b].max(before[a] - 0.2);
            }
        }
    }

    fn between(&self, free: &[P], flat: &[P]) -> Vec<P> {
        let way = free.iter().zip(flat).zip(&self.by);
        way.map(|((&p, &q), h)| add(q, mul(sub(p, q), 1.0 - h)))
            .collect()
    }
}

/// The surface while it is being made.
struct Surface {
    /// The file's normals, uvs and influences, one per file vertex.
    shade: Vec<P>,
    uv: Vec<[f64; 2]>,
    skin: Vec<Skin4>,
    /// Places.
    p: Vec<P>,
    /// The same points on the file's flat polygons.
    flat: Vec<P>,
    /// Triangles over places.
    w: Vec<[u32; 3]>,
    /// Per file triangle its file vertices.
    t: Vec<[u32; 3]>,
    /// Per triangle side the triangle it runs smoothly on into ([`NONE`]: it folds or ends).
    next: Vec<[u32; 3]>,
    /// Per file triangle its submesh.
    sub: Vec<u32>,
    /// How many places the file has.
    base: usize,
    /// Per triangle the file triangle it is cut from; the grid points of its corners.
    face: Vec<u32>,
    grid: Vec<[usize; 3]>,
    cut: Cut,
    /// Per file triangle the polygon size at its corners, and the triangles that
    /// run smoothly on from it round a corner.
    wide: Vec<P>,
    beside: Vec<Vec<u32>>,
}

impl Surface {
    fn new(parts: &[SubMesh], palettes: &[Option<Vec<u32>>]) -> Option<Surface> {
        let (mut place, mut shade, mut uv, mut skin) = (vec![], vec![], vec![], vec![]);
        let (mut tris, mut subs) = (Vec::new(), Vec::new());
        for (i, part) in parts.iter().enumerate() {
            let palette = palettes.get(i).and_then(|p| p.as_deref());
            let first = place.len();
            for v in &part.vertices {
                if v.position.iter().any(|c| !c.is_finite() || c.abs() > 1e4) {
                    return None;
                }
                place.push(v.position.map(f64::from));
                let finite = |c: f32| if c.is_finite() { f64::from(c) } else { 0.0 };
                shade.push(v.normal.map(finite));
                uv.push(v.uv.map(finite));
                skin.push(resolve_skin(v, palette));
            }
            for tri in &part.triangles {
                if tri
                    .indices
                    .iter()
                    .all(|&i| usize::from(i) < part.vertices.len())
                {
                    tris.push(tri.indices.map(|i| first as u32 + u32::from(i)));
                    subs.push(i as u32);
                }
            }
        }
        if tris.is_empty() || tris.len() > MAX_TRIANGLES {
            return None;
        }

        // Points closer than the weld are one place, whatever cell they fall in.
        let mut order: Vec<u32> = (0..place.len() as u32).collect();
        order.sort_by(|&a, &b| {
            place[a as usize][0]
                .total_cmp(&place[b as usize][0])
                .then(a.cmp(&b))
        });
        let mut groups = Groups::new(place.len());
        for (k, &a) in order.iter().enumerate() {
            for &b in &order[k + 1..] {
                let v = sub(place[b as usize], place[a as usize]);
                if v[0] > WELD {
                    break;
                }
                if norm(v) <= WELD {
                    groups.join(a, b);
                }
            }
        }
        let (label, count) = groups.numbers();
        let mut p = vec![[0.0; 3]; count];
        let mut many = vec![0.0; count];
        for (&l, &q) in label.iter().zip(&place) {
            p[l as usize] = add(p[l as usize], q);
            many[l as usize] += 1.0;
        }
        for (q, n) in p.iter_mut().zip(many) {
            *q = mul(*q, 1.0 / n);
        }

        let mut s = Surface {
            shade,
            uv,
            skin,
            flat: Vec::new(),
            w: Vec::new(),
            t: Vec::new(),
            next: Vec::new(),
            sub: Vec::new(),
            base: p.len(),
            p,
            face: Vec::new(),
            grid: Vec::new(),
            cut: Cut::new(1),
            wide: Vec::new(),
            beside: Vec::new(),
        };
        let mut known = std::collections::BTreeSet::new();
        for (t, i) in tris.into_iter().zip(subs) {
            let w = t.map(|v| label[v as usize]);
            if w[0] == w[1] || w[1] == w[2] || w[2] == w[0] || norm(outward(&s.p, w)) <= FLAT {
                continue;
            }
            // A triangle stored twice would run smoothly on into its own copy.
            let low = (1..3).fold(0, |m, k| if w[k] < w[m] { k } else { m });
            if known.insert(([w[low], w[(low + 1) % 3], w[(low + 2) % 3]], i)) {
                s.w.push(w);
                s.t.push(t);
                s.sub.push(i);
            }
        }
        (!s.w.is_empty()).then_some(s)
    }

    /// Finds the sides that run smoothly on. An edge folds when it is steeper than `crease` and the
    /// file gives its two sides different normals (an ear's rim, not a nose's ridge), or steeper
    /// than `thin` in any case. `None` when too many triangles meet.
    fn fold(&mut self, crease: f64, thin: f64) -> Option<()> {
        let mut round = vec![0u32; self.p.len()];
        for &v in self.w.iter().flatten() {
            round[v as usize] += 1;
        }
        let g: Vec<P> = self.w.iter().map(|&t| unit(outward(&self.p, t))).collect();
        let (e, side) = edges(&self.w);
        let mut users: Vec<Vec<(usize, usize)>> = vec![Vec::new(); e.len()];
        for (f, s) in side.iter().enumerate() {
            for k in 0..3 {
                users[s[k] as usize].push((f, k));
            }
        }
        if round.iter().any(|n| *n > MAX_ROUND) || users.iter().any(|u| u.len() > MAX_ON_EDGE) {
            return None;
        }
        self.next = vec![[NONE; 3]; self.w.len()];
        let (crease, thin) = (crease.to_radians().cos(), thin.to_radians().cos());
        let parted = |a: (usize, usize), b: (usize, usize)| {
            [self.w[a.0][a.1], self.w[a.0][(a.1 + 1) % 3]]
                .iter()
                .any(|&v| {
                    let [m, n] =
                        [a.0, b.0].map(|f| self.shade[self.t[f][corner_of(self.w[f], v)] as usize]);
                    dot(m, n) < 0.87
                })
        };
        for u in &users {
            // Three and more sheets on one edge: the flattest pairs run on.
            let mut pairs = Vec::new();
            for (i, &a) in u.iter().enumerate() {
                for &b in &u[i + 1..] {
                    pairs.push((dot(g[a.0], g[b.0]), a, b));
                }
            }
            pairs.sort_by(|x, y| y.0.total_cmp(&x.0));
            for (flat, a, b) in pairs {
                if self.next[a.0][a.1] == NONE
                    && self.next[b.0][b.1] == NONE
                    && (flat > crease || (flat > thin && !parted(a, b)))
                {
                    self.next[a.0][a.1] = b.0 as u32;
                    self.next[b.0][b.1] = a.0 as u32;
                }
            }
        }
        Some(())
    }

    /// The smooth fan every triangle corner belongs to, and whether it closes round its place.
    fn fans(&self) -> (Vec<[u32; 3]>, usize, Vec<[bool; 3]>) {
        let mut groups = Groups::new(self.w.len() * 3);
        for (f, next) in self.next.iter().enumerate() {
            for k in (0..3).filter(|&k| next[k] != NONE) {
                for c in [k, (k + 1) % 3] {
                    let o = next[k] as usize;
                    let j = corner_of(self.w[o], self.w[f][c]);
                    groups.join((f * 3 + c) as u32, (o * 3 + j) as u32);
                }
            }
        }
        let (root, many) = groups.numbers();
        let root: Vec<[u32; 3]> = (0..self.w.len())
            .map(|f| [root[f * 3], root[f * 3 + 1], root[f * 3 + 2]])
            .collect();
        let mut whole = vec![true; many];
        for (next, root) in self.next.iter().zip(&root) {
            for k in (0..3).filter(|&k| next[k] == NONE) {
                whole[root[k] as usize] = false;
                whole[root[(k + 1) % 3] as usize] = false;
            }
        }
        let closed = root.iter().map(|r| r.map(|r| whole[r as usize])).collect();
        (root, many, closed)
    }

    /// The size of the file's triangles round every place, evened out over its neighbours.
    fn width(&self) -> Vec<f64> {
        let (e, _) = edges(&self.w);
        let mut many = vec![0.0f64; self.p.len()];
        let mut x = vec![0.0f64; self.p.len()];
        for &[a, b] in &e {
            let long = norm(sub(self.p[a as usize], self.p[b as usize]));
            for i in [a as usize, b as usize] {
                many[i] += 1.0;
                x[i] += long;
            }
        }
        let share = |x: &mut [f64]| x.iter_mut().zip(&many).for_each(|(x, n)| *x /= n.max(1.0));
        share(&mut x);
        for _ in 0..3 {
            let mut round = vec![0.0; x.len()];
            for &[a, b] in &e {
                round[a as usize] += x[b as usize];
                round[b as usize] += x[a as usize];
            }
            share(&mut round);
            x.iter_mut()
                .zip(round)
                .for_each(|(x, r)| *x = (*x + r) / 2.0);
        }
        x
    }

    /// Cuts every edge into `n` and lays the points on the triangles' curved patches. A patch leaves
    /// its corner at most `lean` degrees off the file's edge.
    fn curve(&mut self, n: usize, lean: f64) {
        let (root, many, _) = self.fans();
        let mut fan: Vec<Vec<u32>> = vec![Vec::new(); many];
        for (f, r) in root.iter().enumerate() {
            for &r in r {
                fan[r as usize].push(f as u32);
            }
        }
        self.beside = root
            .iter()
            .map(|r| {
                let mut all: Vec<u32> = r.iter().flat_map(|&r| fan[r as usize].clone()).collect();
                all.sort_unstable();
                all.dedup();
                all
            })
            .collect();
        let normal = self.normals(&root, many);
        let width = self.width();
        self.wide = self
            .w
            .iter()
            .map(|t| t.map(|i| width[i as usize]))
            .collect();
        let old = std::mem::take(&mut self.next);
        self.cut = Cut::new(n);
        let cut = &self.cut;
        let (place, places) = cut.points(&self.w, self.p.len());

        let most = lean.to_radians().sin();
        let mut sum = vec![[0.0; 3]; places];
        let mut count = vec![0.0f64; places];
        self.flat = vec![[0.0; 3]; places];
        for (f, &t) in self.w.iter().enumerate() {
            let q = t.map(|i| self.p[i as usize]);
            // The patch's points along its sides, a third of the way from corner i towards j.
            let mut inner = [0.0; 3];
            let mut control = [[[0.0; 3]; 3]; 3];
            for k in 0..3 {
                let o = (k + 1) % 3;
                for (i, j) in [(k, o), (o, k)] {
                    let v = sub(q[j], q[i]);
                    let nrm = normal[root[f][i] as usize];
                    let by = if old[f][k] == NONE {
                        0.0
                    } else {
                        dot(v, nrm).clamp(-norm(v) * most, norm(v) * most)
                    };
                    let c = add(q[i], mul(sub(v, mul(nrm, by)), 1.0 / 3.0));
                    control[i][j] = c;
                    inner = add(inner, mul(c, 1.0 / 6.0));
                }
            }
            let middle = mul(add(add(q[0], q[1]), q[2]), 1.0 / 3.0);
            inner = add(inner, mul(sub(inner, middle), 0.5));
            // How many small triangles meet in a point decides how much this side's word counts
            // where two patches disagree by rounding.
            for tri in &cut.small {
                for &k in tri {
                    let b = cut.weights(k);
                    let mut at = mul(inner, 6.0 * b[0] * b[1] * b[2]);
                    for i in 0..3 {
                        at = add(at, mul(q[i], b[i].powi(3)));
                        for j in (0..3).filter(|&j| j != i) {
                            at = add(at, mul(control[i][j], 3.0 * b[i] * b[i] * b[j]));
                        }
                    }
                    let id = place[f][k] as usize;
                    sum[id] = add(sum[id], at);
                    count[id] += 1.0;
                }
            }
            for (k, &id) in place[f].iter().enumerate() {
                self.flat[id as usize] = mix(&self.p, t, cut.weights(k));
            }
        }
        // A place no triangle uses stays where it is.
        for (i, &p) in self.p.iter().enumerate() {
            if count[i] == 0.0 {
                (sum[i], count[i]) = (p, 1.0);
                self.flat[i] = p;
            }
        }

        // Neighbours: inside a file triangle by the shared edge, along its sides by the step on it.
        let m = cut.small.len();
        let mut inside = vec![[NONE; 3]; m];
        let mut child = [[(0usize, 0usize); 4]; 3];
        for (c, tri) in cut.small.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (tri[k], tri[(k + 1) % 3]);
                for (d, other) in cut.small.iter().enumerate() {
                    if (0..3).any(|j| (other[j], other[(j + 1) % 3]) == (b, a)) {
                        inside[c][k] = d as u32;
                    }
                }
                let (from, to) = (cut.steps(a), cut.steps(b));
                for s in 0..3 {
                    // On side s, which leaves corner s: no step towards the corner opposite.
                    if from[(s + 2) % 3] == 0 && to[(s + 2) % 3] == 0 {
                        child[s][from[(s + 1) % 3]] = (c, k);
                    }
                }
            }
        }
        let files = self.w.len();
        let (mut w, mut next) = (Vec::new(), Vec::new());
        for f in 0..files {
            for (c, tri) in cut.small.iter().enumerate() {
                w.push(tri.map(|k| place[f][k]));
                next.push(inside[c].map(|d| if d == NONE { NONE } else { (f * m) as u32 + d }));
                self.face.push(f as u32);
                self.grid.push(*tri);
            }
        }
        for f in 0..files {
            for s in 0..3 {
                let g = old[f][s] as usize;
                if old[f][s] == NONE {
                    continue;
                }
                let [j0, j1] = [s, (s + 1) % 3].map(|k| corner_of(self.w[g], self.w[f][k]));
                // The neighbour's side usually runs the other way.
                let back = (j1 + 1) % 3 == j0;
                for i in 0..n {
                    let (c, k) = child[s][i];
                    let (d, _) = if back {
                        child[j1][n - 1 - i]
                    } else {
                        child[j0][i]
                    };
                    next[f * m + c][k] = (g * m + d) as u32;
                }
            }
        }
        (self.w, self.next) = (w, next);
        self.p = sum
            .into_iter()
            .zip(count)
            .map(|(s, n)| mul(s, 1.0 / n))
            .collect();
    }

    /// Irons out bends shorter than `iron` metres; the lines of folds and open edges first.
    fn smooth(&mut self, rule: &Rule) -> Option<()> {
        let n = self.p.len();
        let (_, _, closed) = self.fans();
        let mut inside = vec![false; n];
        for (t, c) in self.w.iter().zip(&closed) {
            for k in (0..3).filter(|&k| c[k]) {
                inside[t[k] as usize] = true;
            }
        }
        self.lines(rule, &inside)?;

        // The surface's Laplacian by cotangents, one row for every point inside a smooth fan.
        let mut area = vec![0.0f64; n];
        let mut entries: Vec<(u32, u32, f64)> = Vec::new();
        for (t, c) in self.w.iter().zip(&closed) {
            let (cot, double) = cotangents(&self.p, *t);
            for k in 0..3 {
                if c[k] {
                    area[t[k] as usize] += double.max(1e-12) / 6.0;
                }
                let j = (k + 1) % 3;
                for (x, y) in [(k, j), (j, k)] {
                    if c[x] {
                        entries.push((t[x], t[y], cot[k]));
                        entries.push((t[x], t[x], -cot[k]));
                    }
                }
            }
        }
        entries.sort_by_key(|&(a, b, _)| (a, b));
        let mut plate = Symmetric::new(n);
        let mut row: Vec<(usize, f64)> = Vec::new();
        for some in entries.chunk_by(|a, b| a.0 == b.0) {
            row.clear();
            for &(_, b, v) in some {
                match row.last_mut() {
                    Some(last) if last.0 == b as usize => last.1 += v,
                    _ => row.push((b as usize, v)),
                }
            }
            plate.add_square(&row, 1.0 / area[some[0].0 as usize].max(1e-9));
        }
        let (mut size, mut many) = (vec![0.0f64; n], vec![0.0f64; n]);
        for (f, t) in self.w.iter().enumerate() {
            for (&v, &at) in t.iter().zip(&self.grid[f]) {
                size[v as usize] += dot(self.cut.weights(at), self.wide[self.face[f] as usize]);
                many[v as usize] += 1.0;
            }
        }
        let long = |v: usize| {
            (rule.soft * size[v] / many[v].max(1.0))
                .min(rule.iron)
                .max(1e-4)
        };
        let pull: Vec<f64> = (0..n).map(|v| area[v] / long(v).powi(4)).collect();
        let start = self.p.clone();
        plate.relax(&mut self.p, &inside, Some((&start, &pull)))
    }

    /// A fold's own line runs smoothly on where the file's turns by at most `bend` degrees.
    fn lines(&mut self, rule: &Rule, inside: &[bool]) -> Option<()> {
        let n = self.p.len();
        let (e, side) = edges(&self.w);
        let mut hard = vec![false; e.len()];
        for (next, side) in self.next.iter().zip(&side) {
            for k in (0..3).filter(|&k| next[k] == NONE) {
                hard[side[k] as usize] = true;
            }
        }
        let line: Vec<[usize; 2]> = e
            .iter()
            .zip(hard)
            .map(|(e, hard)| (e.map(|i| i as usize), hard))
            .filter(|([a, b], hard)| *hard && !inside[*a] && !inside[*b])
            .map(|(e, _)| e)
            .collect();
        let mut ends: Vec<Vec<usize>> = vec![Vec::new(); n];
        for &[a, b] in &line {
            ends[a].push(b);
            ends[b].push(a);
        }
        // The file's own places hold; the points between them give way.
        let free: Vec<bool> = (0..n)
            .map(|v| !ends[v].is_empty() && v >= self.base)
            .collect();
        let flat = &self.flat;
        let mut wire = Symmetric::new(n);
        for v in 0..n {
            let &[a, b] = ends[v].as_slice() else {
                continue;
            };
            let (x, y) = (sub(flat[a], flat[v]), sub(flat[b], flat[v]));
            let (la, lb) = (norm(x).max(1e-12), norm(y).max(1e-12));
            if v < self.base && -dot(x, y) / (la * lb) < rule.bend.to_radians().cos() {
                continue;
            }
            let row = [(a, 1.0 / la), (b, 1.0 / lb), (v, -1.0 / la - 1.0 / lb)];
            wire.add_square(&row, 2.0 / (la + lb));
        }
        let mut lines = flat.clone();
        wire.relax(&mut lines, &free, None)?;

        // A long side beside a short one would swing out: at most `swing` of its length.
        let mut groups = Groups::new(n);
        for &[a, b] in line.iter().filter(|[a, b]| free[*a] && free[*b]) {
            groups.join(a as u32, b as u32);
        }
        let (own, many) = groups.numbers();
        let (mut away, mut long) = (vec![0.0f64; many], vec![1e-9; many]);
        for v in (0..n).filter(|&v| free[v]) {
            let g = own[v] as usize;
            away[g] = away[g].max(norm(sub(lines[v], flat[v])));
        }
        for &[a, b] in &line {
            long[own[if free[a] { a } else { b }] as usize] += norm(sub(flat[a], flat[b]));
        }
        for v in (0..n).filter(|&v| free[v]) {
            let g = own[v] as usize;
            let part = (rule.swing * long[g] / away[g].max(1e-12)).min(1.0);
            self.p[v] = add(flat[v], mul(sub(lines[v], flat[v]), part));
        }
        Some(())
    }

    /// The place on the file's triangles `some` nearest to point `v`: distance, triangle, weights.
    fn closest(&self, v: usize, some: impl Iterator<Item = usize>) -> Option<(f64, usize, P)> {
        let p = self.flat[v];
        let mut best: Option<(f64, usize, P)> = None;
        for f in some {
            let [a, b, c] = self.w[f].map(|i| self.flat[i as usize]);
            let (ab, ac, q) = (sub(b, a), sub(c, a), sub(p, a));
            let n = cross(ab, ac);
            let nn = dot(n, n).max(1e-20);
            let u = (dot(cross(q, ac), n) / nn).clamp(0.0, 1.0);
            let w = (dot(cross(ab, q), n) / nn).clamp(0.0, 1.0);
            let k = (u + w).max(1.0);
            let (u, w) = (u / k, w / k);
            let away = norm(sub(add(a, add(mul(ab, u), mul(ac, w))), p));
            if best.is_none_or(|b| away < b.0) {
                best = Some((away, f, [1.0 - u - w, u, w]));
            }
        }
        best
    }

    /// Two sheets close together, back to back (a shoulder plate) or one over the other (a collar
    /// on a robe), may not pass through each other: where less than `least` of the file's distance
    /// would be left, both stay nearer to the file's polygons.
    fn apart(&mut self, least: f64) {
        const REACH: f64 = 0.03;
        let count = self.flat.len();
        let g: Vec<P> = self
            .w
            .iter()
            .map(|&t| unit(outward(&self.flat, t)))
            .collect();
        let mut n = vec![[0.0; 3]; count];
        let mut own: Vec<Vec<u32>> = vec![Vec::new(); count];
        for ((t, &g), &f) in self.w.iter().zip(&g).zip(&self.face) {
            for &v in t {
                n[v as usize] = add(n[v as usize], g);
                if own[v as usize].last() != Some(&f) {
                    own[v as usize].push(f);
                }
            }
        }
        n.iter_mut().for_each(|n| *n = unit(*n));
        let middles = self.middles();
        let tree = Tree::new(&middles);
        let mut near = Vec::new();
        /// A point, the triangle straight over or under it, where on it, and how far.
        struct Over {
            v: usize,
            t: [u32; 3],
            bary: P,
            gap: f64,
        }
        let mut over: Vec<Over> = Vec::new();
        for v in (0..count).filter(|&v| !own[v].is_empty()) {
            tree.nearest(self.flat[v], 40, &mut near);
            let near = || near.iter().map(|&(_, f)| f as usize);
            let faces = |f: usize| dot(g[f], n[v]);
            let other = |f: usize| {
                !own[v]
                    .iter()
                    .any(|&o| self.beside[o as usize].binary_search(&self.face[f]).is_ok())
            };
            let back = self.closest(v, near().filter(|&f| faces(f) < -0.3));
            let same = self.closest(v, near().filter(|&f| faces(f) > 0.3 && other(f)));
            for (away, f, bary) in [back, same].into_iter().flatten() {
                let t = self.w[f];
                let gap = dot(sub(self.flat[v], mix(&self.flat, t, bary)), n[v]);
                // Only what lies straight over or under the point.
                if away < REACH && gap.abs() > (0.7 * away).max(0.0003) {
                    over.push(Over { v, t, bary, gap });
                }
            }
        }
        if over.is_empty() {
            return;
        }
        let start = self.p.clone();
        let mut hold = Hold::new(&self.w, count);
        for _ in 0..12 {
            let mut more = vec![0.0f64; count];
            let mut bad = false;
            for o in &over {
                let thick = o.gap.abs();
                let left =
                    dot(sub(self.p[o.v], mix(&self.p, o.t, o.bary)), n[o.v]) * o.gap.signum();
                if left < least * thick * 0.95 {
                    bad = true;
                    let need = 1.0 - (1.0 - least) * thick / (thick - left);
                    for v in o.t.into_iter().chain([o.v as u32]) {
                        more[v as usize] = more[v as usize].max(need);
                    }
                }
            }
            if !bad {
                break;
            }
            hold.more(&more);
            self.p = hold.between(&start, &self.flat);
        }
    }

    /// Needle-thin polygons whose corners look different ways make patches that lap over
    /// themselves, a splinter on a nose. Where a small triangle turned by more than a right angle
    /// from the polygon it is cut from, the surface stays nearer to the polygon; on it nothing is
    /// turned, so this ends.
    fn unfold(&mut self) {
        let start = self.p.clone();
        let mut hold = Hold::new(&self.w, self.p.len());
        for round in 0..24 {
            let mut more = vec![0.0f64; self.p.len()];
            let turned: Vec<usize> = self.turned().collect();
            for v in turned.iter().flat_map(|&f| self.w[f]) {
                more[v as usize] = if round < 16 { 0.2 } else { 1.0 };
            }
            if turned.is_empty() {
                break;
            }
            hold.more(&more);
            self.p = hold.between(&start, &self.flat);
        }
    }

    /// An open edge that rests on another sheet in the file (a beard on a cheek) goes where that
    /// sheet goes and a millimetre under it, so no slit opens and nothing shows through.
    fn rest(&mut self) {
        const REACH: f64 = 0.0015;
        const TUCK: f64 = 0.001;
        let (e, side) = edges(&self.w);
        let mut users = vec![0u32; e.len()];
        side.iter().flatten().for_each(|&s| users[s as usize] += 1);
        let mut edge: Vec<u32> = e
            .iter()
            .zip(users)
            .filter(|(_, n)| *n == 1)
            .flat_map(|(e, _)| *e)
            .collect();
        edge.sort_unstable();
        edge.dedup();
        // The file triangles a point of the edge is a corner of or lies on. They and those that run
        // smoothly on from them are its own sheet: small polygons reach on within `REACH`.
        let mut own: BTreeMap<u32, Vec<u32>> = edge.iter().map(|&v| (v, Vec::new())).collect();
        for (t, &f) in self.w.iter().zip(&self.face) {
            for v in t {
                if let Some(own) = own.get_mut(v).filter(|own| !own.contains(&f)) {
                    own.push(f);
                }
            }
        }
        let middles = self.middles();
        let tree = Tree::new(&middles);
        let mut near = Vec::new();
        let mut moves = Vec::new();
        for (&v, own) in &own {
            tree.nearest(self.flat[v as usize], 40, &mut near);
            let other = near.iter().map(|&(_, f)| f as usize).filter(|&f| {
                !own.iter()
                    .any(|&o| self.beside[o as usize].binary_search(&self.face[f]).is_ok())
            });
            if let Some((away, f, bary)) = self.closest(v as usize, other) {
                if away < REACH {
                    let under = mul(unit(outward(&self.p, self.w[f])), TUCK);
                    moves.push((v, sub(mix(&self.p, self.w[f], bary), under)));
                }
            }
        }
        let before = self.p.clone();
        for (v, to) in moves {
            self.p[v as usize] = to;
        }
        // A move that turns a small triangle over is taken back; without any, none is.
        for _ in 0..8 {
            let turned: Vec<[u32; 3]> = self.turned().map(|f| self.w[f]).collect();
            let mut back = false;
            for v in turned.into_iter().flatten().map(|v| v as usize) {
                back |= self.p[v] != before[v];
                self.p[v] = before[v];
            }
            if !back {
                break;
            }
        }
    }

    /// The small triangles turned by more than a right angle from the polygon they are cut from.
    fn turned(&self) -> impl Iterator<Item = usize> + '_ {
        let over = |&t: &[u32; 3]| dot(outward(&self.p, t), outward(&self.flat, t)) < 0.0;
        self.w
            .iter()
            .enumerate()
            .filter(move |(_, t)| over(t))
            .map(|(f, _)| f)
    }
    /// The middle of every triangle on the file's polygons.
    fn middles(&self) -> Vec<P> {
        self.w
            .iter()
            .map(|&t| mix(&self.flat, t, [1.0 / 3.0; 3]))
            .collect()
    }

    /// One normal per fan: its faces' average by their angle there.
    fn normals(&self, root: &[[u32; 3]], many: usize) -> Vec<P> {
        let mut out = vec![[0.0; 3]; many];
        for (&t, root) in self.w.iter().zip(root) {
            let g = unit(outward(&self.p, t));
            let q = t.map(|i| self.p[i as usize]);
            for k in 0..3 {
                let a = unit(sub(q[(k + 1) % 3], q[k]));
                let b = unit(sub(q[(k + 2) % 3], q[k]));
                let angle = dot(a, b).clamp(-1.0, 1.0).acos();
                let r = root[k] as usize;
                out[r] = add(out[r], mul(g, angle));
            }
        }
        out.iter_mut().for_each(|n| *n = unit(*n));
        out
    }

    /// The normals of the finished surface, evened out along the skin over `soft` of the file
    /// polygons' size there (a face's are small, a giant's large), never across a fold. The paint
    /// carries the small relief already.
    fn light(&self, root: &[[u32; 3]], many: usize, soft: f64) -> Option<Vec<P>> {
        let mut s = self.normals(root, many);
        let (mut far, mut count) = (vec![0.0f64; many], vec![0.0f64; many]);
        let mut area = vec![0.0f64; many];
        let mut at = vec![[0.0; 3]; many];
        let mut entries: Vec<(u32, u32, f64)> = Vec::with_capacity(self.w.len() * 3);
        for (f, (&t, root)) in self.w.iter().zip(root).enumerate() {
            let (cot, double) = cotangents(&self.p, t);
            for k in 0..3 {
                let r = root[k] as usize;
                far[r] += dot(
                    self.cut.weights(self.grid[f][k]),
                    self.wide[self.face[f] as usize],
                );
                count[r] += 1.0;
                area[r] += double.max(1e-12) / 6.0;
                at[r] = self.p[t[k] as usize];
                let (a, b) = (root[k], root[(k + 1) % 3]);
                if a != b {
                    entries.push((a.min(b), a.max(b), cot[k]));
                }
            }
        }
        let far: Vec<f64> = far
            .iter()
            .zip(count)
            .map(|(f, n)| (soft * f / n).powi(2))
            .collect();
        let mut spread = Symmetric::new(many);
        for (r, a) in area.iter().enumerate() {
            spread.add(r, r, *a);
        }
        entries.sort_by_key(|&(a, b, _)| (a, b));
        for some in entries.chunk_by(|x, y| (x.0, x.1) == (y.0, y.1)) {
            let (a, b) = (some[0].0 as usize, some[0].1 as usize);
            // An obtuse corner must not push light away.
            let v = some.iter().map(|x| x.2).sum::<f64>().max(0.0) * (far[a] + far[b]) / 2.0;
            spread.add(a, b, -v);
            spread.add(a, a, v);
            spread.add(b, b, v);
        }
        for (s, a) in s.iter_mut().zip(&area) {
            *s = mul(*s, *a);
        }
        spread.solve(&at, &mut s)?;
        s.iter_mut().for_each(|n| *n = unit(*n));
        Some(s)
    }

    /// The influences of every place. The file's copies of a place may carry different ones (a
    /// collar's border on the neck and on the robe): their average is the place's, and the points
    /// between are mixed of the places. Mixed of their own triangle's copies instead, the point
    /// beside such a place would jump.
    fn skins(&self) -> Vec<Skin4> {
        let m = self.cut.small.len();
        // Per file triangle the places at its corners.
        let mut places = vec![[0u32; 3]; self.t.len()];
        for (c, (t, grid)) in self.w.iter().zip(&self.grid).enumerate() {
            for k in 0..3 {
                let steps = self.cut.steps(grid[k]);
                if let Some(corner) = steps.iter().position(|&s| s == self.cut.n) {
                    places[c / m][corner] = t[k];
                }
            }
        }
        let mut copies: Vec<Vec<(Skin4, f32)>> = vec![Vec::new(); self.base];
        for (corners, places) in self.t.iter().zip(&places) {
            for (&v, &place) in corners.iter().zip(places) {
                copies[place as usize].push((self.skin[v as usize], 1.0));
            }
        }
        for all in &mut copies {
            let share = 1.0 / all.len().max(1) as f32;
            all.iter_mut().for_each(|(_, by)| *by = share);
        }
        let mut out = vec![Skin4::ZERO; self.p.len()];
        let mut known = vec![false; self.p.len()];
        for (c, (t, grid)) in self.w.iter().zip(&self.grid).enumerate() {
            for k in 0..3 {
                let v = t[k] as usize;
                if std::mem::replace(&mut known[v], true) {
                    continue;
                }
                let weights = self.cut.weights(grid[k]);
                let mut terms = Vec::new();
                for (&place, by) in places[c / m].iter().zip(weights) {
                    let copies = copies[place as usize].iter();
                    terms.extend(copies.map(|&(skin, share)| (skin, share * by as f32)));
                }
                out[v] = blend_influences(&terms);
            }
        }
        out
    }

    /// The parts as the game draws them: one vertex per place, uv corner and side of a fold.
    fn pack(&self, parts: &[SubMesh], soft: f64) -> Option<Vec<HdSubMesh>> {
        let (root, many, _) = self.fans();
        let normal = self.light(&root, many, soft)?;
        let cut = &self.cut;
        let m = cut.small.len();
        let skin = self.skins();
        let step = FILE_STEPS as usize / cut.n;
        let mut out = Vec::with_capacity(parts.len());
        for (i, part) in parts.iter().enumerate() {
            // The file stores many corners twice with one uv; the light no longer tells them apart.
            let mut known: BTreeMap<(u32, u32, [i64; 2]), u32> = BTreeMap::new();
            let (mut vertices, mut indices, mut weights) = (Vec::new(), Vec::new(), Vec::new());
            let mut file = FilePolygons::default();
            for f in (0..self.sub.len()).filter(|&f| self.sub[f] == i as u32) {
                let own = u16::try_from(file.triangles.len()).ok()?;
                let mut corners = [0u32; 3];
                for c in f * m..(f + 1) * m {
                    let uv = |b: P| -> [f32; 2] {
                        let of = |a: usize| {
                            (0..3)
                                .map(|k| self.uv[self.t[f][k] as usize][a] * b[k])
                                .sum::<f64>() as f32
                        };
                        [of(0), of(1)]
                    };
                    for k in 0..3 {
                        let (w, r) = (self.w[c][k], root[c][k]);
                        let steps = cut.steps(self.grid[c][k]);
                        let next = vertices.len() as u32;
                        let at = uv(steps.map(|s| s as f64 / cut.n as f64));
                        let paint = at.map(|c| (f64::from(c) * 1e6).round() as i64);
                        let id = *known.entry((w, r, paint)).or_insert(next);
                        if id == next {
                            vertices.push(HdVertex {
                                position: self.p[w as usize].map(|c| c as f32),
                                normal: normal[r as usize].map(|c| c as f32),
                                uv: at,
                            });
                            weights.push(to_hd_skin(skin[w as usize]));
                            file.at
                                .push(([steps[1] * step, steps[2] * step].map(|s| s as u8), own));
                        }
                        if let Some(corner) = steps.iter().position(|&s| s == cut.n) {
                            corners[corner] = id;
                        }
                        indices.push(id);
                    }
                }
                file.triangles.push(corners);
            }
            let bound = weights.iter().any(|s| s.weight.iter().any(|w| *w > 0.0));
            out.push(HdSubMesh {
                vertices,
                indices,
                texture: part.material_texture_name(),
                skin: bound.then_some(weights),
                file: Some(file),
            });
        }
        Some(out)
    }
}

/// Half the cotangent opposite every side (side k runs from corner k to k + 1), and twice the area.
/// The bound only keeps a line without area finite: a lower one shifts the points of needle-thin
/// triangles along the surface, which laps over itself there.
fn cotangents(p: &[P], t: [u32; 3]) -> ([f64; 3], f64) {
    let q = t.map(|i| p[i as usize]);
    let double = norm(cross(sub(q[1], q[0]), sub(q[2], q[0])));
    let cot = [0, 1, 2].map(|k| {
        let o = q[(k + 2) % 3];
        let along = dot(sub(q[k], o), sub(q[(k + 1) % 3], o));
        (along / double.max(1e-14)).clamp(-1000.0, 1000.0) / 2.0
    });
    (cot, double)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use sf_assets::msb::{MeshTriangle, MeshVertex};

    fn part(points: &[P], faces: &[[u32; 3]]) -> SubMesh {
        SubMesh {
            vertices: points
                .iter()
                .map(|p| MeshVertex {
                    position: p.map(|c| c as f32),
                    normal: unit(*p).map(|c| c as f32),
                    weights: [255, 0, 0, 0],
                    uv: [p[0] as f32, p[1] as f32],
                    bone_indices: [3, 0, 0, 0],
                })
                .collect(),
            triangles: faces
                .iter()
                .map(|f| MeshTriangle {
                    indices: f.map(|i| i as u16),
                    control: 0,
                })
                .collect(),
            material_raw: vec![0; 206],
        }
    }

    /// A ball of file polygons in two submeshes that meet at its equator, outward as the game winds.
    fn ball(squash: f64) -> Vec<SubMesh> {
        let mesh = crate::testmesh::sphere(6, 8);
        let points: Vec<P> = mesh
            .positions
            .iter()
            .map(|p| [0, 1, 2].map(|k| f64::from(p[k]) * [squash, 1.0, 1.0][k]))
            .collect();
        let faces: Vec<[u32; 3]> = mesh
            .faces
            .iter()
            .map(|&f| {
                let middle = mix(&points, f, [1.0 / 3.0; 3]);
                match dot(outward(&points, f), middle) > 0.0 {
                    true => f,
                    false => [f[0], f[2], f[1]],
                }
            })
            .collect();
        let north = |f: &&[u32; 3]| f.iter().map(|&v| points[v as usize][1]).sum::<f64>() > 0.0;
        let up: Vec<[u32; 3]> = faces.iter().filter(north).copied().collect();
        let down: Vec<[u32; 3]> = faces.iter().filter(|f| !north(f)).copied().collect();
        vec![part(&points, &up), part(&points, &down)]
    }

    fn done(parts: &[SubMesh], segments: u32) -> Vec<HdSubMesh> {
        refine(
            parts,
            &vec![Some(vec![7, 8, 9, 3]); parts.len()],
            segments,
            &Rule::default(),
        )
        .unwrap()
    }

    #[test]
    fn a_ball_in_two_parts_becomes_one_closed_round_surface() {
        let parts = ball(1.0);
        for n in 1..=4 {
            let out = done(&parts, n);
            assert_eq!(out, done(&parts, n), "the same input gives the same bits");
            // Every side of a small triangle is met once from the other side, across the parts too.
            let mut sides: BTreeMap<[[u32; 3]; 2], i32> = BTreeMap::new();
            for (sm, file) in out.iter().zip(&parts) {
                assert_eq!(
                    sm.indices.len(),
                    file.triangles.len() * 3 * (n * n) as usize
                );
                assert!(sm.file.as_ref().unwrap().fits(sm.vertices.len()));
                for t in sm.indices.as_chunks::<3>().0 {
                    let p = t.map(|i| {
                        sm.vertices[i as usize]
                            .position
                            .map(|c| (c + 0.0).to_bits())
                    });
                    for k in 0..3 {
                        let (a, b) = (p[k], p[(k + 1) % 3]);
                        *sides.entry([a.min(b), a.max(b)]).or_default() +=
                            if a < b { 1 } else { -1 };
                    }
                }
                for (v, s) in sm.vertices.iter().zip(sm.skin.as_ref().unwrap()) {
                    let p = v.position.map(f64::from);
                    assert!((0.9..1.03).contains(&norm(p)), "off the ball: {p:?}");
                    if n > 1 {
                        assert!(dot(unit(p), v.normal.map(f64::from)) > 0.97);
                    }
                    assert_eq!((s.bone[0], s.weight[0]), (3, 1.0));
                }
            }
            assert!(sides.values().all(|n| *n == 0), "a crack or a turned side");
        }
        // Rounder than the file: the middles of its triangles come out towards the ball.
        let far = |n: u32| {
            let sm = &done(&parts, n)[0];
            let file = sm.file.as_ref().unwrap();
            let p = |v: u32| sm.vertices[v as usize].position.map(f64::from);
            let flat = file.triangles[20].map(p);
            let t: Vec<P> = flat.to_vec();
            let inside = file.at.iter().position(|a| *a == ([4, 4], 20)).unwrap();
            norm(p(inside as u32)) - norm(mix(&t, [0, 1, 2], [1.0 / 3.0; 3]))
        };
        assert!(far(3) > 0.02, "{}", far(3));
    }

    /// A small mesh keeps its shape as a large one of the same polygons does: the ironing goes by
    /// their size, so a lip of small ones is not pressed flat.
    #[test]
    fn small_polygons_are_ironed_by_their_size() {
        let made = |size: f32| {
            let mut parts = ball(0.5);
            for v in parts.iter_mut().flat_map(|p| &mut p.vertices) {
                v.position = v.position.map(|c| c * size);
            }
            let mut s = Surface::new(&parts, &[None, None]).unwrap();
            let rule = Rule::default();
            s.fold(rule.crease, rule.thin).unwrap();
            s.curve(3, rule.lean);
            s.smooth(&rule).unwrap();
            s.p
        };
        for (p, q) in made(0.03125).iter().zip(made(0.015625)) {
            assert!(norm(sub(*p, mul(q, 2.0))) < 1e-8, "{p:?} {q:?}");
        }
    }

    /// The nose of the undead Rohan: on needle-thin polygons the patches lapped over themselves.
    #[test]
    fn needle_thin_polygons_do_not_lap_over_themselves() {
        for squash in [0.2, 0.05, 0.01] {
            let parts = ball(squash);
            let mut s = Surface::new(&parts, &[None, None]).unwrap();
            let rule = Rule::default();
            s.fold(rule.crease, rule.thin).unwrap();
            s.curve(3, rule.lean);
            s.smooth(&rule).unwrap();
            s.apart(rule.least);
            s.unfold();
            assert_eq!(s.turned().count(), 0);
            s.rest();
            assert_eq!(s.turned().count(), 0);
        }
    }

    /// A strip of quads along x, `step` wide each, its lower border open at y = 0.
    fn strip(step: f64, many: u32, z: f64) -> SubMesh {
        let points: Vec<P> = (0..=many)
            .flat_map(|i| [0.0, 1.0, 2.0].map(|j| [f64::from(i) * step, j * step, z]))
            .collect();
        let faces: Vec<[u32; 3]> = (0..many)
            .flat_map(|i| [0, 1].map(|j| i * 3 + j))
            .flat_map(|a| [[a, a + 1, a + 3], [a + 1, a + 4, a + 3]])
            .collect();
        part(&points, &faces)
    }

    /// An open border of polygons smaller than the reach of `rest` does not rest on its own sheet;
    /// on another one it does.
    #[test]
    fn a_border_of_small_polygons_does_not_rest_on_its_own_sheet() {
        let moved = |parts: &[SubMesh]| {
            let mut s = Surface::new(parts, &vec![None; parts.len()]).unwrap();
            let rule = Rule::default();
            s.fold(rule.crease, rule.thin).unwrap();
            s.curve(3, rule.lean);
            let before = s.p.clone();
            s.rest();
            before.iter().zip(&s.p).filter(|(a, b)| a != b).count()
        };
        let small = strip(0.0012, 6, 0.0);
        assert_eq!(moved(std::slice::from_ref(&small)), 0);
        assert!(moved(&[small, strip(0.0012, 6, 0.001)]) > 0);
    }

    /// Two copies of an edge's places carry different bones: the skin runs through without a jump.
    #[test]
    fn copies_with_other_bones_mix_evenly_across_their_edge() {
        let near = [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]];
        let far = [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
        let mut parts = [part(&near, &[[0, 1, 2]]), part(&far, &[[0, 2, 1]])];
        for v in &mut parts[1].vertices {
            v.bone_indices = [2, 0, 0, 0];
        }
        let own = Some(vec![0, 1, 2, 3]);
        let mut s = Surface::new(&parts, &[own.clone(), own]).unwrap();
        s.fold(80.0, 145.0).unwrap();
        s.curve(4, 22.0);
        let skin = s.skins();
        for (p, skin) in s.p.iter().zip(&skin) {
            // Half and half on the edge, all of its own at the far corner, straight between.
            let own = 0.5 + p[0].abs() / 2.0;
            let bone = if p[0] > 0.0 { 2 } else { 3 };
            let have: f32 = (0..4)
                .filter(|&k| skin.bone[k] == bone)
                .map(|k| skin.weight[k])
                .sum();
            assert!((f64::from(have) - own).abs() < 1e-5, "{p:?} {skin:?}");
        }
    }

    /// Thousands of triangles on one edge or round one place are not taken on.
    #[test]
    fn a_mesh_of_many_triangles_on_one_edge_is_left_as_it_is() {
        let on_edge = |many: u32| {
            let mut points = vec![[0.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
            points.extend((0..many).map(|i| {
                let turn = f64::from(i) / f64::from(many) * std::f64::consts::TAU;
                [turn.cos(), turn.sin(), 0.5]
            }));
            let faces: Vec<[u32; 3]> = (0..many).map(|i| [0, 1, i + 2]).collect();
            refine(&[part(&points, &faces)], &[None], 1, &Rule::default())
        };
        assert!(on_edge(8).is_some());
        assert!(on_edge(65).is_none());
        assert!(on_edge(20_000).is_none());
    }

    #[test]
    fn damaged_meshes_are_refused_or_skipped() {
        let rule = Rule::default();
        assert!(refine(&[], &[], 3, &rule).is_none());
        let mut parts = ball(1.0);
        parts[1].vertices[4].position[2] = f32::NAN;
        assert!(refine(&parts, &[], 3, &rule).is_none());
        let mut parts = ball(1.0);
        parts[0].vertices[4].normal = [f32::INFINITY; 3];
        let own = parts[0].triangles.len();
        // Past the end, a line, and a triangle stored twice.
        for indices in [[0, 1, 60_000], [2, 2, 9], parts[0].triangles[5].indices] {
            parts[0].triangles.push(MeshTriangle {
                indices,
                control: 0,
            });
        }
        let out = done(&parts, 3);
        assert_eq!(out[0].file.as_ref().unwrap().triangles.len(), own);
        for v in out.iter().flat_map(|sm| &sm.vertices) {
            assert!(v.position.iter().chain(&v.normal).all(|c| c.is_finite()));
        }
    }

    /// Every figure of the game gets the surface, and nowhere does it lap over itself.
    #[test]
    #[ignore = "heavy: makes every skinned figure of the corpus (~1 min release)"]
    fn every_figure_gets_the_surface() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
            return;
        };
        let folder = std::path::Path::new(&corpus).join("skinning").join("b20");
        let mut names: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with("figure_") && n.ends_with(".msb"))
            .collect();
        names.sort();
        let rule = Rule::default();
        let mut wrong = Vec::new();
        for name in &names {
            let Ok(msb) = sf_assets::MsbDocument::parse(&std::fs::read(folder.join(name)).unwrap())
            else {
                continue;
            };
            let made = || -> Option<usize> {
                let mut s = Surface::new(&msb.submeshes, &[])?;
                s.fold(rule.crease, rule.thin)?;
                s.curve(3, rule.lean);
                s.smooth(&rule)?;
                s.apart(rule.least);
                s.unfold();
                s.rest();
                // A line has no side to turn.
                let lapped = s.turned().filter(|&f| norm(outward(&s.p, s.w[f])) > 1e-9);
                Some(lapped.count())
            };
            if made() != Some(0) {
                wrong.push(name);
            }
        }
        assert!(names.len() > 500 && wrong.is_empty(), "{wrong:?}");
    }
}

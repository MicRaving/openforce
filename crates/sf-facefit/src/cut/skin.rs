// SPDX-License-Identifier: GPL-3.0-or-later
//! The converted model's skin, cut finer and opened along a line. Every corner stays a **place on
//! the model's triangles** (up to three of its vertices with weights), so what is written needs no
//! coordinates of its own (FACE-02-72).

use std::collections::{HashMap, HashSet};

use super::maths::{add, cross, len, mix, scale, sub, Line, P};

/// A place on the model: vertices of one of its triangles and their weights (0: unused).
pub type On = [(u32, f64); 3];

/// Corners this near each other are one point (metres).
const WELD: f64 = 2e-5;
/// A corner of the model this near a line counts as lying on it: no slivers are cut.
const ON_LINE: f64 = 1.5e-4;

#[derive(Clone, Debug, Default)]
pub struct Skin {
    pub place: Vec<P>,
    pub normal: Vec<P>,
    pub uv: Vec<[f64; 2]>,
    pub on: Vec<On>,
    /// The lower lip's side of the cut.
    pub lower: Vec<bool>,
    pub tris: Vec<[u32; 3]>,
    /// Per triangle, the submesh and the triangle of the whole model it was part of.
    pub sub: Vec<u32>,
    pub parent: Vec<u32>,
    /// Per corner, its point: corners at one place on one side of the cut are one, so a seam of
    /// the uvs never opens; and one corner of every point.
    pub point: Vec<u32>,
    pub first: Vec<u32>,
}

fn blend(a: On, b: On, t: f64) -> On {
    let mut out: On = [(0, 0.0); 3];
    let of_a = a.iter().map(|(v, w)| (*v, w * (1.0 - t)));
    let of_b = b.iter().map(|(v, w)| (*v, w * t));
    for (v, w) in of_a.chain(of_b).filter(|x| x.1 > 0.0) {
        let own = out.iter().position(|o| o.1 > 0.0 && o.0 == v);
        if let Some(o) = own.or_else(|| out.iter().position(|o| o.1 == 0.0)) {
            out[o] = (v, out[o].1 + w);
        }
    }
    out
}

impl Skin {
    /// Find the points again after corners came or went.
    pub fn weld(&mut self) {
        let mut ids: HashMap<([i64; 3], bool), u32> = HashMap::new();
        self.point.clear();
        self.first.clear();
        for (i, (p, lower)) in self.place.iter().zip(&self.lower).enumerate() {
            let key = (p.map(|x| (x / WELD).round() as i64), *lower);
            let id = *ids.entry(key).or_insert_with(|| {
                self.first.push(i as u32);
                self.first.len() as u32 - 1
            });
            self.point.push(id);
        }
    }

    pub fn points(&self) -> usize {
        self.first.len()
    }

    /// The place of a point.
    pub fn spot(&self, point: usize) -> P {
        self.place[self.first[point] as usize]
    }

    /// A triangle's points.
    pub fn at_points(&self, t: [u32; 3]) -> [usize; 3] {
        t.map(|i| self.point[i as usize] as usize)
    }

    pub fn middle(&self, t: [u32; 3]) -> P {
        let [a, b, c] = t.map(|i| self.place[i as usize]);
        scale(add(add(a, b), c), 1.0 / 3.0)
    }

    /// Drop the triangles whose middle `gone` names.
    pub fn remove(&mut self, gone: impl Fn(P) -> bool) {
        let keep: Vec<bool> = self.tris.iter().map(|t| !gone(self.middle(*t))).collect();
        self.remove_tris(&keep);
    }

    /// Drop the triangles marked `gone` (one flag per triangle).
    pub fn remove_tris(&mut self, gone: &[bool]) {
        let mut of = gone.iter().copied();
        self.tris.retain(|_| !of.next().unwrap_or(false));
        for list in [&mut self.sub, &mut self.parent] {
            let mut of = gone.iter().copied();
            list.retain(|_| !of.next().unwrap_or(false));
        }
    }

    /// Split edges: `wanted(a, b)` gets an edge's corners, in the same order for every copy of
    /// the edge, and gives the share of the way where it is cut. Returns how many were.
    pub fn split(&mut self, wanted: impl Fn(&Skin, usize, usize) -> Option<f64>) -> usize {
        let mut made: HashMap<(u32, u32), Option<u32>> = HashMap::new();
        let old = self.place.len();
        let mut fresh: Vec<(u32, u32, f64)> = Vec::new();
        let mut tris = Vec::with_capacity(self.tris.len());
        let (mut sub_of, mut parent) = (Vec::new(), Vec::new());
        let place =
            |fresh: &[(u32, u32, f64)], i: u32| match fresh.get((i as usize).wrapping_sub(old)) {
                Some((a, b, t)) => mix(self.place[*a as usize], self.place[*b as usize], *t),
                None => self.place[i as usize],
            };
        for (k, t) in self.tris.iter().enumerate() {
            let mut new = [None; 3];
            for (e, slot) in new.iter_mut().enumerate() {
                let (mut a, mut b) = (t[e], t[(e + 1) % 3]);
                if self.point[a as usize] > self.point[b as usize] {
                    (a, b) = (b, a);
                }
                *slot = *made.entry((a, b)).or_insert_with(|| {
                    let at = wanted(self, a as usize, b as usize)?;
                    fresh.push((a, b, at));
                    Some((old + fresh.len() - 1) as u32)
                });
            }
            let [x, y, z] = *t;
            match new {
                [None, None, None] => tris.push(*t),
                [Some(a), Some(b), Some(c)] => {
                    tris.extend([[x, a, c], [a, y, b], [c, b, z], [a, b, c]]);
                }
                _ => {
                    for r in 0..3 {
                        let (i, j, l) = (t[r], t[(r + 1) % 3], t[(r + 2) % 3]);
                        match (new[r], new[(r + 1) % 3], new[(r + 2) % 3]) {
                            (Some(m), None, None) => tris.extend([[i, m, l], [m, j, l]]),
                            // The corner between the two cut edges comes off; what is left is
                            // parted along the shorter way, whichever way round it is read.
                            (None, Some(p), Some(q)) => {
                                tris.push([p, l, q]);
                                let one = len(sub(place(&fresh, i), place(&fresh, p)));
                                let two = len(sub(place(&fresh, j), place(&fresh, q)));
                                if one <= two {
                                    tris.extend([[i, j, p], [i, p, q]]);
                                } else {
                                    tris.extend([[i, j, q], [j, p, q]]);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            sub_of.resize(tris.len(), self.sub[k]);
            parent.resize(tris.len(), self.parent[k]);
        }
        if fresh.is_empty() {
            return 0;
        }
        for (a, b, t) in &fresh {
            let (a, b, t) = (*a as usize, *b as usize, *t);
            self.place.push(mix(self.place[a], self.place[b], t));
            self.normal.push(mix(self.normal[a], self.normal[b], t));
            let (u, v) = (self.uv[a], self.uv[b]);
            self.uv.push([0, 1].map(|c| u[c] * (1.0 - t) + v[c] * t));
            self.on.push(blend(self.on[a], self.on[b], t));
            self.lower.push(self.lower[a] && self.lower[b]);
        }
        self.tris = tris;
        self.sub = sub_of;
        self.parent = parent;
        self.weld();
        fresh.len()
    }

    /// Halve edges longer than `size` allows at their middle.
    pub fn refine(&mut self, size: impl Fn(P) -> f64) {
        for _ in 0..8 {
            let halved = self.split(|s, a, b| {
                let (p, q) = (s.place[a], s.place[b]);
                (len(sub(p, q)) > size(mix(p, q, 0.5))).then_some(0.5)
            });
            if halved == 0 {
                break;
            }
        }
    }

    /// Lay edges along `line` where `near` accepts both corners. Returns per corner whether it
    /// lies on the line. The cut is found on the edge itself, so its point stays on the model.
    fn crease(&mut self, line: &Line, near: impl Fn(P) -> bool) -> Vec<bool> {
        let off = |p: P| p[1] - line.at(p[2]);
        let old = self.place.len();
        let reached: Vec<bool> = self.place.iter().map(|p| near(*p)).collect();
        let on: Vec<bool> = self
            .place
            .iter()
            .zip(&reached)
            .map(|(p, near)| *near && off(*p).abs() < ON_LINE)
            .collect();
        self.split(|s, a, b| {
            if on[a] || on[b] || !reached[a] || !reached[b] {
                return None;
            }
            let (p, q) = (s.place[a], s.place[b]);
            let above = off(p) > 0.0;
            if above == (off(q) > 0.0) {
                return None;
            }
            let (mut low, mut high) = (0.0, 1.0);
            for _ in 0..40 {
                let t = (low + high) / 2.0;
                if (off(mix(p, q, t)) > 0.0) == above {
                    low = t;
                } else {
                    high = t;
                }
            }
            Some((low + high) / 2.0)
        });
        (0..self.place.len()).map(|i| i >= old || on[i]).collect()
    }

    /// Cut the skin open along `line`, `inset` short of its two ends. Returns the cut's upper and
    /// lower corners, side by side from one end to the other.
    pub fn open(&mut self, line: &Line, near: impl Fn(P) -> bool, inset: f64) -> [Vec<u32>; 2] {
        let mut on = self.crease(line, near);
        let used_point: Vec<bool> = {
            let mut u = vec![false; self.points()];
            for t in &self.tris {
                for p in self.at_points(*t) {
                    if let Some(slot) = u.get_mut(p) {
                        *slot = true;
                    }
                }
            }
            u
        };
        let ids: Vec<u32> = (0..on.len() as u32)
            .filter(|i| {
                let k = *i as usize;
                let used = self
                    .point
                    .get(k)
                    .and_then(|p| used_point.get(*p as usize))
                    .copied()
                    .unwrap_or(false);
                on[k]
                    && used
                    && self.place[k][2] > line.from + inset
                    && self.place[k][2] < line.to - inset
            })
            .collect();
        on.fill(false);
        for i in &ids {
            on[*i as usize] = true;
        }
        // The two ends of the cut stay one point (shared by the upper and lower side): duplicating
        // them opens a small hole at each mouth corner when the jaw moves (elf_worker_cold2's
        // green tip, briarwolves' black notches).
        let end_min = ids
            .iter()
            .copied()
            .min_by(|a, b| self.place[*a as usize][2].total_cmp(&self.place[*b as usize][2]));
        let end_max = ids
            .iter()
            .copied()
            .max_by(|a, b| self.place[*a as usize][2].total_cmp(&self.place[*b as usize][2]));
        let mut twin: HashMap<u32, u32> = ids.iter().map(|i| (*i, *i)).collect();
        for i in &ids {
            if Some(*i) == end_min || Some(*i) == end_max {
                continue;
            }
            let k = *i as usize;
            twin.insert(*i, self.place.len() as u32);
            self.place.push(self.place[k]);
            self.normal.push(self.normal[k]);
            self.uv.push(self.uv[k]);
            self.on.push(self.on[k]);
            self.lower.push(true);
        }
        for k in 0..self.tris.len() {
            let t = self.tris[k];
            // A triangle's side from its vertices off the line: corners on the line go with the
            // side its strict corners lie on. Using the middle alone put a small triangle that
            // touches a curved lip line at one on-line corner onto the wrong side, so one corner
            // moved with the jaw and the others with the upper lip, leaving a thin skin strand
            // across the open mouth (hero_male_head_ironheart_brown, short_grey).
            let mut above = false;
            let mut below = false;
            for i in t {
                if twin.contains_key(&i) {
                    continue;
                }
                let p = self.place[i as usize];
                let o = p[1] - line.at(p[2]);
                if o > 0.0 {
                    above = true;
                } else if o < 0.0 {
                    below = true;
                }
            }
            let m = self.middle(t);
            let lower = match (above, below) {
                (true, false) => false,
                (false, true) => true,
                _ => m[1] < line.at(m[2]),
            };
            if lower {
                self.tris[k] = t.map(|i| twin.get(&i).copied().unwrap_or(i));
            }
        }
        self.weld();
        let mut order = ids;
        order.sort_by(|a, b| self.place[*a as usize][2].total_cmp(&self.place[*b as usize][2]));
        let mut seen = HashSet::new();
        order.retain(|i| seen.insert(self.point[*i as usize]));
        let low = order.iter().map(|i| twin[i]).collect();
        [order, low]
    }

    /// Every point's neighbours along the edges.
    pub fn neighbours(&self) -> Vec<Vec<u32>> {
        let mut out = vec![Vec::new(); self.points()];
        for t in &self.tris {
            let p = self.at_points(*t);
            for k in 0..3 {
                let (a, b) = (p[k], p[(k + 1) % 3]);
                out[a].push(b as u32);
                out[b].push(a as u32);
            }
        }
        for n in &mut out {
            n.sort_unstable();
            n.dedup();
        }
        out
    }

    /// The points on edges that only one triangle has.
    pub fn border(&self) -> Vec<bool> {
        let mut uses: HashMap<(usize, usize), u32> = HashMap::new();
        for t in &self.tris {
            let p = self.at_points(*t);
            for k in 0..3 {
                let (a, b) = (p[k], p[(k + 1) % 3]);
                *uses.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        let mut out = vec![false; self.points()];
        for ((a, b), _) in uses.iter().filter(|u| *u.1 == 1) {
            out[*a] = true;
            out[*b] = true;
        }
        out
    }

    /// The connected sheet of every point, over the triangles `of` takes.
    pub fn sheets(&self, of: impl Fn(usize) -> bool) -> Vec<u32> {
        let tris = self.tris.iter().enumerate().filter(|(k, _)| of(*k));
        connected(
            self.points(),
            tris.flat_map(|(_, t)| {
                let [a, b, c] = self.at_points(*t);
                [(a, b), (b, c)]
            }),
        )
    }

    /// The surface's own direction at every point, its points standing at `spot`.
    pub fn facing(&self, spot: impl Fn(usize) -> P) -> Vec<P> {
        let mut out = vec![[0.0; 3]; self.points()];
        for t in &self.tris {
            let p = self.at_points(*t);
            let [a, b, c] = p.map(&spot);
            let n = cross(sub(b, a), sub(c, a));
            for i in p {
                out[i] = add(out[i], n);
            }
        }
        out.into_iter()
            .map(|n| scale(n, 1.0 / len(n).max(1e-15)))
            .collect()
    }
}

/// Names the connected groups of `n` things by one of their members.
pub fn connected(n: usize, pairs: impl Iterator<Item = (usize, usize)>) -> Vec<u32> {
    fn root(up: &mut [u32], mut i: usize) -> usize {
        while up[i] as usize != i {
            up[i] = up[up[i] as usize];
            i = up[i] as usize;
        }
        i
    }
    let mut up: Vec<u32> = (0..n as u32).collect();
    for (a, b) in pairs {
        let (a, b) = (root(&mut up, a), root(&mut up, b));
        up[a.max(b)] = a.min(b) as u32;
    }
    (0..n).map(|i| root(&mut up, i) as u32).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A flat square of 40 mm, `n` by `n` cells, ahead at 0; the right half is of submesh 1 with
    /// uv corners of its own.
    pub fn sheet(n: u32) -> Skin {
        let mut s = Skin::default();
        let w = n / 2 + 1;
        for half in 0..2u32 {
            let base = s.place.len() as u32;
            for y in 0..=n {
                for x in 0..w {
                    let at = |k: u32| f64::from(k) / f64::from(n) * 0.04 - 0.02;
                    s.on.push([(s.place.len() as u32, 1.0), (0, 0.0), (0, 0.0)]);
                    s.place.push([0.0, at(y), at(x + half * n / 2)]);
                    s.normal.push([1.0, 0.0, 0.0]);
                    s.uv.push([f64::from(x), f64::from(y)]);
                    s.lower.push(false);
                }
            }
            for y in 0..n {
                for x in 0..n / 2 {
                    let i = base + y * w + x;
                    for t in [[i, i + 1, i + w], [i + 1, i + w + 1, i + w]] {
                        s.parent.push(s.tris.len() as u32);
                        s.tris.push(t);
                        s.sub.push(half);
                    }
                }
            }
        }
        s.weld();
        s
    }

    fn area(s: &Skin) -> f64 {
        s.tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| s.place[i as usize]);
                len(cross(sub(b, a), sub(c, a))) / 2.0
            })
            .sum()
    }

    /// Every corner is where its weights say.
    fn stands_on(s: &Skin, model: &Skin) {
        for (p, on) in s.place.iter().zip(&s.on) {
            let mut q = [0.0; 3];
            for (v, w) in on {
                q = add(q, scale(model.place[*v as usize], *w));
            }
            assert!(len(sub(*p, q)) < 1e-12);
        }
    }

    #[test]
    fn a_finer_sheet_is_the_same_sheet_without_gaps() {
        let model = sheet(4);
        let mut s = model.clone();
        let border = s.border().iter().filter(|b| **b).count();
        assert_eq!(border, 16, "the seam between the submeshes is no edge");
        s.refine(|p| if len(p) < 0.01 { 0.002 } else { 0.05 });
        assert!(s.tris.len() > model.tris.len());
        assert!((area(&s) - 0.0016).abs() < 1e-12);
        for (i, _) in s.border().iter().enumerate().filter(|b| *b.1) {
            let p = s.spot(i);
            assert!((p[1].abs().max(p[2].abs()) - 0.02).abs() < 1e-9, "{p:?}");
        }
        stands_on(&s, &model);
        let sheets = s.sheets(|_| true);
        assert!(sheets.iter().all(|x| *x == sheets[0]));
    }

    #[test]
    fn a_cut_opens_along_the_line_and_only_there() {
        let model = sheet(8);
        let mut s = model.clone();
        let line = Line::new(&[[-11.0, 1.0], [0.0, 3.0], [11.0, 1.0]], false);
        let [up, low] = s.open(&line, |p| p[2].abs() < 0.016, 0.0009);
        assert!(up.len() >= 5 && up.len() == low.len());
        let corners = up.len();
        for (k, (a, b)) in up.iter().zip(&low).enumerate() {
            let (a, b) = (*a as usize, *b as usize);
            let p = s.place[a];
            assert_eq!(p, s.place[b]);
            assert!((p[1] - line.at(p[2])).abs() < ON_LINE);
            if k == 0 || k + 1 == corners {
                // The two ends of a cut stay one shared point: no hole at the corner.
                assert_eq!(s.point[a], s.point[b], "shared corner");
                assert!(!s.lower[a] && !s.lower[b]);
            } else {
                assert_ne!(s.point[a], s.point[b], "two lips");
                assert!(!s.lower[a] && s.lower[b]);
            }
        }
        assert!(up
            .windows(2)
            .all(|w| s.place[w[0] as usize][2] < s.place[w[1] as usize][2]));
        assert!((area(&s) - 0.0016).abs() < 1e-12);
        stands_on(&s, &model);
        // Beside the cut the sheet still holds together.
        let sheets = s.sheets(|_| true);
        assert!(sheets.iter().all(|x| *x == sheets[0]));
    }

    #[test]
    fn a_flat_sheet_faces_one_way() {
        let s = sheet(4);
        let n = s.facing(|i| s.spot(i));
        assert!(n.iter().all(|v| (v[0].abs() - 1.0).abs() < 1e-9));
        let mut s = s;
        s.remove(|m| m[1] < 0.0);
        assert_eq!((s.tris.len(), s.sub.len(), s.parent.len()), (16, 16, 16));
    }
}

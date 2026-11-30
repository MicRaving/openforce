// SPDX-License-Identifier: GPL-3.0-or-later
//! The region swap and the stitch (`FACE-02-02` step 7, as settled in `FACE-02-10`).
//!
//! The insert's outer border already lies on the host's smooth surface (the fit's rim field).
//! Both are mapped to a 2D chart around the head (azimuth and elevation seen from a point
//! behind the face, where the face is star-shaped); host triangles with a corner inside the
//! border's polygon are removed, and a zipper strip joins the host's cut border (the removed
//! region's longest boundary loop) to the insert's border, both walked in order and paired by
//! arc length. The strip is
//! painted with the host texture and shaded with the host's normals, and the insert's rim
//! takes the host's normals too, so neither paint nor light steps at the seam.

use std::collections::{BTreeMap, BTreeSet};

use sf_face::v3::{self, V3};

use crate::surface::{Surface, TriGrid};

/// The face-centred chart: a point behind the face and the face's axes.
#[derive(Clone, Copy, Debug)]
pub struct Chart {
    pub centre: V3,
    pub side: V3,
    pub up: V3,
    pub forward: V3,
}

impl Chart {
    /// Azimuth and elevation of `p` (radians).
    pub fn map(&self, p: V3) -> [f32; 2] {
        let d = v3::sub(p, self.centre);
        let (x, y, z) = (
            v3::dot(d, self.side),
            v3::dot(d, self.up),
            v3::dot(d, self.forward),
        );
        [x.atan2(z), y.atan2(x.hypot(z))]
    }
}

/// The zipper pairs the loops by angle when each winds round the border's middle once, within
/// this share of a turn (ours, FACE-02-34); else by arc length.
pub const WINDING_SLACK: f32 = 0.1;

/// One vertex of the strip.
#[derive(Clone, Copy, Debug)]
pub struct StripVertex {
    pub position: V3,
    pub uv: [f32; 2],
    pub normal: V3,
    /// The host vertex this is (`u32::MAX` on the insert's side).
    pub host_vertex: u32,
    /// The index into the insert's border this is (`u32::MAX` on the host's side).
    pub border_index: u32,
}

/// The result of the swap.
#[derive(Clone, Debug, Default)]
pub struct Stitch {
    /// Host (smooth) triangles kept.
    pub kept: Vec<usize>,
    /// Host triangles removed.
    pub removed: usize,
    pub strip_vertices: Vec<StripVertex>,
    pub strip_triangles: Vec<[u32; 3]>,
    /// The widest strip edge between host and insert, in mesh units.
    pub widest: f32,
}

impl Stitch {
    /// FACE-02-34: paint each strip triangle from the triangles of `host` not marked in
    /// `skipped` (the caller passes the kept triangles and the layers the bake skips, so the
    /// strip takes the paint of the host skin it replaces). The strip from a kept lock's edge to
    /// the insert's border spans the temple; its middle was nearest the lock, and the lock's
    /// hair, extended over the lock triangle's plane, lay on the temple as shards
    /// (`blondlonghair2`). With nothing left to read, the strip keeps its paint.
    pub fn paint_from(&mut self, host: &Surface, skipped: &[bool]) {
        let (tris, origin): (Vec<[u32; 3]>, Vec<usize>) = host
            .triangles
            .iter()
            .enumerate()
            .filter(|(i, _)| !skipped.get(*i).copied().unwrap_or(false))
            .map(|(i, t)| (*t, i))
            .unzip();
        if tris.is_empty() {
            return;
        }
        let grid = TriGrid::new(&host.positions, &tris);
        for t in &self.strip_triangles {
            let corners = t.map(|i| self.strip_vertices.get(i as usize).map(|v| v.position));
            let [Some(a), Some(b), Some(c)] = corners else {
                continue;
            };
            let mid = v3::scale(v3::add(v3::add(a, b), c), 1.0 / 3.0);
            let Some(h) = grid.nearest(mid, f32::MAX) else {
                continue;
            };
            let Some(&ht) = origin.get(h.triangle) else {
                continue;
            };
            let Some(tri) = host.triangles.get(ht) else {
                continue;
            };
            let tri = tri.map(|i| host.positions[i as usize]);
            for i in t {
                if let Some(v) = self.strip_vertices.get_mut(*i as usize) {
                    v.uv = host.uv_at(ht, plane_bary(v.position, tri));
                }
            }
        }
    }
}

/// Barycentrics of `p` projected onto the plane of `tri` (not clamped: outside the triangle
/// they extrapolate).
fn plane_bary(p: V3, tri: [V3; 3]) -> [f32; 3] {
    let (e1, e2) = (v3::sub(tri[1], tri[0]), v3::sub(tri[2], tri[0]));
    let d = v3::sub(p, tri[0]);
    let (a, b, c) = (v3::dot(e1, e1), v3::dot(e1, e2), v3::dot(e2, e2));
    let (x, y) = (v3::dot(d, e1), v3::dot(d, e2));
    let det = a * c - b * b;
    if det.abs() < 1e-20 {
        return [1.0, 0.0, 0.0];
    }
    let u = (c * x - b * y) / det;
    let v = (a * y - b * x) / det;
    [1.0 - u - v, u, v]
}

fn inside(poly: &[[f32; 2]], p: [f32; 2]) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + n - 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if p[0] < x {
                c = !c;
            }
        }
    }
    c
}

/// FACE-02-25: standing-off host geometry stays only where it hangs from the host outside the
/// face (a beard from the chin, a lock from the hairline). The pieces a stand-off would keep
/// (triangles with no corner in `in_face`), joined by shared corners, that have no corner
/// outside the face (`within` false everywhere) are islands - the dryad's modelled nose tip and
/// nostril rims, which the insert's nostril cavity leaves with nothing behind them - and go.
fn drop_islands(host: &Surface, within: &[bool], in_face: &mut [bool]) {
    let n = host.positions.len();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn root(p: &mut [u32], mut x: u32) -> u32 {
        while let Some(&q) = p.get(x as usize) {
            if q == x {
                break;
            }
            let up = p.get(q as usize).copied().unwrap_or(q);
            if let Some(slot) = p.get_mut(x as usize) {
                *slot = up;
            }
            x = q;
        }
        x
    }
    let kept = |t: &[u32; 3], f: &[bool]| {
        t.iter()
            .all(|v| !f.get(*v as usize).copied().unwrap_or(false))
    };
    for t in &host.triangles {
        if !kept(t, in_face) {
            continue;
        }
        let a = root(&mut parent, t[0]);
        for v in &t[1..] {
            let b = root(&mut parent, *v);
            if a != b {
                if let Some(slot) = parent.get_mut(b as usize) {
                    *slot = a;
                }
            }
        }
    }
    // Components reaching a corner outside the face.
    let mut anchored = vec![false; n];
    let mut member = vec![false; n];
    for t in &host.triangles {
        if !kept(t, in_face) {
            continue;
        }
        for v in t {
            let r = root(&mut parent, *v) as usize;
            if let Some(m) = member.get_mut(*v as usize) {
                *m = true;
            }
            if !within.get(*v as usize).copied().unwrap_or(true) {
                if let Some(a) = anchored.get_mut(r) {
                    *a = true;
                }
            }
        }
    }
    for v in 0..n {
        if member[v] && within[v] && !in_face[v] {
            let r = root(&mut parent, v as u32) as usize;
            if !anchored[r] {
                in_face[v] = true;
            }
        }
    }
}

/// The boundary of the removed host region as closed walks, longest first (FACE-02-38). The
/// game's meshes do not wind their triangles consistently, and the removed region can touch
/// itself at a vertex, so a walk along directed edges with one successor per vertex
/// ([`crate::ict::boundary_loops`]) loses edges and breaks the cut into pieces
/// (`mentalist_empyria_blue`: 7 pieces, the longest winding 0 times round the face, the
/// strip spanning 1.3 head widths over the eyes). Here the boundary edges (used by one
/// triangle) are undirected and each connected part is walked once through every edge
/// (Hierholzer), smallest vertex first, so a pinch joins its loops into one walk. The stitch
/// takes a walk only when the directed loop does not wind once round the face: at a pinch the
/// walk can take a hole's loop in too (a strip edge across the face on heads whose directed
/// loop was whole).
pub fn cut_loops(triangles: &[[u32; 3]]) -> Vec<Vec<u32>> {
    let mut count: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for t in triangles {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if a != b {
                *count.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
    }
    let mut adj: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (&(a, b), n) in &count {
        if *n == 1 {
            adj.entry(a).or_default().push(b);
            adj.entry(b).or_default().push(a);
        }
    }
    let mut used: BTreeSet<(u32, u32)> = BTreeSet::new();
    let free = |v: u32, used: &BTreeSet<(u32, u32)>| -> Option<u32> {
        adj.get(&v)?
            .iter()
            .copied()
            .find(|w| !used.contains(&(v.min(*w), v.max(*w))))
    };
    let mut loops = Vec::new();
    // A part with odd-degree vertices (an open boundary) starts at one of them.
    let starts: Vec<u32> = adj
        .iter()
        .filter(|(_, n)| n.len() % 2 == 1)
        .chain(adj.iter().filter(|(_, n)| n.len() % 2 == 0))
        .map(|(v, _)| *v)
        .collect();
    for start in starts {
        if free(start, &used).is_none() {
            continue;
        }
        let mut stack = vec![start];
        let mut walk = Vec::new();
        while let Some(&v) = stack.last() {
            match free(v, &used) {
                Some(w) => {
                    used.insert((v.min(w), v.max(w)));
                    stack.push(w);
                }
                None => {
                    walk.push(v);
                    stack.pop();
                }
            }
        }
        // A closed walk ends where it began.
        if walk.len() > 1 && walk.first() == walk.last() {
            walk.pop();
        }
        loops.push(walk);
    }
    loops.sort_by_key(|l| std::cmp::Reverse(l.len()));
    loops
}

/// Swap the face region of `host` for an insert whose outer border is `border` (in order).
/// Host vertices marked in `stand_off` (host geometry well in front of the insert, such as a
/// long beard, FACE-02-24) are never removed; an empty slice marks none.
pub fn stitch(
    host: &Surface,
    grid: &TriGrid,
    border: &[V3],
    chart: &Chart,
    stand_off: &[bool],
) -> Stitch {
    let mut out = Stitch::default();
    if border.len() < 3 {
        out.kept = (0..host.triangles.len()).collect();
        return out;
    }
    let poly: Vec<[f32; 2]> = border.iter().map(|p| chart.map(*p)).collect();
    // Only the front half: the back of the head can share a chart point.
    let within: Vec<bool> = host
        .positions
        .iter()
        .map(|p| {
            v3::dot(v3::sub(*p, chart.centre), chart.forward) > 0.0 && inside(&poly, chart.map(*p))
        })
        .collect();
    let stands = |i: usize| stand_off.get(i).copied().unwrap_or(false);
    let mut in_face: Vec<bool> = within
        .iter()
        .enumerate()
        .map(|(i, w)| *w && !stands(i))
        .collect();
    drop_islands(host, &within, &mut in_face);
    let mut removed = vec![false; host.triangles.len()];
    for (i, t) in host.triangles.iter().enumerate() {
        if t.iter().any(|v| in_face[*v as usize]) {
            removed[i] = true;
        } else {
            out.kept.push(i);
        }
    }
    out.removed = removed.iter().filter(|r| **r).count();
    // The cut border: the longest boundary loop of the removed region, in order.
    let removed_tris: Vec<[u32; 3]> = host
        .triangles
        .iter()
        .zip(&removed)
        .filter(|(_, r)| **r)
        .map(|(t, _)| *t)
        .collect();
    // FACE-02-38: the directed walk's longest loop while it winds once round the face's
    // middle; else the longest undirected walk that does (mixed winding broke the loop);
    // else the directed loop as before.
    let middle = {
        let n = poly.len().max(1) as f32;
        let s = poly
            .iter()
            .fold([0.0f32; 2], |a, q| [a[0] + q[0], a[1] + q[1]]);
        [s[0] / n, s[1] / n]
    };
    let winds_once = |lp: &[u32]| -> bool {
        let theta: Vec<f32> = lp
            .iter()
            .filter_map(|v| host.positions.get(*v as usize))
            .map(|p| {
                let q = chart.map(*p);
                (q[1] - middle[1]).atan2(q[0] - middle[0])
            })
            .collect();
        let mut sum = 0.0f32;
        for k in 0..theta.len() {
            let mut d = theta[(k + 1) % theta.len()] - theta[k];
            while d > std::f32::consts::PI {
                d -= std::f32::consts::TAU;
            }
            while d < -std::f32::consts::PI {
                d += std::f32::consts::TAU;
            }
            sum += d;
        }
        ((sum / std::f32::consts::TAU).abs() - 1.0).abs() <= WINDING_SLACK
    };
    let directed = crate::ict::boundary_loops(&removed_tris).into_iter().next();
    let chosen = match directed {
        Some(d) if winds_once(&d) => Some(d),
        d => cut_loops(&removed_tris)
            .into_iter()
            .find(|w| winds_once(w))
            .or(d),
    };
    let Some(cut) = chosen else {
        return out;
    };
    if cut.len() < 3 {
        return out;
    }
    // A UV per cut vertex from one kept corner.
    let mut corner_uv: BTreeMap<u32, [f32; 2]> = BTreeMap::new();
    for &t in &out.kept {
        for (k, v) in host.triangles[t].iter().enumerate() {
            corner_uv.entry(*v).or_insert(host.corner_uv[t * 3 + k]);
        }
    }
    let mut outer: Vec<StripVertex> = cut
        .iter()
        .map(|v| StripVertex {
            position: host.positions[*v as usize],
            uv: corner_uv.get(v).copied().unwrap_or([0.0; 2]),
            normal: host.normals[*v as usize],
            host_vertex: *v,
            border_index: u32::MAX,
        })
        .collect();
    let mut inner: Vec<StripVertex> = border
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let (uv, normal) = match grid.nearest(*p, f32::MAX) {
                Some(h) => (
                    host.uv_at(h.triangle, h.bary),
                    host.normal_at(h.triangle, h.bary),
                ),
                None => ([0.0; 2], chart.forward),
            };
            StripVertex {
                position: *p,
                uv,
                normal,
                host_vertex: u32::MAX,
                border_index: k as u32,
            }
        })
        .collect();
    // Both loops turning the same way in the chart, the outer one starting next to the inner
    // one's first vertex.
    let turn = |l: &[StripVertex]| -> f32 {
        let q: Vec<[f32; 2]> = l.iter().map(|v| chart.map(v.position)).collect();
        (0..q.len())
            .map(|i| {
                let (a, b) = (q[i], q[(i + 1) % q.len()]);
                a[0] * b[1] - a[1] * b[0]
            })
            .sum()
    };
    if turn(&outer) * turn(&inner) < 0.0 {
        outer.reverse();
    }
    let start = (0..outer.len())
        .min_by(|a, b| {
            let da = v3::len(v3::sub(outer[*a].position, inner[0].position));
            let db = v3::len(v3::sub(outer[*b].position, inner[0].position));
            da.total_cmp(&db)
        })
        .unwrap_or(0);
    outer.rotate_left(start);
    inner.push(inner[0]);
    outer.push(outer[0]);
    // Zipper by arc length: advance whichever loop's next vertex comes first.
    let params = |l: &[StripVertex]| -> Vec<f32> {
        let mut s = vec![0.0f32];
        for w in l.windows(2) {
            let last = s.last().copied().unwrap_or(0.0);
            s.push(last + v3::len(v3::sub(w[1].position, w[0].position)));
        }
        let total = s.last().copied().unwrap_or(1.0).max(1e-12);
        s.into_iter().map(|x| x / total).collect()
    };
    // FACE-02-34: by the angle round the border's middle in the chart where both loops wind
    // once round it. A cut that detours round a kept lock (in along one edge, out along the
    // other) shifted every later arc-length pairing by the detour's length: strip triangles
    // spanned 1.2 head widths and lay over the temple as shards (`blondlonghair2`). By angle
    // the detour fans onto the border points beside it. A loop going back (a lock's far edge)
    // holds its parameter.
    let middle = {
        let n = poly.len().max(1) as f32;
        let s = poly
            .iter()
            .fold([0.0f32; 2], |a, q| [a[0] + q[0], a[1] + q[1]]);
        [s[0] / n, s[1] / n]
    };
    let angles = |l: &[StripVertex]| -> Option<Vec<f32>> {
        let theta: Vec<f32> = l
            .iter()
            .map(|v| {
                let q = chart.map(v.position);
                (q[1] - middle[1]).atan2(q[0] - middle[0])
            })
            .collect();
        let mut sum = 0.0f32;
        let mut s = vec![0.0f32];
        for w in theta.windows(2) {
            let mut d = w[1] - w[0];
            while d > std::f32::consts::PI {
                d -= std::f32::consts::TAU;
            }
            while d < -std::f32::consts::PI {
                d += std::f32::consts::TAU;
            }
            sum += d;
            s.push(sum);
        }
        let total = sum / std::f32::consts::TAU;
        if (total.abs() - 1.0).abs() > WINDING_SLACK {
            return None;
        }
        let mut high = 0.0f32;
        let mut out: Vec<f32> = s
            .iter()
            .map(|x| {
                high = high.max((x / sum).clamp(0.0, 1.0));
                high
            })
            .collect();
        if let Some(last) = out.last_mut() {
            *last = 1.0;
        }
        Some(out)
    };
    let (po, pi) = match (angles(&outer), angles(&inner)) {
        (Some(a), Some(b)) => (a, b),
        _ => (params(&outer), params(&inner)),
    };
    let no = outer.len() as u32;
    out.strip_vertices.extend_from_slice(&outer);
    out.strip_vertices.extend_from_slice(&inner);
    let (mut i, mut j) = (0usize, 0usize);
    while i + 1 < outer.len() || j + 1 < inner.len() {
        let take_outer = j + 1 >= inner.len() || (i + 1 < outer.len() && po[i + 1] <= pi[j + 1]);
        if take_outer {
            out.strip_triangles
                .push([i as u32, i as u32 + 1, no + j as u32]);
            i += 1;
        } else {
            out.strip_triangles
                .push([no + j as u32, no + j as u32 + 1, i as u32]);
            j += 1;
        }
    } // One UV island per strip triangle: its corners take the UVs of the host triangle under
      // its middle, extended over that triangle's plane, so a strip triangle across a UV seam
      // does not smear the whole texture between two islands.
    let mut soup_vertices = Vec::with_capacity(out.strip_triangles.len() * 3);
    let mut soup_triangles = Vec::with_capacity(out.strip_triangles.len());
    for t in &out.strip_triangles {
        let c = t.map(|i| out.strip_vertices[i as usize]);
        let mid = v3::scale(
            v3::add(v3::add(c[0].position, c[1].position), c[2].position),
            1.0 / 3.0,
        );
        let under = grid.nearest(mid, f32::MAX);
        let base = soup_vertices.len() as u32;
        for mut v in c {
            if let Some(h) = under {
                let tri = host.triangles[h.triangle].map(|i| host.positions[i as usize]);
                let w = plane_bary(v.position, tri);
                v.uv = host.uv_at(h.triangle, w);
            }
            soup_vertices.push(v);
        }
        soup_triangles.push([base, base + 1, base + 2]);
    }
    out.strip_vertices = soup_vertices;
    out.strip_triangles = soup_triangles;
    for t in &out.strip_triangles {
        for k in 0..3 {
            let p = out.strip_vertices[t[k] as usize].position;
            let q = out.strip_vertices[t[(k + 1) % 3] as usize].position;
            out.widest = out.widest.max(v3::len(v3::sub(p, q)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_square_polygon_contains_its_centre_only() {
        let sq = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        assert!(inside(&sq, [0.5, 0.5]));
        assert!(!inside(&sq, [1.5, 0.5]));
    }

    /// FACE-02-25: a 6 x 1 strip of quads, columns 0-4 inside the face. A stand-off piece in
    /// columns 1-2 that touches nothing outside is an island and goes; one reaching column 5
    /// (outside, like a beard reaching below the border) stays.
    #[test]
    fn a_stand_off_island_goes_and_a_hanging_piece_stays() {
        let positions: Vec<V3> = (0..2)
            .flat_map(|r| (0..7).map(move |c| [c as f32, r as f32, 0.0]))
            .collect();
        let id = |c: u32, r: u32| r * 7 + c;
        let triangles: Vec<[u32; 3]> = (0..6)
            .flat_map(|c| {
                [
                    [id(c, 0), id(c + 1, 0), id(c + 1, 1)],
                    [id(c, 0), id(c + 1, 1), id(c, 1)],
                ]
            })
            .collect();
        let host = Surface {
            positions,
            triangles,
            ..Surface::default()
        };
        let within: Vec<bool> = (0..14).map(|v| v % 7 <= 4).collect();
        // Stand-off: columns 1-3 (island); columns 3-6 reach outside.
        let run = |stand: &dyn Fn(u32) -> bool| {
            let mut in_face: Vec<bool> = (0..14u32)
                .map(|v| within[v as usize] && !stand(v % 7))
                .collect();
            drop_islands(&host, &within, &mut in_face);
            in_face
        };
        let island = run(&|c| (1..=3).contains(&c));
        assert!((0..14).all(|v| island[v] == within[v]), "{island:?}");
        let hanging = run(&|c| c >= 3);
        assert!(!hanging[id(3, 0) as usize] && !hanging[id(4, 1) as usize]);
        assert!(hanging[id(1, 0) as usize]);
    }

    /// A flat host grid in front of the chart centre, an insert border circle inside it: the
    /// middle is cut, the strip closes the gap all the way round.
    #[test]
    fn a_disc_is_cut_and_zipped() {
        let n = 20u32;
        let mut p = Vec::new();
        let mut uv = Vec::new();
        for y in 0..=n {
            for x in 0..=n {
                let (fx, fy) = (
                    x as f32 / n as f32 * 2.0 - 1.0,
                    y as f32 / n as f32 * 2.0 - 1.0,
                );
                p.push([fx, fy, 1.0]);
                uv.push([x as f32 / n as f32, y as f32 / n as f32]);
            }
        }
        let mut tris = Vec::new();
        for y in 0..n {
            for x in 0..n {
                let a = y * (n + 1) + x;
                tris.push([a, a + 1, a + n + 2]);
                tris.push([a, a + n + 2, a + n + 1]);
            }
        }
        let host = Surface::weld(&p, &uv, &tris, 1e-6);
        let grid = TriGrid::new(&host.positions, &host.triangles);
        let border: Vec<V3> = (0..48)
            .map(|k| {
                let a = k as f32 / 48.0 * std::f32::consts::TAU;
                [0.5 * a.cos(), 0.5 * a.sin(), 1.0]
            })
            .collect();
        let chart = Chart {
            centre: [0.0; 3],
            side: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            forward: [0.0, 0.0, 1.0],
        };
        let s = stitch(&host, &grid, &border, &chart, &[]);
        assert!(s.removed > 0 && !s.kept.is_empty());
        // FACE-02-24: vertices marked as standing off are never removed - all marked, nothing is.
        let all = vec![true; host.positions.len()];
        let kept = stitch(&host, &grid, &border, &chart, &all);
        assert_eq!(kept.removed, 0);
        // Every border vertex and every cut vertex is used by the strip.
        let used: std::collections::BTreeSet<u32> =
            s.strip_triangles.iter().flatten().copied().collect();
        assert_eq!(used.len(), s.strip_vertices.len());
        // The strip is narrow: about a grid cell and a half.
        assert!(s.widest < 0.4, "widest {}", s.widest);
        // FACE-02-34: a lock kept standing off (a column hanging from above the border down to
        // below the middle) makes the cut detour along both its edges; zipped by angle, the
        // detour fans onto the border beside it and no strip edge spans the face.
        let lock: Vec<bool> = host
            .positions
            .iter()
            .map(|q| (0.25..=0.4).contains(&q[0]) && q[1] >= -0.3)
            .collect();
        let detour = stitch(&host, &grid, &border, &chart, &lock);
        let used: std::collections::BTreeSet<u32> =
            detour.strip_triangles.iter().flatten().copied().collect();
        assert_eq!(used.len(), detour.strip_vertices.len());
        // How far round the border's middle a strip triangle reaches (radians).
        let reach = detour
            .strip_triangles
            .iter()
            .map(|t| {
                let a: Vec<f32> = t
                    .iter()
                    .map(|i| {
                        let q = chart.map(detour.strip_vertices[*i as usize].position);
                        q[1].atan2(q[0])
                    })
                    .collect();
                let d = |x: f32, y: f32| {
                    let r = (x - y).rem_euclid(std::f32::consts::TAU);
                    r.min(std::f32::consts::TAU - r)
                };
                d(a[0], a[1]).max(d(a[1], a[2])).max(d(a[0], a[2]))
            })
            .fold(0.0f32, f32::max);
        // By arc length 0.44 (the zipper shifted by the detour), by angle 0.32.
        assert!(reach < 0.38, "reach {reach}");
    }

    /// FACE-02-38: a fan whose last triangle winds the other way: the directed walk loses
    /// an edge at vertex 0 and breaks the square; the cut walk keeps it whole.
    #[test]
    fn the_cut_border_survives_mixed_winding() {
        let tris = [[0, 1, 4], [1, 2, 4], [2, 3, 4], [0, 3, 4]];
        let directed = crate::ict::boundary_loops(&tris);
        assert!(directed.first().map_or(0, Vec::len) < 4);
        let loops = cut_loops(&tris);
        assert_eq!(loops.len(), 1);
        let mut l = loops[0].clone();
        assert_eq!(l.len(), 4);
        // Consecutive vertices share a side of the square.
        for k in 0..4 {
            let (a, b) = (l[k], l[(k + 1) % 4]);
            assert!((a + 1) % 4 == b || (b + 1) % 4 == a, "{a}-{b}");
        }
        l.sort_unstable();
        assert_eq!(l, vec![0, 1, 2, 3]);
    }

    /// FACE-02-34: the strip's paint comes from the triangles not skipped.
    #[test]
    fn the_strip_is_painted_from_the_skin_it_replaces() {
        let host = Surface {
            positions: vec![
                [0.0f32, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 0.1],
                [1.0, 0.0, 0.1],
                [0.0, 1.0, 0.1],
            ],
            triangles: vec![[0, 1, 2], [3, 4, 5]],
            corner_uv: vec![
                [0.0, 0.0],
                [1.0, 0.0],
                [0.0, 1.0],
                [5.0, 5.0],
                [6.0, 5.0],
                [5.0, 6.0],
            ],
            ..Surface::default()
        };
        let v = |q: V3| StripVertex {
            position: q,
            uv: [9.0; 2],
            normal: [0.0, 0.0, 1.0],
            host_vertex: u32::MAX,
            border_index: u32::MAX,
        };
        let mut s = Stitch {
            strip_vertices: vec![
                v([0.1, 0.1, 0.09]),
                v([0.3, 0.1, 0.09]),
                v([0.1, 0.3, 0.09]),
            ],
            strip_triangles: vec![[0, 1, 2]],
            ..Stitch::default()
        };
        // Nearest is the upper triangle (the lock); skipped, the lower one paints.
        s.paint_from(&host, &[false, true]);
        let uv = s.strip_vertices[1].uv;
        assert!(
            (uv[0] - 0.3).abs() < 1e-4 && (uv[1] - 0.1).abs() < 1e-4,
            "{uv:?}"
        );
        s.paint_from(&host, &[false, false]);
        assert!(s.strip_vertices[1].uv[0] > 5.0);
    }
}

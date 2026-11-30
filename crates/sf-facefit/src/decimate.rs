// SPDX-License-Identifier: GPL-3.0-or-later
//! Decimation of a head primitive by half-edge collapse (FACE-02-17, ours).
//!
//! A collapse `u -> v` removes vertex `u` and hands its triangles to its neighbour `v`, which
//! keeps its own position, normal, texture coordinate, skin and morph deltas. So the kept
//! vertices are a subset of the original ones and every morph target carries over by index.
//! The cost of a collapse is Garland-Heckbert's quadric error of `v`'s place against `u`'s
//! planes, summed over the rest pose **and the posed shapes** given (a collapse that keeps the
//! rest surface but changes how the lips or lids move costs what that change costs).
//! Locked vertices are never removed: open borders (the mouth and eye openings, texture seams,
//! the seam with the host) are locked always, other locks come from the caller (lip, lid and
//! nostril loops). A collapse that would flip a triangle in any pose or break the surface's
//! manifoldness is refused.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

use sf_face::v3::{self, V3};

/// A symmetric 4x4 quadric as its ten upper entries.
#[derive(Clone, Copy, Debug, Default)]
struct Quadric([f64; 10]);

impl Quadric {
    fn plane(n: V3, d: f32, w: f64) -> Quadric {
        let [a, b, c] = n.map(f64::from);
        let d = f64::from(d);
        Quadric([
            a * a * w,
            a * b * w,
            a * c * w,
            a * d * w,
            b * b * w,
            b * c * w,
            b * d * w,
            c * c * w,
            c * d * w,
            d * d * w,
        ])
    }

    fn add(&mut self, o: &Quadric) {
        for (a, b) in self.0.iter_mut().zip(o.0) {
            *a += b;
        }
    }

    fn error(&self, p: V3) -> f64 {
        let [x, y, z] = p.map(f64::from);
        let q = &self.0;
        q[0] * x * x
            + 2.0 * q[1] * x * y
            + 2.0 * q[2] * x * z
            + 2.0 * q[3] * x
            + q[4] * y * y
            + 2.0 * q[5] * y * z
            + 2.0 * q[6] * y
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9]
    }
}

/// The result: the original index of each kept vertex (ascending) and the triangles over the
/// kept vertices' new indices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decimated {
    pub kept: Vec<u32>,
    pub indices: Vec<u32>,
}

#[derive(PartialEq)]
struct Candidate {
    cost: f64,
    from: u32,
    to: u32,
    stamp: u32,
}

impl Eq for Candidate {}

impl Ord for Candidate {
    fn cmp(&self, o: &Self) -> Ordering {
        // Lowest cost first (BinaryHeap is a max-heap), ties by vertex for determinism.
        o.cost
            .total_cmp(&self.cost)
            .then(o.from.cmp(&self.from))
            .then(o.to.cmp(&self.to))
    }
}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// The smallest dot product between a triangle's normal before and after a collapse that is
/// still allowed (ours: refuses folds and slivers that turn by more than ~78 degrees).
const MIN_NORMAL_DOT: f32 = 0.2;

/// Decimate a triangle mesh to about `target` vertices. `poses[0]` is the rest positions; the
/// others are posed positions of the same vertices (shapes at weight 1). `locked[v]` keeps
/// vertex `v`. Vertices on an open border are locked as well. No collapse of `u` moves the
/// surface by more than `max_error[u]` (the root of the quadric error over the planes' area, in
/// any pose; a vertex without an entry is kept): the result keeps more vertices than `target`
/// where the shape needs them.
pub fn decimate(
    poses: &[Vec<V3>],
    indices: &[u32],
    locked: &[bool],
    target: usize,
    max_error: &[f32],
) -> Decimated {
    let Some(rest) = poses.first() else {
        return Decimated::default();
    };
    let n = rest.len();
    let mut tris: Vec<[u32; 3]> = indices
        .as_chunks::<3>()
        .0
        .iter()
        .copied()
        .filter(|t| t.iter().all(|v| (*v as usize) < n))
        .collect();
    let mut alive_tri = vec![true; tris.len()];
    let mut around: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (i, t) in tris.iter().enumerate() {
        for v in t {
            around[*v as usize].push(i as u32);
        }
    }
    // Open borders: an edge used by one triangle only.
    let mut edge_use: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for t in &tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            *edge_use.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let mut lock: Vec<bool> = (0..n)
        .map(|v| locked.get(v).copied().unwrap_or(false))
        .collect();
    for ((a, b), c) in &edge_use {
        if *c != 2 {
            lock[*a as usize] = true;
            lock[*b as usize] = true;
        }
    }
    // A vertex no triangle uses is dropped at the end; it counts as gone.
    let mut alive: Vec<bool> = around.iter().map(|a| !a.is_empty()).collect();
    let mut count = alive.iter().filter(|a| **a).count();

    // Quadrics per pose per vertex, area-weighted.
    let quadrics: Vec<Vec<Quadric>> = poses
        .iter()
        .map(|pos| {
            let mut q = vec![Quadric::default(); n];
            for t in &tris {
                let [a, b, c] = t.map(|v| pos[v as usize]);
                let cr = v3::cross(v3::sub(b, a), v3::sub(c, a));
                let area = v3::len(cr);
                if area <= 0.0 {
                    continue;
                }
                let nn = v3::scale(cr, 1.0 / area);
                let plane = Quadric::plane(nn, -v3::dot(nn, a), f64::from(area));
                for v in t {
                    q[*v as usize].add(&plane);
                }
            }
            q
        })
        .collect();
    let mut acc: Vec<Vec<Quadric>> = quadrics;
    // The planes' area around each vertex (rest pose), summed like the quadrics.
    let mut area = vec![0.0f64; n];
    for t in &tris {
        let [a, b, c] = t.map(|v| rest[v as usize]);
        let s = f64::from(v3::len(v3::cross(v3::sub(b, a), v3::sub(c, a))));
        for v in t {
            area[*v as usize] += s;
        }
    }
    let limit = |u: u32| {
        f64::from(max_error.get(u as usize).copied().unwrap_or(0.0)).powi(2) * poses.len() as f64
    };

    let neighbours = |around: &[Vec<u32>], tris: &[[u32; 3]], alive_tri: &[bool], u: u32| {
        let mut out: Vec<u32> = around[u as usize]
            .iter()
            .filter(|t| alive_tri[**t as usize])
            .flat_map(|t| tris[*t as usize])
            .filter(|w| *w != u)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    };
    let cost_of = |acc: &[Vec<Quadric>], u: u32, v: u32| -> f64 {
        poses
            .iter()
            .zip(acc)
            .map(|(pos, q)| {
                let mut s = q[u as usize];
                s.add(&q[v as usize]);
                s.error(pos[v as usize]).max(0.0)
            })
            .sum()
    };
    let mut stamp = vec![0u32; n];
    let mut heap = BinaryHeap::new();
    let push_best = |heap: &mut BinaryHeap<Candidate>,
                     acc: &[Vec<Quadric>],
                     area: &[f64],
                     around: &[Vec<u32>],
                     tris: &[[u32; 3]],
                     alive_tri: &[bool],
                     lock: &[bool],
                     stamp: &[u32],
                     u: u32| {
        if lock[u as usize] {
            return;
        }
        let best = neighbours(around, tris, alive_tri, u)
            .into_iter()
            .map(|v| (cost_of(acc, u, v), v))
            .filter(|(c, v)| *c <= limit(u) * (area[u as usize] + area[*v as usize]))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if let Some((cost, v)) = best {
            heap.push(Candidate {
                cost,
                from: u,
                to: v,
                stamp: stamp[u as usize],
            });
        }
    };
    for u in 0..n as u32 {
        if alive[u as usize] {
            push_best(
                &mut heap, &acc, &area, &around, &tris, &alive_tri, &lock, &stamp, u,
            );
        }
    }
    let mut refused: BTreeMap<u32, u32> = BTreeMap::new();
    // Ours: a hard cap on the queue's steps. Every step pops one candidate; a vertex pushes at
    // most 8 refusals plus one per collapse around it, so 64 per vertex is far above what any
    // head needs - the cap only stops a runaway, it never shapes a result.
    let max_steps = 64usize.saturating_mul(n).max(1024);
    let mut steps = 0usize;
    while count > target && steps < max_steps {
        steps += 1;
        let Some(c) = heap.pop() else { break };
        let (u, v) = (c.from, c.to);
        if !alive[u as usize] || !alive[v as usize] || c.stamp != stamp[u as usize] {
            continue;
        }
        if !collapse_allowed(poses, &tris, &alive_tri, &around, u, v) {
            // Try the next best neighbour later: bump the stamp and requeue without this one.
            let tries = refused.entry(u).or_default();
            *tries += 1;
            if *tries < 8 {
                let alt = neighbours(&around, &tris, &alive_tri, u)
                    .into_iter()
                    .filter(|w| *w != v)
                    .filter(|w| {
                        cost_of(&acc, u, *w) <= limit(u) * (area[u as usize] + area[*w as usize])
                    })
                    .map(|w| (cost_of(&acc, u, w) * (1.0 + f64::from(*tries)), w))
                    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                if let Some((cost, w)) = alt {
                    heap.push(Candidate {
                        cost,
                        from: u,
                        to: w,
                        stamp: stamp[u as usize],
                    });
                }
            }
            continue;
        }
        // Collapse: u's triangles take v; those holding both die.
        let list = std::mem::take(&mut around[u as usize]);
        for t in list {
            if !alive_tri[t as usize] {
                continue;
            }
            let tri = &mut tris[t as usize];
            if tri.contains(&v) {
                alive_tri[t as usize] = false;
                continue;
            }
            for x in tri.iter_mut() {
                if *x == u {
                    *x = v;
                }
            }
            around[v as usize].push(t);
        }
        around[v as usize].retain(|t| alive_tri[*t as usize]);
        alive[u as usize] = false;
        count -= 1;
        for p in 0..acc.len() {
            let qu = acc[p][u as usize];
            acc[p][v as usize].add(&qu);
        }
        area[v as usize] += area[u as usize];
        // Neighbours of v get new costs.
        let mut touched = neighbours(&around, &tris, &alive_tri, v);
        touched.push(v);
        for w in touched {
            stamp[w as usize] = stamp[w as usize].wrapping_add(1);
            push_best(
                &mut heap, &acc, &area, &around, &tris, &alive_tri, &lock, &stamp, w,
            );
        }
    }
    // Compact.
    let mut new_index = vec![u32::MAX; n];
    let mut kept = Vec::new();
    for (t, tri) in tris.iter().enumerate() {
        if !alive_tri[t] {
            continue;
        }
        for v in tri {
            if new_index[*v as usize] == u32::MAX {
                new_index[*v as usize] = 0;
            }
        }
    }
    for (v, slot) in new_index.iter_mut().enumerate() {
        if *slot == 0 {
            *slot = kept.len() as u32;
            kept.push(v as u32);
        }
    }
    let indices = tris
        .iter()
        .zip(&alive_tri)
        .filter(|(_, a)| **a)
        .flat_map(|(t, _)| t.map(|v| new_index[v as usize]))
        .collect();
    Decimated { kept, indices }
}

/// Whether `u -> v` keeps the surface a manifold (the link condition: `u` and `v` share as
/// many neighbours as triangles share the edge) and turns no surviving triangle by more than
/// [`MIN_NORMAL_DOT`] in any pose.
fn collapse_allowed(
    poses: &[Vec<V3>],
    tris: &[[u32; 3]],
    alive_tri: &[bool],
    around: &[Vec<u32>],
    u: u32,
    v: u32,
) -> bool {
    let live = |x: u32| {
        around[x as usize]
            .iter()
            .copied()
            .filter(|t| alive_tri[*t as usize])
            .collect::<Vec<u32>>()
    };
    let (tu, tv) = (live(u), live(v));
    let ring = |ts: &[u32], x: u32| {
        let mut r: Vec<u32> = ts
            .iter()
            .flat_map(|t| tris[*t as usize])
            .filter(|w| *w != x)
            .collect();
        r.sort_unstable();
        r.dedup();
        r
    };
    let (ru, rv) = (ring(&tu, u), ring(&tv, v));
    let shared_vertices = ru.iter().filter(|w| rv.binary_search(w).is_ok()).count();
    let shared_tris = tu
        .iter()
        .filter(|t| tris[**t as usize].contains(&v))
        .count();
    if shared_tris == 0 || shared_vertices != shared_tris {
        return false;
    }
    for t in &tu {
        let tri = tris[*t as usize];
        if tri.contains(&v) {
            continue;
        }
        for pos in poses {
            let p = tri.map(|x| pos[x as usize]);
            let q = tri.map(|x| {
                if x == u {
                    pos[v as usize]
                } else {
                    pos[x as usize]
                }
            });
            let before = v3::cross(v3::sub(p[1], p[0]), v3::sub(p[2], p[0]));
            let after = v3::cross(v3::sub(q[1], q[0]), v3::sub(q[2], q[0]));
            let (lb, la) = (v3::len(before), v3::len(after));
            if la <= 1e-12 {
                return false;
            }
            if lb > 1e-12 && v3::dot(before, after) < MIN_NORMAL_DOT * lb * la {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A flat `w x h` grid of vertices in the xy plane, two triangles per cell.
    fn grid(w: u32, h: u32) -> (Vec<V3>, Vec<u32>) {
        let mut p = Vec::new();
        for y in 0..h {
            for x in 0..w {
                p.push([x as f32, y as f32, 0.0]);
            }
        }
        let mut ix = Vec::new();
        for y in 0..h - 1 {
            for x in 0..w - 1 {
                let a = y * w + x;
                ix.extend([a, a + 1, a + w + 1, a, a + w + 1, a + w]);
            }
        }
        (p, ix)
    }

    /// No bound on any vertex.
    fn free(p: &[V3]) -> Vec<f32> {
        vec![f32::INFINITY; p.len()]
    }

    #[test]
    fn a_tight_bound_keeps_the_curve_where_it_is_set() {
        // A bumpy sheet: the bound is tight on the left half only.
        let (mut p, ix) = grid(16, 16);
        for q in &mut p {
            q[2] = (q[0] * 0.8).sin() * (q[1] * 0.8).sin() * 0.5;
        }
        let bound: Vec<f32> = p
            .iter()
            .map(|q| if q[0] < 7.5 { 1e-4 } else { f32::INFINITY })
            .collect();
        let d = decimate(std::slice::from_ref(&p), &ix, &[], 40, &bound);
        let kept_left = d.kept.iter().filter(|k| p[**k as usize][0] < 7.5).count();
        let kept_right = d.kept.len() - kept_left;
        assert!(kept_left > 2 * kept_right, "{kept_left} vs {kept_right}");
    }

    #[test]
    fn a_flat_grid_loses_its_inner_vertices_and_keeps_its_border() {
        let (p, ix) = grid(12, 12);
        let d = decimate(std::slice::from_ref(&p), &ix, &[], 50, &free(&p));
        assert!(d.kept.len() <= 50, "{}", d.kept.len());
        // Every border vertex survives.
        for (i, q) in p.iter().enumerate() {
            if q[0] == 0.0 || q[1] == 0.0 || q[0] == 11.0 || q[1] == 11.0 {
                assert!(d.kept.contains(&(i as u32)), "border vertex {i} lost");
            }
        }
        // Still a flat sheet facing +z, all triangles valid.
        for t in d.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|v| p[d.kept[v as usize] as usize]);
            assert!(v3::cross(v3::sub(b, a), v3::sub(c, a))[2] > 0.0);
        }
    }

    #[test]
    fn locked_loops_survive_and_a_moving_ridge_is_kept() {
        let (p, ix) = grid(16, 16);
        // Lock a loop around the middle.
        let mut locked = vec![false; p.len()];
        let ring: Vec<usize> = (0..p.len())
            .filter(|i| {
                let q = p[*i];
                let r = ((q[0] - 7.5).powi(2) + (q[1] - 7.5).powi(2)).sqrt();
                (3.0..3.8).contains(&r)
            })
            .collect();
        for i in &ring {
            locked[*i] = true;
        }
        // A pose lifts one vertex only (flat at rest): removing it would lose the pose.
        let peak = 2 * 16 + 12;
        let mut posed = p.clone();
        posed[peak][2] = 1.0;
        let d = decimate(&[p.clone(), posed.clone()], &ix, &locked, 120, &free(&p));
        assert!(d.kept.len() <= 120, "{}", d.kept.len());
        for i in &ring {
            assert!(d.kept.contains(&(*i as u32)), "locked vertex {i} lost");
        }
        assert!(
            d.kept.contains(&(peak as u32)),
            "the posed peak was removed"
        );
        // Without the pose it is free to go (the rest surface alone is flat).
        let rest_only = decimate(std::slice::from_ref(&p), &ix, &locked, 120, &free(&p));
        assert!(rest_only.kept.len() <= 120);
    }

    #[test]
    fn decimation_is_deterministic() {
        let (p, ix) = grid(10, 10);
        let bound = free(&p);
        assert_eq!(
            decimate(std::slice::from_ref(&p), &ix, &[], 30, &bound),
            decimate(&[p], &ix, &[], 30, &bound)
        );
    }
}

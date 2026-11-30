// SPDX-License-Identifier: GPL-3.0-or-later
//! Geometry checks for the quality gate (`FACE-02-02` step 12): triangle-triangle
//! intersections, counted with a grid so whole-face counts are exact rather than capped.

use sf_face::v3::{self, V3};

use crate::surface::{bounds, TriGrid};

/// Does the segment `p..q` pass through the triangle (ends excluded)?
pub fn segment_hits_triangle(p: V3, q: V3, tri: [V3; 3]) -> bool {
    let d = v3::sub(q, p);
    let e1 = v3::sub(tri[1], tri[0]);
    let e2 = v3::sub(tri[2], tri[0]);
    let h = v3::cross(d, e2);
    let a = v3::dot(e1, h);
    if a.abs() < 1e-14 {
        return false;
    }
    let f = 1.0 / a;
    let s = v3::sub(p, tri[0]);
    let u = f * v3::dot(s, h);
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let qv = v3::cross(s, e1);
    let v = f * v3::dot(d, qv);
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let t = f * v3::dot(e2, qv);
    (1e-4..=1.0 - 1e-4).contains(&t)
}

/// Do two triangles cross (an edge of one through the other)?
pub fn triangles_cross(a: [V3; 3], b: [V3; 3]) -> bool {
    let edge_hits = |p: [V3; 3], q: [V3; 3]| -> bool {
        (0..3).any(|k| segment_hits_triangle(p[k], p[(k + 1) % 3], q))
    };
    edge_hits(a, b) || edge_hits(b, a)
}

/// Crossing pairs between triangle sets `a` and `b` of `positions` (`b = None`: within `a`).
/// Triangles sharing a corner (by `same`, the identity of a corner: UV splits share one)
/// are neighbours, not crossings.
pub fn crossings(
    positions: &[V3],
    a: &[[u32; 3]],
    b: Option<&[[u32; 3]]>,
    same: &dyn Fn(u32) -> u32,
) -> usize {
    crossing_pairs(positions, a, b, same).len()
}

/// The crossing pairs `(index in a, index in b)` of [`crossings`].
pub fn crossing_pairs(
    positions: &[V3],
    a: &[[u32; 3]],
    b: Option<&[[u32; 3]]>,
    same: &dyn Fn(u32) -> u32,
) -> Vec<(usize, usize)> {
    let other = b.unwrap_or(a);
    let mut pairs = Vec::new();
    if a.is_empty() || other.is_empty() {
        return pairs;
    }
    let grid = TriGrid::new(positions, other);
    let tri = |t: &[u32; 3]| t.map(|v| positions.get(v as usize).copied().unwrap_or([0.0; 3]));
    let mut found = Vec::new();
    for (i, ta) in a.iter().enumerate() {
        let pa = tri(ta);
        let (lo, hi) = bounds(&pa);
        grid.overlapping(lo, hi, &mut found);
        let ka = ta.map(same);
        for &j in &found {
            let j = j as usize;
            if b.is_none() && j <= i {
                continue;
            }
            let tb = other[j];
            let kb = tb.map(same);
            if ka.iter().any(|x| kb.contains(x)) {
                continue;
            }
            let pb = tri(&tb);
            let (blo, bhi) = bounds(&pb);
            if (0..3).any(|c| bhi[c] < lo[c] || blo[c] > hi[c]) {
                continue;
            }
            if triangles_cross(pa, pb) {
                pairs.push((i, j));
            }
        }
    }
    pairs
}

/// Where the segment `p..q` passes through the triangle (ends excluded), if it does.
pub fn segment_triangle_point(p: V3, q: V3, tri: [V3; 3]) -> Option<V3> {
    if !segment_hits_triangle(p, q, tri) {
        return None;
    }
    let n = v3::cross(v3::sub(tri[1], tri[0]), v3::sub(tri[2], tri[0]));
    let d = v3::sub(q, p);
    let denom = v3::dot(n, d);
    if denom.abs() < 1e-20 {
        return None;
    }
    let t = v3::dot(n, v3::sub(tri[0], p)) / denom;
    Some(v3::add(p, v3::scale(d, t)))
}

/// A point on the line where two crossing triangles meet (the first edge found through the
/// other triangle), `None` when they do not cross.
pub fn crossing_point(a: [V3; 3], b: [V3; 3]) -> Option<V3> {
    for (p, q) in [(a, b), (b, a)] {
        for k in 0..3 {
            if let Some(x) = segment_triangle_point(p[k], p[(k + 1) % 3], q) {
                return Some(x);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crossing_point_lies_on_both_triangles() {
        let a = [[0.0f32, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]];
        let b = [[0.5f32, 0.5, -1.0], [0.5, 0.5, 1.0], [1.5, -1.0, 0.0]];
        let x = crossing_point(a, b);
        let nb = v3::cross(v3::sub(b[1], b[0]), v3::sub(b[2], b[0]));
        assert!(
            x.is_some_and(|x| x[2].abs() < 1e-6 && v3::dot(v3::sub(x, b[0]), nb).abs() < 1e-5),
            "{x:?}"
        );
        let far = b.map(|p| v3::add(p, [5.0, 0.0, 0.0]));
        assert!(crossing_point(a, far).is_none());
    }

    #[test]
    fn crossing_triangles_count_once_and_neighbours_do_not() {
        let p = vec![
            [0.0f32, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [0.0, 2.0, 0.0],
            [0.2, 0.2, -1.0],
            [0.2, 0.2, 1.0],
            [1.0, -1.0, 0.0],
            [2.0, 2.0, 0.0],
        ];
        let tris = [[0u32, 1, 2], [3, 4, 5], [1, 6, 2]];
        assert_eq!(crossings(&p, &tris, None, &|v| v), 1);
        assert_eq!(crossings(&p, &tris[..1], Some(&tris[1..2]), &|v| v), 1);
        assert_eq!(crossings(&p, &[tris[0], tris[2]], None, &|v| v), 0);
    }
}

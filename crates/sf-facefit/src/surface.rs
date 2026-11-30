// SPDX-License-Identifier: GPL-3.0-or-later
//! Triangle surfaces the fitter measures against: a welded mesh with per-corner texture
//! coordinates and smooth vertex normals, the host head made round by sf-meshhd's PN triangles
//! (the same scheme the HD figure pipeline draws, `ASSETS-03-3b`), and a uniform grid that
//! answers "the closest surface point to p" fast enough for a 1024 px bake.

use std::collections::BTreeMap;

use sf_face::v3::{self, V3};
use sf_meshhd::pn;
use sf_meshhd::topology::{CornerMesh, Skin4};

use crate::solve::closest_on_triangle;

/// A welded triangle mesh: shared positions, faces, per-corner UVs and smooth vertex normals.
#[derive(Clone, Debug, Default)]
pub struct Surface {
    pub positions: Vec<V3>,
    pub triangles: Vec<[u32; 3]>,
    /// `3 * triangles.len()` texture coordinates, in face order.
    pub corner_uv: Vec<[f32; 2]>,
    /// One unit normal per position (area-weighted face normals).
    pub normals: Vec<V3>,
    /// For a welded surface: the index of each triangle in the list it was welded from
    /// (degenerate input triangles are dropped, so the two lists differ). Empty after a
    /// refinement.
    pub origin: Vec<u32>,
}

/// Where a query landed on a surface.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub triangle: usize,
    pub bary: [f32; 3],
    pub point: V3,
    pub distance: f32,
}

impl Surface {
    /// Weld `positions` (indexed by `triangles`, with one UV per original vertex) by position.
    /// `eps` is the weld distance in mesh units.
    pub fn weld(positions: &[V3], uvs: &[[f32; 2]], triangles: &[[u32; 3]], eps: f32) -> Self {
        let eps = if eps > 0.0 { eps } else { 1e-5 };
        let mut lookup: BTreeMap<[i64; 3], u32> = BTreeMap::new();
        let mut out = Surface::default();
        let mut remap = vec![u32::MAX; positions.len()];
        for (index, t) in triangles.iter().enumerate() {
            let mut face = [0u32; 3];
            for (k, &v) in t.iter().enumerate() {
                let Some(&p) = positions.get(v as usize) else {
                    continue;
                };
                let slot = &mut remap[v as usize];
                if *slot == u32::MAX {
                    let key = p.map(|c| (c / eps).round() as i64);
                    *slot = *lookup.entry(key).or_insert_with(|| {
                        out.positions.push(p);
                        out.positions.len() as u32 - 1
                    });
                }
                face[k] = *slot;
            }
            if face[0] == face[1] || face[1] == face[2] || face[0] == face[2] {
                continue;
            }
            out.triangles.push(face);
            out.origin.push(index as u32);
            for &v in t {
                out.corner_uv
                    .push(uvs.get(v as usize).copied().unwrap_or([0.0; 2]));
            }
        }
        out.normals = vertex_normals(&out.positions, &out.triangles);
        out
    }

    /// PN-triangle refinement with `segments` steps per edge (sf-meshhd, the figure crease
    /// angle). Every source vertex stays where it was; the faces between bulge along the
    /// normals, so the surface is round where the shipped head is faceted.
    pub fn pn_refined(&self, segments: u32, crease_deg: f32) -> Self {
        let mesh = CornerMesh::from_parts(
            self.positions.clone(),
            vec![Skin4::ZERO; self.positions.len()],
            self.triangles.clone(),
            self.corner_uv.clone(),
            false,
        );
        let refined = pn::refine(&mesh, segments, crease_deg);
        let normals = vertex_normals(&refined.positions, &refined.faces);
        Surface {
            positions: refined.positions,
            triangles: refined.faces,
            corner_uv: refined.uv,
            normals,
            origin: Vec::new(),
        }
    }

    /// Split each `chosen` triangle into `segments`² triangles on its own plane (positions and
    /// UVs linear, normals interpolated from the corners and renormalised - the surface and the
    /// shading the game draws for that triangle, only finer); the other triangles stay. Points
    /// on an edge two chosen triangles share are shared; an edge a chosen triangle shares with
    /// an unchosen one gets points on the straight edge (a T-junction without a gap).
    /// `origin` names, per output triangle, the input triangle it lies in.
    pub fn refined_subset(&self, chosen: &[bool], segments: u32) -> Self {
        let n = segments.max(1);
        let mut out = Surface {
            positions: self.positions.clone(),
            normals: self.normals.clone(),
            ..Surface::default()
        };
        // Grid points keyed by (corner a, corner b, steps from a) on edges, by triangle inside.
        let mut on_edge: BTreeMap<(u32, u32, u32), u32> = BTreeMap::new();
        for (t, tri) in self.triangles.iter().enumerate() {
            let uv = |k: usize| self.corner_uv.get(t * 3 + k).copied().unwrap_or([0.0; 2]);
            if !chosen.get(t).copied().unwrap_or(false) || n == 1 {
                out.triangles.push(*tri);
                out.corner_uv.extend([uv(0), uv(1), uv(2)]);
                out.origin.push(t as u32);
                continue;
            }
            let corner = tri.map(|v| self.positions[v as usize]);
            let corner_n = tri.map(|v| self.normals[v as usize]);
            // Grid point (i, j): bary = ((n - i - j) / n, i / n, j / n).
            let mut grid = vec![0u32; ((n + 1) * (n + 2) / 2) as usize];
            let slot = |i: u32, j: u32| (i * (n + 1) - i * (i.saturating_sub(1)) / 2 + j) as usize;
            for i in 0..=n {
                for j in 0..=(n - i) {
                    let k = n - i - j;
                    let id = if k == n {
                        tri[0]
                    } else if i == n {
                        tri[1]
                    } else if j == n {
                        tri[2]
                    } else {
                        // On an edge when one barycentric is zero.
                        let edge = if j == 0 {
                            Some((tri[0], tri[1], i))
                        } else if i == 0 {
                            Some((tri[0], tri[2], j))
                        } else if k == 0 {
                            Some((tri[1], tri[2], j))
                        } else {
                            None
                        };
                        let key =
                            edge.map(|(a, b, s)| if a < b { (a, b, s) } else { (b, a, n - s) });
                        let found = key.and_then(|k| on_edge.get(&k).copied());
                        match found {
                            Some(v) => v,
                            None => {
                                let b = [
                                    k as f32 / n as f32,
                                    i as f32 / n as f32,
                                    j as f32 / n as f32,
                                ];
                                let mut p = [0.0f32; 3];
                                let mut nn = [0.0f32; 3];
                                for c in 0..3 {
                                    p = v3::add(p, v3::scale(corner[c], b[c]));
                                    nn = v3::add(nn, v3::scale(corner_n[c], b[c]));
                                }
                                out.positions.push(p);
                                out.normals.push(v3::normalize(nn));
                                let v = out.positions.len() as u32 - 1;
                                if let Some(k) = key {
                                    on_edge.insert(k, v);
                                }
                                v
                            }
                        }
                    };
                    grid[slot(i, j)] = id;
                }
            }
            let bary_uv = |i: u32, j: u32| {
                let b = [
                    (n - i - j) as f32 / n as f32,
                    i as f32 / n as f32,
                    j as f32 / n as f32,
                ];
                let (a, c, d) = (uv(0), uv(1), uv(2));
                [
                    a[0] * b[0] + c[0] * b[1] + d[0] * b[2],
                    a[1] * b[0] + c[1] * b[1] + d[1] * b[2],
                ]
            };
            let mut push = |q: [(u32, u32); 3]| {
                out.triangles.push(q.map(|(i, j)| grid[slot(i, j)]));
                out.corner_uv.extend(q.map(|(i, j)| bary_uv(i, j)));
                out.origin.push(t as u32);
            };
            for i in 0..n {
                for j in 0..(n - i) {
                    push([(i, j), (i + 1, j), (i, j + 1)]);
                    if i + j + 1 < n {
                        push([(i + 1, j), (i + 1, j + 1), (i, j + 1)]);
                    }
                }
            }
        }
        out
    }

    /// The texture coordinate at a hit.
    /// The face normal of a triangle, turned to agree with its vertices' normals.
    pub fn face_normal(&self, triangle: usize) -> V3 {
        let Some(t) = self.triangles.get(triangle) else {
            return [0.0; 3];
        };
        let p = |k: usize| {
            self.positions
                .get(t[k] as usize)
                .copied()
                .unwrap_or([0.0; 3])
        };
        let n = v3::normalize(v3::cross(v3::sub(p(1), p(0)), v3::sub(p(2), p(0))));
        let smooth = t.iter().fold([0.0; 3], |a, v| {
            v3::add(
                a,
                self.normals.get(*v as usize).copied().unwrap_or([0.0; 3]),
            )
        });
        if v3::dot(n, smooth) < 0.0 {
            v3::scale(n, -1.0)
        } else {
            n
        }
    }

    /// FACE-02-16: the triangles that are a layer over more of the same surface - with another
    /// part of it facing the same way (normals within 60 degrees) between `gap.0` and `gap.1`
    /// behind them: a hair flap hanging over the cheek. Projected onto, it gave the skin
    /// behind it its paint (the hair on `hero_male_head_beard_brown`'s cheek).
    pub fn overlay_layers(&self, grid: &TriGrid, gap: (f32, f32)) -> Vec<bool> {
        (0..self.triangles.len())
            .map(|i| {
                let t = self.triangles[i];
                let c = v3::scale(
                    t.iter().fold([0.0; 3], |a, v| {
                        v3::add(
                            a,
                            self.positions.get(*v as usize).copied().unwrap_or([0.0; 3]),
                        )
                    }),
                    1.0 / 3.0,
                );
                let n = self.face_normal(i);
                let origin = v3::sub(c, v3::scale(n, gap.0));
                grid.ray_ahead(origin, v3::scale(n, -1.0), gap.1 - gap.0)
                    .is_some_and(|h| {
                        h.triangle != i && v3::dot(self.face_normal(h.triangle), n) > 0.5
                    })
            })
            .collect()
    }

    /// `flags` grown by `rings` steps over triangles sharing a vertex (a flap's edge, where no
    /// surface lies behind it, belongs to the flap).
    pub fn grown(&self, flags: &[bool], rings: u32) -> Vec<bool> {
        let mut by_vertex: Vec<Vec<u32>> = vec![Vec::new(); self.positions.len()];
        for (i, t) in self.triangles.iter().enumerate() {
            for v in t {
                if let Some(list) = by_vertex.get_mut(*v as usize) {
                    list.push(i as u32);
                }
            }
        }
        let mut cur = flags.to_vec();
        cur.resize(self.triangles.len(), false);
        for _ in 0..rings {
            let mut next = cur.clone();
            for (i, t) in self.triangles.iter().enumerate() {
                if cur[i] {
                    continue;
                }
                next[i] = t.iter().any(|v| {
                    by_vertex
                        .get(*v as usize)
                        .is_some_and(|l| l.iter().any(|j| cur[*j as usize]))
                });
            }
            cur = next;
        }
        cur
    }

    /// The same surface without the `dropped` triangles (positions and normals kept).
    pub fn without(&self, dropped: &[bool]) -> Surface {
        let keep: Vec<usize> = (0..self.triangles.len())
            .filter(|i| !dropped.get(*i).copied().unwrap_or(false))
            .collect();
        Surface {
            positions: self.positions.clone(),
            triangles: keep.iter().map(|i| self.triangles[*i]).collect(),
            corner_uv: keep
                .iter()
                .flat_map(|i| {
                    (0..3).map(move |k| self.corner_uv.get(i * 3 + k).copied().unwrap_or([0.0; 2]))
                })
                .collect(),
            normals: self.normals.clone(),
            origin: Vec::new(),
        }
    }

    pub fn uv_at(&self, triangle: usize, bary: [f32; 3]) -> [f32; 2] {
        let c = |k: usize| {
            self.corner_uv
                .get(triangle * 3 + k)
                .copied()
                .unwrap_or([0.0; 2])
        };
        let (a, b, d) = (c(0), c(1), c(2));
        [
            a[0] * bary[0] + b[0] * bary[1] + d[0] * bary[2],
            a[1] * bary[0] + b[1] * bary[1] + d[1] * bary[2],
        ]
    }

    /// The interpolated (smooth) normal at a hit.
    pub fn normal_at(&self, triangle: usize, bary: [f32; 3]) -> V3 {
        let Some(t) = self.triangles.get(triangle) else {
            return [0.0, 0.0, 1.0];
        };
        let mut n = [0.0f32; 3];
        for k in 0..3 {
            let nk = self.normals.get(t[k] as usize).copied().unwrap_or([0.0; 3]);
            n = v3::add(n, v3::scale(nk, bary[k]));
        }
        v3::normalize(n)
    }

    /// The axis-aligned box of the positions.
    pub fn bounds(&self) -> (V3, V3) {
        bounds(&self.positions)
    }
}

/// The axis-aligned box of `points` (`([0;3], [0;3])` for none).
pub fn bounds(points: &[V3]) -> (V3, V3) {
    if points.is_empty() {
        return ([0.0; 3], [0.0; 3]);
    }
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for p in points {
        for c in 0..3 {
            lo[c] = lo[c].min(p[c]);
            hi[c] = hi[c].max(p[c]);
        }
    }
    (lo, hi)
}

/// Where the line `o + s * d` meets triangle `(a, b, c)`: `(s, barycentrics)`.
fn line_triangle(o: V3, d: V3, a: V3, b: V3, c: V3) -> Option<(f32, [f32; 3])> {
    let e1 = v3::sub(b, a);
    let e2 = v3::sub(c, a);
    let h = v3::cross(d, e2);
    let det = v3::dot(e1, h);
    if det.abs() < 1e-14 {
        return None;
    }
    let f = 1.0 / det;
    let s = v3::sub(o, a);
    let u = f * v3::dot(s, h);
    // A hair of slack: a line through a shared edge must not slip between its two triangles.
    if !(-1e-5..=1.0 + 1e-5).contains(&u) {
        return None;
    }
    let q = v3::cross(s, e1);
    let v = f * v3::dot(d, q);
    if v < -1e-5 || u + v > 1.0 + 1e-5 {
        return None;
    }
    Some((f * v3::dot(e2, q), [1.0 - u - v, u, v]))
}

/// Flip every normal when most of them point against `outward(position)`: the template's and
/// the host's windings are only as good as their authors made them.
pub fn orient(normals: &mut [V3], positions: &[V3], outward: impl Fn(V3) -> V3) {
    let score: f32 = normals
        .iter()
        .zip(positions)
        .map(|(n, p)| v3::dot(*n, outward(*p)).signum())
        .sum();
    if score < 0.0 {
        for n in normals.iter_mut() {
            *n = v3::scale(*n, -1.0);
        }
    }
}

/// Area-weighted vertex normals.
pub fn vertex_normals(positions: &[V3], triangles: &[[u32; 3]]) -> Vec<V3> {
    let mut n = vec![[0.0f32; 3]; positions.len()];
    for t in triangles {
        let (Some(&a), Some(&b), Some(&c)) = (
            positions.get(t[0] as usize),
            positions.get(t[1] as usize),
            positions.get(t[2] as usize),
        ) else {
            continue;
        };
        let f = v3::cross(v3::sub(b, a), v3::sub(c, a));
        for k in t {
            if let Some(slot) = n.get_mut(*k as usize) {
                *slot = v3::add(*slot, f);
            }
        }
    }
    n.into_iter().map(v3::normalize).collect()
}

/// A uniform grid over a triangle set for closest-point queries. Each triangle is listed in
/// every cell its box touches; a query searches shells of cells outward until no unseen cell
/// can hold anything nearer than the best hit.
#[derive(Clone, Debug)]
pub struct TriGrid {
    positions: Vec<V3>,
    triangles: Vec<[u32; 3]>,
    lo: V3,
    cell: f32,
    dims: [i32; 3],
    cells: Vec<Vec<u32>>,
}

/// Ours: the grid holds at most this many cells (a bound, not a tuning).
const MAX_CELLS: usize = 1 << 20;

impl TriGrid {
    /// Build over `triangles` of `positions`. The cell edge is about twice the mean triangle
    /// edge.
    pub fn new(positions: &[V3], triangles: &[[u32; 3]]) -> Self {
        let (mut lo, mut hi) = bounds(positions);
        let mut edge = 0.0f32;
        let mut n = 0usize;
        for t in triangles {
            if let (Some(a), Some(b)) = (positions.get(t[0] as usize), positions.get(t[1] as usize))
            {
                edge += v3::len(v3::sub(*a, *b));
                n += 1;
            }
        }
        let extent = (0..3).map(|c| hi[c] - lo[c]).fold(1e-6f32, f32::max);
        let mut cell = if n > 0 {
            (2.0 * edge / n as f32).max(extent / 256.0)
        } else {
            extent
        };
        for c in 0..3 {
            lo[c] -= cell * 0.5;
            hi[c] += cell * 0.5;
        }
        let dims_of = |cell: f32| -> [i32; 3] {
            [0, 1, 2].map(|c| (((hi[c] - lo[c]) / cell).ceil() as i32).max(1))
        };
        let mut dims = dims_of(cell);
        while (dims[0] as usize) * (dims[1] as usize) * (dims[2] as usize) > MAX_CELLS {
            cell *= 1.5;
            dims = dims_of(cell);
        }
        let mut cells = vec![Vec::new(); (dims[0] * dims[1] * dims[2]) as usize];
        let mut grid = TriGrid {
            positions: positions.to_vec(),
            triangles: triangles.to_vec(),
            lo,
            cell,
            dims,
            cells: Vec::new(),
        };
        for (i, t) in triangles.iter().enumerate() {
            let pts: Vec<V3> = t
                .iter()
                .filter_map(|v| positions.get(*v as usize).copied())
                .filter(|p| p.iter().all(|c| c.is_finite()))
                .collect();
            // A triangle with a missing or non-finite corner is never listed: it has no place
            // in the grid (a NaN corner would land in cell 0 and be searched by every query).
            if pts.len() != 3 {
                continue;
            }
            let (a, b) = bounds(&pts);
            let ca = grid.cell_of(a);
            let cb = grid.cell_of(b);
            for z in ca[2]..=cb[2] {
                for y in ca[1]..=cb[1] {
                    for x in ca[0]..=cb[0] {
                        let k = grid.index([x, y, z]);
                        cells[k].push(i as u32);
                    }
                }
            }
        }
        grid.cells = cells;
        grid
    }

    fn cell_of(&self, p: V3) -> [i32; 3] {
        [0, 1, 2]
            .map(|c| (((p[c] - self.lo[c]) / self.cell).floor() as i32).clamp(0, self.dims[c] - 1))
    }

    fn index(&self, c: [i32; 3]) -> usize {
        ((c[2] * self.dims[1] + c[1]) * self.dims[0] + c[0]) as usize
    }

    /// Distance from `p` to the grid's box (0 inside).
    fn outside(&self, p: V3) -> f32 {
        let mut d2 = 0.0f32;
        for c in 0..3 {
            let hi = self.lo[c] + self.dims[c] as f32 * self.cell;
            let e = (self.lo[c] - p[c]).max(p[c] - hi).max(0.0);
            d2 += e * e;
        }
        d2.sqrt()
    }

    /// The closest point of the surface to `p`, if any triangle is within `max_distance`.
    /// A non-finite `p` has no nearest point (`None`).
    pub fn nearest(&self, p: V3, max_distance: f32) -> Option<Hit> {
        if !p.iter().all(|c| c.is_finite()) || max_distance.is_nan() {
            return None;
        }
        let start = self.cell_of(p);
        let slack = self.outside(p);
        let mut best: Option<Hit> = None;
        let max_ring = self.dims.iter().copied().max().unwrap_or(1);
        // Membership only (the visiting order stays the cells' order).
        let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
        for r in 0..=max_ring {
            // Nothing in ring r or beyond is nearer than (r - 1) cells plus the gap to the box.
            let floor = slack + (r as f32 - 1.0).max(0.0) * self.cell;
            if floor > max_distance || best.is_some_and(|b| b.distance <= floor) {
                break;
            }
            for z in start[2] - r..=start[2] + r {
                for y in start[1] - r..=start[1] + r {
                    for x in start[0] - r..=start[0] + r {
                        let ring = (x - start[0])
                            .abs()
                            .max((y - start[1]).abs())
                            .max((z - start[2]).abs());
                        if ring != r
                            || x < 0
                            || y < 0
                            || z < 0
                            || x >= self.dims[0]
                            || y >= self.dims[1]
                            || z >= self.dims[2]
                        {
                            continue;
                        }
                        for &t in &self.cells[self.index([x, y, z])] {
                            if !seen.insert(t) {
                                continue;
                            }
                            let tri = self.triangles[t as usize];
                            let (q, w) = closest_on_triangle(
                                p,
                                self.positions[tri[0] as usize],
                                self.positions[tri[1] as usize],
                                self.positions[tri[2] as usize],
                            );
                            let d = v3::len(v3::sub(q, p));
                            if d <= max_distance && best.is_none_or(|b| d < b.distance) {
                                best = Some(Hit {
                                    triangle: t as usize,
                                    bary: w,
                                    point: q,
                                    distance: d,
                                });
                            }
                        }
                    }
                }
            }
        }
        best
    }

    /// The surface point nearest to `origin` along the line `origin + t * dir`,
    /// `|t| <= max_t` (both directions; `dir` need not be unit length).
    pub fn ray(&self, origin: V3, dir: V3, max_t: f32) -> Option<Hit> {
        self.line(origin, dir, max_t, false)
    }

    /// The first surface point along `origin + t * dir`, `0 < t <= max_t` (one side only).
    pub fn ray_ahead(&self, origin: V3, dir: V3, max_t: f32) -> Option<Hit> {
        self.line(origin, dir, max_t, true)
    }

    /// [`TriGrid::ray_ahead`] that never misses a triangle: besides the sampled cells it walks
    /// every cell the segment passes (FACE-02-24). The sampled walk can skip a cell the line
    /// only clips, so a sight check's count moved with the grid's cell size when unrelated
    /// triangles were added; the gate's sight checks use this one, the fit keeps the other.
    pub fn ray_ahead_exact(&self, origin: V3, dir: V3, max_t: f32) -> Option<Hit> {
        let d = v3::normalize(dir);
        if v3::dot(d, d) < 0.5 {
            return None;
        }
        let extra = self.segment_cells(origin, v3::add(origin, v3::scale(d, max_t)));
        self.line_with(origin, d, max_t, true, extra)
    }

    /// The cells the segment `a`-`b` passes through, in order (a 3D grid walk, clipped to
    /// the grid's box).
    fn segment_cells(&self, a: V3, b: V3) -> Vec<usize> {
        let d = v3::sub(b, a);
        let (mut t0, mut t1) = (0.0f32, 1.0f32);
        for c in 0..3 {
            let lo = self.lo[c];
            let hi = lo + self.dims[c] as f32 * self.cell;
            if d[c].abs() < 1e-12 {
                if a[c] < lo || a[c] > hi {
                    return Vec::new();
                }
            } else {
                let (ta, tb) = ((lo - a[c]) / d[c], (hi - a[c]) / d[c]);
                t0 = t0.max(ta.min(tb));
                t1 = t1.min(ta.max(tb));
            }
        }
        // NaN-safe: a NaN bound is no segment.
        if t0
            .partial_cmp(&t1)
            .is_none_or(|o| o == std::cmp::Ordering::Greater)
        {
            return Vec::new();
        }
        let start = v3::add(a, v3::scale(d, t0));
        let mut cell = self.cell_of(start);
        let mut step = [0i32; 3];
        let mut t_max = [f32::INFINITY; 3];
        let mut t_delta = [f32::INFINITY; 3];
        for c in 0..3 {
            if d[c].abs() >= 1e-12 {
                step[c] = if d[c] > 0.0 { 1 } else { -1 };
                let edge = self.lo[c] + (cell[c] + i32::from(d[c] > 0.0)) as f32 * self.cell;
                t_max[c] = (edge - a[c]) / d[c];
                t_delta[c] = self.cell / d[c].abs();
            }
        }
        let mut out = Vec::new();
        let limit = (self.dims[0] + self.dims[1] + self.dims[2]) as usize + 3;
        for _ in 0..limit {
            out.push(self.index(cell));
            let axis = if t_max[0] <= t_max[1] && t_max[0] <= t_max[2] {
                0
            } else if t_max[1] <= t_max[2] {
                1
            } else {
                2
            };
            if t_max[axis] > t1 {
                break;
            }
            cell[axis] += step[axis];
            if cell[axis] < 0 || cell[axis] >= self.dims[axis] {
                break;
            }
            t_max[axis] += t_delta[axis];
        }
        out
    }

    fn line(&self, origin: V3, dir: V3, max_t: f32, ahead: bool) -> Option<Hit> {
        self.line_with(origin, dir, max_t, ahead, Vec::new())
    }

    fn line_with(
        &self,
        origin: V3,
        dir: V3,
        max_t: f32,
        ahead: bool,
        extra: Vec<usize>,
    ) -> Option<Hit> {
        let dir = v3::normalize(dir);
        if v3::dot(dir, dir) < 0.5 {
            return None;
        }
        let mut cells: Vec<usize> = extra;
        let steps = ((2.0 * max_t) / (0.25 * self.cell))
            .ceil()
            .clamp(1.0, 4096.0) as i32;
        for k in 0..=steps {
            let t = -max_t + 2.0 * max_t * k as f32 / steps as f32;
            let p = v3::add(origin, v3::scale(dir, t));
            if self.outside(p) > 0.0 {
                continue;
            }
            let c = self.index(self.cell_of(p));
            if !cells.contains(&c) {
                cells.push(c);
            }
        }
        let mut best: Option<Hit> = None;
        for c in cells {
            for &t in &self.cells[c] {
                let tri = self.triangles[t as usize];
                let (a, b, cc) = (
                    self.positions[tri[0] as usize],
                    self.positions[tri[1] as usize],
                    self.positions[tri[2] as usize],
                );
                let Some((s, w)) = line_triangle(origin, dir, a, b, cc) else {
                    continue;
                };
                if (ahead && s <= 0.0)
                    || s.abs() > max_t
                    || best.is_some_and(|h| h.distance <= s.abs())
                {
                    continue;
                }
                best = Some(Hit {
                    triangle: t as usize,
                    bary: w,
                    point: v3::add(origin, v3::scale(dir, s)),
                    distance: s.abs(),
                });
            }
        }
        best
    }

    /// Triangles whose box overlaps the box `(lo, hi)` (each once).
    pub fn overlapping(&self, lo: V3, hi: V3, out: &mut Vec<u32>) {
        out.clear();
        let a = self.cell_of(lo);
        let b = self.cell_of(hi);
        for z in a[2]..=b[2] {
            for y in a[1]..=b[1] {
                for x in a[0]..=b[0] {
                    for &t in &self.cells[self.index([x, y, z])] {
                        if !out.contains(&t) {
                            out.push(t);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;

    /// FACE-02-24: the exact ray finds what a test against every triangle finds, for rays in
    /// many directions through a field of small scattered triangles.
    #[test]
    fn the_exact_ray_misses_no_triangle() {
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        let mut s = 12345u32;
        let mut rnd = || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (s >> 8) as f32 / (1u32 << 24) as f32
        };
        for _ in 0..400 {
            let c = [rnd(), rnd(), rnd()];
            let b = positions.len() as u32;
            for _ in 0..3 {
                positions.push([
                    c[0] + 0.05 * (rnd() - 0.5),
                    c[1] + 0.05 * (rnd() - 0.5),
                    c[2] + 0.05 * (rnd() - 0.5),
                ]);
            }
            triangles.push([b, b + 1, b + 2]);
        }
        let grid = TriGrid::new(&positions, &triangles);
        for _ in 0..2000 {
            let o = [rnd(), rnd(), rnd()];
            let d = v3::normalize([rnd() - 0.5, rnd() - 0.5, rnd() - 0.5]);
            let brute = triangles
                .iter()
                .filter_map(|t| {
                    let [a, b, c] = t.map(|v| positions[v as usize]);
                    line_triangle(o, d, a, b, c).map(|(s, _)| s)
                })
                .filter(|s| *s > 0.0 && *s <= 0.6)
                .fold(f32::INFINITY, f32::min);
            let exact = grid.ray_ahead_exact(o, d, 0.6).map(|h| h.distance);
            match exact {
                Some(t) => assert!((t - brute).abs() < 1e-5, "{t} vs {brute}"),
                None => assert!(brute.is_infinite(), "missed a hit at {brute}"),
            }
        }
    }

    #[test]
    fn a_flap_over_the_skin_is_a_layer_and_the_skin_is_not() {
        // The skin: a square at z = 0 facing +z; a flap 0.02 in front of it, facing +z too,
        // with a free tail beyond the skin's edge (nothing behind it); a third square facing
        // -z behind the skin (the inside of a mouth) must not make the skin a layer.
        let sq = |x0: f32, z: f32| -> Vec<V3> {
            vec![
                [x0, 0.0, z],
                [x0 + 1.0, 0.0, z],
                [x0 + 1.0, 1.0, z],
                [x0, 1.0, z],
            ]
        };
        let mut positions = sq(0.0, 0.0);
        positions.extend(sq(0.2, 0.02));
        positions.extend(sq(1.2, 0.02));
        positions.extend(sq(0.0, -0.03));
        let mut triangles = Vec::new();
        for k in 0..3u32 {
            let b = 4 * k;
            triangles.push([b, b + 1, b + 2]);
            triangles.push([b, b + 2, b + 3]);
        }
        // The flap's two squares share an edge (vertices 5, 6 = 8, 11 by position): weld them.
        for t in &mut triangles[4..6] {
            for v in t.iter_mut() {
                *v = match *v {
                    8 => 5,
                    11 => 6,
                    x => x,
                };
            }
        }
        triangles.push([12, 14, 13]);
        triangles.push([12, 15, 14]);
        let mut normals = vec![[0.0, 0.0, 1.0]; 12];
        normals.extend(vec![[0.0, 0.0, -1.0]; 4]);
        let s = Surface {
            corner_uv: vec![[0.0; 2]; triangles.len() * 3],
            positions,
            triangles,
            normals,
            origin: Vec::new(),
        };
        let grid = TriGrid::new(&s.positions, &s.triangles);
        let layers = s.overlay_layers(&grid, (0.003, 0.08));
        assert!(!layers[0] && !layers[1], "the skin: {layers:?}");
        assert!(layers[2] && layers[3], "the flap over the skin: {layers:?}");
        assert!(
            !layers[4] && !layers[5],
            "the free tail has nothing behind it"
        );
        let grown = s.grown(&layers, 1);
        assert!(grown[4] || grown[5], "the tail joins the flap: {grown:?}");
        let kept = s.without(&grown);
        assert_eq!(kept.corner_uv.len(), kept.triangles.len() * 3);
    }

    #[test]
    fn a_split_patch_shares_its_edges_and_meets_the_rest_on_straight_edges() {
        let (p, t) = plane(2);
        let uv: Vec<[f32; 2]> = p.iter().map(|q| [q[0], q[1]]).collect();
        let s = Surface::weld(&p, &uv, &t, 1e-6);
        assert_eq!(s.origin, (0..t.len() as u32).collect::<Vec<_>>());
        // Split the first two triangles (they share an edge) three times per edge.
        let mut chosen = vec![false; s.triangles.len()];
        chosen[0] = true;
        chosen[1] = true;
        let r = s.refined_subset(&chosen, 3);
        assert_eq!(r.triangles.len(), 2 * 9 + (s.triangles.len() - 2));
        assert_eq!(r.corner_uv.len(), 3 * r.triangles.len());
        assert_eq!(r.origin.len(), r.triangles.len());
        // Two triangles of 3 x 3: 10 grid points each, 4 shared on the common edge, 3 corners
        // of each already present -> 10 + 10 - 4 - (4 corners) new points.
        assert_eq!(r.positions.len(), s.positions.len() + 12);
        // Every new point lies on the plane (a split never moves the surface) and its UV is its
        // position (linear).
        for (k, tri) in r.triangles.iter().enumerate() {
            for (c, v) in tri.iter().enumerate() {
                let q = r.positions[*v as usize];
                assert!(q[2].abs() < 1e-6);
                let u = r.corner_uv[3 * k + c];
                assert!((u[0] - q[0]).abs() < 1e-5 && (u[1] - q[1]).abs() < 1e-5);
            }
        }
        // Area is kept.
        let area = |s: &Surface| -> f32 {
            s.triangles
                .iter()
                .map(|t| {
                    let [a, b, c] = t.map(|v| s.positions[v as usize]);
                    0.5 * v3::len(v3::cross(v3::sub(b, a), v3::sub(c, a)))
                })
                .sum()
        };
        assert!((area(&s) - area(&r)).abs() < 1e-5);
    }

    fn plane(n: u32) -> (Vec<V3>, Vec<[u32; 3]>) {
        let mut p = Vec::new();
        let mut t = Vec::new();
        for y in 0..=n {
            for x in 0..=n {
                p.push([x as f32 / n as f32, y as f32 / n as f32, 0.0]);
            }
        }
        for y in 0..n {
            for x in 0..n {
                let a = y * (n + 1) + x;
                t.push([a, a + 1, a + n + 2]);
                t.push([a, a + n + 2, a + n + 1]);
            }
        }
        (p, t)
    }

    #[test]
    fn the_grid_finds_what_brute_force_finds() {
        let (p, t) = plane(12);
        let grid = TriGrid::new(&p, &t);
        for q in [
            [0.3f32, 0.7, 0.2],
            [1.4, 0.5, -0.1],
            [0.5, 0.5, 0.0],
            [-2.0, 3.0, 1.0],
        ] {
            let hit = grid.nearest(q, f32::MAX).expect("hit");
            let brute = crate::solve::nearest_surface(&p, &t, q).expect("brute");
            assert!((hit.distance - brute.2).abs() < 1e-5, "{q:?}");
        }
        assert!(grid.nearest([0.5, 0.5, 3.0], 1.0).is_none());
    }

    #[test]
    fn welding_shares_positions_and_keeps_corner_uvs() {
        let p = [
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
        ];
        let uv = [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0], [0.5, 0.5]];
        let s = Surface::weld(&p, &uv, &[[0, 1, 2], [3, 2, 0]], 1e-5);
        assert_eq!(s.positions.len(), 3);
        assert_eq!(s.triangles[1][0], 1);
        assert_eq!(s.corner_uv[3], [0.5, 0.5]);
    }

    /// A NaN surface (a degenerate fit) must neither hang nor answer: its triangles are not
    /// listed, and a NaN query point has no nearest point.
    #[test]
    fn non_finite_points_are_left_out_of_the_grid() {
        let n = 2000;
        let p: Vec<V3> = (0..n).map(|_| [f32::NAN; 3]).collect();
        let t: Vec<[u32; 3]> = (0..n as u32 - 2).map(|i| [i, i + 1, i + 2]).collect();
        let grid = TriGrid::new(&p, &t);
        assert!(grid.cells.iter().all(Vec::is_empty));
        let started = std::time::Instant::now();
        for _ in 0..1000 {
            assert!(grid.nearest([f32::NAN; 3], 1.0).is_none());
            assert!(grid.nearest([0.0; 3], f32::MAX).is_none());
        }
        assert!(started.elapsed().as_secs_f32() < 5.0);
        // A finite triangle next to NaN ones is still found.
        let mut q = p.clone();
        q.extend([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        let mut u = t.clone();
        u.push([n as u32, n as u32 + 1, n as u32 + 2]);
        let hit = TriGrid::new(&q, &u)
            .nearest([0.2, 0.2, 0.5], 1.0)
            .expect("hit");
        assert_eq!(hit.triangle, u.len() - 1);
        assert!((hit.distance - 0.5).abs() < 1e-6);
    }
}

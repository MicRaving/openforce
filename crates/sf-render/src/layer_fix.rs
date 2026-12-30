// SPDX-License-Identifier: GPL-3.0-or-later
//! Nested layers inside one submesh that pass through each other when posed (ours, figure-r41;
//! `docs/spec/RENDER-06-FIGURES.md` J7).
//!
//! Rohen's arm submesh holds two surfaces, the chain-mail sleeve and the white undersleeve
//! beneath it. In the bind pose the undersleeve lies inside the mail; the two are skinned by
//! different weights, so a lowered arm (the cutscene's talk clip) drives the undersleeve's top
//! out through the mail. The original draws the same intersection (the owner confirmed), so this
//! is **our** correction, applied once when the model loads and only to the models listed in
//! [`needs_fix`]: the inner layer's vertices take the skin weights of the nearest outer vertex in
//! the bind pose, so the layers move together and keep their bind-pose gap; the mail layer's
//! vertices are untouched.

// Indices here are built from the same mesh (a render crate may relax the lint, `docs/PLAN.md` B.4).
#![allow(clippy::indexing_slicing, clippy::chunks_exact_to_as_chunks)]

use crate::scene::{Mesh, SkinVertex};
use std::collections::BTreeMap;

/// One welded surface of a submesh.
#[derive(Clone, Debug)]
pub struct Layer {
    /// The mesh's vertex indices the layer's triangles use (sorted, unique).
    pub vertices: Vec<u32>,
    pub triangles: usize,
    /// The layer's triangles as vertex indices.
    pub tris: Vec<[u32; 3]>,
}

/// A pair of layers and how many of the first's vertices crossed to the other side of the second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PairStat {
    pub inner: usize,
    pub outer: usize,
    pub vertices: usize,
    pub flipped: usize,
    pub deepest: f32,
}

/// How near (metres, bind pose) a vertex must lie to the other layer to count as nested in it.
const NEST_DISTANCE: f32 = 0.06;

/// A surface, named by the uv of a corner the file has in it: every refinement of the mesh keeps
/// that corner and its uv, while the order of the layers and their triangle counts change with it.
/// Both arms use one piece of the texture, so the name means one surface on each side of the body.
type Name = [f32; 2];
/// Rohen's arms: the sleeve over the upper arm, the forearm's shell under it (the undersleeve),
/// the band round the upper arm, and the mail over the forearm.
const SLEEVE: Name = [0.37527, 0.67532];
const FOREARM: Name = [0.13846, 0.36552];
const BAND: Name = [0.66351, 0.60138];
const MAIL: Name = [0.67624, 0.30147];

/// The models this correction applies to. Measured with the `layer_probe` example over the talk
/// clip: in Rohen's arm submesh the forearm shells (the undersleeve) pass 17 mm and 12 mm out
/// through the mail; every other nested pair stays under 3 mm.
const FIXES: &[Fix] = &[Fix {
    stem: "figure_boss_rohen",
    submesh: 1,
    skin_from: &[(FOREARM, MAIL)],
    sink: &[(SLEEVE, BAND), (FOREARM, SLEEVE), (FOREARM, BAND)],
}];

/// One model's correction.
struct Fix {
    stem: &'static str,
    submesh: usize,
    /// `(taker, giver)`: the taker layer's vertices near the giver take the giver's skin.
    skin_from: &'static [(Name, Name)],
    /// `(inner, outer)`: the inner layer's vertices that lie inside the outer one move inward
    /// by [`SINK_DEPTH`] (less near a seam), so a posed arm does not push them through.
    sink: &'static [(Name, Name)],
}

/// How far (metres) an inner layer's free vertices sink inward in the bind pose.
const SINK_DEPTH: f32 = 0.015;
/// Within this distance (metres) of another layer's vertex the sink fades out: a seam vertex
/// stays where the layer next to it has its own.
const SEAM_FADE: f32 = 0.02;

/// Whether the correction runs (`OPENFORCE_NO_LAYER_FIX` set turns it off, for before/after
/// captures of the same pose).
fn enabled() -> bool {
    std::env::var_os("OPENFORCE_NO_LAYER_FIX").is_none()
}

/// Correct the part meshed from `stem` (its `mesh` and per-vertex `skin`, both part-local).
/// Returns how many vertices changed. `OPENFORCE_SINK_MM` overrides the sink depth (probe).
pub fn apply_to_part(stem: &str, mesh: &mut Mesh, skin: &mut [SkinVertex]) -> usize {
    if !enabled() {
        return 0;
    }
    let depth = std::env::var("OPENFORCE_SINK_MM")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .map_or(SINK_DEPTH, |mm| mm / 1000.0);
    let mut changed = 0;
    for fix in FIXES.iter().filter(|f| f.stem == stem) {
        let layers = layers_of(mesh, fix.submesh);
        let numbers = |pairs| pairs_of(mesh, &layers, pairs);
        let (skin_from, sinks) = (numbers(fix.skin_from), numbers(fix.sink));
        changed += apply(mesh, skin, fix.submesh, &skin_from);
        changed += sink(mesh, fix.submesh, &sinks, depth);
    }
    changed
}

/// How far a corner's uv may be off its [`Name`].
const NAME_REACH: f32 = 1e-3;

/// The layers `pairs` names, as numbers of [`layers_of`]: each pair on both sides of the body.
fn pairs_of(mesh: &Mesh, layers: &[Layer], pairs: &[(Name, Name)]) -> Vec<(usize, usize)> {
    let find = |name: Name, left: bool| {
        let off = |v: &u32| {
            let v = mesh.vertices.get(*v as usize)?;
            let far = (v.uv[0] - name[0]).hypot(v.uv[1] - name[1]);
            ((v.position[0] < 0.0) == left && far < NAME_REACH).then_some(far)
        };
        let near = layers.iter().enumerate().filter_map(|(i, layer)| {
            let far = layer.vertices.iter().filter_map(off).min_by(f32::total_cmp);
            Some((far?, i))
        });
        near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, i)| i)
    };
    [true, false]
        .iter()
        .flat_map(|&left| pairs.iter().map(move |&(a, b)| (a, b, left)))
        .filter_map(|(a, b, left)| Some((find(a, left)?, find(b, left)?)))
        .collect()
}

/// The place of a vertex in tenths of a millimetre: copies of one point share it.
fn place_of(mesh: &Mesh, v: u32) -> Option<[i64; 3]> {
    let p = mesh.vertices.get(v as usize)?.position;
    Some(p.map(|c| (f64::from(c) * 1e4).round() as i64))
}

/// Move the vertices of the inner layers that lie inside their outer layer inward along their
/// normals by `depth` (fading to nothing at a seam). Returns how many moved.
fn sink(mesh: &mut Mesh, sub: usize, pairs: &[(usize, usize)], depth: f32) -> usize {
    let layers = layers_of(mesh, sub);
    // Per vertex its share of the depth and the way it goes.
    let mut moves: BTreeMap<u32, (f32, [f32; 3])> = BTreeMap::new();
    for &(inner, outer) in pairs {
        let (Some(a), Some(b)) = (layers.get(inner), layers.get(outer)) else {
            continue;
        };
        // Copies of a point (a fold gives them normals of their own) go one way, or the surface
        // would open between them.
        let mut ways: BTreeMap<[i64; 3], [f32; 3]> = BTreeMap::new();
        for &v in &a.vertices {
            if let (Some(place), Some(vertex)) = (place_of(mesh, v), mesh.vertices.get(v as usize))
            {
                let way = ways.entry(place).or_default();
                for (way, n) in way.iter_mut().zip(vertex.normal) {
                    *way += n;
                }
            }
        }
        for (v, q, dist) in nearest(mesh, a, b) {
            if dist > NEST_DISTANCE {
                continue;
            }
            let (Some(p0), Some(q0)) =
                (mesh.vertices.get(v as usize), mesh.vertices.get(q as usize))
            else {
                continue;
            };
            if dot3(sub3(p0.position, q0.position), q0.normal) >= 0.0 {
                continue;
            }
            // Nearest vertex of any other layer: a seam copy sits at distance zero.
            let mut free = f32::MAX;
            for (li, other) in layers.iter().enumerate() {
                if li != inner {
                    if let Some((_, _, d)) = nearest_to(mesh, p0.position, other) {
                        free = free.min(d);
                    }
                }
            }
            let way = place_of(mesh, v).and_then(|place| ways.get(&place));
            let way = way.copied().unwrap_or(p0.normal);
            let long = dot3(way, way).sqrt().max(1e-6);
            let share = (free / SEAM_FADE).clamp(0.0, 1.0);
            moves.insert(v, (share, way.map(|c| c / long)));
        }
    }
    let mut moved = 0;
    for (v, (w, way)) in moves {
        if let Some(vertex) = mesh.vertices.get_mut(v as usize) {
            for (at, way) in vertex.position.iter_mut().zip(way) {
                *at -= way * depth * w;
            }
            moved += 1;
        }
    }
    moved
}

/// The distance from `p` to the nearest vertex of `to`.
fn nearest_to(mesh: &Mesh, p: [f32; 3], to: &Layer) -> Option<(u32, u32, f32)> {
    to.vertices
        .iter()
        .filter_map(|&q| {
            let d = sub3(p, mesh.vertices.get(q as usize)?.position);
            Some((q, q, dot3(d, d).sqrt()))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while let Some(&p) = parent.get(i) {
        if p == i {
            break;
        }
        let gp = parent.get(p).copied().unwrap_or(p);
        if let Some(slot) = parent.get_mut(i) {
            *slot = gp;
        }
        i = gp;
    }
    i
}

/// The surfaces of submesh `sub`: its triangles joined where they share a place **and** its uv.
/// The texture's islands are the layers: the mail and the undersleeve share places at the seams but
/// not uvs there. Vertex numbers will not do: a mesh may store a point twice for its normals alone
/// (a fold), and the refined meshes do so in other places than the file.
pub fn layers_of(mesh: &Mesh, sub: usize) -> Vec<Layer> {
    let Some(range) = mesh.submeshes.get(sub) else {
        return Vec::new();
    };
    let indices = mesh
        .indices
        .get(range.first_index..range.first_index + range.index_count)
        .unwrap_or(&[]);
    let quant = |v: u32| {
        let uv = mesh.vertices.get(v as usize)?.uv;
        Some((
            place_of(mesh, v)?,
            uv.map(|c| (f64::from(c) * 1e4).round() as i64),
        ))
    };
    // Weld id of every vertex the submesh uses.
    let mut weld: BTreeMap<([i64; 3], [i64; 2]), usize> = BTreeMap::new();
    let mut weld_of: BTreeMap<u32, usize> = BTreeMap::new();
    for &i in indices {
        let Some(key) = quant(i) else { continue };
        let n = weld.len();
        let id = *weld.entry(key).or_insert(n);
        weld_of.insert(i, id);
    }
    let mut parent: Vec<usize> = (0..weld.len()).collect();
    for tri in indices.chunks_exact(3) {
        let ids: Vec<usize> = tri.iter().filter_map(|i| weld_of.get(i).copied()).collect();
        if let [a, b, c] = ids[..] {
            for (x, y) in [(a, b), (b, c)] {
                let (rx, ry) = (find(&mut parent, x), find(&mut parent, y));
                if rx != ry {
                    if let Some(slot) = parent.get_mut(rx) {
                        *slot = ry;
                    }
                }
            }
        }
    }
    let mut layers: BTreeMap<usize, Layer> = BTreeMap::new();
    for tri in indices.chunks_exact(3) {
        let Some(&first) = tri.first() else { continue };
        let Some(&w) = weld_of.get(&first) else {
            continue;
        };
        let root = find(&mut parent, w);
        let layer = layers.entry(root).or_insert(Layer {
            vertices: Vec::new(),
            triangles: 0,
            tris: Vec::new(),
        });
        layer.triangles += 1;
        if let [a, b, c] = *tri {
            layer.tris.push([a, b, c]);
        }
        layer.vertices.extend_from_slice(tri);
    }
    let mut out: Vec<Layer> = layers.into_values().collect();
    for l in &mut out {
        l.vertices.sort_unstable();
        l.vertices.dedup();
    }
    out.sort_by_key(|l| std::cmp::Reverse(l.triangles));
    out
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// For each vertex of `from`, the nearest vertex of `to` in the bind pose and the distance.
fn nearest(mesh: &Mesh, from: &Layer, to: &Layer) -> Vec<(u32, u32, f32)> {
    from.vertices
        .iter()
        .filter_map(|&v| {
            let p = mesh.vertices.get(v as usize)?.position;
            let mut best: Option<(u32, f32)> = None;
            for &q in &to.vertices {
                let d = sub3(p, mesh.vertices.get(q as usize)?.position);
                let d2 = dot3(d, d);
                if best.is_none_or(|(_, b)| d2 < b) {
                    best = Some((q, d2));
                }
            }
            best.map(|(q, d2)| (v, q, d2.sqrt()))
        })
        .collect()
}

/// How the layers of a posed mesh crossed: per ordered pair of nested layers, the vertices that
/// were on the inside of the other layer's nearest vertex in the bind pose and are outside it
/// in `posed` (same vertex order as `mesh`; any turn or scale is applied to both sides alike).
pub fn penetration(mesh: &Mesh, posed: &[crate::scene::Vertex], layers: &[Layer]) -> Vec<PairStat> {
    let mut out = Vec::new();
    for (a, la) in layers.iter().enumerate() {
        for (b, lb) in layers.iter().enumerate() {
            if a == b {
                continue;
            }
            let mut stat = PairStat {
                inner: a,
                outer: b,
                vertices: 0,
                flipped: 0,
                deepest: 0.0,
            };
            for (v, q, dist) in nearest(mesh, la, lb) {
                if dist > NEST_DISTANCE {
                    continue;
                }
                let (Some(p0), Some(q0), Some(pp), Some(qp)) = (
                    mesh.vertices.get(v as usize),
                    mesh.vertices.get(q as usize),
                    posed.get(v as usize),
                    posed.get(q as usize),
                ) else {
                    continue;
                };
                let bind_side = dot3(sub3(p0.position, q0.position), q0.normal);
                if bind_side >= 0.0 {
                    continue; // the outer one of the pair, not the inner
                }
                stat.vertices += 1;
                let side = dot3(sub3(pp.position, qp.position), qp.normal);
                if side > 0.0 {
                    stat.flipped += 1;
                    stat.deepest = stat.deepest.max(side);
                }
            }
            if stat.vertices > 0 {
                out.push(stat);
            }
        }
    }
    out
}

/// The bind-pose distance from each vertex of layer `a` to the nearest vertex of layer `b`,
/// sorted (a probe's measure of how thin the gap between two shells is).
pub fn gaps(mesh: &Mesh, a: &Layer, b: &Layer) -> Vec<f32> {
    let mut d: Vec<f32> = nearest(mesh, a, b).into_iter().map(|x| x.2).collect();
    d.sort_by(f32::total_cmp);
    d
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Whether the segment `p..q` crosses the triangle `t` (Moeller-Trumbore, both ends inside).
fn segment_hits(p: [f32; 3], q: [f32; 3], t: [[f32; 3]; 3]) -> bool {
    let dir = sub3(q, p);
    let (e1, e2) = (sub3(t[1], t[0]), sub3(t[2], t[0]));
    let h = cross3(dir, e2);
    let det = dot3(e1, h);
    if det.abs() < 1e-12 {
        return false;
    }
    let inv = 1.0 / det;
    let s = sub3(p, t[0]);
    let u = inv * dot3(s, h);
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let qv = cross3(s, e1);
    let v = inv * dot3(dir, qv);
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let along = inv * dot3(e2, qv);
    // Strictly inside the segment: triangles sharing a seam only touch at their ends.
    (1e-4..=1.0 - 1e-4).contains(&along)
}

/// Pairs of layers whose posed triangles cross each other, with the number of crossing
/// triangle pairs. Triangles that share a position (a seam) do not count.
pub fn crossings(posed: &[crate::scene::Vertex], layers: &[Layer]) -> Vec<(usize, usize, usize)> {
    let tri_points = |t: &[u32; 3]| -> Option<[[f32; 3]; 3]> {
        Some([
            posed.get(t[0] as usize)?.position,
            posed.get(t[1] as usize)?.position,
            posed.get(t[2] as usize)?.position,
        ])
    };
    let mut out = Vec::new();
    for (a, la) in layers.iter().enumerate() {
        for (b, lb) in layers.iter().enumerate().skip(a + 1) {
            let mut count = 0;
            for ta in &la.tris {
                let Some(pa) = tri_points(ta) else { continue };
                for tb in &lb.tris {
                    let Some(pb) = tri_points(tb) else { continue };
                    let hit = [(0, 1), (1, 2), (2, 0)].iter().any(|&(i, j)| {
                        segment_hits(pa[i], pa[j], pb) || segment_hits(pb[i], pb[j], pa)
                    });
                    if hit {
                        count += 1;
                    }
                }
            }
            if count > 0 {
                out.push((a, b, count));
            }
        }
    }
    out
}

/// Correct submesh `sub` of `mesh` in place: every vertex of an inner layer that lies inside
/// its outer layer in the bind pose takes the skin of the nearest vertex of that outer layer.
fn apply(mesh: &Mesh, skin: &mut [SkinVertex], sub: usize, pairs: &[(usize, usize)]) -> usize {
    let layers = layers_of(mesh, sub);
    let mut changed = 0;
    for &(inner, outer) in pairs {
        let (Some(inner), Some(outer)) = (layers.get(inner), layers.get(outer)) else {
            continue;
        };
        for (v, q, dist) in nearest(mesh, inner, outer) {
            if dist > NEST_DISTANCE {
                continue;
            }
            let Some(src) = skin.get(q as usize).copied() else {
                continue;
            };
            if let Some(slot) = skin.get_mut(v as usize) {
                if *slot != src {
                    *slot = src;
                    changed += 1;
                }
            }
        }
    }
    changed
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::scene::{SubMeshRange, Vertex};

    /// Two parallel unit quads, one at z = 0 and one 2 cm above it, both facing +z.
    fn two_quads() -> Mesh {
        let quad = |z: f32| {
            [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(|[x, y]| Vertex {
                position: [x, y, z],
                normal: [0.0, 0.0, 1.0],
                uv: [x, y],
            })
        };
        let mut vertices = quad(0.0).to_vec();
        vertices.extend(quad(0.02));
        Mesh {
            name: "test".into(),
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 12,
                material: 0,
            }],
            skin: None,
        }
    }

    #[test]
    fn separate_surfaces_are_separate_layers() {
        let layers = layers_of(&two_quads(), 0);
        assert_eq!(layers.len(), 2);
        assert!(layers
            .iter()
            .all(|l| l.vertices.len() == 4 && l.triangles == 2));
    }

    #[test]
    fn the_inner_layer_sinks_and_the_outer_stays() {
        let mut mesh = two_quads();
        let layers = layers_of(&mesh, 0);
        let low = layers
            .iter()
            .position(|l| mesh.vertices[l.vertices[0] as usize].position[2] < 0.01)
            .unwrap();
        let high = 1 - low;
        let moved = sink(&mut mesh, 0, &[(low, high)], 0.015);
        assert_eq!(moved, 4);
        assert!((mesh.vertices[0].position[2] + 0.015).abs() < 1e-6);
        assert!((mesh.vertices[4].position[2] - 0.02).abs() < 1e-6);
    }

    /// Two arms with one texture: the names find both, however the mesh is stored. The left arm's
    /// inner surface is split by a fold here and has the most triangles or not; it stays one layer,
    /// and its copies sink together.
    #[test]
    fn a_layer_is_named_by_its_uv_whatever_its_number() {
        let sheet = |x: f32, z: f32, uv: f32, split: bool, mesh: &mut Mesh| {
            let base = mesh.vertices.len() as u32;
            let at = |i: usize, j: usize, n: [f32; 3]| Vertex {
                position: [x + i as f32, j as f32, z],
                normal: n,
                uv: [uv + 0.1 * i as f32, 0.1 * j as f32],
            };
            let up = [0.0, 0.0, 1.0];
            let lean = [0.6, 0.0, 0.8];
            // Two quads side by side over three columns; the middle one twice when `split`.
            mesh.vertices
                .extend([at(0, 0, up), at(1, 0, up), at(1, 1, up), at(0, 1, up)]);
            mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|i| i + base));
            let (b, c) = if split { (6, 7) } else { (1, 2) };
            mesh.vertices.extend([at(2, 0, up), at(2, 1, up)]);
            if split {
                mesh.vertices.extend([at(1, 0, lean), at(1, 1, lean)]);
            }
            mesh.indices.extend([b, 4, 5, b, 5, c].map(|i| i + base));
        };
        let (inner, outer) = ([0.2, 0.0], [0.7, 0.0]);
        for split in [false, true] {
            let mut mesh = Mesh {
                vertices: Vec::new(),
                indices: Vec::new(),
                ..two_quads()
            };
            for x in [-5.0, 5.0] {
                sheet(x, 0.02, 0.7, false, &mut mesh);
                sheet(x, 0.0, 0.2, split && x < 0.0, &mut mesh);
            }
            mesh.submeshes[0].index_count = mesh.indices.len();
            let layers = layers_of(&mesh, 0);
            assert_eq!(layers.len(), 4);
            let pairs = pairs_of(&mesh, &layers, &[(inner, outer)]);
            assert_eq!(pairs.len(), 2);
            for (pair, left) in pairs.iter().zip([true, false]) {
                for (layer, z) in [(pair.0, 0.0), (pair.1, 0.02)] {
                    for &v in &layers[layer].vertices {
                        let p = mesh.vertices[v as usize].position;
                        assert_eq!((p[0] < 0.0, p[2]), (left, z));
                    }
                }
            }
            sink(&mut mesh, 0, &pairs, 0.015);
            let mut middle: Vec<[f32; 3]> = mesh.vertices.iter().map(|v| v.position).collect();
            middle.retain(|p| (p[0] + 4.0).abs() < 0.1 && p[1] == 0.0 && p[2] < 0.01);
            assert_eq!(middle.len(), if split { 2 } else { 1 });
            assert!(middle[0][2] < -0.01 && middle.iter().all(|p| *p == middle[0]));
        }
    }

    #[test]
    fn the_outer_layer_is_never_the_one_that_sinks() {
        let mut mesh = two_quads();
        let layers = layers_of(&mesh, 0);
        let low = layers
            .iter()
            .position(|l| mesh.vertices[l.vertices[0] as usize].position[2] < 0.01)
            .unwrap();
        // The upper quad listed as the inner layer of the lower one: it lies outside, so no move.
        assert_eq!(sink(&mut mesh, 0, &[(1 - low, low)], 0.015), 0);
    }

    #[test]
    fn triangles_that_cross_are_found_and_parallel_ones_are_not() {
        let mut mesh = two_quads();
        let layers = layers_of(&mesh, 0);
        let posed: Vec<Vertex> = mesh.vertices.clone();
        assert!(crossings(&posed, &layers).is_empty());
        // Push the upper quad's far corner below the lower quad: its triangles now cut it.
        mesh.vertices[6].position[2] = -0.5;
        let cut: Vec<Vertex> = mesh.vertices.clone();
        assert!(!crossings(&cut, &layers).is_empty());
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Piece extraction for collapsing buildings (DESTRUCT-01, collapse-r59).
//!
//! A building's mesh is kit-bashed from many separate parts (the census in
//! `docs/spec/DESTRUCT-01.md`: median 19 connected components per mesh). The pieces are those
//! components, found here with a position weld and a union-find over the triangle edges — no
//! fracture step for most meshes. A piece holding over 35 % of the triangles (a quarter in a
//! mesh of few parts) is split by seeded planes, up to six (liannonfx-r69), majority vote per
//! triangle; the jagged cut face each side gets a flat triangulated cap in the piece's
//! dominant material (the lead's rule: hollow insides are accepted, a plane cut is capped).
//!
//! The output is a *pose table*, not new geometry per piece: the source vertex buffer is kept
//! (plus one cap-centre vertex per cut-face loop and eight bounds guards), the index buffer is
//! rebuilt grouped by source submesh (so the pieces mesh draws with the same materials and the
//! same draw count as the standing building), and every vertex carries the piece that poses
//! it. The solver moves pieces rigidly; [`crate::collapse`] writes the posed vertices once a
//! frame.
// The piece tables and the solver index their own, provably in-range arrays: the same
// convention the cloth and layer-fix modules use.
#![allow(clippy::indexing_slicing, clippy::chunks_exact_to_as_chunks)]

use crate::math::Vec3;
use crate::scene::{Mesh, SubMeshRange, Vertex};
use std::collections::BTreeMap;

/// A component smaller than this merges into its nearest big neighbour (DESTRUCT-01 §3 A).
const SMALL_PIECE_TRIANGLES: usize = 20;
/// A mesh of fewer pieces than [`FEW_PIECES`] has its largest piece cut while it holds more
/// than this share (liannonfx-r69, DESTRUCT-01 12): Liannon's hut fell as three or four big
/// slabs that slid off whole, not a collapse.
const SHELL_SHARE: f32 = 0.25;
/// A piece holding more than this share of the mesh's triangles is cut by a seeded plane, again
/// and again up to [`MAX_CUTS`] (DESTRUCT-01 §3 A's planned ~35 %; r60 cut only over 70 %, at
/// most twice, and Liannon's hut fell as a few whole slabs - liannonfx-r69).
const BIG_SHARE: f32 = 0.35;
/// Below this many pieces a mesh counts as a few big parts (the census: median 19 parts).
const FEW_PIECES: usize = 8;
/// Plane cuts per mesh at most (r60 had two).
const MAX_CUTS: usize = 6;
/// A cut only pays on pieces with enough triangles to be worth the caps.
const MIN_CUT_TRIANGLES: usize = 80;
/// The piece id of a bounds-guard vertex: never posed, never drawn.
pub const GUARD_PIECE: u16 = u16::MAX;

/// How a mesh's triangles split into rigid pieces.
#[derive(Debug)]
pub struct TemplatePieces {
    /// The pieces mesh's own vertex buffer at the bind pose: each piece carries its own copy
    /// of the source vertices its triangles use (so a piece can never tear a neighbour's
    /// triangle, and a texture or normal seam stays one), then the cap centres, then the guards.
    pub vertices: Vec<Vertex>,
    /// Per vertex of that buffer, the piece that poses it. [`GUARD_PIECE`] marks a guard,
    /// which never moves.
    pub vertex_piece: Vec<u16>,
    /// Per piece: its vertices' centroid, in source mesh space.
    pub piece_centroids: Vec<Vec3>,
    /// Per piece: its eight contact corners, relative to its centroid (body-local, in the
    /// source mesh's own axes).
    pub piece_corners: Vec<[Vec3; 8]>,
    /// The rebuilt index buffer: every source triangle and every cap triangle exactly once,
    /// grouped by source submesh.
    pub indices: Vec<u32>,
    /// One range per source submesh, same order and material as the source's.
    pub submeshes: Vec<SubMeshRange>,
    /// How many cap triangles the cut added (diagnostics and the partition test).
    pub cap_triangles: usize,
    /// How many plane cuts ran (diagnostics).
    pub cuts: usize,
}

/// A small deterministic RNG (xorshift64*), keyed on the mesh name so a kind's pieces are
/// stable across sessions.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A pseudo-random value in [0, 1).
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1 << 24) as f32
    }
}

/// The mesh's triangles in canonical vertex ids, plus the weld and the originals the assembly
/// needs.
pub(crate) struct Welded {
    /// Per source vertex, the first source vertex at its position (1 mm grid).
    weld: Vec<u32>,
    /// Per triangle: its three vertices in canonical ids.
    pub(crate) canonical: Vec<[u32; 3]>,
    /// Per triangle: its three source vertices, which carry the texture coordinate and the normal
    /// of its side of a seam.
    source: Vec<[u32; 3]>,
    /// Per triangle: its source submesh.
    submesh_of: Vec<usize>,
    positions: Vec<Vec3>,
}

pub(crate) fn weld_mesh(mesh: &Mesh) -> Welded {
    let mut lookup: BTreeMap<[i64; 3], u32> = BTreeMap::new();
    let mut weld = Vec::with_capacity(mesh.vertices.len());
    for v in &mesh.vertices {
        let p = v.position;
        let key = [
            (p[0] * 1000.0).round() as i64,
            (p[1] * 1000.0).round() as i64,
            (p[2] * 1000.0).round() as i64,
        ];
        let canonical = *lookup.entry(key).or_insert(weld.len() as u32);
        weld.push(canonical);
    }
    let positions: Vec<Vec3> = mesh
        .vertices
        .iter()
        .map(|v| Vec3::from_array(v.position))
        .collect();
    let mut canonical = Vec::new();
    let mut source = Vec::new();
    let mut submesh_of = Vec::new();
    for (s, sm) in mesh.submeshes.iter().enumerate() {
        let end = (sm.first_index + sm.index_count).min(mesh.indices.len());
        let mut i = sm.first_index;
        while i + 2 < end {
            let a = mesh.indices[i] as usize;
            let b = mesh.indices[i + 1] as usize;
            let c = mesh.indices[i + 2] as usize;
            canonical.push([weld[a], weld[b], weld[c]]);
            source.push([a as u32, b as u32, c as u32]);
            submesh_of.push(s);
            i += 3;
        }
    }
    Welded {
        weld,
        canonical,
        source,
        submesh_of,
        positions,
    }
}

pub(crate) struct UnionFind {
    parent: Vec<u32>,
}

impl UnionFind {
    pub(crate) fn new(n: usize) -> UnionFind {
        UnionFind {
            parent: (0..n as u32).collect(),
        }
    }

    pub(crate) fn find(&mut self, x: u32) -> u32 {
        let mut root = x;
        while self.parent[root as usize] != root {
            root = self.parent[root as usize];
        }
        let mut path = x;
        while self.parent[path as usize] != root {
            let next = self.parent[path as usize];
            self.parent[path as usize] = root;
            path = next;
        }
        root
    }

    pub(crate) fn union(&mut self, a: u32, b: u32) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.parent[ra as usize] = rb;
        }
    }
}

/// One rigid piece: its triangles (indices into `Welded`) and the fans that cap its cut face.
struct Piece {
    triangles: Vec<usize>,
    /// One fan per closed loop of the cut boundary: the loop's source vertices and the fan
    /// centre (a new vertex).
    caps: Vec<(Vec<u32>, Vec3)>,
}

impl Piece {
    fn new(triangles: Vec<usize>) -> Piece {
        Piece {
            triangles,
            caps: Vec::new(),
        }
    }
}

fn centroid_of(welded: &Welded, triangles: &[usize]) -> Vec3 {
    let mut sum = Vec3::new(0.0, 0.0, 0.0);
    let mut n = 0.0;
    for &t in triangles {
        for v in welded.canonical[t] {
            sum = sum + welded.positions[v as usize];
            n += 1.0;
        }
    }
    if n > 0.0 {
        sum.scale(1.0 / n)
    } else {
        Vec3::new(0.0, 0.0, 0.0)
    }
}

/// The pieces of one mesh: components after the weld, small ones merged into their nearest
/// big neighbour (by component centroid).
fn components(welded: &Welded) -> Vec<Piece> {
    let mut sets = UnionFind::new(welded.weld.len());
    for tri in &welded.canonical {
        sets.union(tri[0], tri[1]);
        sets.union(tri[1], tri[2]);
    }
    let mut groups: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (t, tri) in welded.canonical.iter().enumerate() {
        groups.entry(sets.find(tri[0])).or_default().push(t);
    }
    let mut comps: Vec<Vec<usize>> = groups.into_values().collect();
    while let Some(small) = comps.iter().position(|c| c.len() < SMALL_PIECE_TRIANGLES) {
        let big = comps
            .iter()
            .enumerate()
            .filter(|(_, c)| c.len() >= SMALL_PIECE_TRIANGLES)
            .map(|(i, c)| (i, centroid_of(welded, c)));
        let at = centroid_of(welded, &comps[small]);
        // Everything small and nothing big: the chips stay their own pieces.
        let Some((target, _)) =
            big.min_by(|a, b| (a.1 - at).length().total_cmp(&(b.1 - at).length()))
        else {
            break;
        };
        let moved = std::mem::take(&mut comps[small]);
        comps[target].extend(moved);
        comps.retain(|c| !c.is_empty());
    }
    comps.into_iter().map(Piece::new).collect()
}

fn dominant(pieces: &[Piece]) -> Option<(usize, f32)> {
    let total: usize = pieces.iter().map(|p| p.triangles.len()).sum();
    let (index, count) = pieces
        .iter()
        .enumerate()
        .max_by_key(|(_, p)| p.triangles.len())
        .map(|(i, p)| (i, p.triangles.len()))?;
    Some((index, count as f32 / total.max(1) as f32))
}

fn split_by_plane(
    welded: &Welded,
    triangles: &[usize],
    point: Vec3,
    normal: Vec3,
) -> [Vec<usize>; 2] {
    let mut sides = [Vec::new(), Vec::new()];
    for &t in triangles {
        let tri = welded.canonical[t];
        let c = (welded.positions[tri[0] as usize]
            + welded.positions[tri[1] as usize]
            + welded.positions[tri[2] as usize])
            .scale(1.0 / 3.0);
        let side = usize::from((c - point).dot(normal) >= 0.0);
        sides[side].push(t);
    }
    sides
}

/// The edges shared by both sides of a cut, chained into closed loops (loose ends at
/// T-junctions are dropped: a missing patch of cap is a hollow spot, not a crash).
fn cut_loops(welded: &Welded, sides: &[Vec<usize>; 2]) -> Vec<Vec<u32>> {
    let mut seen: BTreeMap<(u32, u32), u8> = BTreeMap::new();
    for (side, tris) in sides.iter().enumerate() {
        for &t in tris {
            let tri = welded.canonical[t];
            for e in 0..3 {
                let (a, b) = (tri[e], tri[(e + 1) % 3]);
                let key = if a < b { (a, b) } else { (b, a) };
                seen.entry(key)
                    .and_modify(|s| *s |= 1 << side)
                    .or_insert(1 << side);
            }
        }
    }
    let edges: Vec<(u32, u32)> = seen
        .into_iter()
        .filter(|(_, s)| *s == 0b11)
        .map(|(e, _)| e)
        .collect();
    let mut adjacent: BTreeMap<u32, Vec<(usize, u32)>> = BTreeMap::new();
    for (i, &(a, b)) in edges.iter().enumerate() {
        adjacent.entry(a).or_default().push((i, b));
        adjacent.entry(b).or_default().push((i, a));
    }
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    for start in 0..edges.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let (first, mut at) = (edges[start].0, edges[start].1);
        let mut loop_vertices = vec![first];
        while at != first && loop_vertices.len() <= edges.len() {
            let Some(candidates) = adjacent.get(&at) else {
                break;
            };
            let Some(&(i, step)) = candidates.iter().find(|(i, _)| !used[*i]) else {
                break;
            };
            used[i] = true;
            loop_vertices.push(at);
            at = step;
        }
        if loop_vertices.len() >= 3 && at == first {
            loops.push(loop_vertices);
        }
    }
    loops
}

fn dominant_submesh(welded: &Welded, piece: &Piece) -> Option<usize> {
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    for &t in &piece.triangles {
        *counts.entry(welded.submesh_of[t]).or_insert(0) += 1;
    }
    counts.into_iter().max_by_key(|(_, n)| *n).map(|(s, _)| s)
}

/// The piece table of a building mesh (`None` when the mesh draws nothing).
pub fn extract(mesh: &Mesh, seed: u64) -> Option<TemplatePieces> {
    if mesh.vertices.is_empty() || mesh.indices.is_empty() || mesh.submeshes.is_empty() {
        return None;
    }
    let welded = weld_mesh(mesh);
    let mut pieces = components(&welded);
    // A mesh of few own parts, counted before any cut.
    let few = pieces.len() < FEW_PIECES;
    let mut rng = Rng::new(seed);
    let mut cuts = 0;
    while cuts < MAX_CUTS {
        let Some((index, share)) = dominant(&pieces) else {
            break;
        };
        // A big part is cut; a mesh of few pieces (Liannon's hut: a handful of big shell parts)
        // is cut on until no piece holds a quarter.
        let cut = share > BIG_SHARE || (few && share > SHELL_SHARE);
        if !cut || pieces[index].triangles.len() < MIN_CUT_TRIANGLES {
            break;
        }
        let at = centroid_of(&welded, &pieces[index].triangles);
        // A mostly-vertical plane at a seeded yaw, tilted a little: rubble shears, it does
        // not slice cleanly.
        let yaw = rng.unit() * std::f32::consts::TAU;
        let tilt = (rng.unit() - 0.5) * 0.5;
        let normal = Vec3::new(yaw.cos(), tilt, yaw.sin()).normalize_or(Vec3::new(1.0, 0.0, 0.0));
        let sides = split_by_plane(&welded, &pieces[index].triangles, at, normal);
        if sides.iter().any(|s| s.is_empty()) {
            break; // The plane misses the piece: keep it whole.
        }
        let loops = cut_loops(&welded, &sides);
        let mut halves = sides.map(Piece::new);
        // The fans of the cut boundary: one per loop, one new centre vertex each; both sides
        // cap their own face.
        for piece in halves.iter_mut() {
            piece.caps = loops.iter().map(|l| (l.clone(), at)).collect();
        }
        let [first_half, second] = halves;
        pieces[index] = first_half;
        pieces.push(second);
        cuts += 1;
    }
    assemble(&welded, mesh, pieces, cuts)
}

fn assemble(
    welded: &Welded,
    mesh: &Mesh,
    pieces: Vec<Piece>,
    cuts: usize,
) -> Option<TemplatePieces> {
    let piece_count = pieces.len();
    if piece_count == 0 || piece_count > u16::MAX as usize - 1 {
        return None;
    }
    // Per piece: centroid and body-local contact corners, from its triangles' own vertices.
    let mut piece_centroids = Vec::with_capacity(piece_count);
    let mut piece_corners = Vec::with_capacity(piece_count);
    for piece in &pieces {
        let mut sum = Vec3::new(0.0, 0.0, 0.0);
        let mut n = 0.0;
        let (mut lo, mut hi) = (
            Vec3::new(f32::MAX, f32::MAX, f32::MAX),
            Vec3::new(f32::MIN, f32::MIN, f32::MIN),
        );
        for &t in &piece.triangles {
            for v in welded.canonical[t] {
                let pos = welded.positions[v as usize];
                sum = sum + pos;
                n += 1.0;
                lo = lo.min(pos);
                hi = hi.max(pos);
            }
        }
        let centroid = if n > 0.0 {
            sum.scale(1.0 / n)
        } else {
            Vec3::new(0.0, 0.0, 0.0)
        };
        piece_centroids.push(centroid);
        // The eight corners of the piece's bounds about its centre (the solver's contacts).
        let half = (hi + lo).scale(0.5) - centroid;
        piece_corners.push([
            Vec3::new(-half.x, -half.y, -half.z),
            Vec3::new(half.x, -half.y, -half.z),
            Vec3::new(-half.x, half.y, -half.z),
            Vec3::new(half.x, half.y, -half.z),
            Vec3::new(-half.x, -half.y, half.z),
            Vec3::new(half.x, -half.y, half.z),
            Vec3::new(-half.x, half.y, half.z),
            Vec3::new(half.x, half.y, half.z),
        ]);
    }
    // The pieces mesh's own vertex buffer: every piece carries its own copy of the vertices
    // its triangles use. A vertex welded between two parts (or left on both sides of a plane
    // cut) exists twice, one per piece: a triangle then always poses with one piece, and
    // nothing can tear across the map when the pieces fly apart. The copy is of the source
    // vertex, not of the welded one: a seam's two sides keep their own texture coordinate and
    // normal (the weld is for what hangs together, and for the caps' loops). Piece-major order, then the
    // cap centres (each with its piece), then the eight bounds guards.
    let mut vertices: Vec<Vertex> =
        Vec::with_capacity(mesh.vertices.len() + mesh.vertices.len() / 8);
    let mut vertex_piece: Vec<u16> = Vec::with_capacity(vertices.capacity());
    // Per piece: source vertex -> the piece's copy of it (a welded vertex is the first of the
    // source vertices in its place, and gets a copy for the caps only when no triangle used it).
    let mut copies: Vec<BTreeMap<u32, u32>> = vec![BTreeMap::new(); piece_count];
    for (p, piece) in pieces.iter().enumerate() {
        for &t in &piece.triangles {
            for v in welded.source[t] {
                copies[p].entry(v).or_insert_with(|| {
                    vertices.push(mesh.vertices[v as usize]);
                    vertex_piece.push(p as u16);
                    vertices.len() as u32 - 1
                });
            }
        }
        for v in piece.caps.iter().flat_map(|(rim, _)| rim) {
            copies[p].entry(*v).or_insert_with(|| {
                vertices.push(mesh.vertices[*v as usize]);
                vertex_piece.push(p as u16);
                vertices.len() as u32 - 1
            });
        }
    }
    let mut cap_offsets = vec![0usize; piece_count];
    let mut acc = 0usize;
    for (p, piece) in pieces.iter().enumerate() {
        cap_offsets[p] = acc;
        acc += piece.caps.len();
    }
    for (p, piece) in pieces.iter().enumerate() {
        for (_, centre) in &piece.caps {
            vertices.push(Vertex {
                position: centre.to_array(),
                normal: [0.0, 1.0, 0.0],
                uv: [0.5, 0.5],
            });
            vertex_piece.push(p as u16);
        }
    }
    let cap_start = vertices.len() - acc;
    // Pieces spread as they fall: the guards (one per mesh bounds corner, 8) pad the mesh's
    // bounds so frustum culling keeps the debris node drawn while pieces rest on the ground
    // around it.
    const GUARD_COUNT: usize = 8;
    let (mut blo, mut bhi) = mesh
        .bounds()
        .unwrap_or((Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 0.0)));
    let spread = 2.5_f32.max((bhi.x - blo.x) * 0.5);
    let depth = 2.5_f32.max((bhi.z - blo.z) * 0.5);
    blo = Vec3::new(blo.x - spread, blo.y - 1.0, blo.z - depth);
    bhi = Vec3::new(bhi.x + spread, bhi.y + 0.5, bhi.z + depth);
    let guard_positions = [
        [blo.x, blo.y, blo.z],
        [bhi.x, blo.y, blo.z],
        [blo.x, bhi.y, blo.z],
        [bhi.x, bhi.y, blo.z],
        [blo.x, blo.y, bhi.z],
        [bhi.x, blo.y, bhi.z],
        [blo.x, bhi.y, bhi.z],
        [bhi.x, bhi.y, bhi.z],
    ];
    debug_assert_eq!(guard_positions.len(), GUARD_COUNT);
    for c in guard_positions {
        vertices.push(Vertex {
            position: c,
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        });
        vertex_piece.push(GUARD_PIECE);
    }

    // The index buffer: per source submesh, the pieces' triangles of it (re-indexed into the
    // pieces' own copies), then the cap fans whose piece's dominant material is this
    // submesh. A fan is emitted twice (both windings): the loop's orientation does not tell
    // which side the cut face shows.
    let mut indices = Vec::new();
    let mut submeshes = Vec::with_capacity(mesh.submeshes.len());
    let mut cap_triangles = 0usize;
    for (s, sm) in mesh.submeshes.iter().enumerate() {
        let first = indices.len();
        for (p, piece) in pieces.iter().enumerate() {
            for &t in &piece.triangles {
                if welded.submesh_of[t] != s {
                    continue;
                }
                for v in welded.source[t] {
                    indices.push(copies[p][&v]);
                }
            }
        }
        for (p, piece) in pieces.iter().enumerate() {
            if dominant_submesh(welded, piece) != Some(s) {
                continue;
            }
            for (f, (loop_vertices, _)) in piece.caps.iter().enumerate() {
                let centre = (cap_start + cap_offsets[p] + f) as u32;
                for w in 0..loop_vertices.len() {
                    let a = copies[p][&loop_vertices[w]];
                    let b = copies[p][&loop_vertices[(w + 1) % loop_vertices.len()]];
                    indices.extend_from_slice(&[a, b, centre]);
                    indices.extend_from_slice(&[b, a, centre]);
                    cap_triangles += 2;
                }
            }
        }
        submeshes.push(SubMeshRange {
            first_index: first,
            index_count: indices.len() - first,
            material: sm.material,
        });
    }
    Some(TemplatePieces {
        vertices,
        vertex_piece,
        piece_centroids,
        piece_corners,
        indices,
        submeshes,
        cap_triangles,
        cuts,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// A flat patch of triangles (two disconnected ones when `at` differs), enough triangles
    /// to pass the merge and cut thresholds.
    fn patch(mesh: &mut Mesh, cols: usize, rows: usize, at: [f32; 3], submesh: usize) {
        let base = mesh.vertices.len() as u32;
        let first_index = mesh.indices.len();
        for r in 0..=rows {
            for c in 0..=cols {
                mesh.vertices.push(Vertex {
                    position: [at[0] + c as f32, at[1], at[2] + r as f32],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                });
            }
        }
        let at_index = |c: usize, r: usize| base + (r * (cols + 1) + c) as u32;
        for r in 0..rows {
            for c in 0..cols {
                let (a, b, d, e) = (
                    at_index(c, r),
                    at_index(c + 1, r),
                    at_index(c, r + 1),
                    at_index(c + 1, r + 1),
                );
                mesh.indices.extend_from_slice(&[a, b, d, b, e, d]);
            }
        }
        mesh.submeshes.push(SubMeshRange {
            first_index,
            index_count: mesh.indices.len() - first_index,
            material: submesh,
        });
    }

    fn two_patches() -> Mesh {
        let mut mesh = Mesh {
            name: "test".into(),
            vertices: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        };
        patch(&mut mesh, 10, 10, [0.0, 0.0, 0.0], 0); // 200 tris, the dominant part
        patch(&mut mesh, 4, 4, [40.0, 0.0, 0.0], 1); // 32 tris, far away: its own piece
        mesh
    }

    /// Every drawn triangle's corners coincide with source-space triangle corners (the
    /// pieces' copies sit at the same positions), so the geometry partitions the source's.
    #[test]
    fn every_source_triangle_is_drawn_once() {
        let mesh = two_patches();
        let source_tris = mesh.indices.len() / 3;
        let table = extract(&mesh, 7).expect("a mesh with triangles has pieces");
        let drawn = table.indices.len() / 3;
        assert_eq!(
            drawn,
            source_tris + table.cap_triangles,
            "source triangles plus caps, nothing else"
        );
        // No drawn triangle is degenerate in the bind pose (a cap fan's corners are
        // distinct; a duplicated corner would mean a torn seam).
        for t in table.indices.chunks_exact(3) {
            let (a, b, c) = (
                table.vertices[t[0] as usize].position,
                table.vertices[t[1] as usize].position,
                table.vertices[t[2] as usize].position,
            );
            assert!(a != b || b != c || a != c, "a degenerate bind triangle");
        }
    }

    #[test]
    fn the_dominant_part_is_cut_and_the_rest_is_its_own_piece() {
        let mesh = two_patches();
        let table = extract(&mesh, 7).expect("pieces");
        // The 200-triangle patch dominates (200/232): cut, then (liannonfx-r69) cut on while a
        // piece holds over a quarter or until the pieces get too small to cut.
        assert!(table.cuts >= 2, "cuts {}", table.cuts);
        assert!(
            table.piece_centroids.len() >= table.cuts + 2,
            "every cut adds a piece"
        );
        // The far patch is one piece; its centroid sits near its own plane.
        let far = table.piece_centroids.iter().filter(|c| c.x > 30.0).count();
        assert_eq!(far, 1, "the far patch is its own piece");
    }

    #[test]
    fn the_same_seed_gives_the_same_pieces() {
        let mesh = two_patches();
        let a = extract(&mesh, 7).expect("pieces");
        let b = extract(&mesh, 7).expect("pieces");
        assert_eq!(a.vertex_piece, b.vertex_piece);
        assert_eq!(a.indices, b.indices);
        let c = extract(&mesh, 8).expect("pieces");
        // A different seed may cut differently (not asserted either way) but never loses
        // triangles.
        let source_tris = mesh.indices.len() / 3;
        assert_eq!(c.indices.len() / 3, source_tris + c.cap_triangles);
    }

    #[test]
    fn vertex_pieces_cover_the_whole_buffer() {
        let mesh = two_patches();
        let table = extract(&mesh, 7).expect("pieces");
        assert_eq!(table.vertex_piece.len(), table.vertices.len());
        // The guards (the last 8) never pose; everything else belongs to a real piece.
        for (vi, p) in table.vertex_piece.iter().enumerate().rev().take(8) {
            assert_eq!(*p, GUARD_PIECE, "guard {vi} stays put");
        }
        for p in &table.vertex_piece[..table.vertex_piece.len() - 8] {
            assert_ne!(*p, GUARD_PIECE);
        }
    }

    #[test]
    fn two_disjoint_boxes_are_never_one_piece() {
        let mut mesh = Mesh {
            name: "boxes".into(),
            vertices: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        };
        patch(&mut mesh, 10, 10, [0.0, 0.0, 0.0], 0);
        patch(&mut mesh, 10, 10, [40.0, 0.0, 0.0], 0);
        let table = extract(&mesh, 7).expect("pieces");
        // Both patches are big: no merge. Two big parts are a few-part mesh (liannonfx-r69): its
        // largest piece is cut while it holds over a quarter, so each patch is cut too - but no
        // piece ever spans the two (the r60 rule kept the two whole: cuts 0).
        assert!(table.cuts >= 2, "cuts {}", table.cuts);
        assert!(table.piece_centroids.len() >= 4);
        for c in &table.piece_centroids {
            assert!(c.x < 15.0 || c.x > 25.0, "a piece between the boxes: {c:?}");
        }
        assert!(table.piece_centroids.iter().any(|c| c.x > 25.0));
    }

    /// DEBRIS-SEAMS: the two sides of a texture or normal seam share a position, not a vertex.
    #[test]
    fn a_seam_keeps_both_its_sides() {
        let mut mesh = two_patches();
        // A third patch folded onto the first one's edge x = 10: other uvs, another normal.
        let from = mesh.vertices.len();
        patch(&mut mesh, 10, 10, [10.0, 0.0, 0.0], 0);
        for v in &mut mesh.vertices[from..] {
            v.normal = [1.0, 0.0, 0.0];
            v.uv = [0.75, 0.25];
        }
        let table = extract(&mesh, 7).expect("pieces");
        let corner = |v: &Vertex| (v.position, v.normal, v.uv).to_owned();
        let sorted = |mut all: Vec<_>| {
            all.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
            all
        };
        let source = sorted(
            mesh.indices
                .iter()
                .map(|i| corner(&mesh.vertices[*i as usize]))
                .collect(),
        );
        // Every corner of the source is drawn with its own values; only the caps come on top.
        let mut drawn = sorted(
            table
                .indices
                .iter()
                .map(|i| corner(&table.vertices[*i as usize]))
                .collect(),
        );
        assert_eq!(drawn.len(), source.len() + 3 * table.cap_triangles);
        for want in &source {
            let at = drawn.iter().position(|d| d == want).expect("a lost corner");
            drawn.remove(at);
        }
    }

    #[test]
    fn a_degenerate_mesh_has_no_pieces() {
        let mesh = Mesh {
            name: "empty".into(),
            vertices: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        };
        assert!(extract(&mesh, 7).is_none());
    }
}

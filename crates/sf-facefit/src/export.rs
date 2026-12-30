// SPDX-License-Identifier: GPL-3.0-or-later
//! The fitted insert as a **face head asset** (FACE-02-20; moved here from the `export_head`
//! example for `sfkit face.insert`, FACE-02-17). Everything here is **ours**.
//!
//! - Parts: the fitted skin (`skin`, the baked texture), the eye sockets (`skin`, flat), the
//!   eyeballs (`eye`, the eye bakes), the mouth socket, gums and tongue (`mouth`) and the teeth
//!   (`teeth`), the last two with the cavity darkening baked into a gradient texture by depth
//!   behind the lips (as the previewer draws them).
//! - Targets: every ICT shape the insert carries that `sf_face::synth::SHAPES` names, with
//!   normal deltas from the welded skin; the `eyeLook*` targets also turn the eyeballs about
//!   the eye centres by `GAZE_MAX / 0.8` at weight 1 (FACE-02-20: the driver's 0.8 at the gaze
//!   limit).
//! - Skin weights: the host's, interpolated at the closest point of the mesh the game draws
//!   (FACE-02-15; the HD file when it exists, else the head bone wholly). `nearest_weights`
//!   takes the closest vertex's instead (the old rule, to compare).
//! - HD host (FACE-02-12): the insert is stitched into the game's own mesh. Hide = the insert's
//!   `hidden_host` with the HD file's triangle count; the split host patch and the strip are
//!   `skin` parts whose targets carry the host's motion (the wraps); the eyeballs' clear outer
//!   shells are a `cornea` part.
//! - Shipped host (no HD file): the host triangles whose three corners lie inside the skin's
//!   border (seen from the head's centre) - an explicit list with the host's triangle count.
//!
//! ICT-FaceKit (USC ICT, MIT) is the template the insert is fitted from; its data reaches only
//! the output file.

use std::collections::{BTreeMap, BTreeSet};

use sf_core::error::{Error, ErrorKind, R};
use sf_face::head_asset::{
    HeadAsset, HeadPrimitive, HeadTarget, HeadTexture, Hide, PartKind, TargetDelta,
};
use sf_face::synth::{shape_index, GAZE_MAX};
use sf_face::v3::{self, V3};

use crate::host::{Host, HostSource};
use crate::ict::Part;
use crate::insert::{eye_axes, Insert};
use crate::solve::closest_on_triangle;
use crate::surface::Surface;

/// The eyeball turn of an `eyeLook*` target at weight 1 (FACE-02-20).
const LOOK_AT_ONE: f32 = GAZE_MAX / 0.8;
/// The clear eyeball shell: white, mostly see-through (ours; the renderer's glass reflection
/// gives it the wet highlight).
const CORNEA_FACTOR: [f32; 4] = [1.0, 1.0, 1.0, 0.12];

/// Texture slots of an exported head: 0 skin bake, 1-2 eye bakes, 3 socket flat, 4 teeth
/// gradient, 5 mouth gradient, 6 the host's face texture (patch and strip), 7 the clear cornea.
pub const TEX_SKIN: usize = 0;
pub const TEX_SOCKET: usize = 3;
pub const TEX_TEETH: usize = 4;
pub const TEX_MOUTH: usize = 5;
pub const TEX_HOST: usize = 6;
pub const TEX_CORNEA: usize = 7;

fn fail(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(msg.into())
}

/// The host mesh as the game draws it: bind positions, skin as bone names, triangles by submesh.
#[derive(Clone, Debug)]
pub struct GameHost {
    /// `models_hd` or `msb (head bone only)`.
    pub source: &'static str,
    pub bones: Vec<String>,
    pub positions: Vec<V3>,
    /// Per vertex `(bone index into bones, weight)`.
    pub skin: Vec<[(u32, f32); 4]>,
    /// Per submesh, its triangles (global vertex indices).
    pub submeshes: Vec<Vec<[u32; 3]>>,
}

impl GameHost {
    /// The game's mesh of `host`: the HD file's bytes when given, readable and skinned on every
    /// submesh; else the shipped head part wholly on the head bone of `bor` (the `.bor` bytes).
    pub fn new(host: &Host, hd: Option<&[u8]>, bor: &[u8]) -> R<GameHost> {
        if let Some(mesh) = hd
            .and_then(|b| sf_assets::gltf::read_glb(b).ok())
            .filter(|m| m.submeshes.iter().all(|s| s.skin.is_some()))
        {
            let mut g = GameHost {
                source: "models_hd",
                bones: mesh.bones.iter().map(|b| b.name.clone()).collect(),
                positions: Vec::new(),
                skin: Vec::new(),
                submeshes: Vec::new(),
            };
            for sm in &mesh.submeshes {
                let base = g.positions.len() as u32;
                g.positions.extend(sm.vertices.iter().map(|v| v.position));
                let skin = sm.skin.as_deref().unwrap_or(&[]);
                for k in 0..sm.vertices.len() {
                    let s = skin
                        .get(k)
                        .copied()
                        .unwrap_or(sf_assets::gltf::HdSkin::ZERO);
                    g.skin
                        .push([0, 1, 2, 3].map(|i| (u32::from(s.bone[i]), s.weight[i])));
                }
                g.submeshes.push(
                    sm.indices
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|t| t.map(|i| i + base))
                        .collect(),
                );
            }
            return Ok(g);
        }
        let bor = sf_assets::BorDocument::parse(bor).map_err(|e| fail(format!("bor: {e}")))?;
        let bones = bor.bone_names();
        let head = bones
            .iter()
            .position(|n| sf_face::head::is_head_bone(n))
            .unwrap_or(0) as u32;
        let mut g = GameHost {
            source: "msb (head bone only)",
            bones,
            positions: host.head.positions.clone(),
            skin: vec![[(head, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)]; host.head.positions.len()],
            submeshes: Vec::new(),
        };
        for &(_, first, count) in &host.head.submeshes {
            g.submeshes.push(
                host.head
                    .triangles
                    .iter()
                    .filter(|t| t[0] >= first && t[0] < first + count)
                    .copied()
                    .collect(),
            );
        }
        Ok(g)
    }

    /// The whole mesh's triangle count.
    pub fn triangle_count(&self) -> usize {
        self.submeshes.iter().map(Vec::len).sum()
    }
}

/// Read a written head back and check it against the game's mesh: the reader accepts it, its
/// joints are the host's bones, the hide list is made for this mesh and lies inside it.
pub fn check_readback(bytes: &[u8], game: &GameHost) -> R<HeadAsset> {
    let back = sf_face::head_asset::read_glb(bytes)?;
    back.check_joints(&game.bones)?;
    if let Hide::Triangles {
        ranges,
        host_triangles,
    } = &back.hide
    {
        let total = game.triangle_count();
        if *host_triangles != Some(total as u32) {
            return Err(fail(format!(
                "hide list for another mesh ({host_triangles:?} triangles, the game's {total})"
            )));
        }
        for r in ranges {
            let n = game.submeshes.get(r[0] as usize).map_or(0, Vec::len);
            if r[1] as usize + r[2] as usize > n {
                return Err(fail(format!("hide range {r:?} past its submesh ({n})")));
            }
        }
    }
    Ok(back)
}

/// Up to four `(bone, weight)` pairs, weights clamped to 0 and summing to 1.
pub(crate) fn normalised(s: [(u32, f32); 4]) -> ([u16; 4], [f32; 4]) {
    let total: f32 = s.iter().map(|x| x.1.max(0.0)).sum();
    (
        s.map(|x| x.0 as u16),
        s.map(|x| {
            if total > 0.0 {
                x.1.max(0.0) / total
            } else {
                0.0
            }
        }),
    )
}

/// Corner skins blended by barycentric weight: each bone's weight is the sum over the corners
/// of corner weight x bone weight; the four largest are kept (the contract's limit).
pub(crate) fn blend_skin(corners: &[([(u32, f32); 4], f32)]) -> [(u32, f32); 4] {
    let mut by_bone: BTreeMap<u32, f32> = BTreeMap::new();
    for (skin, b) in corners {
        for (bone, w) in skin {
            if *w > 0.0 {
                *by_bone.entry(*bone).or_default() += b.max(0.0) * w;
            }
        }
    }
    let mut list: Vec<(u32, f32)> = by_bone.into_iter().collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out = [(0, 0.0); 4];
    for (o, x) in out.iter_mut().zip(list) {
        *o = x;
    }
    out
}

/// The L1 distance between two normalised skins (0: they skin every point alike in every
/// pose; 2: no bone in common).
fn skin_mismatch(a: ([u16; 4], [f32; 4]), b: ([u16; 4], [f32; 4])) -> f32 {
    let mut by_bone: BTreeMap<u16, f32> = BTreeMap::new();
    for k in 0..4 {
        *by_bone.entry(a.0[k]).or_default() += a.1[k];
        *by_bone.entry(b.0[k]).or_default() -= b.1[k];
    }
    by_bone.values().map(|x| x.abs()).sum()
}

/// Direction of `p` seen from `centre` as (azimuth, elevation) about `forward`/`up`.
fn chart(p: V3, centre: V3, forward: V3, up: V3) -> [f32; 2] {
    let side = v3::normalize(v3::cross(up, forward));
    let d = v3::sub(p, centre);
    let f = v3::dot(d, forward);
    let s = v3::dot(d, side);
    let u = v3::dot(d, up);
    [s.atan2(f), u.atan2((f * f + s * s).sqrt())]
}

fn inside(poly: &[[f32; 2]], p: [f32; 2]) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + n - 1) % n];
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            c = !c;
        }
    }
    c
}

fn welded_normals(positions: &[V3], source: &[u32], triangles: &[[u32; 3]]) -> Vec<V3> {
    let mut acc: BTreeMap<u32, V3> = BTreeMap::new();
    for t in triangles {
        let [a, b, c] = t.map(|v| positions[v as usize]);
        let n = v3::cross(v3::sub(b, a), v3::sub(c, a));
        for v in t {
            let e = acc.entry(source[*v as usize]).or_insert([0.0; 3]);
            *e = v3::add(*e, n);
        }
    }
    (0..positions.len())
        .map(|v| {
            acc.get(&source[v])
                .map_or([0.0, -1.0, 0.0], |n| v3::normalize(*n))
        })
        .collect()
}

/// A 1 x 1 texture of one colour.
pub fn flat_texture(rgb: [f32; 3]) -> HeadTexture {
    HeadTexture {
        width: 1,
        height: 1,
        rgba: vec![
            (rgb[0] * 255.0) as u8,
            (rgb[1] * 255.0) as u8,
            (rgb[2] * 255.0) as u8,
            255,
        ],
    }
}

/// A 64 x 1 gradient: `rgb` at u = 0 to a quarter of it at u = 1 (the cavity, G0's rule).
pub fn cavity_texture(rgb: [f32; 3]) -> HeadTexture {
    let mut rgba = Vec::new();
    for x in 0..64 {
        let k = 1.0 - 0.75 * v3::smoothstep(0.0, 1.0, x as f32 / 63.0);
        for c in rgb {
            rgba.push((c * k * 255.0).round() as u8);
        }
        rgba.push(255);
    }
    HeadTexture {
        width: 64,
        height: 1,
        rgba,
    }
}

/// A split point's barycentric below this counts as zero: the point lies on the opposite edge.
const ON_EDGE_BARY: f32 = 1e-4;

/// The patch's outer edge (FACE-02-19, ours). The patch is the host's own triangles split
/// finer (`Surface::refined_subset`); where a patched triangle meets one the game keeps
/// drawing, the split points sit on the straight host edge. That edge is closed in the bind
/// pose only. The game draws it between its two skinned corners, while a split point skins
/// with the corners' weights blended, and blend skinning is not linear along an edge: in the
/// bald hero's talk movie such points left the host by up to 1.56 mm, the corners by 0.0002.
/// So each split point on an outer edge is merged into the nearer corner of its edge (the row
/// of small triangles along the edge becomes a fan from the two corners; the triangles the
/// merge flattens are dropped), and the outer edge's corners never move with a shape.
struct OuterEdge {
    /// Split point -> (host corner it merges into, that corner's slot in the origin triangle).
    merge: BTreeMap<u32, (u32, usize)>,
    /// The host corners on the outer edge.
    corners: BTreeSet<u32>,
}

fn outer_edge(s: &Surface, smooth: &Surface, patched: &[bool]) -> OuterEdge {
    let is_patched = |o: usize| patched.get(o).copied().unwrap_or(false);
    let mut uses: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for (o, tri) in smooth.triangles.iter().enumerate() {
        if !is_patched(o) {
            continue;
        }
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            *uses.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let outer = |a: u32, b: u32| uses.get(&(a.min(b), a.max(b))) == Some(&1);
    let corners: BTreeSet<u32> = uses
        .iter()
        .filter(|(_, n)| **n == 1)
        .flat_map(|((a, b), _)| [*a, *b])
        .collect();
    let host_vertices = smooth.positions.len() as u32;
    let mut merge = BTreeMap::new();
    for (t, tri) in s.triangles.iter().enumerate() {
        let Some(o) = s.origin.get(t).map(|o| *o as usize) else {
            continue;
        };
        let Some(c) = smooth.triangles.get(o).filter(|_| is_patched(o)) else {
            continue;
        };
        for &v in tri {
            if v < host_vertices || merge.contains_key(&v) {
                continue;
            }
            let Some(&p) = s.positions.get(v as usize) else {
                continue;
            };
            let corner = c.map(|k| smooth.positions.get(k as usize).copied().unwrap_or(p));
            let (_, bary) = closest_on_triangle(p, corner[0], corner[1], corner[2]);
            let Some(k) = (0..3).find(|k| bary[*k] < ON_EDGE_BARY) else {
                continue;
            };
            let (i, j) = ((k + 1) % 3, (k + 2) % 3);
            if outer(c[i], c[j]) {
                let to = if bary[i] >= bary[j] { i } else { j };
                merge.insert(v, (c[to], to));
            }
        }
    }
    OuterEdge { merge, corners }
}

/// The patch (the kept host triangles in the patch, split) and the strip as `skin` parts in the
/// host's texture, with one target per shape the insert moves them in (the wraps' motion;
/// normal deltas none: the motion falls off smoothly and the strip's normals are the seam's).
/// Returns them, the number of shapes that move them and a line about the outer edge.
fn patch_primitives(
    ins: &Insert,
    smooth: &Surface,
    weights_of: &dyn Fn(V3) -> ([u16; 4], [f32; 4]),
) -> (HeadPrimitive, HeadPrimitive, usize, String) {
    let s = &ins.surface;
    let st = &ins.stitch;
    let edge = outer_edge(s, smooth, &ins.patched);
    let mut flattened = 0usize;
    // Patch corners, welded by (surface vertex, uv).
    let mut key_of: BTreeMap<(u32, [u32; 2]), u32> = BTreeMap::new();
    let mut corner_vertex: Vec<u32> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    for &t in &st.kept {
        let Some(o) = s.origin.get(t).map(|o| *o as usize) else {
            continue;
        };
        if !ins.patched.get(o).copied().unwrap_or(false) {
            continue;
        }
        let corner = |k: usize| {
            let v = s.triangles[t][k];
            match edge.merge.get(&v) {
                Some(&(c, slot)) => (
                    c,
                    smooth
                        .corner_uv
                        .get(o * 3 + slot)
                        .copied()
                        .unwrap_or(s.corner_uv[t * 3 + k]),
                ),
                None => (v, s.corner_uv[t * 3 + k]),
            }
        };
        let tri = [corner(0), corner(1), corner(2)];
        if tri[0].0 == tri[1].0 || tri[1].0 == tri[2].0 || tri[0].0 == tri[2].0 {
            flattened += 1;
            continue;
        }
        for (v, uv) in tri {
            let id = *key_of.entry((v, uv.map(f32::to_bits))).or_insert_with(|| {
                corner_vertex.push(v);
                uvs.push(uv);
                (corner_vertex.len() - 1) as u32
            });
            indices.push(id);
        }
    }
    let note = format!(
        "patch outer edge: {} host corners, {} split points merged into them, {} triangles flattened\n",
        edge.corners.len(),
        edge.merge.len(),
        flattened
    );
    // A strip end on a merged split point follows it to its corner.
    let strip_host = |v: u32| edge.merge.get(&v).map_or(v, |m| m.0);
    let rest: Vec<V3> = corner_vertex
        .iter()
        .map(|v| s.positions[*v as usize])
        .collect();
    let strip_rest: Vec<V3> = st
        .strip_vertices
        .iter()
        .map(|v| {
            if v.host_vertex == u32::MAX {
                v.position
            } else {
                s.positions
                    .get(strip_host(v.host_vertex) as usize)
                    .copied()
                    .unwrap_or(v.position)
            }
        })
        .collect();
    let mut patch_targets = Vec::new();
    let mut strip_targets = Vec::new();
    for (name, deltas) in &ins.shapes {
        let Some(shape) = shape_index(name) else {
            continue;
        };
        let posed: Vec<V3> = ins
            .positions
            .iter()
            .zip(deltas)
            .map(|(a, d)| v3::add(*a, *d))
            .collect();
        let motion = ins.host_motion(&posed);
        let host_off = |v: u32| {
            if edge.corners.contains(&v) {
                return [0.0; 3];
            }
            motion.host.get(v as usize).copied().unwrap_or([0.0; 3])
        };
        let list = |offsets: Vec<V3>| -> Vec<TargetDelta> {
            offsets
                .into_iter()
                .enumerate()
                .filter(|(_, d)| v3::len(*d) > 1e-7)
                .map(|(i, d)| TargetDelta {
                    vertex: i as u32,
                    position: d,
                    normal: [0.0; 3],
                })
                .collect()
        };
        let patch = list(corner_vertex.iter().map(|v| host_off(*v)).collect());
        let strip = list(
            st.strip_vertices
                .iter()
                .map(|v| {
                    if v.host_vertex != u32::MAX {
                        host_off(strip_host(v.host_vertex))
                    } else {
                        motion
                            .border
                            .get(v.border_index as usize)
                            .copied()
                            .unwrap_or([0.0; 3])
                    }
                })
                .collect(),
        );
        if !patch.is_empty() {
            patch_targets.push(HeadTarget {
                shape,
                deltas: patch,
            });
        }
        if !strip.is_empty() {
            strip_targets.push(HeadTarget {
                shape,
                deltas: strip,
            });
        }
    }
    let moved = patch_targets.len().max(strip_targets.len());
    let primitive = |positions: Vec<V3>,
                     normals: Vec<V3>,
                     uvs: Vec<[f32; 2]>,
                     indices: Vec<u32>,
                     targets: Vec<HeadTarget>| {
        let (joints, weights) = positions.iter().map(|p| weights_of(*p)).unzip();
        HeadPrimitive {
            part: PartKind::Skin,
            positions,
            normals,
            uvs,
            joints,
            weights,
            indices,
            base_colour: Some(TEX_HOST),
            normal_map: None,
            colour_factor: [1.0; 4],
            targets,
        }
    };
    let patch = primitive(
        rest,
        corner_vertex
            .iter()
            .map(|v| s.normals[*v as usize])
            .collect(),
        uvs,
        indices,
        patch_targets,
    );
    let strip = primitive(
        strip_rest,
        st.strip_vertices.iter().map(|v| v.normal).collect(),
        st.strip_vertices.iter().map(|v| v.uv).collect(),
        st.strip_triangles.iter().flatten().copied().collect(),
        strip_targets,
    );
    (patch, strip, moved, note)
}

/// An exported head: the asset and, per primitive, the insert (template) vertex each of its
/// vertices came from (`u32::MAX` for the host patch and strip), for the decimator's locks.
#[derive(Clone, Debug)]
pub struct Exported {
    pub asset: HeadAsset,
    pub sources: Vec<Vec<u32>>,
    /// The strip primitive (the zipper to the host: never decimated), when there is one.
    pub strip: Option<usize>,
    /// The fit's head width (the unit of the pack's lock bands).
    pub head_width: f32,
    /// Lines of numbers about the export (seam, hide).
    pub notes: String,
}

/// Export an insert as a head asset for `game` (the mesh the game draws for `host`).
pub fn export(
    host: &Host,
    ins: &Insert,
    game: &GameHost,
    stem: &str,
    nearest_weights: bool,
) -> Exported {
    let mut notes = format!("{stem}: host mesh from {}\n", game.source);
    let (up, side) = eye_axes(host);
    let forward = v3::normalize(ins.forward);
    let hw = ins.fit.head_width;

    let image = |b: &crate::bake::Bake| HeadTexture {
        width: b.image.width,
        height: b.image.height,
        rgba: b.image.rgba.clone(),
    };
    let textures = vec![
        image(&ins.skin),
        image(&ins.eyes[0]),
        image(&ins.eyes[1]),
        flat_texture(ins.socket_colour),
        // FACE-02-29: an orc's teeth carry their own bake.
        ins.teeth
            .as_ref()
            .map_or_else(|| cavity_texture([0.86, 0.83, 0.74]), image),
        cavity_texture([0.55, 0.22, 0.24]),
        host.texture.as_ref().map_or_else(
            || flat_texture([0.6, 0.45, 0.36]),
            |t| HeadTexture {
                width: t.width,
                height: t.height,
                rgba: t.rgba.clone(),
            },
        ),
        flat_texture([1.0, 1.0, 1.0]),
    ];

    // Rest normals and per-shape normals over the whole insert, welded by template vertex.
    let mut all_tris: Vec<[u32; 3]> = ins.parts.iter().flat_map(|p| p.triangles.clone()).collect();
    all_tris.extend(ins.corneas.iter().flatten().copied());
    let rest_n = welded_normals(&ins.positions, &ins.source, &all_tris);
    // The posed normals once per shape (every part reads them).
    let posed_normals: BTreeMap<&str, Vec<V3>> = ins
        .shapes
        .iter()
        .filter(|(name, _)| shape_index(name).is_some())
        .map(|(name, deltas)| {
            let posed: Vec<V3> = ins
                .positions
                .iter()
                .zip(deltas)
                .map(|(a, d)| v3::add(*a, *d))
                .collect();
            (
                name.as_str(),
                welded_normals(&posed, &ins.source, &all_tris),
            )
        })
        .collect();

    // Skin weights from the game host near the head.
    let (lo, hi) = host.head.head_box().unwrap_or(([-1.0; 3], [1.0; 3]));
    let margin = 0.3 * hw;
    let near: Vec<usize> = (0..game.positions.len())
        .filter(|i| {
            let p = game.positions[*i];
            (0..3).all(|k| p[k] >= lo[k] - margin && p[k] <= hi[k] + margin)
        })
        .collect();
    let nearest_vertex = |p: V3| -> [(u32, f32); 4] {
        let best = near
            .iter()
            .min_by(|a, b| {
                let da = v3::len(v3::sub(game.positions[**a], p));
                let db = v3::len(v3::sub(game.positions[**b], p));
                da.total_cmp(&db)
            })
            .copied();
        best.map_or([(0, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)], |b| game.skin[b])
    };
    // FACE-02-15: the host's own weights interpolated at the closest point of its surface. A
    // vertex on a host vertex or edge then skins exactly as the host does there, so the seam
    // stays closed in every pose.
    let near_set: BTreeSet<usize> = near.iter().copied().collect();
    let host_tris: Vec<[u32; 3]> = game
        .submeshes
        .iter()
        .flatten()
        .filter(|t| t.iter().any(|v| near_set.contains(&(*v as usize))))
        .copied()
        .collect();
    let host_grid = crate::surface::TriGrid::new(&game.positions, &host_tris);
    let interpolated = |p: V3| -> Option<[(u32, f32); 4]> {
        let hit = host_grid.nearest(p, 0.3 * hw)?;
        let t = host_tris.get(hit.triangle)?;
        Some(blend_skin(
            &[0, 1, 2].map(|k| (game.skin[t[k] as usize], hit.bary[k])),
        ))
    };
    let host_skin_at = |p: V3| interpolated(p).unwrap_or_else(|| nearest_vertex(p));
    let weights_of = |p: V3| -> ([u16; 4], [f32; 4]) {
        let s = if nearest_weights {
            nearest_vertex(p)
        } else {
            host_skin_at(p)
        };
        normalised(s)
    };

    // The eyeLook rotations per eye: (target name, axis, angle).
    let looks = |left: bool| -> [(&'static str, V3, f32); 4] {
        let a = LOOK_AT_ONE;
        if left {
            [
                ("eyeLookOut_L", up, a),
                ("eyeLookIn_L", up, -a),
                ("eyeLookUp_L", side, -a),
                ("eyeLookDown_L", side, a),
            ]
        } else {
            [
                ("eyeLookOut_R", up, -a),
                ("eyeLookIn_R", up, a),
                ("eyeLookUp_R", side, -a),
                ("eyeLookDown_R", side, a),
            ]
        }
    };

    // (kind, texture, triangles, eyeball (0 left, 1 right), colour factor)
    type PartJob<'a> = (PartKind, usize, &'a [[u32; 3]], Option<usize>, [f32; 4]);
    let mut jobs: Vec<PartJob<'_>> = Vec::new();
    for p in &ins.parts {
        let (kind, tex, eye) = match p.part {
            Part::Skin => (PartKind::Skin, TEX_SKIN, None),
            Part::EyeballL => (PartKind::Eye, 1, Some(0)),
            Part::EyeballR => (PartKind::Eye, 2, Some(1)),
            Part::EyeSocketL | Part::EyeSocketR => (PartKind::Skin, TEX_SOCKET, None),
            Part::Teeth => (PartKind::Teeth, TEX_TEETH, None),
            Part::MouthSocket | Part::GumsTongue => (PartKind::Mouth, TEX_MOUTH, None),
            _ => continue,
        };
        jobs.push((kind, tex, &p.triangles, eye, [1.0; 4]));
    }
    for (k, shell) in ins.corneas.iter().enumerate() {
        if !shell.is_empty() {
            jobs.push((PartKind::Cornea, TEX_CORNEA, shell, Some(k), CORNEA_FACTOR));
        }
    }

    let mut primitives = Vec::new();
    let mut sources = Vec::new();
    for (kind, tex, triangles, eye, colour_factor) in jobs {
        let mut verts: Vec<u32> = triangles.iter().flatten().copied().collect();
        verts.sort_unstable();
        verts.dedup();
        let local: BTreeMap<u32, u32> = verts
            .iter()
            .enumerate()
            .map(|(i, v)| (*v, i as u32))
            .collect();
        let baked_teeth = kind == PartKind::Teeth && ins.teeth.is_some();
        let cavity = matches!(kind, PartKind::Teeth | PartKind::Mouth) && !baked_teeth;
        let uvs: Vec<[f32; 2]> = verts
            .iter()
            .map(|v| {
                if cavity {
                    let rest = ins.positions[*v as usize];
                    let d = v3::dot(v3::sub(ins.mouth, rest), forward) / (0.14 * hw);
                    [d.clamp(0.0, 1.0) * (63.0 / 64.0) + 0.5 / 64.0, 0.5]
                } else if tex == TEX_SOCKET || tex == TEX_CORNEA {
                    [0.5, 0.5]
                } else if baked_teeth {
                    // The teeth's UVs lie in tile 3; their bake covers tile 0.
                    ins.uvs[*v as usize].map(|x| x - x.floor())
                } else {
                    ins.uvs[*v as usize]
                }
            })
            .collect();
        let (joints, weights): (Vec<[u16; 4]>, Vec<[f32; 4]>) = verts
            .iter()
            .map(|v| weights_of(ins.positions[*v as usize]))
            .unzip();
        let indices: Vec<u32> = triangles
            .iter()
            .flat_map(|t| t.map(|v| local.get(&v).copied().unwrap_or(0)))
            .collect();
        let mut targets: Vec<HeadTarget> = Vec::new();
        for (name, deltas) in &ins.shapes {
            let Some(shape) = shape_index(name) else {
                continue;
            };
            let Some(posed_n) = posed_normals.get(name.as_str()) else {
                continue;
            };
            let list: Vec<TargetDelta> = verts
                .iter()
                .enumerate()
                .filter_map(|(i, v)| {
                    let d = deltas[*v as usize];
                    let dn = v3::sub(posed_n[*v as usize], rest_n[*v as usize]);
                    (v3::len(d) > 1e-7 || v3::len(dn) > 1e-5).then_some(TargetDelta {
                        vertex: i as u32,
                        position: d,
                        normal: dn,
                    })
                })
                .collect();
            if !list.is_empty() {
                targets.push(HeadTarget {
                    shape,
                    deltas: list,
                });
            }
        }
        if let Some(e) = eye {
            let centre = ins.eye_centres[e];
            for (name, axis, angle) in looks(e == 0) {
                let Some(shape) = shape_index(name) else {
                    continue;
                };
                let rot: Vec<TargetDelta> = verts
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let q = ins.positions[*v as usize];
                        let r = v3::rotate_about(q, centre, axis, angle);
                        let n = rest_n[*v as usize];
                        let rn = v3::rotate_about(n, [0.0; 3], axis, angle);
                        TargetDelta {
                            vertex: i as u32,
                            position: v3::sub(r, q),
                            normal: v3::sub(rn, n),
                        }
                    })
                    .collect();
                match targets.iter_mut().find(|t| t.shape == shape) {
                    Some(t) => {
                        // The template's eyeLook moves no eyeball vertex: add the turn.
                        t.deltas
                            .retain(|d| rot.iter().all(|r| r.vertex != d.vertex));
                        t.deltas.extend(rot);
                        t.deltas.sort_by_key(|d| d.vertex);
                    }
                    None => targets.push(HeadTarget { shape, deltas: rot }),
                }
            }
        }
        targets.sort_by_key(|t| t.shape);
        sources.push(
            verts
                .iter()
                .map(|v| ins.source.get(*v as usize).copied().unwrap_or(u32::MAX))
                .collect(),
        );
        primitives.push(HeadPrimitive {
            part: kind,
            positions: verts.iter().map(|v| ins.positions[*v as usize]).collect(),
            normals: verts.iter().map(|v| rest_n[*v as usize]).collect(),
            uvs,
            joints,
            weights,
            indices,
            base_colour: Some(tex),
            normal_map: None,
            colour_factor,
            targets,
        });
    }

    let mut strip_index = None;
    // The host patch and the strip (HD host): the host's own surface, split as fine as the
    // insert's rim, moved per shape by the wraps.
    if ins.host_version.source == HostSource::Hd {
        let (patch, strip, n_shapes, edge_note) = patch_primitives(ins, &host.smooth, &weights_of);
        notes.push_str(&edge_note);
        notes.push_str(&format!(
            "patch: {} vertices, {} triangles; strip: {} vertices, {} triangles; {} shapes move them\n",
            patch.positions.len(),
            patch.indices.len() / 3,
            strip.positions.len(),
            strip.indices.len() / 3,
            n_shapes
        ));
        // FACE-02-15: the seam - every patch and strip vertex lying on the host's surface -
        // against the host's own skin there (L1 over bones; 0 skins alike in every pose).
        let up = v3::normalize(host.rig.frame.up);
        let (mut n, mut sum, mut worst) = (0usize, 0.0f32, 0.0f32);
        let mut lowest: Option<(f32, f32)> = None;
        for prim in [&patch, &strip] {
            for (i, p) in prim.positions.iter().enumerate() {
                if host_grid.nearest(*p, 0.002 * hw).is_none() {
                    continue;
                }
                let m = skin_mismatch(
                    (prim.joints[i], prim.weights[i]),
                    normalised(host_skin_at(*p)),
                );
                n += 1;
                sum += m;
                worst = worst.max(m);
                let h = v3::dot(*p, up);
                if lowest.is_none_or(|l| h < l.0) {
                    lowest = Some((h, m));
                }
            }
        }
        notes.push_str(&format!(
            "seam skin ({}): {n} vertices on the host, weight mismatch mean {:.4} max {:.4}, lowest vertex {:.4}\n",
            if nearest_weights { "closest host vertex" } else { "host surface interpolated" },
            sum / n.max(1) as f32,
            worst,
            lowest.map_or(0.0, |l| l.1)
        ));
        sources.push(vec![u32::MAX; patch.positions.len()]);
        sources.push(vec![u32::MAX; strip.positions.len()]);
        primitives.push(patch);
        strip_index = Some(primitives.len());
        primitives.push(strip);
    }

    // Hide: game-host triangles wholly inside the skin's border, seen from the head's centre.
    let centre = v3::scale(v3::add(lo, hi), 0.5);
    let poly: Vec<[f32; 2]> = ins
        .border
        .iter()
        .map(|v| chart(ins.positions[*v as usize], centre, forward, up))
        .collect();
    let mut ranges: Vec<[u32; 3]> = Vec::new();
    let mut hidden = 0usize;
    let mut total = 0usize;
    let game_counts: Vec<u32> = game.submeshes.iter().map(|s| s.len() as u32).collect();
    let hd_list = ins.host_version.source == HostSource::Hd
        && game.source == "models_hd"
        && game_counts == ins.host_version.submesh_triangles;
    if ins.host_version.source == HostSource::Hd && !hd_list {
        notes.push_str("WARNING: the game's HD file differs from the insert's host; border hide\n");
    }
    if hd_list {
        // The insert's own list: (submesh, triangle), sorted; runs of consecutive triangles.
        total = ins.host_version.host_triangles() as usize;
        hidden = ins.hidden_host.len();
        for &(s, t) in &ins.hidden_host {
            match ranges.last_mut() {
                Some(r) if r[0] == s && r[1] + r[2] == t => r[2] += 1,
                _ => ranges.push([s, t, 1]),
            }
        }
    }
    for (s, tris) in game.submeshes.iter().enumerate().filter(|_| !hd_list) {
        total += tris.len();
        let mut run: Option<(u32, u32)> = None;
        for (t, tri) in tris.iter().enumerate() {
            let hide = tri.iter().all(|v| {
                let p = game.positions[*v as usize];
                // Within the head's box: the border's cone from the centre alone reaches the
                // chest's front below the chin.
                (0..3).all(|k| p[k] >= lo[k] - margin && p[k] <= hi[k] + margin)
                    && v3::dot(v3::sub(p, centre), forward) > 0.0
                    && inside(&poly, chart(p, centre, forward, up))
            });
            if hide {
                hidden += 1;
                run = Some(match run {
                    Some((first, n)) if first + n == t as u32 => (first, n + 1),
                    Some((first, n)) => {
                        ranges.push([s as u32, first, n]);
                        (t as u32, 1)
                    }
                    None => (t as u32, 1),
                });
            }
        }
        if let Some((first, n)) = run {
            ranges.push([s as u32, first, n]);
        }
    }
    notes.push_str(&format!(
        "hide: {hidden} of {total} host triangles in {} runs\n",
        ranges.len()
    ));
    Exported {
        asset: HeadAsset {
            host: stem.to_string(),
            hide: Hide::Triangles {
                ranges,
                host_triangles: Some(total as u32),
            },
            joints: game.bones.clone(),
            inverse_bind: vec![
                [
                    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0
                ];
                game.bones.len()
            ],
            primitives,
            cut: None,
            textures,
            ignored_targets: Vec::new(),
        },
        sources,
        strip: strip_index,
        head_width: hw,
        notes,
    }
}

/// The file as read back, drawn over the game's mesh minus its hide list (cornea left out: the
/// previewer draws no blending): one row per pose (`poses`: shape names at weight 1), columns
/// front and three-quarter. Holes or doubled skin at the seam show here.
pub fn readback_picture(
    asset: &HeadAsset,
    game: &GameHost,
    host: &Host,
    poses: &[&[&str]],
    cell: u32,
) -> sf_face::plot::Canvas {
    use crate::render::{self, ImageRef, Paint};
    let hidden: BTreeSet<(u32, u32)> = match &asset.hide {
        Hide::Triangles { ranges, .. } => ranges
            .iter()
            .flat_map(|r| (r[1]..r[1] + r[2]).map(move |t| (r[0], t)))
            .collect(),
        Hide::HeadWeight(_) => BTreeSet::new(),
    };
    let body: Vec<[u32; 3]> = game
        .submeshes
        .iter()
        .enumerate()
        .flat_map(|(s, tris)| {
            let hidden = &hidden;
            tris.iter()
                .enumerate()
                .filter(move |(t, _)| !hidden.contains(&(s as u32, *t as u32)))
                .map(|(_, tri)| *tri)
        })
        .collect();
    let l = &host.rig.landmarks;
    let eyes = v3::scale(v3::add(l.eye_left.pos, l.eye_right.pos), 0.5);
    let centre = v3::lerp(l.mouth_centre.pos, eyes, 0.45);
    let az = |d: V3| (-d[0]).atan2(-d[1]).to_degrees();
    let f = host.rig.frame.forward;
    let (_, side) = eye_axes(host);
    let views = [az(f), az(v3::normalize(v3::add(f, v3::scale(side, 0.75))))];
    let rows = poses.len().max(1) as u32;
    let mut canvas = sf_face::plot::Canvas::new(cell * 2, cell * rows, [24, 26, 30, 255]);
    for (row, names) in poses.iter().enumerate() {
        let shapes: Vec<usize> = names.iter().filter_map(|n| shape_index(n)).collect();
        let mut parts = vec![render::Part {
            name: "host".into(),
            positions: game.positions.clone(),
            uvs: vec![[0.0; 2]; game.positions.len()],
            triangles: body.clone(),
            paint: Paint::Flat([0.45, 0.47, 0.55]),
            gloss: 0.0,
            normals: None,
        }];
        for p in asset
            .primitives
            .iter()
            .filter(|p| p.part != PartKind::Cornea)
        {
            let mut positions = p.positions.clone();
            for t in p.targets.iter().filter(|t| shapes.contains(&t.shape)) {
                for d in &t.deltas {
                    if let Some(q) = positions.get_mut(d.vertex as usize) {
                        *q = v3::add(*q, d.position);
                    }
                }
            }
            let paint = match p.base_colour.and_then(|i| asset.textures.get(i)) {
                Some(t) => Paint::Texture(ImageRef {
                    width: t.width,
                    height: t.height,
                    rgba: &t.rgba,
                }),
                None => Paint::Flat([0.6, 0.45, 0.36]),
            };
            parts.push(render::Part {
                name: p.part.label().into(),
                positions,
                uvs: p.uvs.clone(),
                triangles: p.indices.as_chunks::<3>().0.to_vec(),
                paint,
                gloss: if matches!(p.part, PartKind::Eye | PartKind::Mouth) {
                    1.0
                } else {
                    0.0
                },
                normals: None,
            });
        }
        for (col, azimuth) in views.iter().enumerate() {
            let v = render::face_view(centre, 0.62 * host.rig.head_width, *azimuth);
            let pic = render::render_parts(&parts, v, cell, 2, [24, 26, 30, 255]);
            render::blit(
                &mut canvas,
                &pic,
                (col as u32 * cell) as i32,
                (row as u32 * cell) as i32,
            );
        }
    }
    canvas
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn blended_skins_keep_four_bones_summing_to_the_corner_weights() {
        let a = [(1, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)];
        let b = [(2, 0.5), (3, 0.5), (0, 0.0), (0, 0.0)];
        let s = blend_skin(&[(a, 0.5), (b, 0.5)]);
        let total: f32 = s.iter().map(|x| x.1).sum();
        assert!((total - 1.0).abs() < 1e-6);
        assert_eq!(s[0], (1, 0.5));
        assert!(skin_mismatch(normalised(s), normalised(s)) < 1e-6);
    }

    #[test]
    fn split_points_on_the_outer_edge_merge_into_its_corners_without_a_fold() {
        // Two host triangles in a plane; the first is patched and split 5 x 5. Every edge of it
        // is outer (no other patched triangle shares one), the shared one included.
        let positions = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ];
        let uvs = vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
        let smooth = Surface::weld(&positions, &uvs, &[[0, 1, 2], [1, 3, 2]], 1e-5);
        let patched = [true, false];
        let s = smooth.refined_subset(&patched, 5);
        let edge = outer_edge(&s, &smooth, &patched);
        assert_eq!(edge.corners.len(), 3);
        // 4 split points on each of the three edges.
        assert_eq!(edge.merge.len(), 12);
        let at = |v: u32| edge.merge.get(&v).map_or(v, |m| m.0);
        let mut area = 0.0f32;
        for (t, tri) in s.triangles.iter().enumerate() {
            if s.origin[t] != 0 {
                continue;
            }
            let c = tri.map(at);
            if c[0] == c[1] || c[1] == c[2] || c[0] == c[2] {
                continue;
            }
            let p = c.map(|v| s.positions[v as usize]);
            let n = v3::cross(v3::sub(p[1], p[0]), v3::sub(p[2], p[0]));
            assert!(n[2] > 0.0, "triangle {t} folded over: {n:?}");
            area += 0.5 * n[2];
            // No corner of a kept triangle is a split point on the outer edge any more.
            for v in c {
                let q = s.positions[v as usize];
                let on_edge =
                    q[1].abs() < 1e-6 || q[0].abs() < 1e-6 || (q[0] + q[1] - 1.0).abs() < 1e-6;
                assert!(
                    !on_edge || v < 4,
                    "split point {v} at {q:?} left on the outer edge"
                );
            }
        }
        assert!((area - 0.5).abs() < 1e-5, "area {area}");
    }

    #[test]
    fn a_point_inside_a_square_chart_is_inside() {
        let sq = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        assert!(inside(&sq, [0.5, 0.5]));
        assert!(!inside(&sq, [1.5, 0.5]));
    }
}

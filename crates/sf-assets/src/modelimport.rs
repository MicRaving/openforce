// SPDX-License-Identifier: GPL-3.0-or-later
//! A model import: a **glTF 2.0 binary** (`.glb`) mesh in, the game's own `.msb` mesh out
//! (`docs/spec/ASSETS-05-IMPORT.md`).
//!
//! # What this module is for
//!
//! The editor's import manager takes a modder's model and places it in a mod. The mesh a figure
//! or a map object is drawn from is an `.msb` (`crates/sf-render/src/art.rs` reads
//! `skinning/b20/<stem>.msb` for a figure part and `mesh/<stem>.msb` for a rigid piece), and a
//! skinned one is bound to its skeleton by the `.bsi` sidecar; `.msh` is the Krass text mesh of
//! the landscape/effect route and carries no skin (`ASSETS-05-1`). Both writers already exist and
//! are byte-stable over the whole corpus ([`crate::msb`], [`crate::bsi`]); this module is the
//! **conversion** between an authored file and them.
//!
//! # The rules it keeps
//!
//! * **glTF 2.0 binary only.** The container is split by [`crate::gltf::split_container`] and the
//!   JSON read with `serde_json`; a `.gltf` with external files has no base path here and is
//!   refused by name. A required extension we do not implement is refused, never ignored.
//! * **Axes: one swap, no reorder.** glTF is +Y up, right-handed, CCW front faces; the game's
//!   mesh space is Z up and the renderer swaps y and z (`objects.rs`'s *to render*, the same
//!   swap the figures use). Positions and normals are swapped, the corner order is kept, so the
//!   surface is drawn the same way (`ASSETS-05-3`).
//! * **The material block is measured, not invented.** Every field the writer sets is the value
//!   the shipped blocks carry in the majority, with the counts in [`material_block`]'s doc and
//!   `ASSETS-05-4`.
//! * **A local bone index is not a bone id.** The `.msb` stores local indices and the `.bsi`
//!   maps them to the rig's bone ids; the map is built per submesh so the corpus's own rule
//!   (`map_len == 1 + max local index`) holds (`ASSETS-05-5`).
//! * **No panics.** Every count is bounded against the buffer before a read, every accessor is
//!   sliced with a checked range, and nothing indexes without a check (`AGENTS.md`, rule "No panics on input").
//!
//! # What it does not do
//!
//! Textures. A material block names its texture by stem (a `char[64]`); the image bytes in the
//! glTF are not written here. The mod's own `texture/<stem>.{dds,tga}` is what the renderer
//! reads for a mesh's texture (`art.rs`, the install's lookup), and this workspace has no DDS
//! writer yet — so a modded model's material should name a shipped texture until one lands.

use std::collections::BTreeMap;

use serde_json::Value;
use sf_core::error::{Error, ErrorKind, R};

use crate::bsi::{BsiDocument, BsiRecord, MAX_BONES};
use crate::msb::{
    MeshTriangle, MeshVertex, MsbDocument, SubMesh, MATERIAL_BLOCK_SIZE, MATERIAL_BOUNDS_OFFSET,
    MATERIAL_TEXTURE_NAME_OFFSET, MATERIAL_TEXTURE_NAME_SIZE, MATERIAL_TILING_U_OFFSET,
    MAX_VERTICES,
};

/// The most submeshes one import may carry (bounded before any allocation).
pub const MAX_SUBMESHES: usize = 4096;

/// The deepest node chain the transform walk follows (a corrupt file cannot recurse for ever).
pub const MAX_NODE_DEPTH: usize = 64;

/// glTF's triangle primitive mode (`TRIANGLES`).
const MODE_TRIANGLES: u64 = 4;

/// `UNSIGNED_BYTE`.
const COMPTYPE_UBYTE: u64 = 5_121;
/// `UNSIGNED_SHORT`.
const COMPTYPE_USHORT: u64 = 5_123;
/// `UNSIGNED_INT`.
const COMPTYPE_UINT: u64 = 5_125;
/// `FLOAT`.
const COMPTYPE_FLOAT: u64 = 5_126;

/// One mesh vertex of an imported model, already in the game's mesh space (z up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImportVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// The four skin joints, as **ordinals into [`ImportSubMesh::joints`]**; zero for a static
    /// submesh.
    pub joints: [u16; 4],
    /// The four weights, `0..=1`; zero for a static submesh.
    pub weights: [f32; 4],
}

/// One submesh of an imported model.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportSubMesh {
    /// The glTF mesh's name (the node's when the mesh has none).
    pub name: String,
    pub vertices: Vec<ImportVertex>,
    /// Triangle corners, three per triangle, each below `vertices.len()`.
    pub indices: Vec<u32>,
    /// The material's texture stem, when it names one.
    pub texture: Option<String>,
    /// The joint names of the skin this submesh is bound to, in skin order (empty: static).
    pub joints: Vec<String>,
}

impl ImportSubMesh {
    /// Whether this submesh carries skin data.
    pub fn is_skinned(&self) -> bool {
        !self.joints.is_empty()
    }

    /// Its triangle count.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

/// A whole imported model: its submeshes and the notes worth showing the modder.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportModel {
    pub submeshes: Vec<ImportSubMesh>,
    /// Non-fatal observations (an image it could not name, an absent UV set, ...).
    pub warnings: Vec<String>,
}

impl ImportModel {
    /// Whether any submesh carries skin data.
    pub fn is_skinned(&self) -> bool {
        self.submeshes.iter().any(ImportSubMesh::is_skinned)
    }

    /// Vertices over every submesh.
    pub fn vertex_count(&self) -> usize {
        self.submeshes.iter().map(|s| s.vertices.len()).sum()
    }

    /// Triangles over every submesh.
    pub fn triangle_count(&self) -> usize {
        self.submeshes
            .iter()
            .map(ImportSubMesh::triangle_count)
            .sum()
    }

    /// Every joint name the model names, in first-use order.
    pub fn joint_names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for sm in &self.submeshes {
            for name in &sm.joints {
                if !out.iter().any(|n| n == name) {
                    out.push(name.clone());
                }
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Reading the glTF
// ---------------------------------------------------------------------------

/// Read a `.glb` model into [`ImportModel`], in the game's mesh space.
pub fn read_model(bytes: &[u8]) -> R<ImportModel> {
    let (json, bin) = crate::gltf::split_container(bytes)
        .map_err(|e| e.context("model import: glb container"))?;
    let root: Value = serde_json::from_slice(&json).map_err(|e| {
        Error::new(ErrorKind::Parse)
            .context("model import: glb JSON chunk")
            .context(e.to_string())
    })?;
    let asset = root
        .get("asset")
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("model import: glb has no asset"))?;
    let version = asset.get("version").and_then(Value::as_str).unwrap_or("");
    if !version.starts_with("2.") {
        return Err(Error::new(ErrorKind::Unsupported)
            .context(format!("model import: glTF version '{version}' is not 2.x")));
    }
    if let Some(required) = root.get("extensionsRequired").and_then(Value::as_array) {
        let names: Vec<&str> = required.iter().filter_map(Value::as_str).collect();
        if !names.is_empty() {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "model import: the file requires the extension(s) {}, which this build does not \
                 read; export without them",
                names.join(", ")
            )));
        }
    }
    let empty: Vec<Value> = Vec::new();
    // Our own HD container (`crates/sf-meshhd`) is glTF 2.0 but holds the game's mesh space, not
    // glTF's y-up frame (`gltf.rs`: the conversion keeps the source coordinates). A file that
    // carries its schema is read as it is; anything else is swapped.
    let in_game_axes = asset
        .get("extras")
        .and_then(|e| e.get("sf_schema"))
        .and_then(Value::as_str)
        == Some(crate::gltf::HD_SCHEMA);
    let accessors = array(&root, "accessors").unwrap_or(&empty);
    let views = array(&root, "bufferViews").unwrap_or(&empty);
    let nodes = array(&root, "nodes").unwrap_or(&empty);
    let meshes =
        array(&root, "meshes").map_err(|e| e.context("model import: the file has no meshes"))?;

    // The node chains that place each mesh: (mesh index, world transform, skin index).
    let placed = placed_meshes(&root, nodes)?;
    if placed.is_empty() {
        return Err(Error::new(ErrorKind::Schema).context("model import: no node places a mesh"));
    }

    let mut warnings: Vec<String> = Vec::new();
    let mut submeshes: Vec<ImportSubMesh> = Vec::new();
    for (mesh_index, world, skin) in placed {
        let mesh = meshes.get(mesh_index).ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!(
                "model import: a node names mesh {mesh_index}, which the file does not hold"
            ))
        })?;
        let name = mesh
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("mesh")
            .to_string();
        let joints = match skin {
            Some(skin) => skin_joint_names(&root, skin, nodes)?,
            None => Vec::new(),
        };
        let prims = mesh
            .get("primitives")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema)
                    .context(format!("model import: mesh '{name}' has no primitives"))
            })?;
        for (at, prim) in prims.iter().enumerate() {
            if submeshes.len() >= MAX_SUBMESHES {
                return Err(Error::new(ErrorKind::Limit)
                    .context(format!("model import: more than {MAX_SUBMESHES} submeshes")));
            }
            let mode = prim
                .get("mode")
                .and_then(Value::as_u64)
                .unwrap_or(MODE_TRIANGLES);
            if mode != MODE_TRIANGLES {
                return Err(Error::new(ErrorKind::Unsupported).context(format!(
                    "model import: mesh '{name}' primitive {at} has mode {mode}; only triangles \
                     ({MODE_TRIANGLES}) are read"
                )));
            }
            let mut sm = read_primitive(
                &root,
                &bin,
                views,
                accessors,
                prim,
                &name,
                at,
                &joints,
                &mut warnings,
            )?;
            // The node's placement, then the game's frame (glTF y-up right-handed -> z-up).
            let placed_by_node = world != Mat4::IDENTITY;
            for v in &mut sm.vertices {
                if placed_by_node {
                    v.position = world.point(v.position);
                    v.normal = world.direction(v.normal);
                }
                if !in_game_axes {
                    v.position = to_game(v.position);
                    v.normal = to_game(v.normal);
                }
            }
            submeshes.push(sm);
        }
    }
    if submeshes.is_empty() {
        return Err(
            Error::new(ErrorKind::Schema).context("model import: the meshes hold no primitives")
        );
    }
    Ok(ImportModel {
        submeshes,
        warnings,
    })
}

/// The bone names of a shipped `.bor` skeleton, in file order (the bone ids).
pub fn skeleton_bone_names(bor_bytes: &[u8]) -> R<Vec<String>> {
    let doc = crate::bor::BorDocument::parse(bor_bytes)
        .map_err(|e| e.context("model import: the skeleton"))?;
    let names = doc.bone_names();
    if names.is_empty() {
        return Err(
            Error::new(ErrorKind::Schema).context("model import: the skeleton names no bones")
        );
    }
    if names.len() > MAX_BONES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "model import: the skeleton has {} bones, over the {MAX_BONES} the engine allows for \
             animated mesh computation",
            names.len()
        )));
    }
    Ok(names)
}

fn array<'a>(root: &'a Value, key: &str) -> R<&'a Vec<Value>> {
    root.get(key).and_then(Value::as_array).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("model import: no {key} array"))
    })
}

#[allow(clippy::too_many_arguments)]
fn read_primitive(
    root: &Value,
    bin: &[u8],
    views: &[Value],
    accessors: &[Value],
    prim: &Value,
    mesh_name: &str,
    at: usize,
    joints: &[String],
    warnings: &mut Vec<String>,
) -> R<ImportSubMesh> {
    let where_ = format!("model import: mesh '{mesh_name}' primitive {at}");
    let attrs = prim
        .get("attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context(format!("{where_}: no attributes")))?;
    let attr = |name: &str| -> Option<usize> {
        attrs.get(name).and_then(Value::as_u64).map(|i| i as usize)
    };
    let position_index = attr("POSITION").ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("{where_}: no POSITION attribute"))
    })?;
    let positions: Vec<[f32; 3]> = read_f32x(bin, views, accessors, position_index, 3)
        .map_err(|e| e.context(format!("{where_}: POSITION")))?;
    let count = positions.len();
    if count == 0 {
        return Err(Error::new(ErrorKind::Schema).context(format!("{where_}: POSITION is empty")));
    }
    if count > MAX_VERTICES as usize {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "{where_}: {count} vertices, over the game's 16-bit index cap {MAX_VERTICES}"
        )));
    }
    let normals: Vec<[f32; 3]> = match attr("NORMAL") {
        Some(i) => read_f32x(bin, views, accessors, i, 3)
            .map_err(|e| e.context(format!("{where_}: NORMAL")))?,
        None => {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "{where_}: no NORMAL attribute; export the mesh with normals"
            )))
        }
    };
    if normals.len() != count {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{where_}: NORMAL has {} entries, POSITION {count}",
            normals.len()
        )));
    }
    let uvs: Vec<[f32; 2]> = match attr("TEXCOORD_0") {
        Some(i) => read_f32x(bin, views, accessors, i, 2)
            .map_err(|e| e.context(format!("{where_}: TEXCOORD_0")))?,
        None => {
            warnings.push(format!("{where_}: no TEXCOORD_0, the vertices have uv 0,0"));
            vec![[0.0, 0.0]; count]
        }
    };
    if uvs.len() != count {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{where_}: TEXCOORD_0 has {} entries, POSITION {count}",
            uvs.len()
        )));
    }

    let indices: Vec<u32> = match prim.get("indices").and_then(Value::as_u64) {
        Some(i) => read_indices(bin, views, accessors, i as usize)
            .map_err(|e| e.context(format!("{where_}: indices")))?,
        None => (0..count as u32).collect(),
    };
    if !indices.len().is_multiple_of(3) {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{where_}: {} indices are not a whole number of triangles",
            indices.len()
        )));
    }
    if let Some(bad) = indices.iter().find(|&&i| i as usize >= count) {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{where_}: index {bad} is past the {count} vertices"
        )));
    }

    let skinned = attr("JOINTS_0").is_some() || attr("WEIGHTS_0").is_some();
    if skinned && joints.is_empty() {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{where_}: the primitive carries skin data but its node names no skin"
        )));
    }
    let skin: Vec<([u16; 4], [f32; 4])> = if skinned {
        let j = read_joints(bin, views, accessors, attr("JOINTS_0"), count, &where_)?;
        let w = read_weights(bin, views, accessors, attr("WEIGHTS_0"), count, &where_)?;
        j.into_iter().zip(w).collect()
    } else {
        Vec::new()
    };
    if skinned {
        for (i, (j, w)) in skin.iter().enumerate() {
            for (slot, &ordinal) in j.iter().enumerate() {
                let weighted = w.get(slot).copied().unwrap_or(0.0) > 0.0;
                if weighted && usize::from(ordinal) >= joints.len() {
                    return Err(Error::new(ErrorKind::Schema).context(format!(
                        "{where_}: vertex {i} weights joint {ordinal}, past the skin's {} joints",
                        joints.len()
                    )));
                }
            }
        }
    }

    let mut vertices: Vec<ImportVertex> = Vec::with_capacity(count);
    for i in 0..count {
        let (j, w) = skin.get(i).copied().unwrap_or(([0; 4], [0.0; 4]));
        if let (Some(p), Some(n), Some(uv)) = (positions.get(i), normals.get(i), uvs.get(i)) {
            if !p.iter().all(|v| v.is_finite()) || !n.iter().all(|v| v.is_finite()) {
                return Err(Error::new(ErrorKind::Schema)
                    .context(format!("{where_}: vertex {i} has a non-finite coordinate")));
            }
            vertices.push(ImportVertex {
                position: *p,
                normal: normalize(*n),
                uv: *uv,
                joints: j,
                weights: w,
            });
        }
    }

    let texture = material_texture(root, prim, warnings);
    Ok(ImportSubMesh {
        name: mesh_name.to_string(),
        vertices,
        indices,
        texture,
        joints: if skinned { joints.to_vec() } else { Vec::new() },
    })
}

/// The texture stem a primitive's material names, if any.
fn material_texture(root: &Value, prim: &Value, warnings: &mut Vec<String>) -> Option<String> {
    let materials = root.get("materials").and_then(Value::as_array)?;
    let material = prim.get("material").and_then(Value::as_u64)? as usize;
    let material = materials.get(material)?;
    let direct = material
        .get("pbrMetallicRoughness")
        .and_then(|p| p.get("baseColorTexture"))
        .and_then(|t| t.get("index"))
        .and_then(Value::as_u64)
        .and_then(|i| {
            root.get("textures")
                .and_then(Value::as_array)?
                .get(i as usize)
        })
        .and_then(|t| t.get("source"))
        .and_then(Value::as_u64)
        .and_then(|i| {
            root.get("images")
                .and_then(Value::as_array)?
                .get(i as usize)
        })
        .and_then(|image| {
            image
                .get("name")
                .and_then(Value::as_str)
                .or_else(|| image.get("uri").and_then(Value::as_str))
        });
    let name = direct
        .or_else(|| material.get("name").and_then(Value::as_str))
        .map(texture_stem);
    if name.is_none() {
        warnings.push(
            "a material names no texture: the imported submesh draws with the default".to_string(),
        );
    }
    name
}

/// A texture name reduced to the stem the material block stores (no folder, no extension).
pub fn texture_stem(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    let mut out: String = stem
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    out.truncate(MATERIAL_TEXTURE_NAME_SIZE - 1);
    out.trim_matches('_').to_string()
}

/// The joint names of skin `index`, in skin order.
fn skin_joint_names(root: &Value, index: usize, nodes: &[Value]) -> R<Vec<String>> {
    let skins = root.get("skins").and_then(Value::as_array).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!(
            "model import: a node names skin {index}, but the file has no skins"
        ))
    })?;
    let skin = skins.get(index).ok_or_else(|| {
        Error::new(ErrorKind::Schema)
            .context(format!("model import: skin {index} is not in the file"))
    })?;
    let joints = skin
        .get("joints")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context(format!("model import: skin {index} names no joints"))
        })?;
    if joints.len() > MAX_BONES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "model import: skin {index} has {} joints, over the {MAX_BONES} the engine allows for \
             animated mesh computation",
            joints.len()
        )));
    }
    let mut out: Vec<String> = Vec::with_capacity(joints.len());
    for (at, joint) in joints.iter().enumerate() {
        let name = joint
            .as_u64()
            .and_then(|i| nodes.get(i as usize))
            .and_then(|n| n.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("joint_{at}"));
        out.push(name);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// The node tree
// ---------------------------------------------------------------------------

/// A world transform: row-major 4x4 with the translation in the fourth column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4([f32; 16]);

impl Mat4 {
    /// The identity.
    pub const IDENTITY: Mat4 = Mat4([
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ]);

    /// A point through the transform (translation applied).
    pub fn point(&self, p: [f32; 3]) -> [f32; 3] {
        let m = &self.0;
        let at = |r: usize| -> f32 {
            let (a, b, c, d) = (
                m.get(r * 4).copied().unwrap_or(0.0),
                m.get(r * 4 + 1).copied().unwrap_or(0.0),
                m.get(r * 4 + 2).copied().unwrap_or(0.0),
                m.get(r * 4 + 3).copied().unwrap_or(0.0),
            );
            a * p[0] + b * p[1] + c * p[2] + d
        };
        [at(0), at(1), at(2)]
    }

    /// A direction through the transform's rotation, normalised (the translation is ignored and
    /// a non-uniform scale is undone, so a squashed model's normals stay square to its surface).
    pub fn direction(&self, n: [f32; 3]) -> [f32; 3] {
        let m = &self.0;
        let axis = |r: usize| -> f32 {
            let v = [
                m.get(r * 4).copied().unwrap_or(0.0),
                m.get(r * 4 + 1).copied().unwrap_or(0.0),
                m.get(r * 4 + 2).copied().unwrap_or(0.0),
            ];
            let len2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
            let scale = if len2 > 1e-20 { 1.0 / len2 } else { 0.0 };
            (v[0] * n[0] + v[1] * n[1] + v[2] * n[2]) * scale
        };
        normalize([axis(0), axis(1), axis(2)])
    }

    /// `self * other` (other applied first).
    pub fn mul(&self, other: &Mat4) -> Mat4 {
        let mut out = [0.0f32; 16];
        for r in 0..4 {
            for c in 0..4 {
                let mut sum = 0.0;
                for k in 0..4 {
                    sum += self.0.get(r * 4 + k).copied().unwrap_or(0.0)
                        * other.0.get(k * 4 + c).copied().unwrap_or(0.0);
                }
                if let Some(slot) = out.get_mut(r * 4 + c) {
                    *slot = sum;
                }
            }
        }
        Mat4(out)
    }

    /// A node's own transform: its `matrix`, else translation × rotation × scale.
    fn of_node(node: &Value) -> R<Mat4> {
        if let Some(m) = node.get("matrix").and_then(Value::as_array) {
            if m.len() != 16 {
                return Err(Error::new(ErrorKind::Schema)
                    .context("model import: a node matrix is not 16 numbers"));
            }
            let mut out = [0.0f32; 16];
            for (slot, v) in out.iter_mut().zip(m.iter()) {
                *slot = number(v).ok_or_else(|| {
                    Error::new(ErrorKind::Schema)
                        .context("model import: a node matrix holds a non-number")
                })?;
            }
            // glTF stores the matrix column-major; this type is row-major.
            let mut rows = [0.0f32; 16];
            for r in 0..4 {
                for c in 0..4 {
                    if let Some(slot) = rows.get_mut(r * 4 + c) {
                        *slot = out.get(c * 4 + r).copied().unwrap_or(0.0);
                    }
                }
            }
            return Ok(Mat4(rows));
        }
        let t = Vec3::read(node.get("translation"))?;
        let r = Quat::read(node.get("rotation"))?;
        let s = Vec3::read(node.get("scale"))?.or_one();
        Ok(r.matrix().with_scale_and_translation(s, t))
    }
}

fn number(v: &Value) -> Option<f32> {
    v.as_f64().map(|f| f as f32).filter(|f| f.is_finite())
}

/// Three components with a default of zero.
#[derive(Clone, Copy, Debug)]
struct Vec3([f32; 3]);

impl Vec3 {
    fn read(v: Option<&Value>) -> R<Vec3> {
        let Some(v) = v else {
            return Ok(Vec3([0.0; 3]));
        };
        let a = v.as_array().ok_or_else(|| {
            Error::new(ErrorKind::Schema).context("model import: a node vector is not an array")
        })?;
        let mut out = [0.0f32; 3];
        for (slot, x) in out.iter_mut().zip(a.iter()) {
            *slot = number(x).ok_or_else(|| {
                Error::new(ErrorKind::Schema)
                    .context("model import: a node vector holds a non-number")
            })?;
        }
        Ok(Vec3(out))
    }

    fn or_one(self) -> Vec3 {
        Vec3({
            let [x, y, z] = self.0;
            [
                if x == 0.0 { 1.0 } else { x },
                if y == 0.0 { 1.0 } else { y },
                if z == 0.0 { 1.0 } else { z },
            ]
        })
    }
}

/// A rotation quaternion `(x, y, z, w)` with a default of the identity.
#[derive(Clone, Copy, Debug)]
struct Quat([f32; 4]);

impl Quat {
    fn read(v: Option<&Value>) -> R<Quat> {
        let Some(v) = v else {
            return Ok(Quat([0.0, 0.0, 0.0, 1.0]));
        };
        let a = v.as_array().ok_or_else(|| {
            Error::new(ErrorKind::Schema).context("model import: a node rotation is not an array")
        })?;
        let mut out = [0.0f32, 0.0, 0.0, 1.0];
        for (slot, x) in out.iter_mut().zip(a.iter()) {
            *slot = number(x).ok_or_else(|| {
                Error::new(ErrorKind::Schema)
                    .context("model import: a node rotation holds a non-number")
            })?;
        }
        Ok(Quat(out))
    }

    /// The rotation as a row-major 4x4.
    fn matrix(self) -> Mat4 {
        let [x, y, z, w] = self.0;
        let (x2, y2, z2) = (x + x, y + y, z + z);
        let (xx, xy, xz) = (x * x2, x * y2, x * z2);
        let (yy, yz, zz) = (y * y2, y * z2, z * z2);
        let (wx, wy, wz) = (w * x2, w * y2, w * z2);
        Mat4([
            1.0 - (yy + zz),
            xy - wz,
            xz + wy,
            0.0, //
            xy + wz,
            1.0 - (xx + zz),
            yz - wx,
            0.0, //
            xz - wy,
            yz + wx,
            1.0 - (xx + yy),
            0.0, //
            0.0,
            0.0,
            0.0,
            1.0,
        ])
    }
}

impl Mat4 {
    /// This rotation with a scale per axis and a translation.
    fn with_scale_and_translation(&self, s: Vec3, t: Vec3) -> Mat4 {
        let mut m = self.0;
        for r in 0..4 {
            for c in 0..3 {
                let v =
                    m.get(r * 4 + c).copied().unwrap_or(0.0) * s.0.get(c).copied().unwrap_or(1.0);
                if let Some(slot) = m.get_mut(r * 4 + c) {
                    *slot = v;
                }
            }
        }
        for (c, v) in t.0.iter().enumerate() {
            if let Some(slot) = m.get_mut(c * 4 + 3) {
                *slot = *v;
            }
        }
        Mat4(m)
    }
}

/// Every `(mesh, world transform, skin)` a node tree places, in scene order.
fn placed_meshes(root: &Value, nodes: &[Value]) -> R<Vec<(usize, Mat4, Option<usize>)>> {
    let mut roots: Vec<usize> = Vec::new();
    if let Some(scenes) = root.get("scenes").and_then(Value::as_array) {
        for scene in scenes {
            for node in scene
                .get("nodes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(i) = node.as_u64().map(|i| i as usize) {
                    roots.push(i);
                }
            }
        }
    }
    if roots.is_empty() {
        // No scene lists a node: every node nobody parents is a root.
        let mut parented = vec![false; nodes.len()];
        for node in nodes {
            for child in node
                .get("children")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(c) = child.as_u64().map(|c| c as usize) {
                    if let Some(slot) = parented.get_mut(c) {
                        *slot = true;
                    }
                }
            }
        }
        roots.extend(
            parented
                .iter()
                .enumerate()
                .filter(|(_, p)| !**p)
                .map(|(i, _)| i),
        );
    }
    let mut out: Vec<(usize, Mat4, Option<usize>)> = Vec::new();
    for root_index in roots {
        walk_node(nodes, root_index, Mat4::IDENTITY, 0, &mut out)?;
    }
    Ok(out)
}

fn walk_node(
    nodes: &[Value],
    index: usize,
    parent: Mat4,
    depth: usize,
    out: &mut Vec<(usize, Mat4, Option<usize>)>,
) -> R<()> {
    if depth > MAX_NODE_DEPTH {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "model import: a node chain is deeper than {MAX_NODE_DEPTH}"
        )));
    }
    let node = nodes.get(index).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!(
            "model import: a scene names node {index}, which is not in the file"
        ))
    })?;
    let world = parent.mul(&Mat4::of_node(node)?);
    if let Some(mesh) = node.get("mesh").and_then(Value::as_u64) {
        let skin = node.get("skin").and_then(Value::as_u64).map(|s| s as usize);
        out.push((mesh as usize, world, skin));
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            let c = child.as_u64().ok_or_else(|| {
                Error::new(ErrorKind::Schema)
                    .context("model import: a node's children hold a non-number")
            })? as usize;
            walk_node(nodes, c, world, depth + 1, out)?;
        }
    }
    Ok(())
}

/// glTF's frame (y up, right-handed) to the game's (z up), the renderer's own swap.
fn to_game(v: [f32; 3]) -> [f32; 3] {
    [v[0], v[2], v[1]]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if !len2.is_finite() || len2 <= 1e-20 {
        return [0.0, 0.0, 1.0];
    }
    // A normal already at unit length is kept as the file wrote it: renormalising would move its
    // last bits and make a round trip through the format inexact.
    if (len2 - 1.0).abs() <= 1e-6 {
        return v;
    }
    let inv = 1.0 / len2.sqrt();
    [v[0] * inv, v[1] * inv, v[2] * inv]
}

// ---------------------------------------------------------------------------
// Accessors
// ---------------------------------------------------------------------------

/// One accessor's slice of the binary chunk.
struct Accessor<'a> {
    bytes: &'a [u8],
    base: usize,
    count: usize,
    /// Components per element, from its `type`.
    components: usize,
    /// Bytes per element (`components × component size`, or the bufferView's `byteStride`).
    stride: usize,
    comp_type: u64,
    normalized: bool,
    what: String,
}

impl<'a> Accessor<'a> {
    fn of(bin: &'a [u8], views: &[Value], accessors: &[Value], index: usize) -> R<Accessor<'a>> {
        let acc = accessors.get(index).ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context(format!("model import: accessor {index} is not in the file"))
        })?;
        let view_index = acc
            .get("bufferView")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema).context(format!(
                    "model import: accessor {index} has no bufferView (a sparse accessor is not read)"
                ))
            })? as usize;
        let view = views.get(view_index).ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!(
                "model import: accessor {index} names bufferView {view_index}, which is not in the file"
            ))
        })?;
        let components: usize = match acc.get("type").and_then(Value::as_str).unwrap_or("") {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            other => {
                return Err(Error::new(ErrorKind::Unsupported)
                    .context(format!("model import: accessor {index} has type '{other}'")))
            }
        };
        let comp_type = acc
            .get("componentType")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema).context(format!(
                    "model import: accessor {index} has no componentType"
                ))
            })?;
        let size = component_size(comp_type).ok_or_else(|| {
            Error::new(ErrorKind::Unsupported).context(format!(
                "model import: accessor {index} componentType {comp_type} is not read"
            ))
        })?;
        let count = acc.get("count").and_then(Value::as_u64).ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context(format!("model import: accessor {index} has no count"))
        })? as usize;
        let element = components.checked_mul(size).ok_or_else(|| {
            Error::new(ErrorKind::Limit)
                .context("model import: an accessor's element size overflows")
        })?;
        let view_offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let acc_offset = acc.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let base = view_offset.checked_add(acc_offset).ok_or_else(|| {
            Error::new(ErrorKind::Limit).context("model import: an accessor offset overflows")
        })?;
        let stride = view
            .get("byteStride")
            .and_then(Value::as_u64)
            .map(|s| s as usize)
            .filter(|s| *s >= element && *s > 0)
            .unwrap_or(element);
        // The span every element must be inside the binary chunk.
        let span = count
            .checked_mul(stride)
            .and_then(|s| base.checked_add(s))
            .ok_or_else(|| {
                Error::new(ErrorKind::Limit).context("model import: an accessor's span overflows")
            })?;
        if count > 0 && span > bin.len() {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "model import: accessor {index} reads {base}..{span} of a {}-byte binary chunk",
                bin.len()
            )));
        }
        Ok(Accessor {
            bytes: bin,
            base,
            count,
            components,
            stride,
            comp_type,
            normalized: acc
                .get("normalized")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            what: format!("accessor {index}"),
        })
    }

    /// The `at`-th element's bytes.
    fn element(&self, at: usize) -> R<&'a [u8]> {
        let start = self
            .base
            .checked_add(at.checked_mul(self.stride).ok_or_else(|| {
                Error::new(ErrorKind::Limit).context("model import: an element offset overflows")
            })?)
            .ok_or_else(|| {
                Error::new(ErrorKind::Limit).context("model import: an element offset overflows")
            })?;
        let end = start
            .checked_add(self.components * component_size(self.comp_type).unwrap_or(4))
            .ok_or_else(|| {
                Error::new(ErrorKind::Limit).context("model import: an element end overflows")
            })?;
        self.bytes.get(start..end).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context(format!(
                "model import: {} element {at} is past the binary chunk",
                self.what
            ))
        })
    }

    /// One element's components as `f32`.
    fn floats(&self, at: usize) -> R<Vec<f32>> {
        let bytes = self.element(at)?;
        let size = component_size(self.comp_type).unwrap_or(0);
        let mut out: Vec<f32> = Vec::with_capacity(self.components);
        for c in 0..self.components {
            let start = c * size;
            let slice = bytes.get(start..start + size).unwrap_or_default();
            out.push(match self.comp_type {
                COMPTYPE_FLOAT => le_f32(slice),
                COMPTYPE_UBYTE => {
                    let v = slice.first().copied().unwrap_or(0) as f32;
                    if self.normalized {
                        v / 255.0
                    } else {
                        v
                    }
                }
                COMPTYPE_USHORT => {
                    let v = le_u16(slice) as f32;
                    if self.normalized {
                        v / 65_535.0
                    } else {
                        v
                    }
                }
                _ => 0.0,
            });
        }
        Ok(out)
    }

    /// One element's components as whole numbers.
    fn uints(&self, at: usize) -> R<Vec<u32>> {
        let bytes = self.element(at)?;
        let size = component_size(self.comp_type).unwrap_or(0);
        let mut out: Vec<u32> = Vec::with_capacity(self.components);
        for c in 0..self.components {
            let start = c * size;
            let slice = bytes.get(start..start + size).unwrap_or_default();
            out.push(match self.comp_type {
                COMPTYPE_UBYTE => u32::from(slice.first().copied().unwrap_or(0)),
                COMPTYPE_USHORT => u32::from(le_u16(slice)),
                COMPTYPE_UINT => le_u32(slice),
                _ => 0,
            });
        }
        Ok(out)
    }
}

fn component_size(comp_type: u64) -> Option<usize> {
    match comp_type {
        COMPTYPE_UBYTE => Some(1),
        COMPTYPE_USHORT => Some(2),
        COMPTYPE_UINT => Some(4),
        COMPTYPE_FLOAT => Some(4),
        _ => None,
    }
}

fn read_f32x<const C: usize>(
    bin: &[u8],
    views: &[Value],
    accessors: &[Value],
    index: usize,
    components: usize,
) -> R<Vec<[f32; C]>> {
    let acc = Accessor::of(bin, views, accessors, index)?;
    if acc.components != components {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "model import: accessor {index} has {} components, expected {components}",
            acc.components
        )));
    }
    if acc.comp_type != COMPTYPE_FLOAT {
        return Err(Error::new(ErrorKind::Unsupported).context(format!(
            "model import: accessor {index} is not FLOAT; quantised geometry is not read"
        )));
    }
    let mut out: Vec<[f32; C]> = Vec::with_capacity(acc.count);
    for at in 0..acc.count {
        let values = acc.floats(at)?;
        let mut row = [0.0f32; C];
        for (slot, v) in row.iter_mut().zip(values.iter()) {
            *slot = *v;
        }
        out.push(row);
    }
    Ok(out)
}

fn read_indices(bin: &[u8], views: &[Value], accessors: &[Value], index: usize) -> R<Vec<u32>> {
    let acc = Accessor::of(bin, views, accessors, index)?;
    if acc.components != 1 {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "model import: indices accessor {index} is not SCALAR"
        )));
    }
    if !matches!(
        acc.comp_type,
        COMPTYPE_UBYTE | COMPTYPE_USHORT | COMPTYPE_UINT
    ) {
        return Err(Error::new(ErrorKind::Unsupported).context(format!(
            "model import: indices accessor {index} is not an unsigned integer"
        )));
    }
    (0..acc.count)
        .map(|at| {
            acc.uints(at)?
                .first()
                .copied()
                .ok_or_else(|| Error::new(ErrorKind::Schema).context("model import: empty index"))
        })
        .collect()
}

fn read_joints(
    bin: &[u8],
    views: &[Value],
    accessors: &[Value],
    index: Option<usize>,
    count: usize,
    what: &str,
) -> R<Vec<[u16; 4]>> {
    let index = index.ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("{what}: skin data without JOINTS_0"))
    })?;
    let acc = Accessor::of(bin, views, accessors, index)?;
    if acc.components != 4 {
        return Err(Error::new(ErrorKind::Schema).context(format!("{what}: JOINTS_0 is not VEC4")));
    }
    if !matches!(acc.comp_type, COMPTYPE_UBYTE | COMPTYPE_USHORT) {
        return Err(Error::new(ErrorKind::Unsupported)
            .context(format!("{what}: JOINTS_0 is not an unsigned integer")));
    }
    if acc.count != count {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{what}: JOINTS_0 has {} entries, POSITION {count}",
            acc.count
        )));
    }
    let mut out: Vec<[u16; 4]> = Vec::with_capacity(count);
    for at in 0..count {
        let v = acc.uints(at)?;
        let mut row = [0u16; 4];
        for (slot, x) in row.iter_mut().zip(v.iter()) {
            *slot = u16::try_from(*x).unwrap_or(0);
        }
        out.push(row);
    }
    Ok(out)
}

fn read_weights(
    bin: &[u8],
    views: &[Value],
    accessors: &[Value],
    index: Option<usize>,
    count: usize,
    what: &str,
) -> R<Vec<[f32; 4]>> {
    let index = index.ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("{what}: skin data without WEIGHTS_0"))
    })?;
    let acc = Accessor::of(bin, views, accessors, index)?;
    if acc.components != 4 {
        return Err(Error::new(ErrorKind::Schema).context(format!("{what}: WEIGHTS_0 is not VEC4")));
    }
    if !matches!(
        acc.comp_type,
        COMPTYPE_FLOAT | COMPTYPE_UBYTE | COMPTYPE_USHORT
    ) {
        return Err(Error::new(ErrorKind::Unsupported).context(format!(
            "{what}: WEIGHTS_0 is not float or a normalised integer"
        )));
    }
    if acc.count != count {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{what}: WEIGHTS_0 has {} entries, POSITION {count}",
            acc.count
        )));
    }
    let mut out: Vec<[f32; 4]> = Vec::with_capacity(count);
    for at in 0..count {
        let v = acc.floats(at)?;
        let mut row = [0.0f32; 4];
        for (slot, x) in row.iter_mut().zip(v.iter()) {
            if !x.is_finite() || *x < 0.0 {
                return Err(Error::new(ErrorKind::Schema).context(format!(
                    "{what}: WEIGHTS_0 entry {at} holds {x}, which is not a weight"
                )));
            }
            *slot = *x;
        }
        out.push(row);
    }
    Ok(out)
}

fn le_u16(b: &[u8]) -> u16 {
    u16::from_le_bytes([
        b.first().copied().unwrap_or(0),
        b.get(1).copied().unwrap_or(0),
    ])
}

fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes([
        b.first().copied().unwrap_or(0),
        b.get(1).copied().unwrap_or(0),
        b.get(2).copied().unwrap_or(0),
        b.get(3).copied().unwrap_or(0),
    ])
}

fn le_f32(b: &[u8]) -> f32 {
    f32::from_le_bytes([
        b.first().copied().unwrap_or(0),
        b.get(1).copied().unwrap_or(0),
        b.get(2).copied().unwrap_or(0),
        b.get(3).copied().unwrap_or(0),
    ])
}

// ---------------------------------------------------------------------------
// Writing the game's mesh
// ---------------------------------------------------------------------------

/// The measured defaults of a new material block (`ASSETS-05-4`).
///
/// Every one is the value the shipped blocks carry in the majority, over 5,861 files and
/// 11,179 blocks: the tag `00 02` and the constant `ff ff ff ff` at `+0x02` are 11,179/11,179;
/// the diffuse `UserData` byte `0` is 6,460/8,077 (`mesh`) and 2,650/3,102 (`skinning`); the
/// render mode `0` 2,959/3,102; the opacity `255` 3,015/3,102; the flags `7` (depth write, depth
/// test, one-sided) 1,778/3,102 (next `3`, 1,324); the depth bias `0` 11,049/11,179; `TilingU`
/// `1.0` 3,102/3,102; the diffuse colour `95 95 95 00` 4,701/11,179 (`255 255 255` next, 4,421);
/// the self-illumination `0` 10,944/11,179. The uninitialised build-machine text the shipped
/// blocks carry at `+0x08..0x0E` and `+0xCA..0xCE` is **not** a field (`FORMATS.md` §8), so a new
/// block leaves it zero.
pub const BLOCK_HEAD: [u8; 6] = [0x00, 0x02, 0xff, 0xff, 0xff, 0xff];
/// `+0x06`, the diffuse map's `UserData` byte.
pub const BLOCK_USER_DATA: usize = 0x06;
/// `+0x0A`, the render-mode byte (`TrancparencyType`): 0, opaque.
pub const BLOCK_RENDER_MODE: usize = 0x0A;
/// `+0x0B`, opacity × 255.
pub const BLOCK_OPACITY: usize = 0x0B;
/// `+0x0C`, the flags byte: bit 0 depth write, bit 1 depth test, bit 2 one-sided.
pub const BLOCK_FLAGS: usize = 0x0C;
/// `+0x0D`, the depth bias.
pub const BLOCK_DEPTH_BIAS: usize = 0x0D;
/// `+0xA2`, the diffuse colour `B, G, R, 0`.
pub const BLOCK_DIFFUSE: usize = 0xA2;
/// The flags a new block carries: depth write + depth test + one-sided.
pub const BLOCK_FLAGS_VALUE: u8 = 0b0111;
/// The diffuse colour a new block carries (the majority of the corpus).
pub const BLOCK_DIFFUSE_VALUE: [u8; 3] = [0x95, 0x95, 0x95];

/// A new 206-byte material block naming `texture` and carrying its own vertex box.
pub fn material_block(texture: Option<&str>, bounds: ([f32; 3], [f32; 3])) -> R<Vec<u8>> {
    let mut block = vec![0u8; MATERIAL_BLOCK_SIZE];
    put(&mut block, 0, &BLOCK_HEAD)?;
    put(&mut block, BLOCK_USER_DATA, &[0])?;
    put(&mut block, BLOCK_RENDER_MODE, &[0])?;
    put(&mut block, BLOCK_OPACITY, &[255])?;
    put(&mut block, BLOCK_FLAGS, &[BLOCK_FLAGS_VALUE])?;
    put(&mut block, BLOCK_DEPTH_BIAS, &[0])?;
    put(&mut block, MATERIAL_TILING_U_OFFSET, &1.0f32.to_le_bytes())?;
    put(&mut block, BLOCK_DIFFUSE, &BLOCK_DIFFUSE_VALUE)?;
    put(&mut block, BLOCK_DIFFUSE + 3, &[0])?;
    if let Some(texture) = texture {
        let name = texture.as_bytes();
        let cut = name
            .get(..name.len().min(MATERIAL_TEXTURE_NAME_SIZE - 1))
            .unwrap_or_default();
        put(&mut block, MATERIAL_TEXTURE_NAME_OFFSET, cut)?;
    }
    let (lo, hi) = bounds;
    let mut six: Vec<u8> = Vec::with_capacity(24);
    for v in lo.iter().chain(hi.iter()) {
        six.extend_from_slice(&v.to_le_bytes());
    }
    put(&mut block, MATERIAL_BOUNDS_OFFSET, &six)?;
    Ok(block)
}

/// Write `bytes` at `offset` of `block`; a range past the end is an internal error.
fn put(block: &mut [u8], offset: usize, bytes: &[u8]) -> R<()> {
    let end = offset.checked_add(bytes.len()).ok_or_else(|| {
        Error::new(ErrorKind::Internal).context("model import: a material field offset overflows")
    })?;
    let slot = block.get_mut(offset..end).ok_or_else(|| {
        Error::new(ErrorKind::Internal).context("model import: a material field is past the block")
    })?;
    slot.copy_from_slice(bytes);
    Ok(())
}

/// A mesh written for the game.
#[derive(Clone, Debug, PartialEq)]
pub struct Written {
    /// The `.msb` image.
    pub msb: Vec<u8>,
    /// The `.bsi` image of a skinned mesh (`None` for a static one).
    pub bsi: Option<Vec<u8>>,
    pub vertices: usize,
    pub triangles: usize,
    /// The rig bone ids the skin names, sorted (`0` alone for a static mesh).
    pub bones: Vec<u16>,
    /// The observations worth showing the modder, including a joint the skeleton does not name.
    pub warnings: Vec<String>,
}

/// Convert an imported model to the game's `.msb` (and its `.bsi` when skinned).
///
/// `skeleton` is the shipped rig's bone names in file order (the bone ids), or `None` when none
/// was named — then the glTF joint order is written as the bone ids, with a warning naming the
/// difference the modder must check.
pub fn to_msb(model: &ImportModel, skeleton: Option<&[String]>) -> R<Written> {
    let mut warnings = model.warnings.clone();
    let skinned = model.is_skinned();
    let table: Option<BTreeMap<String, u16>> = match skeleton {
        Some(names) => {
            if names.len() > MAX_BONES {
                return Err(Error::new(ErrorKind::Limit).context(format!(
                    "model import: the skeleton has {} bones, over the {MAX_BONES} the engine \
                     allows for animated mesh computation",
                    names.len()
                )));
            }
            let mut map: BTreeMap<String, u16> = BTreeMap::new();
            for (i, name) in names.iter().enumerate() {
                let id = u16::try_from(i).map_err(|_| {
                    Error::new(ErrorKind::Limit).context("model import: a bone id past 65535")
                })?;
                map.entry(key_of(name)).or_insert(id);
            }
            Some(map)
        }
        None => None,
    };
    if skinned && skeleton.is_none() {
        warnings.push(
            "no skeleton was named: the glTF joint order is written as the bone ids, so the mesh \
             deforms only where that order is the rig's own"
                .to_string(),
        );
    }

    let mut submeshes: Vec<SubMesh> = Vec::with_capacity(model.submeshes.len());
    let mut palettes: Vec<Vec<u32>> = Vec::with_capacity(model.submeshes.len());
    let mut bones: Vec<u16> = Vec::new();
    let mut total_vertices = 0usize;
    let mut total_triangles = 0usize;

    for (index, sm) in model.submeshes.iter().enumerate() {
        let where_ = format!("model import: submesh {index} ('{}')", sm.name);
        // The bone id of every joint this submesh names.
        let mut joint_ids: Vec<Option<u16>> = Vec::with_capacity(sm.joints.len());
        for (at, name) in sm.joints.iter().enumerate() {
            let id = match &table {
                Some(map) => map.get(&key_of(name)).copied(),
                None => u16::try_from(at).ok(),
            };
            if id.is_none() {
                let note = format!("joint '{name}' has no bone of that name in the skeleton");
                if !warnings.contains(&note) {
                    warnings.push(note);
                }
            }
            joint_ids.push(id);
        }
        // The local palette: the distinct bone ids the submesh uses, in first-use order.
        let mut palette: Vec<u16> = Vec::new();
        let mut local: Vec<[u8; 4]> = Vec::with_capacity(sm.vertices.len());
        let mut weights: Vec<[u8; 4]> = Vec::with_capacity(sm.vertices.len());
        for v in &sm.vertices {
            let mut slots = [0u8; 4];
            if sm.is_skinned() {
                for (slot, &weight) in v.weights.iter().enumerate() {
                    if weight <= 0.0 {
                        continue;
                    }
                    let ordinal = usize::from(v.joints.get(slot).copied().unwrap_or(0));
                    let id = joint_ids.get(ordinal).copied().flatten().ok_or_else(|| {
                        Error::new(ErrorKind::Schema).context(format!(
                            "{where_}: a vertex weights joint {ordinal} ('{}'), which the skeleton \
                             does not name",
                            sm.joints.get(ordinal).map(String::as_str).unwrap_or("?")
                        ))
                    })?;
                    let index = match palette.iter().position(|&b| b == id) {
                        Some(at) => at,
                        None => {
                            palette.push(id);
                            palette.len() - 1
                        }
                    };
                    let index = u8::try_from(index).map_err(|_| {
                        Error::new(ErrorKind::Limit).context(format!(
                            "{where_}: more than {MAX_BONES} bones, the engine's animated-mesh limit"
                        ))
                    })?;
                    if let Some(slot) = slots.get_mut(slot) {
                        *slot = index;
                    }
                }
            }
            // A palette is never empty: the corpus's `map_len == 1 + max local index` counts the
            // zero-weight slots too (`bsi.rs`).
            if palette.is_empty() {
                palette.push(0);
            }
            weights.push(if sm.is_skinned() {
                quantise(v.weights)
            } else {
                // The static-mesh sentinel (`MeshVertex::is_static_weighted`).
                [0xff, 0xff, 0xff, 0xff]
            });
            local.push(slots);
        }
        if palette.len() > MAX_BONES {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "{where_}: {} bones, over the {MAX_BONES} the engine allows for animated mesh \
                 computation",
                palette.len()
            )));
        }
        for &id in &palette {
            if !bones.contains(&id) {
                bones.push(id);
            }
        }

        let mut vertices: Vec<MeshVertex> = Vec::with_capacity(sm.vertices.len());
        for (at, v) in sm.vertices.iter().enumerate() {
            vertices.push(MeshVertex {
                position: v.position,
                normal: v.normal,
                uv: v.uv,
                weights: weights.get(at).copied().unwrap_or([0; 4]),
                bone_indices: local.get(at).copied().unwrap_or([0; 4]),
            });
        }
        if vertices.is_empty() {
            return Err(Error::new(ErrorKind::Schema).context(format!("{where_}: no vertices")));
        }
        let mut triangles: Vec<MeshTriangle> = Vec::with_capacity(sm.indices.len() / 3);
        for tri in sm.indices.as_chunks::<3>().0 {
            let mut corners = [0u16; 3];
            for (slot, &i) in corners.iter_mut().zip(tri.iter()) {
                *slot = u16::try_from(i).map_err(|_| {
                    Error::new(ErrorKind::Limit)
                        .context(format!("{where_}: index {i} does not fit the 16-bit index"))
                })?;
            }
            // The `+6` word: 0 is the value the corpus's triangles carry (1,123,610 of the
            // 2,648,027 `mesh` ones and 485,052 of the 934,488 `skinning` ones).
            triangles.push(MeshTriangle {
                indices: corners,
                control: 0,
            });
        }
        total_vertices += vertices.len();
        total_triangles += triangles.len();
        let material_raw = material_block(sm.texture.as_deref(), vertex_box(&vertices))?;
        palettes.push(palette.iter().map(|&b| u32::from(b)).collect());
        submeshes.push(SubMesh {
            vertices,
            triangles,
            material_raw,
        });
    }

    let doc = MsbDocument {
        submeshes,
        bounding_box: model_box(model),
    };
    if let Err(errors) = doc.validate() {
        return Err(Error::new(ErrorKind::Schema)
            .context("model import: the written mesh does not validate")
            .context(errors.join("; ")));
    }
    let bsi = if skinned {
        let first = palettes.first().cloned().unwrap_or_else(|| vec![0]);
        let records: Vec<BsiRecord> = palettes
            .iter()
            .skip(1)
            .map(|map| BsiRecord {
                // The record's prefix word is opaque (0..7 in the corpus); ours is 0.
                prefix: 0,
                map: map.clone(),
            })
            .collect();
        let count = u32::try_from(palettes.len()).map_err(|_| {
            Error::new(ErrorKind::Limit).context("model import: too many submeshes for a bsi")
        })?;
        Some(
            BsiDocument {
                submesh_count: count,
                unknown_1: 0,
                first_palette: first,
                records,
            }
            .write(),
        )
    } else {
        None
    };
    bones.sort_unstable();
    bones.dedup();
    Ok(Written {
        msb: doc.write(),
        bsi,
        vertices: total_vertices,
        triangles: total_triangles,
        bones,
        warnings,
    })
}

/// A bone name reduced to the form the join uses: trimmed, lower-case.
fn key_of(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// Four weights as the mesh stores them: bytes that sum to exactly 255, so the engine's
/// `/ 255` reproduces them. An all-zero weight keeps the vertex in its bind pose.
fn quantise(weights: [f32; 4]) -> [u8; 4] {
    let total: f32 = weights.iter().filter(|w| w.is_finite() && **w > 0.0).sum();
    if !total.is_finite() || total <= 0.0 {
        return [0; 4];
    }
    let mut out = [0u8; 4];
    let mut largest = 0usize;
    let mut best = -1.0f32;
    let mut sum = 0i32;
    for (slot, &w) in weights.iter().enumerate() {
        let share = if w.is_finite() && w > 0.0 {
            w / total
        } else {
            0.0
        };
        let v = (share * 255.0).round().clamp(0.0, 255.0);
        if share > best {
            best = share;
            largest = slot;
        }
        if let Some(cell) = out.get_mut(slot) {
            *cell = v as u8;
            sum += i32::from(*cell);
        }
    }
    // Rounding leaves at most a few units: give them to the largest weight, so the bytes sum to
    // exactly 255 (ours; it keeps the engine's division exact).
    let fix = 255 - sum;
    if let Some(cell) = out.get_mut(largest) {
        let adjusted = i32::from(*cell) + fix;
        *cell = adjusted.clamp(0, 255) as u8;
    }
    out
}

/// The box of one submesh's own vertices.
fn vertex_box(vertices: &[MeshVertex]) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for v in vertices {
        for (&c, (l, h)) in v.position.iter().zip(lo.iter_mut().zip(hi.iter_mut())) {
            if c < *l {
                *l = c;
            }
            if c > *h {
                *h = c;
            }
        }
    }
    if vertices.is_empty() {
        return ([0.0; 3], [0.0; 3]);
    }
    (lo, hi)
}

/// The box of the whole model, the document trailer (`FORMATS.md` §8).
fn model_box(model: &ImportModel) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for sm in &model.submeshes {
        for v in &sm.vertices {
            for (&c, (l, h)) in v.position.iter().zip(lo.iter_mut().zip(hi.iter_mut())) {
                if c < *l {
                    *l = c;
                }
                if c > *h {
                    *h = c;
                }
            }
        }
    }
    if !lo.iter().all(|v| v.is_finite()) || !hi.iter().all(|v| v.is_finite()) {
        return ([0.0; 3], [0.0; 3]);
    }
    (lo, hi)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use serde_json::json;

    /// A synthetic `.bor` skeleton of two bones, in the family's own dialect (the same fixture
    /// the animation tests use).
    const BOR: &str = "// Massive Bone Reference Frame Exporter, v1.0\r\n[AnimData]\r\n{\r\n\tNOB = 2\r\n\tNOSV = 3\r\n\t[B0]\r\n\t{\r\n\t\tN = \"root\"\r\n\t\tId = 0\r\n\t\tF = -1\r\n\t\t[SV0]\r\n\t\t{\r\n\t\t\tT = 0.000000\r\n\t\t\tP = 0.000000, 0.000000, 0.000000\r\n\t\t\tRre = 1.000000\r\n\t\t\tRim = 0.000000, 0.000000, 0.000000\r\n\t\t}\r\n\t}\r\n\t[B1]\r\n\t{\r\n\t\tN = \"child\"\r\n\t\tId = 1\r\n\t\tF = 0\r\n\t\t[SV0]\r\n\t\t{\r\n\t\t\tT = 0.000000\r\n\t\t\tP = 0.000000, 0.000000, 0.500000\r\n\t\t\tRre = 1.000000\r\n\t\t\tRim = 0.000000, 0.000000, 0.000000\r\n\t\t}\r\n\t}\r\n}\r\n";

    /// Builds a glTF binary chunk and its `bufferView`/`accessor` entries.
    #[derive(Default)]
    struct Blob {
        bytes: Vec<u8>,
        views: Vec<Value>,
        accessors: Vec<Value>,
    }

    impl Blob {
        fn floats(&mut self, values: &[f32], components: usize) -> usize {
            let mut bytes: Vec<u8> = Vec::with_capacity(values.len() * 4);
            for v in values {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            self.view(&bytes, components, 5_126, values.len() / components)
        }

        fn u16s(&mut self, values: &[u16], components: usize) -> usize {
            let mut bytes: Vec<u8> = Vec::with_capacity(values.len() * 2);
            for v in values {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            self.view(&bytes, components, 5_123, values.len() / components)
        }

        fn view(&mut self, bytes: &[u8], components: usize, comp_type: u64, count: usize) -> usize {
            while !self.bytes.len().is_multiple_of(4) {
                self.bytes.push(0);
            }
            let offset = self.bytes.len();
            self.bytes.extend_from_slice(bytes);
            self.views.push(json!({
                "buffer": 0,
                "byteOffset": offset,
                "byteLength": bytes.len(),
            }));
            let atype = match components {
                1 => "SCALAR",
                2 => "VEC2",
                3 => "VEC3",
                _ => "VEC4",
            };
            self.accessors.push(json!({
                "bufferView": self.views.len() - 1,
                "componentType": comp_type,
                "count": count,
                "type": atype,
            }));
            self.accessors.len() - 1
        }
    }

    /// Wrap a glTF document and its binary chunk in the `.glb` container.
    fn glb(mut doc: Value, blob: &Blob) -> Vec<u8> {
        let object = doc.as_object_mut().expect("a glTF object");
        object.insert("asset".to_string(), json!({ "version": "2.0" }));
        object.insert(
            "buffers".to_string(),
            json!([{ "byteLength": blob.bytes.len() }]),
        );
        object.insert("bufferViews".to_string(), json!(blob.views));
        object.insert("accessors".to_string(), json!(blob.accessors));
        let bin = &blob.bytes;
        let mut json_text = serde_json::to_vec(&doc).expect("the document serialises");
        while !json_text.len().is_multiple_of(4) {
            json_text.push(b' ');
        }
        let mut binary = bin.to_vec();
        while !binary.len().is_multiple_of(4) {
            binary.push(0);
        }
        let total = 12 + 8 + json_text.len() + 8 + binary.len();
        let mut out: Vec<u8> = Vec::with_capacity(total);
        out.extend_from_slice(&0x4654_6C67u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_text.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
        out.extend_from_slice(&json_text);
        out.extend_from_slice(&(binary.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        out.extend_from_slice(&binary);
        out
    }

    /// One triangle, three vertices, a texture name, an optional skin whose joints are `joints`.
    fn triangle(joints: &[&str], weights: &[[f32; 4]]) -> Vec<u8> {
        let mut blob = Blob::default();
        let position = blob.floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], 3);
        let normal = blob.floats(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0], 3);
        let uv = blob.floats(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0], 2);
        let indices = blob.u16s(&[0, 1, 2], 1);
        let mut attributes = json!({
            "POSITION": position,
            "NORMAL": normal,
            "TEXCOORD_0": uv,
        });
        // Node 0 places the mesh; a skinned model hangs it under a root beside its joint nodes.
        let mut nodes: Vec<Value> = vec![json!({ "mesh": 0, "name": "body" })];
        let mut skin = Value::Null;
        if !joints.is_empty() {
            let mut j: Vec<u16> = Vec::new();
            let mut w: Vec<f32> = Vec::new();
            for row in weights {
                for (slot, weight) in row.iter().enumerate() {
                    j.push(slot as u16);
                    w.push(*weight);
                }
            }
            let joints_accessor = blob.u16s(&j, 4);
            let weights_accessor = blob.floats(&w, 4);
            attributes["JOINTS_0"] = json!(joints_accessor);
            attributes["WEIGHTS_0"] = json!(weights_accessor);
            let mut names: Vec<Value> = Vec::new();
            for name in joints {
                names.push(json!({ "name": name }));
            }
            let first = nodes.len();
            let count = names.len();
            nodes.extend(names);
            // The mesh node carries the skin; the joint nodes are plain names.
            nodes[0] = json!({ "mesh": 0, "name": "body", "skin": 0 });
            skin = json!({ "joints": (first..first + count).collect::<Vec<_>>() });
        }
        let mut doc = json!({
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": nodes,
            "meshes": [{ "name": "body", "primitives": [{
                "attributes": attributes,
                "indices": indices,
                "material": 0,
                "mode": 4,
            }] }],
            "materials": [{
                "name": "fallback",
                "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } },
            }],
            "textures": [{ "source": 0 }],
            "images": [{ "name": "MyChecker.PNG" }],
        });
        if !skin.is_null() {
            doc["skins"] = json!([skin]);
        }
        glb(doc, &blob)
    }

    #[test]
    fn a_static_triangle_becomes_the_game_mesh_and_reads_back() {
        let bytes = triangle(&[], &[]);
        let model = read_model(&bytes).expect("read");
        assert_eq!(model.submeshes.len(), 1);
        assert!(!model.is_skinned());
        assert_eq!(model.vertex_count(), 3);
        assert_eq!(model.triangle_count(), 1);
        let sm = &model.submeshes[0];
        // The game's frame: glTF's y-up (0, 1, 0) becomes the game's z-up (0, 0, 1).
        assert_eq!(sm.vertices[2].position, [0.0, 0.0, 1.0]);
        assert_eq!(sm.vertices[1].position, [1.0, 0.0, 0.0]);
        assert_eq!(sm.texture.as_deref(), Some("mychecker"));
        assert_eq!(sm.joints.len(), 0);

        let written = to_msb(&model, None).expect("write");
        assert!(written.bsi.is_none(), "a static mesh has no bsi");
        assert_eq!((written.vertices, written.triangles), (3, 1));
        let doc = MsbDocument::parse(&written.msb).expect("the written mesh reads back");
        assert_eq!(doc.submeshes.len(), 1);
        let back = &doc.submeshes[0];
        assert_eq!((back.vertex_count(), back.triangle_count()), (3, 1));
        assert_eq!(back.material_texture_name().as_deref(), Some("mychecker"));
        assert_eq!(back.material_tiling_u(), Some(1.0));
        assert!(back.vertices.iter().all(|v| v.is_static_weighted()));
        assert_eq!(back.vertices[2].position, [0.0, 0.0, 1.0]);
        assert_eq!(back.triangles[0].indices, [0, 1, 2]);
        assert_eq!(back.triangles[0].control, 0);
        assert_eq!(doc.bounding_box.0, [0.0, 0.0, 0.0]);
        assert_eq!(doc.bounding_box.1, [1.0, 0.0, 1.0]);
        // The measured block defaults (ASSETS-05-4).
        let raw = &back.material_raw;
        assert_eq!(&raw[0..6], &BLOCK_HEAD);
        assert_eq!(raw[BLOCK_USER_DATA], 0);
        assert_eq!(raw[BLOCK_RENDER_MODE], 0);
        assert_eq!(raw[BLOCK_OPACITY], 255);
        assert_eq!(raw[BLOCK_FLAGS], BLOCK_FLAGS_VALUE);
        assert_eq!(raw[BLOCK_DEPTH_BIAS], 0);
        assert_eq!(
            &raw[BLOCK_DIFFUSE..BLOCK_DIFFUSE + 4],
            &[0x95, 0x95, 0x95, 0]
        );
        assert_eq!(back.material_bounds(), Some(doc.bounding_box));
    }

    #[test]
    fn a_skinned_mesh_binds_to_the_skeleton_by_bone_name() {
        let bytes = triangle(
            &["root", "child"],
            &[
                [1.0, 0.0, 0.0, 0.0],
                [0.5, 0.5, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
            ],
        );
        let model = read_model(&bytes).expect("read");
        assert!(model.is_skinned());
        assert_eq!(
            model.joint_names(),
            vec!["root".to_string(), "child".to_string()]
        );
        let bones = skeleton_bone_names(BOR.as_bytes()).expect("the fixture skeleton reads");
        assert_eq!(bones, vec!["root".to_string(), "child".to_string()]);

        let written = to_msb(&model, Some(&bones)).expect("write");
        let bsi = written.bsi.as_ref().expect("a skinned mesh has a bsi");
        let palette = BsiDocument::parse(bsi).expect("the written bsi reads back");
        assert_eq!(palette.submesh_count, 1);
        assert_eq!(palette.first_palette, vec![0, 1]);
        assert!(palette.records.is_empty());

        let doc = MsbDocument::parse(&written.msb).expect("the written mesh reads back");
        let back = &doc.submeshes[0];
        // The mesh stores LOCAL indices; the palette maps them to the rig's bone ids.
        assert_eq!(back.vertices[0].bone_indices, [0, 0, 0, 0]);
        assert_eq!(back.vertices[1].bone_indices, [0, 1, 0, 0]);
        assert_eq!(back.vertices[2].bone_indices, [0, 1, 0, 0]);
        // The weights sum to exactly 255, so the engine's /255 reproduces them.
        for vertex in &back.vertices {
            let sum: u32 = vertex.weights.iter().map(|&w| u32::from(w)).sum();
            assert_eq!(sum, 255);
        }
        assert_eq!(back.vertices[0].weights, [255, 0, 0, 0]);
        assert_eq!(written.bones, vec![0, 1]);
    }

    /// A joint the skeleton does not name is reported; one a vertex *weights* refuses the import.
    #[test]
    fn a_joint_the_skeleton_lacks_is_reported_and_refused_when_weighted() {
        let unweighted = triangle(
            &["root", "tail"],
            &[
                [1.0, 0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
            ],
        );
        let model = read_model(&unweighted).expect("read");
        let bones = skeleton_bone_names(BOR.as_bytes()).unwrap();
        let written = to_msb(&model, Some(&bones)).expect("an unweighted joint is only a warning");
        assert!(
            written
                .warnings
                .iter()
                .any(|w| w.contains("'tail'") && w.contains("no bone")),
            "{:?}",
            written.warnings
        );

        let weighted = triangle(
            &["root", "tail"],
            &[
                [1.0, 0.0, 0.0, 0.0],
                [0.5, 0.5, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
            ],
        );
        let model = read_model(&weighted).expect("read");
        let error = to_msb(&model, Some(&bones)).expect_err("a weighted joint refuses");
        assert!(format!("{error:?}").contains("tail"), "{error:?}");
    }

    /// Without a named skeleton the joint order is written as the bone ids, and says so.
    #[test]
    fn an_unbound_skin_uses_the_joint_order_and_says_so() {
        let bytes = triangle(
            &["root", "child"],
            &[
                [0.0, 1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
            ],
        );
        let model = read_model(&bytes).expect("read");
        let written = to_msb(&model, None).expect("write");
        assert!(written.warnings.iter().any(|w| w.contains("no skeleton")));
        let palette = BsiDocument::parse(written.bsi.as_ref().unwrap()).unwrap();
        // First use decides the local order: vertex 0 weights joint 1, so local 0 is bone 1.
        assert_eq!(palette.first_palette, vec![1, 0]);
        assert_eq!(written.bones, vec![0, 1]);
    }

    #[test]
    fn a_node_transform_places_the_mesh() {
        let mut blob = Blob::default();
        let position = blob.floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], 3);
        let normal = blob.floats(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0], 3);
        let doc = json!({
            "scenes": [{ "nodes": [0] }],
            "nodes": [{
                "mesh": 0,
                "translation": [10.0, 0.0, 0.0],
                "scale": [2.0, 2.0, 2.0],
            }],
            "meshes": [{ "primitives": [{ "attributes": {
                "POSITION": position,
                "NORMAL": normal,
            } }] }],
        });
        let model = read_model(&glb(doc, &blob)).expect("read");
        let sm = &model.submeshes[0];
        assert_eq!(sm.vertices[1].position, [12.0, 0.0, 0.0]);
        // glTF's +Z is the game's +Y (the y/z swap), unchanged by the uniform scale.
        assert_eq!(sm.vertices[1].normal, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn the_weight_bytes_sum_to_255() {
        let bytes = quantise([0.333, 0.333, 0.333, 0.0]);
        assert_eq!(bytes.iter().map(|&b| u32::from(b)).sum::<u32>(), 255);
        let bytes = quantise([1.0, 0.0, 0.0, 0.0]);
        assert_eq!(bytes, [255, 0, 0, 0]);
        assert_eq!(quantise([0.0; 4]), [0; 4]);
    }

    #[test]
    fn a_texture_name_is_reduced_to_the_stem_the_block_holds() {
        assert_eq!(texture_stem("C:\\art\\My Body.PNG"), "my_body");
        assert_eq!(texture_stem("texture/a-b_c.dds"), "a-b_c");
        assert_eq!(texture_stem("x"), "x");
        assert!(texture_stem(&"a".repeat(200)).len() < MATERIAL_TEXTURE_NAME_SIZE);
    }

    #[test]
    fn a_broken_or_foreign_file_is_refused() {
        let bytes = triangle(&[], &[]);
        let mut broken = bytes.clone();
        broken[0] = 0;
        assert!(read_model(&broken).is_err());
        assert!(read_model(b"").is_err());
        // A `.gltf` (JSON text) is not a container.
        assert!(read_model(b"{\"asset\":{\"version\":\"2.0\"}}").is_err());
        // A document with no mesh placed is refused.
        let doc = json!({ "scenes": [{ "nodes": [0] }], "nodes": [{ "name": "empty" }] });
        assert!(read_model(&glb(doc, &Blob::default())).is_err());
    }

    #[test]
    fn a_skeleton_fixture_names_its_bones_in_file_order() {
        let names = skeleton_bone_names(BOR.as_bytes()).expect("parse");
        assert_eq!(names.len(), 2);
        assert_eq!(names[0], "root");
        assert!(skeleton_bone_names(b"not a skeleton").is_err());
    }
}

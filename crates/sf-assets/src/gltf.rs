// SPDX-License-Identifier: GPL-3.0-or-later
//! The HD mesh container: glTF 2.0 binary (`.glb`) for `models_hd/*` (`ASSETS-03-HDMESH.md`).
//!
//! This module owns the **one** container the HD pipeline writes and the game reads, so the
//! writer (`crates/sf-meshhd`) and the reader (the renderer's future HD path) cannot drift:
//! [`HdMesh`] is both the writer's input and the reader's output, and a round-trip test in
//! `sf-meshhd` pins them against each other.
//!
//! # Why a hand-written container and not the `gltf` crate
//!
//! The lead's format note (`target/briefs/ASSETS-r41.md`) names the `gltf` crate, but this build
//! has no registry access to fetch it and the container we need is small and fully specified by
//! the glTF 2.0 standard. Writing it here keeps the format layer dependency-free and lets the
//! reader be exactly as tolerant as the writer is exact. The conversion contract of
//! `sf-convert`'s glTF writer is a separate concern (`crates/sf-convert/src/gltf.rs`) and is not
//! touched.
//!
//! # What is written
//!
//! One primitive per submesh: `POSITION`, `NORMAL`, `TEXCOORD_0`, and `JOINTS_0`/`WEIGHTS_0`
//! when the submesh is skinned, with `UNSIGNED_INT` indices (`u32` — the point of the format,
//! `ASSETS-03-8`). A figure's submesh also carries `_SF_FILE` (two step counts and the triangle's
//! number as `u16`, four bytes a vertex) and `extras.sf_file`, the accessor of the file's triangles
//! ([`FilePolygons`]); other readers ignore both. A skinned mesh carries one `skin` whose `joints` name the ORIGINAL `.bor`
//! bones in file order, so a `.bob` drives it unchanged. The submesh's texture name travels on
//! its material (`name` and `extras.sf_texture`).
//!
//! # No panics
//!
//! The reader walks untrusted bytes (`AGENTS.md`, rule "No panics on input"): every count is bounded against the
//! buffer before a read, every accessor checks `count × component size` against its
//! `bufferView`, and nothing indexes without a check.

use serde_json::{json, Map, Value};
use sf_core::error::{Error, ErrorKind, R};

/// `"glTF"` little-endian.
const GLB_MAGIC: u32 = 0x4654_6C67;
/// The only container version this module writes or reads.
const GLB_VERSION: u32 = 2;
/// The JSON chunk type, `"JSON"`.
const CHUNK_JSON: u32 = 0x4E4F_534A;
/// `asset.extras.sf_source_bounds` as `(min, max)`, when present and finite.
fn source_bounds(root: &Value) -> Option<([f32; 3], [f32; 3])> {
    let pair = root
        .get("asset")?
        .get("extras")?
        .get("sf_source_bounds")?
        .as_array()?;
    let corner = |v: &Value| -> Option<[f32; 3]> {
        let a = v.as_array()?;
        let mut out = [0.0f32; 3];
        for (slot, x) in out.iter_mut().zip(a.iter()) {
            let x = x.as_f64()? as f32;
            if !x.is_finite() {
                return None;
            }
            *slot = x;
        }
        (a.len() == 3).then_some(out)
    };
    Some((corner(pair.first()?)?, corner(pair.get(1)?)?))
}

/// The binary chunk type, `"BIN\0"`.
const CHUNK_BIN: u32 = 0x004E_4942;

/// The generator string stamped into `asset.generator`.
pub const HD_GENERATOR: &str = "sf-meshhd (OpenForce ASSETS-03)";
/// The schema id stamped into `asset.extras.sf_schema` and asserted on read.
pub const HD_SCHEMA: &str = "openforce.hdmesh.v1";

// glTF component types we use.
const COMPTYPE_UBYTE: u32 = 5_121;
const COMPTYPE_FLOAT: u32 = 5_126;
const COMPTYPE_UINT: u32 = 5_125;

// glTF bufferView targets.
const TARGET_ARRAY: u32 = 34_962;
const TARGET_ELEMENT: u32 = 34_963;

/// The engine's bone limit (`sf_assets::bsi::MAX_BONES`), which is why a joint index fits a `u8`.
pub const HD_MAX_BONES: usize = 256;

/// One vertex's four skin influences (bone id + weight, weights summing to 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdSkin {
    pub bone: [u8; 4],
    pub weight: [f32; 4],
}

impl HdSkin {
    pub const ZERO: HdSkin = HdSkin {
        bone: [0; 4],
        weight: [0.0; 4],
    };
}

/// One HD vertex: position, normal, UV.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// The steps one side of a file triangle is counted in ([`FilePolygons::at`]): a multiple of every
/// number of segments a figure's edge is cut into (1 to 4), so a place is exact.
pub const FILE_STEPS: u8 = 12;

/// Where a refined submesh's vertices lie on the shipped file's polygons (FACE-02-71): the cloth is
/// simulated on those and the vertices between follow (RENDER-10).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilePolygons {
    /// The file's triangles, as the vertices standing at their corners.
    pub triangles: Vec<[u32; 3]>,
    /// Per vertex the steps from its triangle's first corner to the second and to the third (of
    /// [`FILE_STEPS`]), and that triangle.
    pub at: Vec<([u8; 2], u16)>,
}

impl FilePolygons {
    /// Whether the table describes a submesh of `vertices` vertices: one place each, inside its
    /// triangle, and no corner past the end.
    pub fn fits(&self, vertices: usize) -> bool {
        self.at.len() == vertices
            && self
                .triangles
                .iter()
                .flatten()
                .all(|&v| (v as usize) < vertices)
            && self.at.iter().all(|&([a, b], t)| {
                u16::from(a) + u16::from(b) <= u16::from(FILE_STEPS)
                    && usize::from(t) < self.triangles.len()
            })
    }
}

/// One subdivided submesh: its vertices, its `u32` indices and the texture name to draw it with.
#[derive(Clone, Debug, PartialEq)]
pub struct HdSubMesh {
    pub vertices: Vec<HdVertex>,
    /// Triangle corners, `u32` (the reason the format exists).
    pub indices: Vec<u32>,
    /// The source material block's texture name (`sf_assets::msb`), when it has one.
    pub texture: Option<String>,
    /// Per-vertex skin, parallel to `vertices`; `None` for a static submesh.
    pub skin: Option<Vec<HdSkin>>,
    /// The vertices' places on the file's polygons; `None` where the refinement keeps none.
    pub file: Option<FilePolygons>,
}

/// One bone of the original `.bor` the mesh is bound to, in file order.
#[derive(Clone, Debug, PartialEq)]
pub struct HdBone {
    pub name: String,
}

/// A whole HD model: every submesh and the skeleton its joints index.
#[derive(Clone, Debug, PartialEq)]
pub struct HdMesh {
    pub submeshes: Vec<HdSubMesh>,
    /// The bones the joints index, in file order (empty for a static mesh).
    pub bones: Vec<HdBone>,
    /// The mesh's bounding box, carried verbatim from the source MSB trailer.
    pub bounds: ([f32; 3], [f32; 3]),
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

/// Which triangles a model is made of, submesh by submesh (FNV-1a over their corners, counted from
/// each submesh's lowest one): the same for the file and for the mesh the game draws from it, so
/// what was cut out of one is known to fit the other (FACE-02-72).
pub fn topology_hash<'a>(submeshes: impl IntoIterator<Item = &'a [u32]>) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut take = |x: u32| {
        for byte in x.to_le_bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for indices in submeshes {
        let lowest = indices.iter().copied().min().unwrap_or(0);
        take(u32::try_from(indices.len()).unwrap_or(u32::MAX));
        indices.iter().for_each(|i| take(i - lowest));
    }
    hash
}

/// Accumulates the binary blob together with its `bufferView` and `accessor` entries.
///
/// Each view starts on a 4-byte boundary, in bytes; the entries are kept in insertion order so
/// an index returned by [`Bin::view`] or [`Bin::accessor`] stays valid. Constructing one is
/// infallible ([`Default`]).
#[derive(Default)]
pub struct Bin {
    /// The binary chunk's bytes (buffer 0), unpadded at the end; [`encode_container`] pads it.
    pub bytes: Vec<u8>,
    /// The `bufferViews` array entries, in insertion order.
    pub views: Vec<Value>,
    /// The `accessors` array entries, in insertion order.
    pub accessors: Vec<Value>,
}

impl Bin {
    /// Appends `data` (bytes) to the blob, padded to a 4-byte boundary, and records it as one
    /// `bufferView` of buffer 0 with the glTF `target` (34962 array, 34963 element).
    ///
    /// Returns the new view's index. Infallible: no input is refused.
    pub fn view(&mut self, data: &[u8], target: u32) -> usize {
        while !self.bytes.len().is_multiple_of(4) {
            self.bytes.push(0);
        }
        let offset = self.bytes.len();
        self.bytes.extend_from_slice(data);
        self.views.push(json!({
            "buffer": 0,
            "byteOffset": offset,
            "byteLength": data.len(),
            "target": target,
        }));
        self.views.len().saturating_sub(1)
    }

    /// Records one `accessor` over the `bufferView` with index `view`: `count` elements of the
    /// glTF `component_type` (e.g. 5126 float) and attribute `atype` (`"VEC3"`, `"SCALAR"`, …),
    /// with optional per-component `minmax` bounds.
    ///
    /// Returns the new accessor's index. Infallible: it only appends the entry.
    #[allow(clippy::too_many_arguments)]
    pub fn accessor(
        &mut self,
        view: usize,
        component_type: u32,
        atype: &str,
        count: usize,
        minmax: Option<(Vec<f64>, Vec<f64>)>,
    ) -> usize {
        let mut m = Map::new();
        m.insert("bufferView".to_string(), json!(view));
        m.insert("componentType".to_string(), json!(component_type));
        m.insert("count".to_string(), json!(count));
        m.insert("type".to_string(), json!(atype));
        if let Some((mn, mx)) = minmax {
            m.insert("min".to_string(), json!(mn));
            m.insert("max".to_string(), json!(mx));
        }
        self.accessors.push(Value::Object(m));
        self.accessors.len().saturating_sub(1)
    }
}

/// Encode an [`HdMesh`] as a glTF 2.0 binary container.
///
/// Deterministic: the same `HdMesh` always encodes to the same bytes, so a rerun of the
/// converter produces an identical file.
pub fn write_glb(mesh: &HdMesh) -> Vec<u8> {
    let mut bin = Bin::default();
    let mut primitives: Vec<Value> = Vec::with_capacity(mesh.submeshes.len());
    let mut materials: Vec<Value> = Vec::with_capacity(mesh.submeshes.len());

    let skinned = mesh
        .submeshes
        .iter()
        .any(|sm| sm.skin.as_ref().is_some_and(|s| !s.is_empty()));

    for (index, sm) in mesh.submeshes.iter().enumerate() {
        let positions: Vec<[f32; 3]> = sm.vertices.iter().map(|v| v.position).collect();
        let normals: Vec<[f32; 3]> = sm.vertices.iter().map(|v| v.normal).collect();
        let uvs: Vec<[f32; 2]> = sm.vertices.iter().map(|v| v.uv).collect();

        let pos_view = bin.view(&pack_vec3(&positions), TARGET_ARRAY);
        let pos = bin.accessor(
            pos_view,
            COMPTYPE_FLOAT,
            "VEC3",
            positions.len(),
            Some(min_max(&positions)),
        );
        let nrm_view = bin.view(&pack_vec3(&normals), TARGET_ARRAY);
        let nrm = bin.accessor(nrm_view, COMPTYPE_FLOAT, "VEC3", normals.len(), None);
        let uv_view = bin.view(&pack_vec2(&uvs), TARGET_ARRAY);
        let uv = bin.accessor(uv_view, COMPTYPE_FLOAT, "VEC2", uvs.len(), None);
        let mut attributes = Map::new();
        attributes.insert("POSITION".to_string(), json!(pos));
        attributes.insert("NORMAL".to_string(), json!(nrm));
        attributes.insert("TEXCOORD_0".to_string(), json!(uv));

        if let Some(skin) = &sm.skin {
            if skin.len() == sm.vertices.len() && !skin.is_empty() {
                let joints: Vec<[u8; 4]> = skin.iter().map(|s| s.bone).collect();
                let weights: Vec<[f32; 4]> = skin.iter().map(|s| s.weight).collect();
                let j_view = bin.view(&pack_u8x4(&joints), TARGET_ARRAY);
                let j = bin.accessor(j_view, COMPTYPE_UBYTE, "VEC4", joints.len(), None);
                let w_view = bin.view(&pack_f32x4(&weights), TARGET_ARRAY);
                let w = bin.accessor(w_view, COMPTYPE_FLOAT, "VEC4", weights.len(), None);
                attributes.insert("JOINTS_0".to_string(), json!(j));
                attributes.insert("WEIGHTS_0".to_string(), json!(w));
            }
        }

        let mut prim = Map::new();
        if let Some(file) = &sm.file {
            let at: Vec<[u8; 4]> = file.at.iter().map(pack_place).collect();
            let at_view = bin.view(&pack_u8x4(&at), TARGET_ARRAY);
            let at = bin.accessor(at_view, COMPTYPE_UBYTE, "VEC4", at.len(), None);
            attributes.insert(ATTR_FILE.to_string(), json!(at));
            let corners: Vec<u32> = file.triangles.iter().flatten().copied().collect();
            let view = bin.view(&pack_u32(&corners), TARGET_ARRAY);
            let corners = bin.accessor(view, COMPTYPE_UINT, "SCALAR", corners.len(), None);
            prim.insert("extras".to_string(), json!({ "sf_file": corners }));
        }

        let idx_view = bin.view(&pack_u32(&sm.indices), TARGET_ELEMENT);
        let idx = bin.accessor(idx_view, COMPTYPE_UINT, "SCALAR", sm.indices.len(), None);

        prim.insert("attributes".to_string(), Value::Object(attributes));
        prim.insert("indices".to_string(), json!(idx));
        prim.insert("material".to_string(), json!(index));
        primitives.push(Value::Object(prim));

        let name = sm
            .texture
            .clone()
            .unwrap_or_else(|| format!("submesh_{index}"));
        materials.push(json!({
            "name": name,
            "pbrMetallicRoughness": { "baseColorFactor": [1.0, 1.0, 1.0, 1.0] },
            "extras": { "sf_texture": sm.texture },
        }));
    }

    // One node per bone (named), then the mesh node that skins them.
    let mut nodes: Vec<Value> = Vec::with_capacity(mesh.bones.len() + 1);
    for bone in &mesh.bones {
        nodes.push(json!({ "name": bone.name }));
    }
    let joints: Vec<usize> = (0..mesh.bones.len()).collect();
    let mut mesh_node = Map::new();
    mesh_node.insert("mesh".to_string(), json!(0));
    mesh_node.insert("name".to_string(), json!("hd_mesh"));
    if skinned {
        mesh_node.insert("skin".to_string(), json!(0));
    }
    let mesh_node_index = nodes.len();
    nodes.push(Value::Object(mesh_node));

    let mut gltf = Map::new();
    gltf.insert(
        "asset".to_string(),
        json!({
            "version": "2.0",
            "generator": HD_GENERATOR,
            "extras": {
                "sf_schema": HD_SCHEMA,
                // The SOURCE mesh's box (the MSB trailer), so a loader can tell which shipped
                // mesh this file replaces; the refined vertices' own extent differs from it.
                "sf_source_bounds": [mesh.bounds.0, mesh.bounds.1],
            },
        }),
    );
    gltf.insert("scene".to_string(), json!(0));
    gltf.insert(
        "scenes".to_string(),
        json!([{ "nodes": [mesh_node_index] }]),
    );
    gltf.insert("nodes".to_string(), Value::Array(nodes));
    gltf.insert(
        "meshes".to_string(),
        json!([{ "name": "hd_mesh", "primitives": primitives }]),
    );
    gltf.insert("materials".to_string(), Value::Array(materials));
    if skinned {
        gltf.insert(
            "skins".to_string(),
            json!([{ "joints": joints, "name": "hd_skin" }]),
        );
    }
    gltf.insert("accessors".to_string(), Value::Array(bin.accessors));
    gltf.insert("bufferViews".to_string(), Value::Array(bin.views));
    gltf.insert(
        "buffers".to_string(),
        json!([{ "byteLength": bin.bytes.len() }]),
    );

    let json_bytes = serde_json::to_vec(&Value::Object(gltf)).unwrap_or_default();
    encode_container(&json_bytes, &bin.bytes)
}

/// The vertex attribute of [`FilePolygons::at`].
const ATTR_FILE: &str = "_SF_FILE";

/// One entry of [`FilePolygons::at`] in four bytes: the steps, then the triangle, little-endian.
pub fn pack_place(&([a, b], t): &([u8; 2], u16)) -> [u8; 4] {
    let [low, high] = t.to_le_bytes();
    [a, b, low, high]
}

/// [`pack_place`] back.
pub fn unpack_place([a, b, low, high]: [u8; 4]) -> ([u8; 2], u16) {
    ([a, b], u16::from_le_bytes([low, high]))
}

/// Wrap the JSON and binary chunks in the GLB container: a 12-byte header (magic `glTF`,
/// version 2, total length) and the two chunks, the JSON padded with spaces and the binary
/// chunk with zeros to a 4-byte alignment. All lengths are in bytes.
///
/// Infallible: it returns the container bytes. The length fields are `u32`, so a pair larger
/// than 4 GiB would truncate them.
pub fn encode_container(json_bytes: &[u8], bin: &[u8]) -> Vec<u8> {
    let mut json_padded = json_bytes.to_vec();
    while !json_padded.len().is_multiple_of(4) {
        json_padded.push(b' ');
    }
    let mut bin_padded = bin.to_vec();
    while !bin_padded.len().is_multiple_of(4) {
        bin_padded.push(0);
    }
    let total = 12 + 8 + json_padded.len() + 8 + bin_padded.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
    out.extend_from_slice(&GLB_VERSION.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_padded.len() as u32).to_le_bytes());
    out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
    out.extend_from_slice(&json_padded);
    out.extend_from_slice(&(bin_padded.len() as u32).to_le_bytes());
    out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
    out.extend_from_slice(&bin_padded);
    out
}

fn pack_vec3(rows: &[[f32; 3]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len().saturating_mul(12));
    for r in rows {
        for c in r {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    out
}

fn pack_vec2(rows: &[[f32; 2]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len().saturating_mul(8));
    for r in rows {
        for c in r {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    out
}

fn pack_u8x4(rows: &[[u8; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len().saturating_mul(4));
    for r in rows {
        out.extend_from_slice(r);
    }
    out
}

fn pack_f32x4(rows: &[[f32; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len().saturating_mul(16));
    for r in rows {
        for c in r {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    out
}

fn pack_u32(rows: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len().saturating_mul(4));
    for r in rows {
        out.extend_from_slice(&r.to_le_bytes());
    }
    out
}

/// The per-axis minimum and maximum of `rows` as `(min, max)` `f64` vectors (x, y, z), the
/// shape a glTF accessor's `min`/`max` takes. An empty slice gives zeros on both sides.
///
/// Infallible. The values are the rows' own units, widened to `f64`.
pub fn min_max(rows: &[[f32; 3]]) -> (Vec<f64>, Vec<f64>) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in rows {
        for (&c, (lo, hi)) in p.iter().zip(min.iter_mut().zip(max.iter_mut())) {
            if c < *lo {
                *lo = c;
            }
            if c > *hi {
                *hi = c;
            }
        }
    }
    if rows.is_empty() {
        return (vec![0.0, 0.0, 0.0], vec![0.0, 0.0, 0.0]);
    }
    (
        min.iter().map(|&v| v as f64).collect(),
        max.iter().map(|&v| v as f64).collect(),
    )
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// Read a `.glb` image back into an [`HdMesh`].
pub fn read_glb(bytes: &[u8]) -> R<HdMesh> {
    let (json, bin) = split_container(bytes)?;
    let root: Value = serde_json::from_slice(&json).map_err(|e| {
        Error::new(ErrorKind::Parse)
            .context("hd glb JSON chunk")
            .context(e.to_string())
    })?;
    check_schema(&root)?;

    let accessors = array(&root, "accessors")?;
    let views = array(&root, "bufferViews")?;
    let meshes = array(&root, "meshes")?;
    let materials = root.get("materials").and_then(Value::as_array);
    let nodes = root.get("nodes").and_then(Value::as_array);

    // The bones the skin's joints name, in joint order.
    let mut bones: Vec<HdBone> = Vec::new();
    if let Some(skins) = root.get("skins").and_then(Value::as_array) {
        if let Some(skin) = skins.first() {
            if let Some(joints) = skin.get("joints").and_then(Value::as_array) {
                for j in joints {
                    let node = j
                        .as_u64()
                        .and_then(|i| nodes.and_then(|n| n.get(i as usize)));
                    let name = node
                        .and_then(|n| n.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("bone")
                        .to_string();
                    bones.push(HdBone { name });
                }
            }
        }
    }

    let mut submeshes: Vec<HdSubMesh> = Vec::new();
    for mesh in meshes {
        let prims = mesh
            .get("primitives")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema).context("hd glb mesh has no primitives")
            })?;
        for prim in prims {
            let attrs = prim.get("attributes").ok_or_else(|| {
                Error::new(ErrorKind::Schema).context("hd glb primitive has no attributes")
            })?;
            let positions = read_vec3(&bin, views, accessors, attr(attrs, "POSITION")?)?;
            let normals = read_vec3(&bin, views, accessors, attr(attrs, "NORMAL")?)?;
            let uvs = read_vec2(&bin, views, accessors, attr(attrs, "TEXCOORD_0")?)?;
            let indices = read_u32(&bin, views, accessors, prim_index(prim)?)?;
            if positions.len() != normals.len() || positions.len() != uvs.len() {
                return Err(Error::new(ErrorKind::Schema)
                    .context("hd glb primitive POSITION/NORMAL/TEXCOORD_0 counts differ"));
            }
            let vertices: Vec<HdVertex> = positions
                .iter()
                .zip(normals.iter().zip(uvs.iter()))
                .map(|(p, (n, uv))| HdVertex {
                    position: *p,
                    normal: *n,
                    uv: *uv,
                })
                .collect();

            let skin = match attrs.get("JOINTS_0").and_then(Value::as_u64) {
                Some(joints_acc) => {
                    let weights_acc = attr(attrs, "WEIGHTS_0")?;
                    let joints = read_u8x4(&bin, views, accessors, joints_acc as usize)?;
                    let weights = read_f32x4(&bin, views, accessors, weights_acc)?;
                    if joints.len() != vertices.len() || weights.len() != vertices.len() {
                        return Err(Error::new(ErrorKind::Schema)
                            .context("hd glb skin attribute counts differ from POSITION"));
                    }
                    Some(
                        joints
                            .iter()
                            .zip(weights.iter())
                            .map(|(b, w)| HdSkin {
                                bone: *b,
                                weight: *w,
                            })
                            .collect(),
                    )
                }
                None => None,
            };

            let corners = prim
                .get("extras")
                .and_then(|e| e.get("sf_file"))
                .and_then(Value::as_u64);
            let file = match (attrs.get(ATTR_FILE).and_then(Value::as_u64), corners) {
                (Some(at), Some(corners)) => {
                    let at = read_u8x4(&bin, views, accessors, at as usize)?;
                    let corners = read_u32(&bin, views, accessors, corners as usize)?;
                    let file = FilePolygons {
                        triangles: corners.as_chunks::<3>().0.to_vec(),
                        at: at.into_iter().map(unpack_place).collect(),
                    };
                    if !file.fits(vertices.len()) {
                        return Err(Error::new(ErrorKind::Schema)
                            .context("hd glb places on the file's polygons do not fit"));
                    }
                    Some(file)
                }
                _ => None,
            };

            let texture = prim
                .get("material")
                .and_then(Value::as_u64)
                .and_then(|i| materials.and_then(|m| m.get(i as usize)))
                .and_then(|m| {
                    m.get("extras")
                        .and_then(|e| e.get("sf_texture"))
                        .and_then(Value::as_str)
                        .or_else(|| m.get("name").and_then(Value::as_str))
                })
                .map(str::to_string);

            submeshes.push(HdSubMesh {
                vertices,
                indices,
                texture,
                skin,
                file,
            });
        }
    }

    // The bounding box is the union of every primitive's POSITION extent.
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for sm in &submeshes {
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
    let extent = if submeshes.is_empty() {
        ([0.0; 3], [0.0; 3])
    } else {
        (lo, hi)
    };
    // The source box the writer recorded; a file without one falls back to its own extent.
    let bounds = source_bounds(&root).unwrap_or(extent);

    Ok(HdMesh {
        submeshes,
        bones,
        bounds,
    })
}

/// Split a GLB container into its JSON chunk and its binary chunk, returned as stored (each
/// 4-byte padded); a container without a binary chunk yields an empty one. All lengths are in
/// bytes.
///
/// Fails with `Parse` when the input is shorter than its header, its magic is not `glTF`, it
/// declares more bytes than are present, a chunk runs past it, or it has no JSON chunk;
/// `Unsupported` for a version other than 2; `Limit` when a chunk length overflows.
pub fn split_container(bytes: &[u8]) -> R<(Vec<u8>, Vec<u8>)> {
    let header = bytes
        .get(..12)
        .ok_or_else(|| Error::new(ErrorKind::Parse).context("hd glb is shorter than its header"))?;
    let magic = u32_at(header, 0)?;
    let version = u32_at(header, 4)?;
    if magic != GLB_MAGIC {
        return Err(Error::new(ErrorKind::Parse)
            .context(format!("hd glb magic 0x{magic:08x} is not 'glTF'")));
    }
    if version != GLB_VERSION {
        return Err(Error::new(ErrorKind::Unsupported).context(format!(
            "hd glb version {version}, only {GLB_VERSION} is read"
        )));
    }
    let total = u32_at(header, 8)? as usize;
    if total > bytes.len() {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "hd glb declares {total} bytes but only {} are present",
            bytes.len()
        )));
    }
    let mut json: Option<Vec<u8>> = None;
    let mut bin: Vec<u8> = Vec::new();
    let mut at = 12usize;
    while at + 8 <= total {
        let chunk_len = u32_at(bytes, at)? as usize;
        let chunk_type = u32_at(bytes, at + 4)?;
        let start = at + 8;
        let end = start
            .checked_add(chunk_len)
            .ok_or_else(|| Error::new(ErrorKind::Limit).context("hd glb chunk length overflows"))?;
        let data = bytes.get(start..end).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context("hd glb chunk runs past the container")
        })?;
        match chunk_type {
            CHUNK_JSON => json = Some(data.to_vec()),
            CHUNK_BIN => bin = data.to_vec(),
            _ => {}
        }
        at = end;
    }
    let json =
        json.ok_or_else(|| Error::new(ErrorKind::Parse).context("hd glb has no JSON chunk"))?;
    Ok((json, bin))
}

fn check_schema(root: &Value) -> R<()> {
    let schema = root
        .get("asset")
        .and_then(|a| a.get("extras"))
        .and_then(|e| e.get("sf_schema"))
        .and_then(Value::as_str);
    match schema {
        Some(s) if s == HD_SCHEMA => Ok(()),
        Some(other) => Err(Error::new(ErrorKind::Schema)
            .context(format!("hd glb schema '{other}' is not '{HD_SCHEMA}'"))),
        None => {
            Err(Error::new(ErrorKind::Schema).context("hd glb carries no asset.extras.sf_schema"))
        }
    }
}

fn array<'a>(root: &'a Value, key: &str) -> R<&'a Vec<Value>> {
    root.get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context(format!("hd glb has no {key} array")))
}

fn attr(attrs: &Value, name: &str) -> R<usize> {
    attrs
        .get(name)
        .and_then(Value::as_u64)
        .map(|i| i as usize)
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context(format!("hd glb primitive has no {name} accessor"))
        })
}

fn prim_index(prim: &Value) -> R<usize> {
    prim.get("indices")
        .and_then(Value::as_u64)
        .map(|i| i as usize)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("hd glb primitive has no indices"))
}

/// The exact byte slice accessor `ai` reads from `bin`, with the tamper check that its
/// `count × component` (component = bytes per element) equals its bufferView's `byteLength`.
/// `views` and `accessors` are the parsed JSON chunk's arrays.
///
/// Fails with `Schema` when the accessor is out of range or lacks a bufferView/count, when its
/// view is absent or its length disagrees; `Limit` when the byte count or offset overflows;
/// `Parse` when the slice lies outside `bin`.
pub fn accessor_bytes<'a>(
    bin: &'a [u8],
    views: &[Value],
    accessors: &[Value],
    ai: usize,
    component: usize,
) -> R<&'a [u8]> {
    let acc = accessors.get(ai).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("hd glb accessor {ai} is out of range"))
    })?;
    let bvi = acc
        .get("bufferView")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("hd glb accessor has no bufferView"))?
        as usize;
    let count = acc
        .get("count")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("hd glb accessor has no count"))?
        as usize;
    let view = views.get(bvi).ok_or_else(|| {
        Error::new(ErrorKind::Schema)
            .context(format!("hd glb accessor {ai} bufferView {bvi} absent"))
    })?;
    let view_len = view.get("byteLength").and_then(Value::as_u64).unwrap_or(0) as usize;
    let view_off = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let expected = count.checked_mul(component).ok_or_else(|| {
        Error::new(ErrorKind::Limit).context("hd glb accessor byte count overflows")
    })?;
    if view_len != expected {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "hd glb accessor {ai} declares {count} elements ({expected} bytes) but its bufferView \
             holds {view_len}"
        )));
    }
    let end = view_off
        .checked_add(expected)
        .ok_or_else(|| Error::new(ErrorKind::Limit).context("hd glb accessor slice overflows"))?;
    bin.get(view_off..end).ok_or_else(|| {
        Error::new(ErrorKind::Parse).context(format!(
            "hd glb accessor {ai} slice {view_off}..{end} is out of the binary chunk"
        ))
    })
}

/// Reads accessor `ai` as `[f32; 3]` rows (positions or normals, 12 bytes per element).
///
/// Fails exactly as [`accessor_bytes`] does.
pub fn read_vec3(bin: &[u8], views: &[Value], accessors: &[Value], ai: usize) -> R<Vec<[f32; 3]>> {
    let bytes = accessor_bytes(bin, views, accessors, ai, 12)?;
    Ok(bytes
        .as_chunks::<12>()
        .0
        .iter()
        .map(|c| {
            [
                le_f32(c.get(0..4).unwrap_or_default()),
                le_f32(c.get(4..8).unwrap_or_default()),
                le_f32(c.get(8..12).unwrap_or_default()),
            ]
        })
        .collect())
}

/// Reads accessor `ai` as `[f32; 2]` rows (texture coordinates, 8 bytes per element).
///
/// Fails exactly as [`accessor_bytes`] does.
pub fn read_vec2(bin: &[u8], views: &[Value], accessors: &[Value], ai: usize) -> R<Vec<[f32; 2]>> {
    let bytes = accessor_bytes(bin, views, accessors, ai, 8)?;
    Ok(bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| {
            [
                le_f32(c.get(0..4).unwrap_or_default()),
                le_f32(c.get(4..8).unwrap_or_default()),
            ]
        })
        .collect())
}

/// Reads accessor `ai` as `u32` scalars (triangle indices, 4 bytes per element).
///
/// Fails exactly as [`accessor_bytes`] does.
pub fn read_u32(bin: &[u8], views: &[Value], accessors: &[Value], ai: usize) -> R<Vec<u32>> {
    let bytes = accessor_bytes(bin, views, accessors, ai, 4)?;
    Ok(bytes.as_chunks::<4>().0.iter().map(|c| le_u32(c)).collect())
}

/// Reads accessor `ai` as `[u8; 4]` rows (joint indices, 4 bytes per element).
///
/// Fails exactly as [`accessor_bytes`] does.
pub fn read_u8x4(bin: &[u8], views: &[Value], accessors: &[Value], ai: usize) -> R<Vec<[u8; 4]>> {
    let bytes = accessor_bytes(bin, views, accessors, ai, 4)?;
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| {
            [
                c.first().copied().unwrap_or(0),
                c.get(1).copied().unwrap_or(0),
                c.get(2).copied().unwrap_or(0),
                c.get(3).copied().unwrap_or(0),
            ]
        })
        .collect())
}

/// Reads accessor `ai` as `[f32; 4]` rows (skin weights, 16 bytes per element).
///
/// Fails exactly as [`accessor_bytes`] does.
pub fn read_f32x4(bin: &[u8], views: &[Value], accessors: &[Value], ai: usize) -> R<Vec<[f32; 4]>> {
    let bytes = accessor_bytes(bin, views, accessors, ai, 16)?;
    Ok(bytes
        .as_chunks::<16>()
        .0
        .iter()
        .map(|c| {
            [
                le_f32(c.get(0..4).unwrap_or_default()),
                le_f32(c.get(4..8).unwrap_or_default()),
                le_f32(c.get(8..12).unwrap_or_default()),
                le_f32(c.get(12..16).unwrap_or_default()),
            ]
        })
        .collect())
}

fn u32_at(bytes: &[u8], at: usize) -> R<u32> {
    let end = at
        .checked_add(4)
        .ok_or_else(|| Error::new(ErrorKind::Limit).context("hd glb offset overflows"))?;
    let slice = bytes
        .get(at..end)
        .ok_or_else(|| Error::new(ErrorKind::Parse).context("hd glb read past its end"))?;
    Ok(le_u32(slice))
}

fn le_u32(c: &[u8]) -> u32 {
    let mut a = [0u8; 4];
    for (i, slot) in a.iter_mut().enumerate() {
        if let Some(&b) = c.get(i) {
            *slot = b;
        }
    }
    u32::from_le_bytes(a)
}

fn le_f32(c: &[u8]) -> f32 {
    let mut a = [0u8; 4];
    for (i, slot) in a.iter_mut().enumerate() {
        if let Some(&b) = c.get(i) {
            *slot = b;
        }
    }
    f32::from_le_bytes(a)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::expect_used,
        clippy::unwrap_used,
        clippy::panic
    )]

    use super::*;

    fn sample() -> HdMesh {
        HdMesh {
            submeshes: vec![HdSubMesh {
                vertices: vec![
                    HdVertex {
                        position: [0.0, 0.0, 0.0],
                        normal: [0.0, 1.0, 0.0],
                        uv: [0.0, 0.0],
                    },
                    HdVertex {
                        position: [1.0, 0.0, 0.0],
                        normal: [0.0, 1.0, 0.0],
                        uv: [1.0, 0.0],
                    },
                    HdVertex {
                        position: [0.0, 0.0, 1.0],
                        normal: [0.0, 1.0, 0.0],
                        uv: [0.0, 1.0],
                    },
                ],
                indices: vec![0, 1, 2],
                texture: Some("nature_grass".to_string()),
                skin: None,
                file: None,
            }],
            bones: Vec::new(),
            bounds: ([0.0, 0.0, 0.0], [1.0, 0.0, 1.0]),
        }
    }

    #[test]
    fn the_topology_hash_knows_the_triangles_and_not_where_the_vertices_lie() {
        let hash = |a: &[u32], b: &[u32]| topology_hash([a, b]);
        let one = hash(&[0, 1, 2, 2, 1, 3], &[0, 1, 2]);
        assert_eq!(one, hash(&[0, 1, 2, 2, 1, 3], &[4, 5, 6]), "one buffer");
        assert_ne!(one, hash(&[0, 1, 2, 2, 3, 1], &[0, 1, 2]), "turned");
        assert_ne!(one, hash(&[0, 1, 2], &[2, 1, 3, 0, 1, 2]), "other cut");
    }

    #[test]
    fn the_places_on_the_files_polygons_round_trip_and_wrong_ones_are_refused() {
        let mut mesh = sample();
        let file = FilePolygons {
            triangles: vec![[2, 0, 1]],
            at: vec![([0, 0], 0), ([4, 8], 0), ([0, 12], 0)],
        };
        mesh.submeshes[0].file = Some(file.clone());
        let bytes = write_glb(&mesh);
        assert_eq!(read_glb(&bytes).unwrap(), mesh);
        for wrong in [
            (vec![[2, 0, 3]], file.at.clone()),
            (file.triangles.clone(), vec![([0, 0], 1); 3]),
            (file.triangles.clone(), vec![([7, 6], 0); 3]),
            (file.triangles.clone(), vec![([0, 0], 0); 2]),
        ] {
            let (triangles, at) = wrong;
            mesh.submeshes[0].file = Some(FilePolygons { triangles, at });
            assert!(read_glb(&write_glb(&mesh)).is_err());
        }
    }

    #[test]
    fn a_static_mesh_round_trips() {
        let mesh = sample();
        let bytes = write_glb(&mesh);
        let back = read_glb(&bytes).expect("read back");
        assert_eq!(back.submeshes.len(), 1);
        let sm = back.submeshes.first().expect("one submesh");
        assert_eq!(sm.indices, vec![0, 1, 2]);
        assert_eq!(sm.texture.as_deref(), Some("nature_grass"));
        assert_eq!(sm.vertices.len(), 3);
        assert_eq!(sm.vertices[1].position, [1.0, 0.0, 0.0]);
        assert_eq!(sm.vertices[2].uv, [0.0, 1.0]);
        assert!(sm.skin.is_none());
    }

    #[test]
    fn the_source_bounds_survive_the_round_trip() {
        // Bounds that differ from the HD extent: the reader must return the stored ones.
        let mut mesh = sample();
        mesh.bounds = ([-2.0, -1.0, -3.0], [4.0, 5.0, 6.0]);
        let back = read_glb(&write_glb(&mesh)).expect("read back");
        assert_eq!(back.bounds, mesh.bounds);
    }

    #[test]
    fn a_skinned_mesh_round_trips_its_bones() {
        let mut mesh = sample();
        mesh.bones = vec![
            HdBone {
                name: "Spine1".to_string(),
            },
            HdBone {
                name: "Head".to_string(),
            },
        ];
        if let Some(sm) = mesh.submeshes.first_mut() {
            sm.skin = Some(vec![
                HdSkin {
                    bone: [0, 1, 0, 0],
                    weight: [0.75, 0.25, 0.0, 0.0],
                };
                3
            ]);
        }
        let bytes = write_glb(&mesh);
        let back = read_glb(&bytes).expect("read back");
        assert_eq!(back.bones.len(), 2);
        assert_eq!(back.bones[1].name, "Head");
        let skin = back
            .submeshes
            .first()
            .and_then(|s| s.skin.as_ref())
            .expect("skin");
        assert_eq!(skin[0].bone, [0, 1, 0, 0]);
        assert_eq!(skin[0].weight, [0.75, 0.25, 0.0, 0.0]);
    }

    #[test]
    fn a_doctored_container_is_refused() {
        let bytes = write_glb(&sample());
        // Flip the magic: the header check must refuse it, not read garbage.
        let mut broken = bytes.clone();
        if let Some(b) = broken.get_mut(0) {
            *b = 0;
        }
        assert!(read_glb(&broken).is_err());
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The glTF 2.0 writer and reader shared by the mesh converters (`docs/FORMATS.md` §13).
//!
//! This module owns three things and nothing else:
//!
//! * [`GltfView`] — one exported asset: the glTF JSON, the raw binary blob it embeds, and the
//!   `warnings` the converter raised on the way through. The JSON is **self-contained**: the one
//!   buffer is embedded as a `data:…;base64,…` URI so [`dump_json`] alone round-trips it, and
//!   [`GltfView::buffers`] exposes the *same* bytes decoded for a caller that prefers to write an
//!   external `.bin` beside a `.gltf`.
//! * [`GltfBuilder`] — the low-level accumulator (one binary blob, a list of `bufferView`s and a
//!   list of `accessor`s) the two converters push attributes into. Every offset is 4-byte aligned
//!   and tightly packed, so `bufferView.byteLength == accessor.count × component size` holds
//!   exactly — which is what makes the reload's tamper check real.
//! * [`FidelityReport`] + [`fidelity_from_gltf`] — the conversion-contract measurement and the
//!   glTF→report reader half (the dual-path/reload equality the §13 table requires).
//!
//! **Winding is preserved, never flipped.** Triangles are emitted in exactly the order the source
//! stores them. SpellForce is left-handed; a standard Blender FBX export inverts that winding and
//! makes single-sided figures invisible (`AGENTS.md` §8), so this crate never reorders a corner.
//! [`FidelityReport`] records the left-handed sign *census* so the inversion minority is reported,
//! not corrected.

use serde_json::{json, Map, Value};
use sf_core::error::{Error, ErrorKind, R};

/// Written into every exported `asset.generator`, so an exported file names its producer.
pub const GENERATOR: &str = "sf-convert (OpenForce WP-15)";
/// The schema id stamped into every exported `extras.sf_schema` and asserted on reload.
pub const GLTF_SCHEMA: &str = "openforce.gltf.v1";

// glTF 2.0 enums we emit or read.
const TARGET_ELEMENT_ARRAY_BUFFER: u32 = 34_963;
const COMPTYPE_UBYTE: u32 = 5_121;
const COMPTYPE_UINT: u32 = 5_125;
const COMPTYPE_FLOAT: u32 = 5_126;

/// One exported asset. See the module comment for the self-contained/`.bin` relationship.
#[derive(Clone, Debug)]
pub struct GltfView {
    /// The glTF 2.0 JSON. Its single buffer is embedded as a base64 `data:` URI, and the file's
    /// source bounding box is recorded under `extras` and `meshes[0].extras`.
    pub gltf: Value,
    /// The decoded binary blob (`buffers[0]` of the JSON). Exactly the bytes the embedded
    /// `data:` URI carries, so a caller can write an external `.bin` if it prefers.
    pub buffers: Vec<Vec<u8>>,
    /// Non-fatal observations raised during conversion (e.g. a material-name heuristic miss, a
    /// submesh that carries live skin weights). A warning never changes the geometry.
    pub warnings: Vec<String>,
}

/// Pretty-print a [`Value`] deterministically.
///
/// `serde_json`'s default `Map` is a `BTreeMap`, so every object's keys are emitted in sorted
/// order and arrays keep their insertion order; the converters build in a fixed file order, so
/// two dumps of the same document are byte-identical. A [`Value`] built by this crate always
/// serialises, so the `Err` arm is unreachable in practice and falls back to empty rather than
/// panicking.
pub fn dump_json(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// The builder
// ---------------------------------------------------------------------------

/// The low-level accumulator. One binary blob, a list of `bufferView`s, a list of `accessor`s;
/// the caller assembles the rest of the glTF tree (`meshes`, `materials`, …) around them.
///
/// Fields are `pub(super)`-visible to the two converter modules in this crate; integration tests
/// never touch the builder directly — they use [`crate::msb_to_gltf`] and [`fidelity_from_gltf`].
#[derive(Default)]
pub(crate) struct GltfBuilder {
    pub(crate) bin: Vec<u8>,
    pub(crate) buffer_views: Vec<Value>,
    pub(crate) accessors: Vec<Value>,
}

impl GltfBuilder {
    /// Append a `bufferView` over `bytes` (4-byte aligned) and return its index.
    fn add_view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let byte_offset = self.bin.len();
        self.bin.extend_from_slice(bytes);
        let mut m = Map::new();
        m.insert("buffer".to_string(), json!(0));
        m.insert("byteOffset".to_string(), json!(byte_offset));
        m.insert("byteLength".to_string(), json!(bytes.len()));
        if let Some(t) = target {
            m.insert("target".to_string(), json!(t));
        }
        self.buffer_views.push(Value::Object(m));
        self.buffer_views.len().saturating_sub(1)
    }

    /// Append an `accessor` over `view_idx` and return its index.
    #[allow(clippy::too_many_arguments)]
    fn add_accessor(
        &mut self,
        view_idx: usize,
        component_type: u32,
        atype: &str,
        count: usize,
        normalized: bool,
        minmax: Option<(Vec<f64>, Vec<f64>)>,
    ) -> usize {
        let mut m = Map::new();
        m.insert("bufferView".to_string(), json!(view_idx));
        m.insert("componentType".to_string(), json!(component_type));
        m.insert("count".to_string(), json!(count));
        m.insert("type".to_string(), json!(atype));
        if normalized {
            m.insert("normalized".to_string(), json!(true));
        }
        if let Some((mn, mx)) = minmax {
            m.insert("min".to_string(), json!(mn));
            m.insert("max".to_string(), json!(mx));
        }
        self.accessors.push(Value::Object(m));
        self.accessors.len().saturating_sub(1)
    }

    /// POSITION/NORMAL — `f32 × 3`, with the min/max the glTF spec requires for POSITION.
    pub(crate) fn push_f32_vec3(
        &mut self,
        rows: &[[f32; 3]],
        target: Option<u32>,
        with_minmax: bool,
    ) -> usize {
        let mut bytes = Vec::with_capacity(rows.len().saturating_mul(12));
        for r in rows {
            for &c in r {
                bytes.extend_from_slice(&c.to_le_bytes());
            }
        }
        let view = self.add_view(&bytes, target);
        let minmax = with_minmax.then(|| min_max_vec3(rows));
        self.add_accessor(view, COMPTYPE_FLOAT, "VEC3", rows.len(), false, minmax)
    }

    /// TEXCOORD_0 — `f32 × 2`. No min/max (only POSITION requires it).
    pub(crate) fn push_f32_vec2(&mut self, rows: &[[f32; 2]], target: Option<u32>) -> usize {
        let mut bytes = Vec::with_capacity(rows.len().saturating_mul(8));
        for r in rows {
            for &c in r {
                bytes.extend_from_slice(&c.to_le_bytes());
            }
        }
        let view = self.add_view(&bytes, target);
        self.add_accessor(view, COMPTYPE_FLOAT, "VEC2", rows.len(), false, None)
    }

    /// JOINTS_0 / WEIGHTS_0 — `u8 × 4`. `normalized` is false for joint indices, true for the
    /// quantised skin weights (the shader divides by 255, exactly the glTF skinning convention).
    pub(crate) fn push_ubyte_vec4(
        &mut self,
        rows: &[[u8; 4]],
        target: Option<u32>,
        normalized: bool,
    ) -> usize {
        let mut bytes = Vec::with_capacity(rows.len().saturating_mul(4));
        for r in rows {
            bytes.extend_from_slice(r);
        }
        let view = self.add_view(&bytes, target);
        self.add_accessor(view, COMPTYPE_UBYTE, "VEC4", rows.len(), normalized, None)
    }

    /// Indices — the source's `u16` corners widened to `u32` (the §8 rule: indices stay `u32` in
    /// glTF, but a submesh over the 65,535-vertex cap is refused upstream). Order is preserved,
    /// so the winding is untouched.
    pub(crate) fn push_indices(&mut self, corners: &[[u16; 3]]) -> usize {
        let mut bytes = Vec::with_capacity(corners.len().saturating_mul(12));
        for tri in corners {
            for &idx in tri {
                bytes.extend_from_slice(&(u32::from(idx)).to_le_bytes());
            }
        }
        let count = corners.len().saturating_mul(3);
        let view = self.add_view(&bytes, Some(TARGET_ELEMENT_ARRAY_BUFFER));
        self.add_accessor(view, COMPTYPE_UINT, "SCALAR", count, false, None)
    }

    /// Indices from `u32` corners (the `.msh` path stores them as `usize` after validation).
    pub(crate) fn push_indices_u32(&mut self, corners: &[[u32; 3]]) -> usize {
        let mut bytes = Vec::with_capacity(corners.len().saturating_mul(12));
        for tri in corners {
            for &idx in tri {
                bytes.extend_from_slice(&idx.to_le_bytes());
            }
        }
        let count = corners.len().saturating_mul(3);
        let view = self.add_view(&bytes, Some(TARGET_ELEMENT_ARRAY_BUFFER));
        self.add_accessor(view, COMPTYPE_UINT, "SCALAR", count, false, None)
    }

    /// The `buffers` array: one buffer, its length, and the embedded base64 `data:` URI.
    pub(crate) fn build_buffers(&self) -> Value {
        let uri = format!(
            "data:application/octet-stream;base64,{}",
            sf_map::base64::encode(&self.bin)
        );
        json!([{ "byteLength": self.bin.len() as u64, "uri": uri }])
    }
}

/// The per-axis min/max of a set of positions, as the `Vec<f64>` pair glTF accessors take.
/// An empty set is `[0,0,0]` rather than the infinities the search started from. Shared by the
/// `.msh` converter for its bounding box.
pub(crate) fn min_max_vec3(rows: &[[f32; 3]]) -> (Vec<f64>, Vec<f64>) {
    if rows.is_empty() {
        return (vec![0.0, 0.0, 0.0], vec![0.0, 0.0, 0.0]);
    }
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
    let to_v = |a: [f32; 3]| a.iter().map(|&v| v as f64).collect::<Vec<f64>>();
    (to_v(min), to_v(max))
}

// ---------------------------------------------------------------------------
// The fidelity report, and the glTF → report reader half
// ---------------------------------------------------------------------------

/// The conversion-contract measurement: the four quantities `docs/FORMATS.md` §13 says to
/// compare, plus the left-handed winding census and two reference counts.
///
/// **`bbox_min`/`bbox_max` are the *source* bounding box** — the MSB trailer, or the `.msh`
/// vertex extent — carried verbatim through the export in `extras`, *not* recomputed from the
/// accessor `min`/`max` (which are only ever the vertices actually present, a subset of the
/// trailer box). Comparing the carried box, not the accessor box, is what makes the reload
/// equality honest against the source the audit pins.
#[derive(Clone, Debug, PartialEq)]
pub struct FidelityReport {
    /// `"msb"` for a report measured from the source document, `"gltf"` for one read back from
    /// an export. The two are equal on every field *except* this label.
    pub source: String,
    /// One per source submesh / glTF primitive.
    pub submeshes: usize,
    /// The triangle (index / 3) count.
    pub triangles: usize,
    /// One material per submesh — the 206-byte source blocks map 1:1 onto glTF materials, so
    /// this equals `submeshes`; the reload asserts the glTF `materials` array really is that long.
    pub materials: usize,
    pub bbox_min: [f32; 3],
    pub bbox_max: [f32; 3],
    /// Winding sign census: `dot(vertexNormal, (v1−v0)×(v2−v0)) < 0` is the left-handed front
    /// face. The corpus is ~98.45 % left-handed; the ~1.5 % inverted minority is reported here,
    /// never flipped.
    pub left_handed_triangles: u64,
    pub inverted_triangles: u64,
    pub undetermined_triangles: u64,
    /// Total vertices carried (reference count; not one of the four compared quantities, because
    /// the rewrite's exporter quantises and dedupes vertices so a raw vertex count never
    /// matches — `docs/FORMATS.md` §13).
    pub vertices: u64,
    /// Submeshes whose vertices carry per-vertex skin weights (not the `ff ff ff ff` static
    /// sentinel). Reference count; drives the `JOINTS_0`/`WEIGHTS_0` warning.
    pub skinned_submeshes: usize,
}

impl FidelityReport {
    /// Quantitative equality — every field *except* `source`. This is the conversion contract:
    /// a report read back from an export must match the report measured from its source.
    pub fn matches(&self, other: &FidelityReport) -> bool {
        self.submeshes == other.submeshes
            && self.triangles == other.triangles
            && self.materials == other.materials
            && same3(&self.bbox_min, &other.bbox_min)
            && same3(&self.bbox_max, &other.bbox_max)
            && self.left_handed_triangles == other.left_handed_triangles
            && self.inverted_triangles == other.inverted_triangles
            && self.undetermined_triangles == other.undetermined_triangles
            && self.vertices == other.vertices
            && self.skinned_submeshes == other.skinned_submeshes
    }
}

/// Bit-exact `f32` equality — `-0.0` vs `0.0` must not fake a match (mirrors
/// `sf_assets::msb::same`).
fn same3(a: &[f32; 3], b: &[f32; 3]) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| x.to_bits() == y.to_bits())
}

// Small left-handed-geometry helpers for the reload's winding recompute. Standard vector maths,
// destructured (never `v[0]`, which the workspace's `indexing_slicing` lint denies) — the same
// form `sf_assets::msb` uses, so an export is classified exactly as the source audit classifies.
fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    [ax - bx, ay - by, az - bz]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    ax * bx + ay * by + az * bz
}

/// Read a [`FidelityReport`] back from an exported glTF [`Value`] — the reload half of the
/// conversion contract.
///
/// Everything is re-derived from the actual bytes: `submeshes` from the primitives, `triangles`
/// from the index accessors, `materials` from the `materials` array, the bounding box from the
/// `sf_source_bbox` extras, and the winding census from the decoded POSITION/NORMAL/index data.
/// The **tamper check** is the reason this is a real reader and not a re-labeller: for every
/// accessor it recomputes `count × component size` and requires the `bufferView` to hold exactly
/// that many bytes, so a dump with a doctored `count` is refused rather than silently accepted.
pub fn fidelity_from_gltf(v: &Value) -> R<FidelityReport> {
    let accessors = v
        .get("accessors")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("gltf has no accessors array"))?;
    let buffer_views = v
        .get("bufferViews")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("gltf has no bufferViews array"))?;
    let buffers = v
        .get("buffers")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("gltf has no buffers array"))?;

    // Decode every buffer we might touch (this crate emits exactly one, embedded as base64).
    let mut decoded: Vec<Vec<u8>> = Vec::with_capacity(buffers.len());
    for (i, b) in buffers.iter().enumerate() {
        decoded.push(decode_embedded_buffer(b, i)?);
    }

    let meshes = v
        .get("meshes")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("gltf has no meshes array"))?;
    let materials = v.get("materials").and_then(Value::as_array);

    let mut report = FidelityReport {
        source: "gltf".to_string(),
        submeshes: 0,
        triangles: 0,
        materials: materials.map_or(0, Vec::len),
        bbox_min: [0.0; 3],
        bbox_max: [0.0; 3],
        left_handed_triangles: 0,
        inverted_triangles: 0,
        undetermined_triangles: 0,
        vertices: 0,
        skinned_submeshes: 0,
    };

    // The carried source bounding box (glTF recompute would only see a subset).
    read_bbox_extras(v, &mut report.bbox_min, &mut report.bbox_max)?;

    for mesh in meshes {
        let prims = mesh
            .get("primitives")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema).context("a gltf mesh has no primitives array")
            })?;
        for prim in prims {
            report.submeshes = report.submeshes.saturating_add(1);
            if let Some(mat) = prim.get("material").and_then(Value::as_u64) {
                if mat as usize >= report.materials {
                    return Err(Error::new(ErrorKind::Schema).context(format!(
                        "primitive references material {mat} but only {} materials exist",
                        report.materials
                    )));
                }
            }
            let attrs = prim.get("attributes").ok_or_else(|| {
                Error::new(ErrorKind::Schema).context("a gltf primitive has no attributes")
            })?;
            let idx_acc = prim.get("indices").and_then(Value::as_u64).ok_or_else(|| {
                Error::new(ErrorKind::Schema).context("a gltf primitive has no indices accessor")
            })? as usize;

            let positions = read_vec3_accessor(
                &decoded,
                buffer_views,
                accessors,
                accessor_of(attrs, "POSITION")?,
            )?;
            let has_normals = attrs.get("NORMAL").is_some();
            let normals = if has_normals {
                read_vec3_accessor(
                    &decoded,
                    buffer_views,
                    accessors,
                    accessor_of(attrs, "NORMAL")?,
                )?
            } else {
                Vec::new()
            };
            let indices = read_u32_accessor(&decoded, buffer_views, accessors, idx_acc)?;

            report.vertices = report.vertices.saturating_add(positions.len() as u64);
            report.triangles = report.triangles.saturating_add(indices.len() / 3);
            classify_winding(
                &positions,
                &normals,
                has_normals,
                &indices,
                &mut report.left_handed_triangles,
                &mut report.inverted_triangles,
                &mut report.undetermined_triangles,
            );
        }
    }

    Ok(report)
}

/// Look up an accessor index by attribute name, with a named error when it is missing.
fn accessor_of(attrs: &Value, name: &str) -> R<usize> {
    attrs
        .get(name)
        .and_then(Value::as_u64)
        .map(|i| i as usize)
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!("primitive has no {name} accessor"))
        })
}

/// Decode one embedded (`data:…;base64,…`) buffer. External buffers are not supported on the
/// reload path, and refusing loudly is better than reading nothing.
fn decode_embedded_buffer(b: &Value, i: usize) -> R<Vec<u8>> {
    let uri = b.get("uri").and_then(Value::as_str).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!(
            "buffer {i} has no uri (external .bin not supported on reload)"
        ))
    })?;
    let comma = uri.find(',').ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("buffer {i} uri is not a data: URI"))
    })?;
    let meta = uri.get(..comma).unwrap_or_default();
    if !meta.contains("base64") {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "buffer {i} uri is not base64-encoded (found {meta:?})"
        )));
    }
    let body = uri.get(comma.saturating_add(1)..).unwrap_or_default();
    sf_map::base64::decode(body).map_err(|e| e.context(format!("decode buffer {i} data uri")))
}

/// The byte length of one element for a glTF `componentType`.
fn component_size(ct: u64) -> Option<usize> {
    match ct {
        5120 | 5121 => Some(1), // BYTE | UNSIGNED_BYTE
        5122 | 5123 => Some(2), // SHORT | UNSIGNED_SHORT
        5125 | 5126 => Some(4), // UNSIGNED_INT | FLOAT
        _ => None,
    }
}

/// The number of components in a glTF accessor `type`.
fn type_count(t: &str) -> Option<usize> {
    match t {
        "SCALAR" => Some(1),
        "VEC2" => Some(2),
        "VEC3" => Some(3),
        "VEC4" => Some(4),
        _ => None,
    }
}

/// The exact byte slice one accessor reads out of its buffer, with the tamper check enforced.
fn accessor_bytes<'a>(
    decoded: &'a [Vec<u8>],
    buffer_views: &[Value],
    accessors: &[Value],
    ai: usize,
) -> R<&'a [u8]> {
    let acc = accessors.get(ai).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("accessor {ai} is out of range"))
    })?;
    let bvi = acc
        .get("bufferView")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!("accessor {ai} has no bufferView"))
        })? as usize;
    let count = acc.get("count").and_then(Value::as_u64).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("accessor {ai} has no count"))
    })? as usize;
    let ct = acc
        .get("componentType")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!("accessor {ai} has no componentType"))
        })?;
    let ty = acc.get("type").and_then(Value::as_str).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("accessor {ai} has no type"))
    })?;
    let csz = component_size(ct).ok_or_else(|| {
        Error::new(ErrorKind::Schema)
            .context(format!("accessor {ai} has unknown componentType {ct}"))
    })?;
    let tcnt = type_count(ty).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("accessor {ai} has unknown type {ty}"))
    })?;
    let expected = count
        .checked_mul(csz)
        .and_then(|n| n.checked_mul(tcnt))
        .ok_or_else(|| {
            Error::new(ErrorKind::Limit)
                .context(format!("accessor {ai} count arithmetic overflows"))
        })?;

    let view = buffer_views.get(bvi).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!(
            "accessor {ai} references out-of-range bufferView {bvi}"
        ))
    })?;
    let view_len = view.get("byteLength").and_then(Value::as_u64).unwrap_or(0) as usize;
    // The tamper check: the declared count must account for exactly the bytes the bufferView
    // holds. A dump with a doctored `count` is refused here, not silently repaired.
    if view_len != expected {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "accessor {ai} declares count {count} ({ty}/{ct} = {expected} bytes) but its \
             bufferView holds {view_len} bytes"
        )));
    }
    let view_off = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let acc_off = acc.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let start = view_off
        .checked_add(acc_off)
        .ok_or_else(|| Error::new(ErrorKind::Limit).context("accessor start offset overflow"))?;
    let end = start
        .checked_add(expected)
        .ok_or_else(|| Error::new(ErrorKind::Limit).context("accessor end offset overflow"))?;
    let buf = decoded.first().ok_or_else(|| {
        Error::new(ErrorKind::Schema).context("gltf has no decodable buffer but has accessors")
    })?;
    buf.get(start..end).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!(
            "accessor {ai} slice {start}..{end} is out of buffer bounds"
        ))
    })
}

fn read_vec3_accessor(
    decoded: &[Vec<u8>],
    buffer_views: &[Value],
    accessors: &[Value],
    ai: usize,
) -> R<Vec<[f32; 3]>> {
    let bytes = accessor_bytes(decoded, buffer_views, accessors, ai)?;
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

fn read_u32_accessor(
    decoded: &[Vec<u8>],
    buffer_views: &[Value],
    accessors: &[Value],
    ai: usize,
) -> R<Vec<u32>> {
    let bytes = accessor_bytes(decoded, buffer_views, accessors, ai)?;
    Ok(bytes.as_chunks::<4>().0.iter().map(|c| le_u32(c)).collect())
}

/// A little-endian `f32` from up to four bytes (never panics; missing bytes read as `0`).
fn le_f32(c: &[u8]) -> f32 {
    let mut a = [0u8; 4];
    for (i, slot) in a.iter_mut().enumerate() {
        if let Some(&b) = c.get(i) {
            *slot = b;
        }
    }
    f32::from_le_bytes(a)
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

/// Read `meshes[0].extras.sf_source_bbox_min/max`, or the top-level `extras` fallback, into the
/// report's box. A missing box is an error — the export always records it.
fn read_bbox_extras(v: &Value, min: &mut [f32; 3], max: &mut [f32; 3]) -> R<()> {
    let extras = v
        .get("meshes")
        .and_then(Value::as_array)
        .and_then(|m| m.first())
        .and_then(|m| m.get("extras"));
    let read = |key: &str| -> Option<[f32; 3]> {
        extras
            .and_then(|e| e.get(key))
            .and_then(Value::as_array)
            .map(|a| {
                let g = |i: usize| a.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                [g(0), g(1), g(2)]
            })
    };
    match (read("sf_source_bbox_min"), read("sf_source_bbox_max")) {
        (Some(lo), Some(hi)) => {
            *min = lo;
            *max = hi;
            Ok(())
        }
        _ => Err(Error::new(ErrorKind::Schema)
            .context("gltf carries no sf_source_bbox in meshes[0].extras")
            .context("the conversion export always records the source bounding box")),
    }
}

/// Classify every triangle's winding, exactly as `sf_assets::msb`'s audit does. When the export
/// carried no normals (the `.msh` path has none), every triangle is `undetermined` rather than
/// guessed.
fn classify_winding(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    has_normals: bool,
    indices: &[u32],
    left: &mut u64,
    inverted: &mut u64,
    undetermined: &mut u64,
) {
    if !has_normals {
        *undetermined = undetermined.saturating_add((indices.len() / 3) as u64);
        return;
    }
    for tri in indices.as_chunks::<3>().0 {
        let (Some(&ia), Some(&ib), Some(&ic)) = (tri.first(), tri.get(1), tri.get(2)) else {
            *undetermined = undetermined.saturating_add(1);
            continue;
        };
        let (pa, pb, pc) = (
            positions.get(ia as usize),
            positions.get(ib as usize),
            positions.get(ic as usize),
        );
        let na = normals.get(ia as usize);
        if let (Some(pa), Some(pb), Some(pc), Some(na)) = (pa, pb, pc, na) {
            let e1 = sub3(*pb, *pa);
            let e2 = sub3(*pc, *pa);
            let d = dot3(*na, cross3(e1, e2));
            match d.partial_cmp(&0.0) {
                Some(std::cmp::Ordering::Less) => *left = left.saturating_add(1),
                Some(std::cmp::Ordering::Greater) => *inverted = inverted.saturating_add(1),
                _ => *undetermined = undetermined.saturating_add(1),
            }
        } else {
            *undetermined = undetermined.saturating_add(1);
        }
    }
}

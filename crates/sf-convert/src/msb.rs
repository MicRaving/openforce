// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.msb` → glTF converter (`docs/FORMATS.md` §13 MSB row).
//!
//! One [`sf_assets::MsbDocument`] becomes one glTF file: a single mesh whose **primitive count
//! equals the submesh count**, one glTF material per submesh, and POSITION/NORMAL/TEXCOORD_0/
//! JOINTS_0/WEIGHTS_0 accessors plus a `u32` index accessor per primitive.
//!
//! ## The §13 fidelity contract
//!
//! The rewrite's glTF exporter quantises positions and dedupes vertices, so a raw vertex count
//! never matches the source and **must not be compared**. The four quantities that *are*
//! compared are submesh count, triangle count, material count and the bounding box, and both
//! [`fidelity`] (source) and [`crate::fidelity_from_gltf`] (export) measure exactly those, plus
//! the winding census. [`FidelityReport::matches`] is the dual-path equality between them.
//!
//! ## Preserved, never invented
//!
//! The **206-byte material block stays opaque**: its interior is E-10 (unknown), so it is carried
//! verbatim as base64 in each material's `extras.sf_material_block_b64`, and the material *name*
//! is the documented first-printable-run heuristic of [`sf_assets::msb`], labelled as a heuristic
//! (`sf_material_name_heuristic` + `sf_note`). No offset inside the block is claimed.
//!
//! ## The gates (`AGENTS.md`, rule "No panics on input")
//!
//! A source submesh over the 65,535-vertex cap is **refused** with a clear error naming the cap
//! and the original engine's own reason — the §8 content-compat rule, held even though glTF could
//! represent a larger index. A non-finite float or an index past its vertex list is refused
//! too, never silently repaired. The winding is **never flipped**: corners are emitted in source
//! order, so an inverted submesh exports inverted and is reported, not corrected.

use serde_json::{json, Map, Value};
use sf_assets::msb::MAX_VERTICES;
use sf_assets::MsbDocument;
use sf_core::error::{Error, ErrorKind, R};

use crate::gltf::{FidelityReport, GltfBuilder, GltfView, GENERATOR, GLTF_SCHEMA};

/// Measure a source [`MsbDocument`]: the §13 four quantities, the winding census, and two
/// reference counts.
///
/// The hard invariants come from [`MsbDocument::audit`], so the numbers here are the same ones
/// the `sf-assets` corpus census pins (11,179 submeshes / 2,648,027 triangles over 5,861 files).
/// `materials` is the submesh count — one 206-byte block per submesh maps 1:1 onto a glTF
/// material. `bbox` is the file's trailer, the same box the audit checks containment against.
pub fn fidelity(doc: &MsbDocument) -> FidelityReport {
    let audit = doc.audit();
    let (min, max) = doc.bounding_box;
    let skinned = doc
        .submeshes
        .iter()
        .filter(|sm| sm.vertices.iter().any(|v| !v.is_static_weighted()))
        .count();
    FidelityReport {
        source: "msb".to_string(),
        submeshes: audit.submeshes,
        triangles: audit.triangles as usize,
        materials: audit.submeshes,
        bbox_min: min,
        bbox_max: max,
        left_handed_triangles: audit.triangles_left_handed,
        inverted_triangles: audit.triangles_inverted,
        undetermined_triangles: audit.triangles_undetermined,
        vertices: audit.vertices,
        skinned_submeshes: skinned,
    }
}

/// Convert one `.msb` document to glTF (node and mesh named `"msb"`; see [`msb_to_gltf_named`]).
pub fn msb_to_gltf(doc: &MsbDocument) -> R<GltfView> {
    msb_to_gltf_named(doc, "msb")
}

/// Parse an in-memory `.msb` image and convert it. The `.msb` end of the converter's real entry
/// point, so a truncated file is refused here at the parse step rather than reaching the export.
pub fn msb_bytes_to_gltf(bytes: &[u8]) -> R<GltfView> {
    let doc = MsbDocument::parse(bytes)?;
    msb_to_gltf(&doc)
}

/// Convert one `.msb` document to glTF, naming the single node and mesh `name`.
pub fn msb_to_gltf_named(doc: &MsbDocument, name: &str) -> R<GltfView> {
    let mut builder = GltfBuilder::default();
    let mut primitives: Vec<Value> = Vec::with_capacity(doc.submeshes.len());
    let mut materials: Vec<Value> = Vec::with_capacity(doc.submeshes.len());
    let mut warnings: Vec<String> = Vec::new();

    for (i, sm) in doc.submeshes.iter().enumerate() {
        // Gate 1 — the 16-bit index cap, refused with the original engine's own reason (§8).
        if sm.vertices.len() > MAX_VERTICES as usize {
            return Err(Error::new(ErrorKind::Limit)
                .context(format!(
                    "submesh {i}: vertexCount {} exceeds the 16-bit index cap {MAX_VERTICES} \
                     (REB_Mesh::Reconstruct refuses a meshbuffer with index > U16_MAX)",
                    sm.vertices.len()
                ))
                .context("the glTF export preserves the original pipeline's limit, not glTF's"));
        }
        // Gate 2 — a non-finite coordinate must never reach a renderer or the JSON (NaN is not
        // valid JSON either). Measured 0 occurrences across the whole corpus.
        for (v, vertex) in sm.vertices.iter().enumerate() {
            if !vertex.is_finite() {
                return Err(Error::new(ErrorKind::Schema).context(format!(
                    "submesh {i} vertex {v}: a non-finite float in position, normal or uv"
                )));
            }
        }
        // Gate 3 — every triangle index must name a vertex that exists.
        for (t, tri) in sm.triangles.iter().enumerate() {
            for (slot, &idx) in tri.indices.iter().enumerate() {
                if idx as usize >= sm.vertices.len() {
                    return Err(Error::new(ErrorKind::Schema).context(format!(
                        "submesh {i} triangle {t}: index {idx} (slot {slot}) >= vertexCount {}",
                        sm.vertices.len()
                    )));
                }
            }
        }

        let positions: Vec<[f32; 3]> = sm.vertices.iter().map(|v| v.position).collect();
        let normals: Vec<[f32; 3]> = sm.vertices.iter().map(|v| v.normal).collect();
        let uvs: Vec<[f32; 2]> = sm.vertices.iter().map(|v| v.uv).collect();
        let joints: Vec<[u8; 4]> = sm.vertices.iter().map(|v| v.bone_indices).collect();
        let weights: Vec<[u8; 4]> = sm.vertices.iter().map(|v| v.weights).collect();

        let a_pos = builder.push_f32_vec3(&positions, None, true);
        let a_norm = builder.push_f32_vec3(&normals, None, false);
        let a_uv = builder.push_f32_vec2(&uvs, None);
        let a_joints = builder.push_ubyte_vec4(&joints, None, false);
        let a_weights = builder.push_ubyte_vec4(&weights, None, true);
        // Corners in source order — widened u16 → u32 by the builder, winding untouched.
        let triples: Vec<[u16; 3]> = sm.triangles.iter().map(|t| t.indices).collect();
        let a_idx = builder.push_indices(&triples);

        let mut attrs = Map::new();
        attrs.insert("POSITION".to_string(), json!(a_pos));
        attrs.insert("NORMAL".to_string(), json!(a_norm));
        attrs.insert("TEXCOORD_0".to_string(), json!(a_uv));
        attrs.insert("JOINTS_0".to_string(), json!(a_joints));
        attrs.insert("WEIGHTS_0".to_string(), json!(a_weights));

        let mut prim = Map::new();
        prim.insert("attributes".to_string(), Value::Object(attrs));
        prim.insert("indices".to_string(), json!(a_idx));
        // glTF defaults `mode` to 4 (TRIANGLES); recorded explicitly for a reader that skips it.
        prim.insert("mode".to_string(), json!(4));
        prim.insert("material".to_string(), json!(i));
        primitives.push(Value::Object(prim));

        materials.push(build_msb_material(i, sm, &sm.material_raw, &mut warnings));
    }

    let (bmin, bmax) = doc.bounding_box;
    let gltf = json!({
        "asset": { "version": "2.0", "generator": GENERATOR, "source": "msb" },
        "extras": {
            "sf_schema": GLTF_SCHEMA,
            "sf_submesh_count": doc.submeshes.len(),
            "sf_note":
                "positions/normals/uv/weights/bones are carried verbatim from the corrected \
                 40-byte vertex; the 206-byte material block is opaque (E-10) and preserved as \
                 base64 in each material's extras; the material name is the first-printable-run \
                 heuristic, not a decoded field; left-handed winding is preserved (corner order \
                 never flipped).",
        },
        "scene": 0,
        "scenes": [ { "nodes": [0] } ],
        "nodes": [ { "mesh": 0, "name": name } ],
        "meshes": [ {
            "name": name,
            "primitives": primitives,
            "extras": {
                "sf_source_bbox_min": bmin,
                "sf_source_bbox_max": bmax,
            },
        } ],
        "materials": materials,
        "accessors": builder.accessors,
        "bufferViews": builder.buffer_views,
        "buffers": builder.build_buffers(),
    });

    Ok(GltfView {
        gltf,
        buffers: vec![builder.bin],
        warnings,
    })
}

/// Build one glTF material for a submesh: the opaque block as base64, the labelled heuristic
/// name, and a placeholder PBR block (the block's interior is unknown, so no colour is claimed).
fn build_msb_material(
    i: usize,
    sm: &sf_assets::SubMesh,
    raw: &[u8],
    warnings: &mut Vec<String>,
) -> Value {
    let block_b64 = sf_map::base64::encode(raw);
    let name = sm.material_name();
    let mut extras = Map::new();
    extras.insert("sf_material_block_b64".to_string(), json!(block_b64));
    extras.insert("sf_material_name_heuristic".to_string(), json!(name));
    extras.insert(
        "sf_note".to_string(),
        json!(
            "MSB submesh material block: 206 bytes, base64 RFC 4648. The interior is unknown \
             (E-10); only the leading 00 02 tag is proven, so the whole block is preserved \
             verbatim and never re-interpreted. The name is the first-printable-run heuristic of \
             sf_assets::msb, NOT a decoded field."
        ),
    );
    match name {
        Some(_) => {}
        None => warnings.push(
            "a material block yielded no printable-run name (heuristic miss; E-10)".to_string(),
        ),
    }
    if sm.vertices.iter().any(|v| !v.is_static_weighted()) {
        warnings.push(
            "a submesh carries per-vertex skin weights (JOINTS_0/WEIGHTS_0 are live)".to_string(),
        );
    }
    json!({
        "name": name,
        "pbrMetallicRoughness": {
            "baseColorFactor": [1.0, 1.0, 1.0, 1.0],
            "metallicFactor": 0.0,
            "roughnessFactor": 1.0,
        },
        "extras": Value::Object(extras),
        "_sf_submesh": i,
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::gltf::{dump_json, fidelity_from_gltf};
    use sf_assets::MeshTriangle;

    /// One left-handed triangle: normal `(0,-1,0)` over corners whose `(v1−v0)×(v2−v0)` points
    /// `+Y`, so `dot(normal, cross) < 0` — the left-handed front face, exactly `box.msb`'s sense.
    pub(crate) fn left_handed_doc(corners: [u16; 3]) -> MsbDocument {
        use sf_assets::{MeshVertex, SubMesh};
        let v = |p: [f32; 3], b: [u8; 4]| MeshVertex {
            position: p,
            normal: [0.0, -1.0, 0.0],
            weights: [0xff, 0xff, 0xff, 0xff],
            uv: [0.0, 0.0],
            bone_indices: b,
        };
        let sm = SubMesh {
            vertices: vec![
                v([0.0, 0.0, 0.0], [0, 0, 0, 0]),
                v([1.0, 0.0, 0.0], [1, 0, 0, 0]),
                v([0.0, 0.0, -1.0], [2, 0, 0, 0]),
            ],
            triangles: vec![MeshTriangle {
                indices: corners,
                control: 0,
            }],
            material_raw: vec![0x00, 0x02, b'g', b'l', b'o', b'w'],
        };
        MsbDocument {
            submeshes: vec![sm],
            bounding_box: ([0.0, 0.0, -1.0], [1.0, 0.0, 0.0]),
        }
    }

    #[test]
    fn a_left_handed_triangle_exports_one_primitive_and_reloads_to_the_same_report() {
        let doc = left_handed_doc([0, 1, 2]);
        let f = fidelity(&doc);
        assert_eq!(f.submeshes, 1);
        assert_eq!(f.triangles, 1);
        assert_eq!(f.materials, 1);
        assert_eq!(
            f.left_handed_triangles, 1,
            "corner order 0,1,2 is left-handed"
        );
        assert_eq!(f.inverted_triangles, 0);

        let view = msb_to_gltf(&doc).expect("export");
        let dumped = dump_json(&view.gltf);
        let reloaded: serde_json::Value = serde_json::from_str(&dumped).expect("parse dump");
        let back = fidelity_from_gltf(&reloaded).expect("reload");
        assert!(f.matches(&back), "source {f:?} must match reload {back:?}");
        assert_eq!(
            back.left_handed_triangles, 1,
            "winding survives the round-trip"
        );
        // Determinism: two dumps are byte-identical.
        assert_eq!(dumped, dump_json(&view.gltf));
    }

    #[test]
    fn an_inverted_corner_order_exports_inverted_and_is_reported_not_flipped() {
        // The winding guard in miniature: reversing the corners (0,1,2 → 2,1,0) makes the very
        // same geometry wound against its normal, and the export must carry it through
        // unflipped — reported as `inverted`, never silently corrected.
        let doc = left_handed_doc([2, 1, 0]);
        let f = fidelity(&doc);
        assert_eq!(f.inverted_triangles, 1);
        assert_eq!(f.left_handed_triangles, 0);

        let view = msb_to_gltf(&doc).expect("export must succeed, not refuse");
        // The exported index accessor still reads 2,1,0 (source order, unflipped).
        let reloaded: serde_json::Value =
            serde_json::from_str(&dump_json(&view.gltf)).expect("parse dump");
        let back = fidelity_from_gltf(&reloaded).expect("reload");
        assert_eq!(
            back.inverted_triangles, 1,
            "the inverted winding survives the export"
        );
        assert!(f.matches(&back));
    }
}

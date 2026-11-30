// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.msh` → glTF converter (`docs/FORMATS.md` §13, the animation/mesh family `§9`).
//!
//! The Krass text mesh carries geometry the MSB reader does not — texture coordinates per
//! **polygon corner** rather than per vertex — and no normals. glTF wants per-vertex UVs, so the
//! export performs the one transform that is faithful rather than lossy: each polygon corner
//! becomes its own vertex (`position` of the referenced `V<n>`, `uv` of that corner), and the
//! polygons keep their material grouping as primitives. Triangle order and corner order are
//! preserved, so the left-handed winding is untouched (there are no normals to classify it
//! against, so the reload reports every triangle as `undetermined` rather than guessing).
//!
//! ## Materials stay typed
//!
//! Unlike the opaque 206-byte MSB block, a Krass material is already typed: `Name` and its
//! `[Map_*]` blocks. Those are carried directly (no base64 needed), and the physical `Diffuse`
//! line is *not* one of them — it stays a gap, documented, because the reader keeps it only as an
//! untyped line inside `MshDocument`'s byte-exact re-encode.
//!
//! ## Gate
//!
//! A polygon whose `V<n>` names a vertex past the list, or a `M` past the material list, is
//! refused by [`sf_assets::MshDocument::audit`] and surfaced here as an error naming the reason —
//! never a silent repair. That is the `.msh` negative control.

use serde_json::{json, Value};
use sf_assets::MshDocument;
use sf_core::error::{Error, ErrorKind, R};

use crate::gltf::{min_max_vec3, GltfBuilder, GltfView, GENERATOR, GLTF_SCHEMA};

/// Convert one `.msh` document to glTF (node and mesh named `"msh"`; see [`msh_to_gltf_named`]).
pub fn msh_to_gltf(doc: &MshDocument) -> R<GltfView> {
    msh_to_gltf_named(doc, "msh")
}

/// Parse an in-memory `.msh` image and convert it.
pub fn msh_bytes_to_gltf(bytes: &[u8]) -> R<GltfView> {
    let doc = MshDocument::parse(bytes)?;
    msh_to_gltf(&doc)
}

/// Convert one `.msh` document to glTF, naming the single node and mesh `name`.
pub fn msh_to_gltf_named(doc: &MshDocument, name: &str) -> R<GltfView> {
    // The gate: a hard-invariant failure (index past the vertex list, material past the list,
    // non-finite coordinate, vertex count over the 16-bit cap) is refused with its reason.
    let audit = doc.audit();
    if let Some(first) = audit.errors.first() {
        return Err(Error::new(ErrorKind::Schema)
            .context(format!("msh audit failed: {first}"))
            .context(format!(
                "the .msh export refuses a mesh with a hard-invariant failure ({} total)",
                audit.errors.len()
            )));
    }

    let vertices = doc.vertices();
    let polygons = doc.polygons();
    let materials = doc.materials();

    let mut builder = GltfBuilder::default();
    let mut warnings: Vec<String> = Vec::new();

    // Expand one vertex per polygon corner (the per-corner UV → per-vertex UV transform).
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(polygons.len().saturating_mul(3));
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(polygons.len().saturating_mul(3));
    let mut per_material: Vec<Vec<[u32; 3]>> = vec![Vec::new(); materials.len()];
    for poly in &polygons {
        let base = positions.len() as u32;
        let c0 = base;
        let c1 = positions.len() as u32 + 1;
        let c2 = positions.len() as u32 + 2;
        for k in 0..3 {
            let vi = poly.indices.get(k).copied().unwrap_or(0);
            let pos = vertices
                .get(vi)
                .map(|v| v.position)
                .unwrap_or([0.0, 0.0, 0.0]);
            let uv = poly.uvs.get(k).copied().unwrap_or([0.0, 0.0]);
            positions.push(pos);
            uvs.push(uv);
        }
        if let Some(bucket) = per_material.get_mut(poly.material) {
            bucket.push([c0, c1, c2]);
        }
    }

    // One shared POSITION/TEXCOORD_0 pair; one index accessor per non-empty material.
    let a_pos = builder.push_f32_vec3(&positions, None, true);
    let a_uv = builder.push_f32_vec2(&uvs, None);
    let mut primitives: Vec<Value> = Vec::new();
    for (m, bucket) in per_material.iter().enumerate() {
        if bucket.is_empty() {
            continue;
        }
        let a_idx = builder.push_indices_u32(bucket);
        primitives.push(json!({
            "attributes": { "POSITION": a_pos, "TEXCOORD_0": a_uv },
            "indices": a_idx,
            "mode": 4,
            "material": m,
        }));
    }

    // The source bounding box is the vertex extent (a Krass file has no trailer box).
    let (bmin, bmax) = min_max_vec3(&positions);

    if doc.dimension().is_some() {
        warnings.push(
            "a [Dimension] bounds block is present; it is renderer-deferred (§9) and not applied"
                .to_string(),
        );
    }
    if audit.untyped_lines > 0 {
        warnings.push(format!(
            "{} DES line(s) the grammar does not type (e.g. a Diffuse line with no `=`) are not \
             carried into glTF; they survive in the .msh re-encode, not here",
            audit.untyped_lines
        ));
    }
    warnings
        .push("the .msh carries no per-vertex normals; the NORMAL accessor is omitted".to_string());

    let materials_json: Vec<Value> = materials.iter().map(build_msh_material).collect();

    let gltf = json!({
        "asset": { "version": "2.0", "generator": GENERATOR, "source": "msh" },
        "extras": {
            "sf_schema": GLTF_SCHEMA,
            "sf_polygon_count": polygons.len(),
            "sf_note":
                "one export vertex per polygon corner (Krass stores UVs per corner); corner and \
                 triangle order preserved, left-handed winding untouched; no per-vertex normals; \
                 the material name is the file's typed Name record.",
        },
        "scene": 0,
        "scenes": [ { "nodes": [0] } ],
        "nodes": [ { "mesh": 0, "name": name } ],
        "meshes": [ {
            "name": name,
            "primitives": primitives,
            "extras": { "sf_source_bbox_min": bmin, "sf_source_bbox_max": bmax },
        } ],
        "materials": materials_json,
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

/// Build one glTF material from a typed Krass material: the `Name` record and its `[Map_*]`
/// blocks, carried verbatim. No colour is claimed (the Krass `Diffuse` line is not a typed field
/// of `MshMaterial`).
fn build_msh_material(m: &sf_assets::MshMaterial) -> Value {
    let maps: Vec<Value> = m
        .maps
        .iter()
        .map(|t| {
            json!({
                "kind": t.kind,
                "name": t.name,
                "bitmap": t.bitmap,
                "mapping_type": t.mapping_type,
            })
        })
        .collect();
    json!({
        "name": m.name,
        "pbrMetallicRoughness": {
            "baseColorFactor": [1.0, 1.0, 1.0, 1.0],
            "metallicFactor": 0.0,
            "roughnessFactor": 1.0,
        },
        "extras": {
            "sf_maps": maps,
            "sf_source":
                "typed Krass .msh material; the Diffuse/Opacity records are not typed fields of \
                 the reader and are not carried here (they survive in the .msh re-encode).",
        },
    })
}

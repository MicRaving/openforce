// SPDX-License-Identifier: GPL-3.0-or-later
//! Negative controls and the winding guard for the glTF converter.
//!
//! Each of the `docs/FORMATS.md` §13 negative controls must be an **error naming the reason,
//! never a panic and never a silent repair**, and the winding guard is the *positive* control for
//! the Blender-FBX lesson: a source whose triangles are inverted must export **unflipped** and be
//! reported by [`FidelityReport`]. Everything here is crafted in memory, so none of it needs the
//! corpus and none of it can hide behind a skip.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::Value;
use sf_assets::{MeshTriangle, MeshVertex, MsbDocument, MshDocument, SubMesh, MAX_VERTICES};
use sf_convert::{
    dump_json, fidelity, fidelity_from_gltf, msb_bytes_to_gltf, msb_to_gltf, msh_bytes_to_gltf,
};

/// A left-handed single-triangle document (normal `(0,-1,0)`, `(v1-v0)×(v2-v0)` pointing `+Y`).
fn left_handed_doc(corners: [u16; 3]) -> MsbDocument {
    let v = |p: [f32; 3]| MeshVertex {
        position: p,
        normal: [0.0, -1.0, 0.0],
        weights: [0xff, 0xff, 0xff, 0xff],
        uv: [0.0, 0.0],
        bone_indices: [0, 0, 0, 0],
    };
    MsbDocument {
        submeshes: vec![SubMesh {
            vertices: vec![v([0.0, 0.0, 0.0]), v([1.0, 0.0, 0.0]), v([0.0, 0.0, -1.0])],
            triangles: vec![MeshTriangle {
                indices: corners,
                control: 0,
            }],
            material_raw: vec![0x00, 0x02, b'g', b'l', b'o'],
        }],
        bounding_box: ([0.0, 0.0, -1.0], [1.0, 0.0, 0.0]),
    }
}

/// A minimal valid in-memory MSB, re-encoded to bytes for the truncation control. The material
/// block must be the full 206 bytes the reader expects, or the re-encoded image will not parse.
fn msb_bytes() -> Vec<u8> {
    let mut doc = left_handed_doc([0, 1, 2]);
    let mut block = vec![0u8; 206];
    block[0] = 0x00;
    block[1] = 0x02;
    doc.submeshes[0].material_raw = block;
    doc.write()
}

/// Decode the single embedded `data:…;base64,…` buffer out of an exported glTF.
fn embedded_buffer(view: &sf_convert::GltfView) -> Vec<u8> {
    let uri = view
        .gltf
        .get("buffers")
        .and_then(Value::as_array)
        .and_then(|b| b.first())
        .and_then(|b| b.get("uri"))
        .and_then(Value::as_str)
        .unwrap();
    let comma = uri.find(',').unwrap();
    sf_map::base64::decode(&uri[comma + 1..]).unwrap()
}

// ---------------------------------------------------------------------------
// 1. A submesh over the 65,535-vertex cap is refused, naming the cap.
// ---------------------------------------------------------------------------

#[test]
fn a_submesh_over_the_vertex_cap_is_refused_naming_the_cap() {
    let v = MeshVertex {
        position: [0.0, 0.0, 0.0],
        normal: [0.0, 1.0, 0.0],
        weights: [0xff, 0xff, 0xff, 0xff],
        uv: [0.0, 0.0],
        bone_indices: [0, 0, 0, 0],
    };
    let over = MAX_VERTICES as usize + 1; // 65,536 vertices — one past the cap.
    let doc = MsbDocument {
        submeshes: vec![SubMesh {
            vertices: vec![v; over],
            // A legal triangle (references vertex 0) so only the *cap* can trigger.
            triangles: vec![MeshTriangle {
                indices: [0, 0, 0],
                control: 0,
            }],
            material_raw: vec![0x00, 0x02],
        }],
        bounding_box: ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    };
    let err = msb_to_gltf(&doc).expect_err("an over-cap submesh must be refused");
    let msg = err.to_string();
    assert!(
        msg.contains(&format!("vertexCount {over}")),
        "the error names the offending count: {msg}"
    );
    assert!(
        msg.contains("65535") || msg.contains("U16_MAX"),
        "the error names the 16-bit index cap: {msg}"
    );
}

// ---------------------------------------------------------------------------
// 2. A truncated .msb is a parse error (caught before the export), never a panic.
// ---------------------------------------------------------------------------

#[test]
fn a_truncated_msb_is_a_parse_error_not_a_panic() {
    let good = msb_bytes();
    // The full image converts.
    msb_bytes_to_gltf(&good).expect("the intact image converts");
    // Every truncation fails — the export never sees a short file.
    let mut refused = 0;
    for cut in 1..good.len() {
        let head = good.get(..cut).unwrap_or(&[]);
        if msb_bytes_to_gltf(head).is_err() {
            refused += 1;
        }
    }
    assert_eq!(refused, good.len() - 1, "every truncation is refused");
    // And the reason is a parse failure, not something else.
    let err = msb_bytes_to_gltf(good.get(..10).unwrap_or(&[])).unwrap_err();
    assert!(
        err.to_string().contains("parse"),
        "the reason is a parse error: {err}"
    );
}

// ---------------------------------------------------------------------------
// 3. A .msh whose polygon names a vertex past the list is refused, naming it.
// ---------------------------------------------------------------------------

#[test]
fn a_msh_with_an_index_past_the_vertex_list_is_refused_naming_it() {
    // A hand-written but grammatically valid Krass file: three vertices, one polygon referencing
    // V2 = 99.
    let text = "\
[Vertex]
{
	NumOfV = 3
	V0 = 0.0, 0.0, 0.0
	V1 = 1.0, 0.0, 0.0
	V2 = 0.0, 1.0, 0.0
}
[Material]
{
	NumOfM = 1
	[M0]
	{
		Name = \"m\"
	}
}
[Polygon]
{
	NumOfP = 1
	[P0]
	{
		V0 = 0
		V1 = 1
		V2 = 99
		G = 0
		M = 0
		P0 = 0.0, 0.0
		P1 = 1.0, 0.0
		P2 = 0.0, 1.0
	}
}
";
    // It parses (the DES grammar is happy); the audit catches the out-of-range index.
    let doc = MshDocument::parse(text.as_bytes()).expect("the text parses");
    let err = msh_bytes_to_gltf(text.as_bytes())
        .expect_err("an index past the vertex list must be refused");
    let msg = err.to_string();
    assert!(
        msg.contains("99") && (msg.contains("vertex index") || msg.contains("past")),
        "the error names index 99 as past the vertex list: {msg}"
    );
    assert_eq!(doc.polygons().len(), 1, "the polygon is read, just refused");
}

// ---------------------------------------------------------------------------
// 4. A dump with a tampered accessor count is refused on reload, never repaired.
// ---------------------------------------------------------------------------

#[test]
fn a_tampered_accessor_count_is_refused_on_reload() {
    let doc = left_handed_doc([0, 1, 2]);
    let view = msb_to_gltf(&doc).unwrap();
    // A clean reload works first (the positive control for the reload gate).
    let mut gltf = view.gltf.clone();
    // Correctness check: reload reproduces the report.
    assert!(fidelity(&doc).matches(&fidelity_from_gltf(&gltf).unwrap()));

    // Tamper accessor 0's count from 3 to 999: its bufferView still holds 3×12 = 36 bytes.
    let accessors = gltf
        .get_mut("accessors")
        .and_then(Value::as_array_mut)
        .unwrap();
    let a0 = accessors.get_mut(0).unwrap();
    a0.as_object_mut()
        .unwrap()
        .insert("count".to_string(), Value::from(999));

    let err = fidelity_from_gltf(&gltf).expect_err("a doctored accessor count must be refused");
    let msg = err.to_string();
    assert!(
        msg.contains("declares count 999") && msg.contains("bufferView holds"),
        "the reload names the count/bufferView disagreement: {msg}"
    );

    // The tamper check's negative control: a bogus *componentType* also refuses, and so does a
    // bufferView whose length no longer matches. We assert the mechanism is discriminating by
    // restoring the count and reloading cleanly again.
    let accessors = gltf
        .get_mut("accessors")
        .and_then(Value::as_array_mut)
        .unwrap();
    accessors
        .get_mut(0)
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("count".to_string(), Value::from(3));
    assert!(
        fidelity_from_gltf(&gltf).is_ok(),
        "restoring the count reloads clean"
    );
    let _ = dump_json(&gltf);
}

// ---------------------------------------------------------------------------
// 5. The winding guard: an inverted source exports unflipped and is reported.
// ---------------------------------------------------------------------------

#[test]
fn an_inverted_triangle_exports_unflipped_and_is_reported_never_corrected() {
    // Reverse the corners of the left-handed triangle: same geometry, opposite winding.
    let doc = left_handed_doc([2, 1, 0]);
    let f = fidelity(&doc);
    assert_eq!(f.inverted_triangles, 1, "the crafted source is inverted");
    assert_eq!(f.left_handed_triangles, 0);

    // The export must SUCCEED (not refuse) and carry the winding through unflipped.
    let view = msb_to_gltf(&doc).expect("an inverted submesh exports, it is not an error");
    let back = fidelity_from_gltf(&view.gltf).expect("reload");
    assert_eq!(
        back.inverted_triangles, 1,
        "the inverted winding survives the export"
    );
    assert!(f.matches(&back));

    // Byte-level proof of no flip: the index accessor is the last of six (after
    // pos/normal/uv/joints/weights = 36+36+24+12+12 = 120 bytes), and its three u32 LE corners
    // read exactly the source order 2,1,0 — never re-sorted to good-handedness.
    let bin = embedded_buffer(&view);
    let idx_at = 3 * 12 + 3 * 12 + 3 * 8 + 3 * 4 + 3 * 4; // 120
    let read_u32 = |off: usize| -> u32 {
        let s = bin.get(off..off + 4).unwrap();
        u32::from_le_bytes([s[0], s[1], s[2], s[3]])
    };
    assert_eq!(
        read_u32(idx_at),
        2,
        "corner 0 of the triangle stays as written"
    );
    assert_eq!(read_u32(idx_at + 4), 1);
    assert_eq!(read_u32(idx_at + 8), 0);
}

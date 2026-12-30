// SPDX-License-Identifier: GPL-3.0-or-later
//! The MSB reader's unit suite: the corrected 40-byte layout, the closure arithmetic, the
//! negative controls, the material-name heuristic, the winding audit and the fuzz target.
//!
//! Everything here runs **without a corpus** — the fixtures are authored in this file as
//! original project work (`AGENTS.md`, rule "Never commit game data"). The corpus goldens and the whole-corpus census live
//! in `msb_corpus.rs`.
//!
//! Positive *and* negative controls for every behaviour (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8): a check that cannot
//! fail proves nothing, so each golden below is paired with the input that must break it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::msb::{
    material_bounds_from_block, material_name_from_block, material_second_stage_mode_from_block,
    material_second_texture_name_from_block, material_second_tiling_from_block,
    material_texture_name_from_block, material_tiling_u_from_block, MeshTriangle, MeshVertex,
    MsbDocument, SubMesh, BBOX_TRAILER_SIZE, FILE_HEADER_SIZE, MATERIAL_BLOCK_SIZE,
    MATERIAL_BOUNDS_OFFSET, MATERIAL_NAME_MIN_RUN, MATERIAL_SECOND_STAGE_MODE_OFFSET,
    MATERIAL_SECOND_TEXTURE_NAME_OFFSET, MATERIAL_SECOND_TILING_OFFSET, MATERIAL_TEXTURE_NAME_MAX,
    MATERIAL_TEXTURE_NAME_OFFSET, MATERIAL_TEXTURE_NAME_SIZE, MATERIAL_TILING_U_OFFSET,
    MATERIAL_UNINITIALISED_SPANS, MAX_VERTICES, SUBMESH_HEADER_SIZE, SUBMESH_TAG, TRIANGLE_SIZE,
    VERTEX_SIZE,
};
use sf_core::error::ErrorKind;

/// Vertex offsets inside the 40-byte record — restated here because the reader keeps them
/// private; the layout assertions below are the public contract.
const OFF_WEIGHTS: usize = 0x18;
const OFF_UV: usize = 0x1C;
const OFF_BONE_INDICES: usize = 0x24;
/// Where the first vertex begins: file header (6 B) + submesh header (10 B).
const FIRST_VERTEX_OFFSET: usize = FILE_HEADER_SIZE + SUBMESH_HEADER_SIZE;

/// A left-handed triangle: normal `(0,-1,0)` over a triangle whose right-handed cross product
/// points `+y`, so the product with the normal is negative — the left-handed front face.
fn lh_vertex(x: f32, y: f32, z: f32) -> MeshVertex {
    MeshVertex {
        position: [x, y, z],
        normal: [0.0, -1.0, 0.0],
        weights: [0xff, 0xff, 0xff, 0xff],
        uv: [0.25, 0.75],
        bone_indices: [0, 1, 2, 3],
    }
}

/// A 206-byte material block: the proven `00 02` tag, then a printable name, then filler.
fn material_block(name: &[u8]) -> Vec<u8> {
    let mut b = vec![0x00u8, 0x02, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00];
    b.extend_from_slice(name);
    assert!(b.len() <= MATERIAL_BLOCK_SIZE);
    b.resize(MATERIAL_BLOCK_SIZE, 0x00);
    b
}

/// A synthetic two-submesh document: submesh 0 a static quad, submesh 1 three vertices with
/// non-trivial weights, bones and a material name.
fn synthetic() -> MsbDocument {
    let quad = SubMesh {
        vertices: vec![
            lh_vertex(1.0, 0.0, 0.0),
            lh_vertex(0.0, 0.0, 0.0),
            lh_vertex(0.0, 0.0, 1.0),
        ],
        triangles: vec![MeshTriangle {
            indices: [0, 1, 2],
            control: 0,
        }],
        material_raw: material_block(b"testmat"),
    };
    let body = SubMesh {
        vertices: vec![
            MeshVertex {
                position: [-4.5, 6.25, 7.0],
                normal: [0.0, 1.0, 0.0],
                weights: [0x40, 0x30, 0x20, 0x10],
                uv: [-1.5, 2.5],
                bone_indices: [3, 2, 1, 0],
            },
            MeshVertex {
                position: [8.0, -2.0, -3.0],
                normal: [0.0, 0.0, -1.0],
                weights: [0, 0, 0, 0],
                uv: [0.0, 0.0],
                bone_indices: [0, 0, 0, 0],
            },
            MeshVertex {
                position: [1.0, 1.0, 1.0],
                normal: [0.0, -1.0, 0.0],
                weights: [0xff, 0xff, 0xff, 0xff],
                uv: [0.984_375, 0.015_625],
                bone_indices: [9, 9, 9, 9],
            },
        ],
        triangles: vec![
            MeshTriangle {
                indices: [0, 1, 2],
                control: 0xbeef,
            },
            MeshTriangle {
                indices: [2, 1, 0],
                control: 0,
            },
        ],
        material_raw: material_block(b"body_mat"),
    };
    MsbDocument {
        submeshes: vec![quad, body],
        bounding_box: ([-8.0, -3.0, -3.0], [8.0, 7.0, 7.0]),
    }
}

fn u16le(v: u16) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

fn u32le(v: u32) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

/// A file header + one submesh header with the given counts, no bodies.
fn header_with_counts(vertex_count: u32, triangle_count: u32) -> Vec<u8> {
    let mut b = u16le(SUBMESH_TAG);
    b.extend(u32le(1));
    b.extend(u16le(SUBMESH_TAG));
    b.extend(u32le(vertex_count));
    b.extend(u32le(triangle_count));
    b
}

#[test]
fn the_corrected_40_byte_vertex_layout_is_what_the_decoder_reads() {
    // A 40-byte vertex written with a distinctive value in every field, then re-encoded by the
    // decoder: the positive control for `FF §8.2` being refuted (44 bytes, UV at `+0x18`, first
    // vertex at `0x14`).
    let v = MeshVertex {
        position: [1.0, 2.0, 3.0],
        normal: [4.0, 5.0, 6.0],
        weights: [0x0a, 0x0b, 0x0c, 0x0d],
        uv: [7.0, 8.0],
        bone_indices: [0x11, 0x22, 0x33, 0x44],
    };
    let doc = MsbDocument {
        submeshes: vec![SubMesh {
            vertices: vec![v],
            triangles: vec![],
            material_raw: material_block(b"abc"),
        }],
        bounding_box: ([0.0; 3], [0.0; 3]),
    };
    let bytes = doc.write();
    assert_eq!(
        bytes.len(),
        FIRST_VERTEX_OFFSET + VERTEX_SIZE + MATERIAL_BLOCK_SIZE + BBOX_TRAILER_SIZE
    );
    assert_eq!(FIRST_VERTEX_OFFSET, 0x10, "the refuted layout claimed 0x14");
    assert_eq!(VERTEX_SIZE, 40, "the refuted layout claimed 44");
    let vbase = FIRST_VERTEX_OFFSET;
    assert_eq!(
        &bytes[vbase..vbase + 4],
        &1.0f32.to_le_bytes(),
        "pos x @+0x00"
    );
    assert_eq!(
        &bytes[vbase + 0x0c..vbase + 0x10],
        &4.0f32.to_le_bytes(),
        "normal x @+0x0C"
    );
    assert_eq!(
        &bytes[vbase + OFF_WEIGHTS..vbase + OFF_WEIGHTS + 4],
        &[0x0a, 0x0b, 0x0c, 0x0d],
        "weights @+0x18"
    );
    assert_eq!(
        &bytes[vbase + OFF_UV..vbase + OFF_UV + 4],
        &7.0f32.to_le_bytes(),
        "uv u @+0x1C"
    );
    assert_eq!(
        &bytes[vbase + OFF_BONE_INDICES..vbase + OFF_BONE_INDICES + 4],
        &[0x11, 0x22, 0x33, 0x44],
        "local bone indices @+0x24"
    );
    // …and the decoder puts them back in the same places.
    let back = MsbDocument::parse(&bytes).unwrap();
    assert_eq!(back.submeshes[0].vertices[0], v);
    assert!(!back.submeshes[0].vertices[0].is_static_weighted());
    let mut static_v = v;
    static_v.weights = [0xff; 4];
    assert!(static_v.is_static_weighted());
}

#[test]
fn the_closure_arithmetic_and_the_ten_byte_submesh_header() {
    // 6 + 10 + 4·40 + 2·8 + 206 + 24 = 422, the `box.msb` golden size. The submesh header is
    // **ten** bytes; the six-byte word is the file header and is counted once.
    let doc = MsbDocument {
        submeshes: vec![SubMesh {
            vertices: vec![lh_vertex(0.0, 0.0, 0.0); 4],
            triangles: vec![
                MeshTriangle {
                    indices: [0, 1, 2],
                    control: 0,
                },
                MeshTriangle {
                    indices: [0, 2, 3],
                    control: 0,
                },
            ],
            material_raw: material_block(b"abc"),
        }],
        bounding_box: ([-0.5, 0.0, -0.5], [0.5, 0.0, 0.5]),
    };
    assert_eq!(doc.encoded_len(), 422);
    assert_eq!(doc.write().len(), 422);
    assert_eq!(SUBMESH_HEADER_SIZE, 10);
    assert_eq!(FILE_HEADER_SIZE, 6);
    // A two-submesh file adds the per-submesh block, not the file header, again.
    let mut two = doc.clone();
    two.submeshes.push(doc.submeshes[0].clone());
    assert_eq!(
        two.encoded_len(),
        6 + 2 * (SUBMESH_HEADER_SIZE + 4 * VERTEX_SIZE + 2 * TRIANGLE_SIZE + MATERIAL_BLOCK_SIZE)
            + BBOX_TRAILER_SIZE
    );
}

#[test]
fn round_trip_is_byte_identical_and_document_equal() {
    let doc = synthetic();
    let bytes = doc.write();
    assert_eq!(bytes.len(), doc.encoded_len());
    let back = MsbDocument::parse(&bytes).unwrap();
    assert_eq!(back, doc, "parse → write → parse must be equal");
    assert_eq!(back.submesh_count(), 2);
    assert_eq!(back.bbox_min(), [-8.0, -3.0, -3.0]);
    assert_eq!(back.bbox_max(), [8.0, 7.0, 7.0]);
    assert_eq!(back.submeshes[1].triangles[0].control, 0xbeef);
    assert_eq!(back.vertex_count(), 6);
    assert_eq!(back.triangle_count(), 3);
    // Re-encoding the re-parsed document is stable too.
    assert_eq!(back.write(), bytes);
}

#[test]
fn triangle_index_and_pad_word_survive_the_round_trip() {
    let doc = MsbDocument {
        submeshes: vec![SubMesh {
            vertices: vec![lh_vertex(0.0, 0.0, 0.0), lh_vertex(1.0, 0.0, 0.0)],
            triangles: vec![MeshTriangle {
                indices: [1, 0, 1],
                control: 0x1234,
            }],
            material_raw: material_block(b"abc"),
        }],
        bounding_box: ([0.0; 3], [1.0, 0.0, 0.0]),
    };
    let back = MsbDocument::parse(&doc.write()).unwrap();
    let t = back.submeshes[0].triangles[0];
    assert_eq!(t.indices, [1, 0, 1]);
    assert_eq!(t.control, 0x1234);
    assert_eq!(back.triangle_count(), 1);
    assert_eq!(back.vertex_count(), 2);
}

// ---------------------------------------------------------------------------
// Negative controls: every malformed input is an error that names its reason.
// ---------------------------------------------------------------------------

fn assert_error_names(bytes: &[u8], needle: &str) {
    match MsbDocument::parse(bytes) {
        Ok(d) => panic!(
            "expected an error containing {needle:?}, parsed {} submeshes",
            d.submesh_count()
        ),
        Err(e) => {
            let msg = e.to_string();
            assert!(
                msg.contains(needle),
                "message {msg:?} did not name {needle:?}"
            );
        }
    }
}

#[test]
fn a_truncated_file_is_a_parse_error_not_a_panic() {
    let good = synthetic().write();
    for cut in [0usize, 1, 2, 5, 6, 7, 15, 16, 17, good.len() - 1] {
        let bytes = good.get(..cut).unwrap_or(&[]);
        match MsbDocument::parse(bytes) {
            Ok(_) => panic!("a {cut}-byte prefix parsed"),
            Err(e) => assert_eq!(e.kind(), ErrorKind::Parse, "cut {cut}"),
        }
    }
}

#[test]
fn a_bad_file_tag_names_the_expected_word() {
    let mut bytes = synthetic().write();
    bytes[0] = 0x00;
    bytes[1] = 0x03;
    assert_error_names(&bytes, "0x0300 is not 0x0200");
}

#[test]
fn a_bad_submesh_tag_names_the_offset() {
    let mut bytes = synthetic().write();
    // Submesh 0's tag sits right after the six-byte file header.
    bytes[FILE_HEADER_SIZE] = 0x00;
    bytes[FILE_HEADER_SIZE + 1] = 0x01;
    assert_error_names(&bytes, "submesh 0 tag 0x0100 at offset 0x6");
}

#[test]
fn an_inflated_submesh_count_fails_with_the_size_bound() {
    let mut bytes = synthetic().write();
    bytes[2..6].copy_from_slice(&9_999u32.to_le_bytes());
    assert_error_names(&bytes, "declares 9999 submeshes but a");
    assert_error_names(&bytes, "cannot hold more than");
}

#[test]
fn a_vertex_count_over_the_16_bit_cap_is_refused_with_the_engine_reason() {
    // Crafted: vertexCount 65536. The original's own message names the cap.
    let mut bytes = header_with_counts(MAX_VERTICES + 1, 0);
    bytes.extend(vec![0u8; MATERIAL_BLOCK_SIZE + BBOX_TRAILER_SIZE]);
    assert_error_names(&bytes, "vertexCount 65536");
    assert_error_names(&bytes, "16-bit index cap 65535");
    assert_error_names(&bytes, "U16_MAX");
    // 65535 itself is accepted by the cap (the corpus never reaches it, but it is legal).
    let mut ok = header_with_counts(MAX_VERTICES, 0);
    ok.extend(vec![0u8; MAX_VERTICES as usize * VERTEX_SIZE]);
    ok.extend(vec![0u8; MATERIAL_BLOCK_SIZE + BBOX_TRAILER_SIZE]);
    let doc = MsbDocument::parse(&ok).unwrap();
    assert_eq!(doc.vertex_count(), MAX_VERTICES as usize);
    doc.validate().unwrap();
}

#[test]
fn a_triangle_count_running_past_the_end_names_the_shortfall() {
    // Padded so the file-level bound admits one submesh: the failure must name the per-submesh
    // shortfall, not the file size.
    let mut bytes = header_with_counts(3, 4_000);
    bytes.extend(vec![0u8; 3 * VERTEX_SIZE]);
    bytes.extend(vec![0u8; 100]);
    assert_error_names(&bytes, "triangleCount 4000");
    assert_error_names(&bytes, "remain");
}

#[test]
fn a_vertex_count_running_past_the_end_names_the_shortfall() {
    let mut bytes = header_with_counts(60_000, 0);
    bytes.extend(vec![0u8; 220]);
    assert_error_names(&bytes, "vertexCount 60000");
    assert_error_names(&bytes, "remain");
}

#[test]
fn trailing_bytes_after_the_trailer_are_a_schema_error() {
    let mut bytes = synthetic().write();
    bytes.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
    assert_error_names(&bytes, "trailing bytes after the bounding-box trailer");
    match MsbDocument::parse(&bytes) {
        Ok(_) => panic!("trailing bytes accepted"),
        Err(e) => assert_eq!(e.kind(), ErrorKind::Schema),
    }
}

#[test]
fn validate_names_an_index_past_the_vertex_count() {
    // The format stores any u16; the engine limit is a validation, and it must be named.
    let doc = MsbDocument {
        submeshes: vec![SubMesh {
            vertices: vec![lh_vertex(0.0, 0.0, 0.0), lh_vertex(1.0, 0.0, 0.0)],
            triangles: vec![MeshTriangle {
                indices: [0, 5, 1],
                control: 0,
            }],
            material_raw: material_block(b"abc"),
        }],
        bounding_box: ([0.0; 3], [1.0, 0.0, 0.0]),
    };
    let errors = doc.validate().unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("triangle 0") && e.contains("index 5 (slot 1) >= vertexCount 2")),
        "errors were {errors:?}"
    );
}

#[test]
fn validate_names_a_short_material_block_and_a_broken_box() {
    let mut doc = MsbDocument {
        submeshes: vec![SubMesh {
            vertices: vec![lh_vertex(0.0, 0.0, 0.0)],
            triangles: vec![],
            material_raw: vec![0u8; 100],
        }],
        bounding_box: ([1.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
    };
    let errors = doc.validate().unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("material block is 100 bytes")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("bounding box x")),
        "{errors:?}"
    );

    doc.bounding_box = ([f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0]);
    let errors = doc.validate().unwrap_err();
    assert!(
        errors.iter().any(|e| e.contains("non-finite")),
        "{errors:?}"
    );

    // The clean counterpart: the same document with a real block and an ordered box validates.
    doc.submeshes[0].material_raw = material_block(b"abc");
    doc.bounding_box = ([0.0; 3], [1.0, 1.0, 1.0]);
    doc.submeshes[0].vertices[0].position = [0.5, 0.5, 0.5];
    doc.validate().unwrap();
}

#[test]
fn validate_names_a_submesh_over_the_vertex_cap() {
    // 65,536 vertices is beyond the cap the original enforces, so a document carrying that many
    // is refused with the engine's reason (crafted here, never from the corpus).
    let doc = MsbDocument {
        submeshes: vec![SubMesh {
            vertices: vec![lh_vertex(0.0, 0.0, 0.0); MAX_VERTICES as usize + 1],
            triangles: vec![],
            material_raw: material_block(b"abc"),
        }],
        bounding_box: ([0.0; 3], [0.0; 3]),
    };
    let errors = doc.validate().unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("vertexCount 65536 exceeds the 16-bit index cap")),
        "{errors:?}"
    );
}

#[test]
fn a_non_finite_float_is_reported_and_never_reaches_the_renderer() {
    let mut doc = synthetic();
    doc.submeshes[1].vertices[0].position = [f32::NAN, 1.0, 1.0];
    let errors = doc.validate().unwrap_err();
    assert!(
        errors.iter().any(|e| e.contains("non-finite float")),
        "{errors:?}"
    );
    // It still round-trips: preservation beats sanitation, validation is the gate.
    let back = MsbDocument::parse(&doc.write()).unwrap();
    assert_eq!(
        back.submeshes[1].vertices[0].position[0].to_bits(),
        f32::NAN.to_bits()
    );
}

// ---------------------------------------------------------------------------
// The material-name heuristic: positive and negative controls.
// ---------------------------------------------------------------------------

#[test]
fn material_name_takes_the_first_printable_run() {
    assert_eq!(
        material_name_from_block(b"\x00\x02\xff\xff\xff\xff\x00\x00glow\x00rest"),
        Some("glow".into())
    );
    // A run shorter than the minimum is not a name.
    assert_eq!(material_name_from_block(b"\x00\x02ab\x00cd"), None);
    // No printable byte at all.
    assert_eq!(material_name_from_block(&[0u8, 1, 2, 0xff]), None);
    // A run that reaches the end of the block counts.
    assert_eq!(material_name_from_block(b"\x00\x00xyz"), Some("xyz".into()));
    // Exactly the minimum length.
    assert_eq!(material_name_from_block(b"\x00\x00abc"), Some("abc".into()));
    // A leading run that is too short is skipped: the first *qualifying* run wins.
    assert_eq!(
        material_name_from_block(b"zz\x00darkelf_arcanum"),
        Some("darkelf_arcanum".into())
    );
    assert_eq!(MATERIAL_NAME_MIN_RUN, 3);
}

/// A 206-byte material block with the texture name at the **measured** byte 18: the fixed 18-byte
/// prefix (`00 02`, four words and a `1.0f`) then the NUL-terminated name.
fn textured_material_block(name: &[u8]) -> Vec<u8> {
    material_block_with(name, 1.0, None)
}

/// A block with a chosen `TilingU` and optional six `f32` submesh bounds.
fn material_block_with(name: &[u8], tiling_u: f32, bounds: Option<[f32; 6]>) -> Vec<u8> {
    let mut b = vec![
        0x00u8, 0x02, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x2f, 0x00, 0x00, 0xff, 0x07, 0x00,
    ];
    b.extend_from_slice(&tiling_u.to_le_bytes());
    assert_eq!(b.len(), MATERIAL_TEXTURE_NAME_OFFSET);
    assert_eq!(b.len(), MATERIAL_TILING_U_OFFSET + 4);
    b.extend_from_slice(name);
    b.push(0x00);
    assert!(b.len() <= MATERIAL_BLOCK_SIZE);
    b.resize(MATERIAL_BLOCK_SIZE, 0x00);
    if let Some(values) = bounds {
        for (i, value) in values.iter().enumerate() {
            let at = MATERIAL_BOUNDS_OFFSET + i * 4;
            b[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    b
}

/// The texture name is the NUL-terminated field at byte 18 — a decoded offset, not a scan.
#[test]
fn the_material_texture_name_is_the_field_at_byte_eighteen() {
    assert_eq!(MATERIAL_TEXTURE_NAME_OFFSET, 18);
    let block = textured_material_block(b"building_darkelf_arcanum_id1");
    assert_eq!(
        material_texture_name_from_block(&block).as_deref(),
        Some("building_darkelf_arcanum_id1")
    );
    // The heuristic reads the same block differently only because it scans from byte 0: the
    // `0x3f` of the trailing `1.0f` joins its run. The field read is the stricter one.
    assert_eq!(
        material_name_from_block(&block).as_deref(),
        Some("?building_darkelf_arcanum_id1")
    );
    assert_eq!(block[17], 0x3f);
    assert_eq!(&block[18..46], b"building_darkelf_arcanum_id1");

    // The name is a bare stem: no extension, no path separator.
    assert!(!block[18..].starts_with(b"."));
}

/// The negative controls: an empty field, a non-printable byte, a short block, and an over-long
/// run are all `None` — never a fabricated name and never a panic.
#[test]
fn a_material_texture_name_that_is_not_there_is_none() {
    // Empty field (byte 18 is the terminating NUL).
    assert_eq!(
        material_texture_name_from_block(&textured_material_block(b"")),
        None
    );
    // A non-printable byte at 18 (a block whose name field is absent).
    let mut absent = textured_material_block(b"x");
    absent[18] = 0x00;
    assert_eq!(material_texture_name_from_block(&absent), None);
    // A block shorter than the field's offset.
    assert_eq!(material_texture_name_from_block(b"\x00\x02short"), None);
    assert_eq!(material_texture_name_from_block(&[]), None);
    // A run over the cap is refused rather than returned unbounded.
    let long = vec![b'a'; MATERIAL_TEXTURE_NAME_MAX + 1];
    assert_eq!(
        material_texture_name_from_block(&textured_material_block(&long)),
        None
    );
    // Exactly the cap is accepted.
    let at_cap = vec![b'a'; MATERIAL_TEXTURE_NAME_MAX];
    assert_eq!(
        material_texture_name_from_block(&textured_material_block(&at_cap)).map(|s| s.len()),
        Some(MATERIAL_TEXTURE_NAME_MAX)
    );
}

/// The document-level accessor agrees with the block-level one and never panics out of range.
#[test]
fn the_document_exposes_each_submesh_texture_name() {
    let mut doc = synthetic();
    doc.submeshes[0].material_raw = textured_material_block(b"texture_a");
    doc.submeshes[1].material_raw = textured_material_block(b"texture_b");
    assert_eq!(doc.material_texture_name(0).as_deref(), Some("texture_a"));
    assert_eq!(doc.material_texture_name(1).as_deref(), Some("texture_b"));
    assert_eq!(doc.material_texture_name(2), None);
    assert_eq!(doc.material_texture_name(usize::MAX), None);
}

/// The material block's `TilingU` field, its accessors, and its negative controls.
#[test]
fn the_material_tiling_u_is_the_field_at_the_measured_offset() {
    assert_eq!(MATERIAL_TILING_U_OFFSET, 14);
    assert_eq!(MATERIAL_TILING_U_OFFSET + 4, MATERIAL_TEXTURE_NAME_OFFSET);
    for tiling in [1.0f32, 16.0, 4.0, 0.0, 0.5] {
        let block = material_block_with(b"landscape_island_001_base", tiling, None);
        assert_eq!(material_tiling_u_from_block(&block), Some(tiling));
        // The field is the `f32` that *ends* at the name: byte 17 is its top byte.
        assert_eq!(block[MATERIAL_TILING_U_OFFSET + 3], tiling.to_le_bytes()[3]);
    }
    // The name still reads the same block, so the two fields cannot be confused.
    let block = material_block_with(b"landscape_island_001_base", 16.0, None);
    assert_eq!(
        material_texture_name_from_block(&block).as_deref(),
        Some("landscape_island_001_base")
    );
}

/// Negative controls for the tiling field: a short block and a non-finite value are `None`, never
/// a fabricated number that a shader would then multiply a UV by.
#[test]
fn a_material_tiling_u_that_is_not_there_or_not_finite_is_none() {
    // Shorter than the field.
    assert_eq!(material_tiling_u_from_block(&[]), None);
    assert_eq!(material_tiling_u_from_block(&[0u8; 14]), None);
    assert_eq!(material_tiling_u_from_block(&[0u8; 17]), None);
    // A block that is exactly long enough reads its value.
    let mut short = vec![0u8; MATERIAL_TILING_U_OFFSET];
    short.extend_from_slice(&2.0f32.to_le_bytes());
    assert_eq!(material_tiling_u_from_block(&short), Some(2.0));
    // NaN and the infinities are refused.
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let block = material_block_with(b"x", bad, None);
        assert_eq!(material_tiling_u_from_block(&block), None, "{bad}");
    }
    // The accessors agree, and an out-of-range submesh is None rather than a panic.
    let mut doc = synthetic();
    doc.submeshes[0].material_raw = material_block_with(b"a", 16.0, None);
    doc.submeshes[1].material_raw = material_block_with(b"b", 0.0, None);
    assert_eq!(doc.material_tiling_u(0), Some(16.0));
    assert_eq!(doc.material_tiling_u(1), Some(0.0));
    assert_eq!(doc.material_tiling_u(2), None);
    assert_eq!(doc.material_tiling_u(usize::MAX), None);
}

/// The material block's six submesh-bound floats, and the negative controls that keep a
/// non-finite box out of a consumer.
#[test]
fn the_material_bounds_are_the_six_floats_at_the_measured_offset() {
    assert_eq!(MATERIAL_BOUNDS_OFFSET, 0xAE);
    assert_eq!(MATERIAL_BOUNDS_OFFSET + 24 + 8, MATERIAL_BLOCK_SIZE);
    let bounds = [-0.5f32, 0.0, -0.5, 0.5, 0.0, 0.5];
    let block = material_block_with(b"glow", 1.0, Some(bounds));
    assert_eq!(
        material_bounds_from_block(&block),
        Some(([-0.5, 0.0, -0.5], [0.5, 0.0, 0.5]))
    );
    // A block with no bounds written reads the zeros the filler leaves.
    assert_eq!(
        material_bounds_from_block(&textured_material_block(b"glow")),
        Some(([0.0; 3], [0.0; 3]))
    );
    // Shorter than the field, or a non-finite value in it: None.
    assert_eq!(material_bounds_from_block(&[]), None);
    assert_eq!(
        material_bounds_from_block(&[0u8; MATERIAL_BOUNDS_OFFSET]),
        None
    );
    for bad in [f32::NAN, f32::INFINITY] {
        let mut values = bounds;
        values[3] = bad;
        let block = material_block_with(b"glow", 1.0, Some(values));
        assert_eq!(material_bounds_from_block(&block), None, "{bad}");
    }
    // The accessors agree, and an out-of-range submesh is None.
    let mut doc = synthetic();
    doc.submeshes[0].material_raw = material_block_with(b"a", 1.0, Some(bounds));
    assert_eq!(
        doc.material_bounds(0),
        Some(([-0.5, 0.0, -0.5], [0.5, 0.0, 0.5]))
    );
    assert_eq!(doc.material_bounds(2), None);
    assert_eq!(doc.material_bounds(usize::MAX), None);
}

/// The name buffer is a fixed 64 bytes: the name and its NUL live inside it, and the byte after it
/// is not part of the name.
#[test]
fn the_material_texture_name_buffer_is_sixty_four_bytes() {
    assert_eq!(MATERIAL_TEXTURE_NAME_SIZE, 64);
    assert_eq!(
        MATERIAL_TEXTURE_NAME_OFFSET + MATERIAL_TEXTURE_NAME_SIZE,
        0x52
    );
    // The longest corpus name (56 bytes) plus its NUL fits with room to spare.
    let longest = b"figure_hero_female_chest_leather_plate_studded_brown_id1";
    assert_eq!(longest.len(), 56);
    assert!(longest.len() < MATERIAL_TEXTURE_NAME_SIZE);
    let block = textured_material_block(longest);
    assert_eq!(
        material_texture_name_from_block(&block).as_deref(),
        Some("figure_hero_female_chest_leather_plate_studded_brown_id1")
    );
    // A name that would not fit the buffer cannot be produced by this reader: the run stops at
    // the first non-printable byte, and the filler after the NUL is a NUL.
    let over = vec![b'a'; MATERIAL_TEXTURE_NAME_SIZE];
    let block = textured_material_block(&over);
    assert_eq!(
        material_texture_name_from_block(&block).map(|s| s.len()),
        Some(MATERIAL_TEXTURE_NAME_SIZE)
    );
}

#[test]
fn material_name_is_a_heuristic_and_says_nothing_about_offsets() {
    let doc = synthetic();
    assert_eq!(doc.material_name(0).as_deref(), Some("testmat"));
    assert_eq!(doc.material_name(1).as_deref(), Some("body_mat"));
    // Out of range is None, never a panic.
    assert_eq!(doc.material_name(2), None);
    assert_eq!(doc.material_name(usize::MAX), None);
    // The material block is preserved with all 206 bytes, whatever the heuristic says.
    assert_eq!(doc.submeshes[0].material_raw.len(), MATERIAL_BLOCK_SIZE);
    assert_eq!(doc.submeshes[0].material_raw[0], 0x00);
    assert_eq!(doc.submeshes[0].material_raw[1], 0x02);
}

// ---------------------------------------------------------------------------
// The winding audit: the left-handed convention, measured not assumed.
// ---------------------------------------------------------------------------

#[test]
fn the_winding_audit_separates_left_handed_from_inverted() {
    // `box.msb`'s golden triangle shape: normal (0,-1,0), the face's right-handed cross product
    // is (0,1,0), so the product is negative — the left-handed front face.
    let corners = vec![
        lh_vertex(0.5, 0.0, -0.5),
        lh_vertex(-0.5, 0.0, -0.5),
        lh_vertex(-0.5, 0.0, 0.5),
    ];
    let boxed = ([-0.5, 0.0, -0.5], [0.5, 0.0, 0.5]);
    let lh = MsbDocument {
        submeshes: vec![SubMesh {
            vertices: corners.clone(),
            triangles: vec![MeshTriangle {
                indices: [0, 1, 2],
                control: 0,
            }],
            material_raw: material_block(b"abc"),
        }],
        bounding_box: boxed,
    };
    let a = lh.audit();
    assert_eq!(a.triangles_left_handed, 1);
    assert_eq!(a.triangles_inverted, 0);
    assert_eq!(a.triangles_classified(), 1);
    assert!(a.is_clean());

    // The reversed winding with the same normal must be *detected*, not silently accepted.
    let inverted = MsbDocument {
        submeshes: vec![SubMesh {
            vertices: corners.clone(),
            triangles: vec![MeshTriangle {
                indices: [0, 2, 1],
                control: 0,
            }],
            material_raw: material_block(b"abc"),
        }],
        bounding_box: boxed,
    };
    let a = inverted.audit();
    assert_eq!(
        a.triangles_inverted, 1,
        "a reversed triangle is counted, not ignored"
    );
    assert_eq!(a.triangles_left_handed, 0);
    // …but it is an audit statistic, not a validation failure: the corpus contains 39,777 of
    // them (1.50% of triangles) and still validates clean.
    assert!(inverted.validate().is_ok());

    // A degenerate triangle (two identical corners) is undetermined, and it is not an error.
    let flat = MsbDocument {
        submeshes: vec![SubMesh {
            vertices: corners,
            triangles: vec![MeshTriangle {
                indices: [0, 0, 1],
                control: 0,
            }],
            material_raw: material_block(b"abc"),
        }],
        bounding_box: boxed,
    };
    let a = flat.audit();
    assert_eq!(a.triangles_undetermined, 1);
    assert!(a.is_clean());
}

#[test]
fn a_vertex_outside_the_trailer_box_is_a_validation_failure() {
    // Containment is a stated invariant — measured 0 / 2,522,126 outside over the corpus — so a
    // vertex the trailer does not cover must be named, not silently accepted.
    let mut doc = synthetic();
    doc.submeshes[1].vertices[1].position = [99.0, 0.0, 0.0];
    let audit = doc.audit();
    assert_eq!(audit.vertices_outside_bbox, 1);
    let errors = doc.validate().unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("submesh 1 vertex 1") && e.contains("outside the bounding box")),
        "{errors:?}"
    );
    // The whole corpus satisfies it, so the check has a positive control on real data too.
    let mut ok = synthetic();
    ok.submeshes[1].vertices[1].position = [7.9, 0.0, 0.0];
    ok.validate().unwrap();
    assert_eq!(ok.audit().vertices_outside_bbox, 0);
}

// ---------------------------------------------------------------------------
// The fuzz target (`AGENTS.md`, rule "No panics on input"): a parser without one is not done.
// ---------------------------------------------------------------------------

/// A deterministic xorshift — no external crates, so the fuzz target is reproducible.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
}

#[test]
fn ten_thousand_deterministic_mutations_never_panic_and_always_round_trip() {
    let golden = synthetic().write();
    let mut rng = Rng(0x243f_6a88_85a3_08d3);
    let mut parsed = 0usize;
    let mut rejected = 0usize;
    let mut validated_clean = 0usize;
    let mut validated_dirty = 0usize;
    let mut names = 0usize;
    for _ in 0..10_000 {
        let mut m = golden.clone();
        let cuts = 1 + rng.below(4);
        for _ in 0..cuts {
            if m.is_empty() {
                break;
            }
            let at = rng.below(m.len());
            match rng.below(4) {
                0 => m[at] ^= 0xff,
                1 => m[at] = rng.below(256) as u8,
                2 => m.truncate(at),
                _ => {
                    let end = (at + 4).min(m.len());
                    if let Some(window) = m.get_mut(at..end) {
                        for b in window.iter_mut() {
                            *b ^= 0x5a;
                        }
                    }
                }
            }
        }
        // Every path returns a Result and never aborts.
        match MsbDocument::parse(&m) {
            Ok(doc) => {
                parsed += 1;
                // `write` is total and agrees with `encoded_len`, and the re-encode re-parses to
                // the very same document — the invariant the fuzz target exists to break.
                let bytes = doc.write();
                assert_eq!(
                    bytes.len(),
                    doc.encoded_len(),
                    "encoded_len disagrees with write"
                );
                match MsbDocument::parse(&bytes) {
                    Ok(again) => {
                        assert_eq!(again, doc, "re-parsed document differs after write");
                        assert_eq!(again.write(), bytes);
                    }
                    Err(e) => panic!("our own re-encode failed to parse: {e}"),
                }
                if doc.validate().is_ok() {
                    validated_clean += 1;
                    assert!(doc.audit().is_clean());
                } else {
                    validated_dirty += 1;
                    assert!(!doc.audit().errors.is_empty());
                }
                for i in 0..=doc.submesh_count() {
                    if doc.material_name(i).is_some() {
                        names += 1;
                    }
                }
            }
            Err(_) => rejected += 1,
        }
    }
    assert_eq!(parsed + rejected, 10_000);
    // A positive control on the fuzz target itself: the mutations must keep a meaningful share
    // of the population parseable, otherwise the loop proves nothing.
    assert!(
        parsed > 100,
        "only {parsed} of 10 000 mutations still parsed"
    );
    assert!(rejected > 100, "only {rejected} mutations were rejected");
    assert!(
        validated_clean > 0 && validated_dirty > 0,
        "both validate outcomes must occur"
    );
    assert!(names > 0, "material names must survive some mutations");
    println!(
        "fuzz: 10 000 mutations, {parsed} parsed, {rejected} rejected, \
         {validated_clean} validate-clean, {validated_dirty} validate-dirty"
    );
}

#[test]
fn an_empty_input_is_an_error() {
    assert!(MsbDocument::parse(&[]).is_err());
    assert!(MsbDocument::parse(&[0x00]).is_err());
    // A file header alone: submesh count 0 closes, but the 24-byte trailer is missing.
    let mut b = u16le(SUBMESH_TAG);
    b.extend(u32le(0));
    assert!(MsbDocument::parse(&b).is_err());
}

/// A 206-byte block with **both** texture stages planted: the first name at byte 18 with its
/// tiling at `+0x0E`, the second at `0x62` with its tiling at `0x5E`.
fn material_block_with_two_stages(
    first: &[u8],
    first_tiling: f32,
    second: &[u8],
    second_tiling: f32,
) -> Vec<u8> {
    let mut b = material_block_with(first, first_tiling, None);
    b[MATERIAL_SECOND_TILING_OFFSET..MATERIAL_SECOND_TILING_OFFSET + 4]
        .copy_from_slice(&second_tiling.to_le_bytes());
    let at = MATERIAL_SECOND_TEXTURE_NAME_OFFSET;
    b[at..at + second.len()].copy_from_slice(second);
    b[at + second.len()] = 0x00;
    b
}

/// The second texture stage is the field at the measured offsets, and the first name still reads
/// the same block — the two buffers cannot be confused.
#[test]
fn the_material_second_texture_stage_is_at_the_measured_offsets() {
    assert_eq!(MATERIAL_SECOND_TEXTURE_NAME_OFFSET, 0x62);
    assert_eq!(MATERIAL_SECOND_TILING_OFFSET, 0x5E);
    assert_eq!(MATERIAL_SECOND_STAGE_MODE_OFFSET, 0x5A);
    // The second buffer is the same 64 bytes as the first, and it ends at 0xA2 — 12 bytes before
    // the six bounds floats at 0xAE.
    assert_eq!(
        MATERIAL_SECOND_TEXTURE_NAME_OFFSET + MATERIAL_TEXTURE_NAME_SIZE,
        0xA2
    );
    assert_eq!(MATERIAL_BOUNDS_OFFSET - 0xA2, 12);

    // A planted second stage with values that occur nowhere in the corpus: a reader that
    // defaulted to 1.0, or that read the first buffer, cannot pass.
    let block = material_block_with_two_stages(
        b"landscape_island_001_base",
        16.0,
        b"landscape_island_001_baseD",
        0.25,
    );
    assert_eq!(
        material_second_texture_name_from_block(&block).as_deref(),
        Some("landscape_island_001_baseD")
    );
    assert_eq!(material_second_tiling_from_block(&block), Some(0.25));
    assert_eq!(
        material_texture_name_from_block(&block).as_deref(),
        Some("landscape_island_001_base"),
        "the first name is a different field and must not move"
    );
    assert_eq!(material_tiling_u_from_block(&block), Some(16.0));

    // The mode byte is read as a measurement, not interpreted.
    assert_eq!(material_second_stage_mode_from_block(&block), Some(0));
    let mut three = block.clone();
    three[MATERIAL_SECOND_STAGE_MODE_OFFSET] = 3;
    assert_eq!(material_second_stage_mode_from_block(&three), Some(3));
}

/// The exact-offset control: a name one byte late is **not** read, so the offset is a measurement
/// and not a scan. Short blocks, empty buffers and non-finite values are `None`, never a guess.
#[test]
fn a_second_stage_that_is_not_at_the_offset_is_not_read() {
    let mut block = material_block_with_two_stages(b"a", 1.0, b"detail", 4.0);
    // Move the name one byte to the right: 0x62 is now NUL, so the field is empty.
    block.copy_within(
        MATERIAL_SECOND_TEXTURE_NAME_OFFSET..MATERIAL_SECOND_TEXTURE_NAME_OFFSET + 6,
        MATERIAL_SECOND_TEXTURE_NAME_OFFSET + 1,
    );
    block[MATERIAL_SECOND_TEXTURE_NAME_OFFSET] = 0x00;
    assert_eq!(material_second_texture_name_from_block(&block), None);

    // An empty buffer.
    assert_eq!(
        material_second_texture_name_from_block(&material_block_with_two_stages(
            b"a", 1.0, b"", 1.0
        )),
        None
    );
    // Shorter than each field.
    assert_eq!(
        material_second_texture_name_from_block(&[0u8; MATERIAL_SECOND_TEXTURE_NAME_OFFSET]),
        None
    );
    assert_eq!(
        material_second_tiling_from_block(&[0u8; MATERIAL_SECOND_TILING_OFFSET + 3]),
        None
    );
    assert_eq!(material_second_stage_mode_from_block(&[0u8; 8]), None);
    // A non-finite tiling is refused rather than handed to a shader.
    let mut nan = material_block_with_two_stages(b"a", 1.0, b"detail", 1.0);
    nan[MATERIAL_SECOND_TILING_OFFSET..MATERIAL_SECOND_TILING_OFFSET + 4]
        .copy_from_slice(&f32::NAN.to_le_bytes());
    assert_eq!(material_second_tiling_from_block(&nan), None);

    // The document accessors agree and never panic out of range.
    let mut doc = synthetic();
    doc.submeshes[0].material_raw = material_block_with_two_stages(b"one", 16.0, b"oneD", 4.0);
    assert_eq!(doc.material_second_texture_name(0).as_deref(), Some("oneD"));
    assert_eq!(doc.material_second_tiling(0), Some(4.0));
    assert_eq!(doc.material_second_texture_name(9), None);
    assert_eq!(doc.material_second_tiling(9), None);
}

/// The spans the reader measured to be uninitialised memory are declared, and none of them
/// overlaps a decoded field — the check that keeps the refusal honest as offsets move.
#[test]
fn the_uninitialised_spans_do_not_overlap_a_decoded_field() {
    // The decoded fields: the mode word, the tiling, the first name, the second tiling and name,
    // and the bounds.
    let decoded: [(usize, usize); 6] = [
        (6, 2),
        (MATERIAL_TILING_U_OFFSET, 4),
        (MATERIAL_TEXTURE_NAME_OFFSET, MATERIAL_TEXTURE_NAME_SIZE),
        (MATERIAL_SECOND_TILING_OFFSET, 4),
        (
            MATERIAL_SECOND_TEXTURE_NAME_OFFSET,
            MATERIAL_TEXTURE_NAME_SIZE,
        ),
        (MATERIAL_BOUNDS_OFFSET, 24),
    ];
    for (at, len) in MATERIAL_UNINITIALISED_SPANS {
        assert!(
            at + len <= MATERIAL_BLOCK_SIZE,
            "span {at:#x}+{len} runs past the block"
        );
        for (field_at, field_len) in decoded {
            let disjoint = at + len <= field_at || field_at + field_len <= at;
            assert!(
                disjoint,
                "span {at:#x}+{len} overlaps the field at {field_at:#x}"
            );
        }
    }
}

/// The engine's smooth-normal rebuild (0x005F5F30): the triangle normal is the cross product of
/// the second and first position edges (left-handed), accumulated per vertex, then normalised.
#[test]
fn the_smooth_normal_rebuild_is_the_engines_left_handed_accumulation() {
    let v = |p: [f32; 3]| MeshVertex {
        position: p,
        normal: [0.0; 3],
        weights: [0xff; 4],
        uv: [0.0; 2],
        bone_indices: [0; 4],
    };
    let mut sm = SubMesh {
        vertices: vec![v([0.0, 0.0, 0.0]), v([1.0, 0.0, 0.0]), v([0.0, 1.0, 0.0])],
        triangles: vec![MeshTriangle {
            indices: [0, 1, 2],
            control: 0,
        }],
        material_raw: material_block(b"t"),
    };
    // cross(v2 - v0, v1 - v0) = (0, 0, -1): the engine crosses the second edge into the first.
    assert_eq!(sm.smoothed_normal(0), Some([0.0, 0.0, -1.0]));
    sm.rebuild_normals();
    for i in 0..3 {
        assert_eq!(sm.vertices[i].normal, [0.0, 0.0, -1.0], "vertex {i}");
    }
    // A vertex no triangle uses has nothing to rebuild, and the full pass leaves it as it was.
    sm.vertices.push(v([5.0, 5.0, 5.0]));
    assert_eq!(sm.smoothed_normal(3), None);
    sm.rebuild_normals();
    assert_eq!(sm.vertices[3].normal, [0.0; 3]);

    // A second triangle sharing the edge 1-2 with the same winding: the shared vertices sum both
    // face normals and come back unit length.
    sm.vertices.push(v([1.0, 1.0, 0.0]));
    sm.triangles.push(MeshTriangle {
        indices: [2, 1, 3],
        control: 0,
    });
    sm.rebuild_normals();
    let n = sm.vertices[1].normal;
    assert!(
        (n[0] * n[0] + n[1] * n[1] + n[2] * n[2] - 1.0).abs() < 1e-6,
        "{n:?}"
    );
    assert!(n[2] < -0.9, "{n:?}");

    // A degenerate triangle adds its zero cross as it stands; a zero normal stays zero.
    let mut flat = SubMesh {
        vertices: vec![v([0.0, 0.0, 0.0]), v([1.0, 0.0, 0.0]), v([2.0, 0.0, 0.0])],
        triangles: vec![MeshTriangle {
            indices: [0, 1, 2],
            control: 0,
        }],
        material_raw: material_block(b"t"),
    };
    flat.rebuild_normals();
    for i in 0..3 {
        assert_eq!(flat.vertices[i].normal, [0.0; 3], "vertex {i}");
    }
    // No triangle at all: the pass returns before touching a normal.
    let mut empty = SubMesh {
        vertices: vec![v([0.0, 0.0, 0.0])],
        triangles: Vec::new(),
        material_raw: material_block(b"t"),
    };
    empty.vertices[0].normal = [0.0, 1.0, 0.0];
    empty.rebuild_normals();
    assert_eq!(empty.vertices[0].normal, [0.0, 1.0, 0.0]);
}

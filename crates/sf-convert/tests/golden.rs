// SPDX-License-Identifier: GPL-3.0-or-later
//! Golden glTF exports on real corpus files, with the `docs/FORMATS.md` §13 fidelity contract.
//!
//! Read semantics: `box.msb` (the 422-B single-submesh golden) and `building_darkelf_arcanum.msb`
//! (three submeshes) are read from `%SPELLFORCE_CORPUS%\mesh`, exported by
//! [`sf_convert::msb_to_gltf`], and the resulting glTF is checked for the four quantities that
//! actually compare — submesh count, triangle count, material count and bounding box — exactly as
//! the source audit pins them. The material block must round-trip through base64 verbatim, and a
//! reload of the dump must reproduce the same report.
//!
//! Every test **skips** when the corpus is absent (`AGENTS.md`, rule "Never commit game data").

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::Value;
use sf_assets::MsbDocument;
use sf_convert::{dump_json, fidelity, fidelity_from_gltf, msb_to_gltf};
use std::path::{Path, PathBuf};

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn corpus_root() -> Option<PathBuf> {
    if let Some(c) = env_dir("SPELLFORCE_CORPUS") {
        return Some(c);
    }
    let direct = PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked");
    direct.is_dir().then_some(direct)
}

macro_rules! needs_corpus {
    () => {
        match corpus_root() {
            Some(p) => p,
            None => {
                println!("skip: corpus absent (set SPELLFORCE_CORPUS / SPELLFORCE_INSTALL)");
                return;
            }
        }
    };
}

fn read(root: &Path, name: &str) -> Option<Vec<u8>> {
    let p = root.join("mesh").join(name);
    p.is_file().then(|| std::fs::read(p).unwrap())
}

/// Assert the §13 four-way comparison plus a reload, using the source audit as ground truth.
fn assert_fidelity_contract(doc: &MsbDocument, label: &str) {
    let view = msb_to_gltf(doc).expect("export");
    let source = fidelity(doc);

    // The glTF JSON parses and carries the structure we claim.
    let gltf = &view.gltf;
    let prims = gltf
        .get("meshes")
        .and_then(Value::as_array)
        .and_then(|m| m.first())
        .and_then(|m| m.get("primitives"))
        .and_then(Value::as_array)
        .expect("one mesh with a primitives array");
    let materials = gltf
        .get("materials")
        .and_then(Value::as_array)
        .expect("materials array");
    let accessors = gltf
        .get("accessors")
        .and_then(Value::as_array)
        .expect("accessors array");

    // Submesh count == primitive count; material count == material array length == submeshes.
    assert_eq!(prims.len(), source.submeshes, "{label}: primitive count");
    assert_eq!(materials.len(), source.materials, "{label}: material count");
    assert_eq!(
        source.materials, source.submeshes,
        "{label}: 1:1 material/submesh"
    );

    // Triangle count: sum of index accessors (each `count`/3), and the accessor census
    // (5 attributes + 1 index = 6 per submesh).
    let mut tris = 0usize;
    for p in prims {
        let idx = p.get("indices").and_then(Value::as_u64).unwrap();
        let count = accessors
            .get(idx as usize)
            .and_then(|a| a.get("count"))
            .and_then(Value::as_u64)
            .unwrap();
        tris += (count / 3) as usize;
    }
    assert_eq!(tris, source.triangles, "{label}: triangle count");
    assert_eq!(
        accessors.len(),
        source.submeshes * 6,
        "{label}: 6 accessors per submesh"
    );

    // The material block round-trips through base64 verbatim, and the name is labelled a heuristic.
    for (i, mat) in materials.iter().enumerate() {
        let b64 = mat
            .get("extras")
            .and_then(|e| e.get("sf_material_block_b64"))
            .and_then(Value::as_str)
            .unwrap();
        let decoded = sf_map::base64::decode(b64).unwrap();
        assert_eq!(
            decoded, doc.submeshes[i].material_raw,
            "{label}: submesh {i} material block round-trips"
        );
        assert!(
            mat.get("extras")
                .unwrap()
                .get("sf_material_name_heuristic")
                .is_some(),
            "{label}: the heuristic name is present and labelled"
        );
    }

    // Reload equality: the conversion contract, the same shape `sf-map`/`sf-data` satisfy.
    let dumped = dump_json(gltf);
    let reparsed: Value = serde_json::from_str(&dumped).expect("dump parses");
    let back = fidelity_from_gltf(&reparsed).expect("reload");
    assert!(
        source.matches(&back),
        "{label}: reload must reproduce the report"
    );
    // Determinism.
    assert_eq!(dumped, dump_json(gltf));
}

/// The `f32` bit-equality helper so the four-quantity comparison is exact, not epsilon.
fn same3(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| x.to_bits() == y.to_bits())
}

#[test]
fn box_msb_exports_and_satisfies_the_fidelity_contract() {
    let root = needs_corpus!();
    let Some(bytes) = read(&root, "box.msb") else {
        println!("skip: box.msb absent");
        return;
    };
    let doc = MsbDocument::parse(&bytes).unwrap();
    let source = fidelity(&doc);
    // The documented golden: 1 submesh, 2 triangles, 1 material, the trailer box.
    assert_eq!(source.submeshes, 1);
    assert_eq!(source.triangles, 2);
    assert_eq!(source.materials, 1);
    assert!(same3(source.bbox_min, [-0.5, 0.0, -0.5]));
    assert!(same3(source.bbox_max, [0.5, 0.0, 0.5]));
    assert_eq!(source.left_handed_triangles, 2);
    assert_eq!(source.inverted_triangles, 0);

    assert_fidelity_contract(&doc, "box.msb");

    // The heuristic name for box.msb is `?glow` (the `1.0f` low byte bleeds into the run), and
    // it must appear under the explicitly-heuristic key.
    let view = msb_to_gltf(&doc).unwrap();
    let name = view
        .gltf
        .get("materials")
        .and_then(Value::as_array)
        .and_then(|m| m.first())
        .and_then(|m| m.get("name"))
        .and_then(Value::as_str);
    assert_eq!(
        name,
        Some("?glow"),
        "the labelled heuristic reads ?glow for box.msb"
    );
}

#[test]
fn building_darkelf_arcanum_exports_three_submeshes_and_closes() {
    let root = needs_corpus!();
    let Some(bytes) = read(&root, "building_darkelf_arcanum.msb") else {
        println!("skip: building_darkelf_arcanum.msb absent");
        return;
    };
    let doc = MsbDocument::parse(&bytes).unwrap();
    let source = fidelity(&doc);
    // 3 submeshes, 1,969 triangles (1491 + 180 + 298), 3 materials, 2,043 vertices.
    assert_eq!(source.submeshes, 3);
    assert_eq!(source.triangles, 1969);
    assert_eq!(source.materials, 3);
    assert_eq!(source.vertices, 2043);
    assert!(
        source.left_handed_triangles + source.inverted_triangles + source.undetermined_triangles
            == 1969,
        "every triangle is classified"
    );
    assert_fidelity_contract(&doc, "building_darkelf_arcanum.msb");
}

#[test]
fn the_accessor_bytes_are_exactly_one_buffer_view_each() {
    // A structural invariant the reload's tamper check relies on: every accessor's bufferView
    // holds exactly count × component-size bytes (no interleaving, no slack).
    let root = needs_corpus!();
    let Some(bytes) = read(&root, "building_darkelf_arcanum.msb") else {
        println!("skip: building_darkelf_arcanum.msb absent");
        return;
    };
    let doc = MsbDocument::parse(&bytes).unwrap();
    let view = msb_to_gltf(&doc).unwrap();
    let views = view
        .gltf
        .get("bufferViews")
        .and_then(Value::as_array)
        .unwrap();
    let accessors = view
        .gltf
        .get("accessors")
        .and_then(Value::as_array)
        .unwrap();
    for a in accessors {
        let bvi = a.get("bufferView").and_then(Value::as_u64).unwrap() as usize;
        let count = a.get("count").and_then(Value::as_u64).unwrap() as usize;
        let ct = a.get("componentType").and_then(Value::as_u64).unwrap();
        let ty = a.get("type").and_then(Value::as_str).unwrap();
        let csz = match ct {
            5121 => 1, // UNSIGNED_BYTE
            5125 => 4, // UNSIGNED_INT
            5126 => 4, // FLOAT
            other => panic!("unexpected componentType {other}"),
        };
        let tcnt = match ty {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            other => panic!("unexpected type {other}"),
        };
        let vlen = views[bvi]
            .get("byteLength")
            .and_then(Value::as_u64)
            .unwrap() as usize;
        assert_eq!(
            vlen,
            count * csz * tcnt,
            "bufferView tightly fits its accessor"
        );
    }
}

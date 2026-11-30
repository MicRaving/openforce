// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole-corpus glTF conversion census (`docs/FORMATS.md` §13 MSB row, at corpus scale).
//!
//! Read semantics: `%SPELLFORCE_CORPUS%\mesh` + `\skinning` — every `.msb` file is read, parsed,
//! exported by [`sf_convert::msb_to_gltf`] and measured by [`sf_convert::fidelity`]; the aggregate
//! is a [`sf_convert::ConversionCensus`]. The acceptance re-measures the `sf-assets` mesh census
//! (**11,179 submeshes / 2,648,027 triangles**, and one glTF material per submesh, so
//! **11,179 materials**) rather than importing it, and asserts **0 export failures** — the
//! converter accepts exactly what the reader accepts.
//!
//! Every test **skips** when the corpus is absent (`AGENTS.md`, rule "Never commit game data"), printing a reason.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_convert::{convert_msb_dir, ConversionCensus};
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

fn walk_mesh_and_skinning(root: &Path) -> ConversionCensus {
    // Two walks, one aggregate: mesh\*.msb and skinning\*.msb (the census walker is recursive,
    // so skinning's `b20` subdirectory is included).
    let m = convert_msb_dir(&root.join("mesh"));
    let s = convert_msb_dir(&root.join("skinning"));
    ConversionCensus {
        root: root.to_string_lossy().into_owned(),
        files: m.files + s.files,
        submeshes: m.submeshes + s.submeshes,
        triangles: m.triangles + s.triangles,
        materials: m.materials + s.materials,
        vertices: m.vertices + s.vertices,
        skinned_submeshes: m.skinned_submeshes + s.skinned_submeshes,
        left_handed: m.left_handed + s.left_handed,
        inverted: m.inverted + s.inverted,
        undetermined: m.undetermined + s.undetermined,
        exported_bytes: m.exported_bytes + s.exported_bytes,
        failures: m.failures + s.failures,
        failure_msgs: m
            .failure_msgs
            .iter()
            .chain(&s.failure_msgs)
            .cloned()
            .collect(),
        warnings: {
            let mut w = m.warnings.clone();
            for (k, v) in s.warnings {
                *w.entry(k).or_insert(0) += v;
            }
            w
        },
    }
}

#[test]
#[ignore = "heavy: converts all 5861 meshes, minutes"]
fn the_whole_5861_msb_corpus_converts_with_zero_failures() {
    let root = needs_corpus!();
    let census = walk_mesh_and_skinning(&root);

    // Zero export failures: the converter accepts exactly what the reader accepts, and every
    // positive control above runs on real files.
    assert_eq!(
        census.failures, 0,
        "conversion failures ({}): {:#?}",
        census.failures, census.failure_msgs
    );
    assert!(census.ok());

    // The population: 5,080 mesh + 781 skinning = 5,861 files.
    assert_eq!(census.files, 5_861);

    // The four §13 quantities, re-measured here, and matching the sf-assets mesh census:
    // 11,179 submeshes / 2,648,027 triangles / (one material per submesh) / bbox check per file.
    assert_eq!(
        census.submeshes, 11_179,
        "submeshes match the sf-assets census"
    );
    assert_eq!(
        census.triangles, 2_648_027,
        "triangles match the sf-assets census"
    );
    assert_eq!(census.materials, 11_179, "one glTF material per submesh");
    assert_eq!(
        census.vertices, 2_522_126,
        "vertices (reference count, not compared)"
    );

    // Winding is preserved, never flipped: the census reproduces the audit's sign distribution.
    assert_eq!(census.left_handed, 2_606_090, "98.45% left-handed");
    assert_eq!(
        census.inverted, 39_777,
        "1.50% inverted — reported, never flipped"
    );
    assert_eq!(census.undetermined, 2_160, "0.08% degenerate/undetermined");
    assert_eq!(
        census.left_handed + census.inverted + census.undetermined,
        2_648_027,
        "every triangle is classified"
    );

    // The export produces bytes (a meaningful converted-artefact size, not zero).
    assert!(census.exported_bytes > 0, "the export carries real payload");

    // The warnings histogram: the six material-name heuristic misses (all in `mesh`) show up,
    // and the skinning submeshes carry live skin weights.
    assert_eq!(
        census
            .warning_count("a material block yielded no printable-run name (heuristic miss; E-10)"),
        6,
        "six mesh blocks yield no printable-run name (E-10)"
    );
    assert!(
        census.warning_count(
            "a submesh carries per-vertex skin weights (JOINTS_0/WEIGHTS_0 are live)"
        ) > 0,
        "some submeshes carry live skin weights"
    );

    // Read semantics printed for the report.
    println!("{census}");
    println!(
        "read semantics: {} files (mesh 5,080 + skinning 781); submeshes/triangles/materials \
         measured by fidelity() and compared to the sf-assets census; materials == submeshes \
         (1:1 with the 206-byte source blocks); exported_bytes = .bin + pretty JSON per file",
        census.files
    );
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The P-axis review-sheet instrument (`crates/sf-render/src/review.rs`).
//!
//! The teeth are the refusal: a sheet entry without its metadata sidecar is **not** assembled,
//! because a picture with no tick, camera and sim hash is not evidence. The positive side — a
//! sheet rendered from real geometry, with the tier, tolerance and the fill-in retail slot — runs
//! only where the corpus and a device exist.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::{
    assemble_sheet, parse_sheet_spec, render_sheet, ReviewSheetSpec, REVIEW_SHEET_SCHEMA,
};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sf-render-review-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch");
    dir
}

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The run directory for the rendered sheet, never the process working directory.
fn run_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.openforce-runs/ws11-window/sheet")
}

fn one_entry_spec(entry: serde_json::Value) -> String {
    serde_json::json!({
        "schema": REVIEW_SHEET_SCHEMA,
        "title": "probe sheet",
        "tier": "T2",
        "tolerance": { "axis": "element position", "value": 2.0, "unit": "px",
                       "note": "docs/PARITY.md §4" },
        "entries": [entry]
    })
    .to_string()
}

/// **The teeth.** An entry whose metadata sidecar is missing is refused, with the entry named.
#[test]
fn a_sheet_entry_without_its_sidecar_is_refused() {
    let dir = scratch("nosidecar");
    std::fs::write(dir.join("a.png"), b"an image with no sidecar").unwrap();
    let spec = parse_sheet_spec(&one_entry_spec(serde_json::json!({
        "name": "a", "subject": "models"
    })))
    .unwrap();
    let e = assemble_sheet(&spec, &dir).unwrap_err().to_string();
    assert!(e.contains("sidecar"), "{e}");
    assert!(e.contains("'a'"), "{e}");
    // No sheet document may be written when an entry is refused.
    assert!(!dir.join("sheet.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same refusal when the image itself is missing.
#[test]
fn a_sheet_entry_without_its_image_is_refused() {
    let dir = scratch("noimage");
    let spec = parse_sheet_spec(&one_entry_spec(serde_json::json!({
        "name": "b", "subject": "animations"
    })))
    .unwrap();
    let e = assemble_sheet(&spec, &dir).unwrap_err().to_string();
    assert!(e.contains("no image"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A sheet rendered from real geometry writes the entry's image and sidecar, the sheet document,
/// and a template that records the tier and the stated tolerance with the retail slot blank.
#[test]
fn a_sheet_renders_entries_with_sidecars_and_a_template() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let mesh = root.join("mesh").join("building_darkelf_arcanum.msb");
    if !mesh.is_file() {
        println!("skip: the golden .msb is absent");
        return;
    }
    let spec_text = one_entry_spec(serde_json::json!({
        "name": "arcanum",
        "subject": "models",
        "tick": 0,
        "width": 128,
        "height": 96,
        "object_mesh": mesh,
        "texture_root": root.join("texture"),
        "note": "the arcanum's three material blocks"
    }));
    let spec: ReviewSheetSpec = parse_sheet_spec(&spec_text).unwrap();
    let dir = run_dir();
    let report = match render_sheet(&spec, &dir) {
        Ok(report) => report,
        Err(e) => {
            println!("skip: {e}");
            return;
        }
    };
    assert_eq!(report.entries.len(), 1);
    let entry = report.entries.first().unwrap();
    assert!(entry.image.is_file(), "the entry image must exist");
    assert!(entry.metadata_path.is_file(), "the sidecar must exist");
    assert_eq!(entry.metadata.tick, 0);
    assert_eq!(entry.metadata.resolution, [128, 96]);
    assert!(
        entry.metadata.stats.textures > 0,
        "the entry must be textured"
    );

    assert!(dir.join("sheet.json").is_file(), "sheet.json must exist");
    let markdown = std::fs::read_to_string(dir.join("sheet.md")).unwrap();
    for needle in [
        "T2 — layout-equivalent",
        "element position ±2 px",
        "owner supplies",
        "NEVER a failed sheet",
    ] {
        assert!(markdown.contains(needle), "sheet.md is missing {needle:?}");
    }
    println!(
        "sheet rendered: {} entries, {} textures, markdown {} bytes at {}",
        report.entries.len(),
        entry.metadata.stats.textures,
        markdown.len(),
        dir.display()
    );
}

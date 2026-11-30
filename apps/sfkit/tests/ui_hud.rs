// SPDX-License-Identifier: GPL-3.0-or-later
//! `ui.run` end to end through the registry (WP-13, the HUD and the minimap slice).
//!
//! The proofs, and the controls that keep them honest:
//!
//! * the **HUD's line positions** are the face's measured numbers: line `i` sits at
//!   `origin + i * line_step`, its baseline `baseline_row - ink_top` below its top, and the
//!   step is **not** the ink extent and **not** a glyph's advance (the unit tests in
//!   `sf-render` plant both wrong steps and the layout moves);
//! * the **minimap's markers land on their cells**: the report draws every marker the map's
//!   `0x35` prefix holds, and the shader-free draw reads the raster texel of the marker's own
//!   cell (unit tests assert the texel under the marker pixel, and that an off-by-one marker
//!   lands on a different one);
//! * the **labels** are the six avatar races the TextIDs name, resolved from text chunk 2016 -
//!   or the legend shows the ids, with the report saying which file was missing;
//! * the run states a **frame rate and a drift**, and a run that did not keep the cadence is
//!   reported outside the tolerance (`realtime: false`) and refused by
//!   `sf_render::refuse_drift` (unit test);
//! * the **capture is written under the run directory** (`cargo xtask rundirs`), image and
//!   sidecar, and the sidecar carries the metrics the drawing used.
//!
//! The corpus tests skip when `SPELLFORCE_CORPUS` is unset or not a directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::{json, Value};
use sfkit::commands::{dispatch, Context};
use std::path::{Path, PathBuf};

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn install() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The corpus maps, sorted, as the reader's own census walks them.
fn corpus_maps(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for rel in ["map", "Editor/maps", "Editor\\maps"] {
        let Ok(census) = sf_map::census(&root.join(rel)) else {
            continue;
        };
        for row in &census.files {
            files.push(PathBuf::from(&row.path));
        }
    }
    files.sort();
    files.dedup();
    files
}

/// A map whose `0x35` prefix closes and holds at least one marker, with its marker count.
fn map_with_markers(root: &Path) -> Option<(PathBuf, usize)> {
    for path in corpus_maps(root).into_iter().take(60) {
        let Ok(doc) = sf_map::MapDocument::load(&path) else {
            continue;
        };
        let Some(lightmap) = doc.views.lightmap.as_ref() else {
            continue;
        };
        let Some(prefix) = lightmap.markers.as_ref() else {
            continue;
        };
        if !prefix.is_empty() {
            return Some((path, prefix.len()));
        }
    }
    None
}

/// A map that carries no `0x35` chunk: the negative control for "no raster, no minimap".
fn map_without_lightmap(root: &Path) -> Option<PathBuf> {
    for path in corpus_maps(root).into_iter().take(60) {
        let Ok(doc) = sf_map::MapDocument::load(&path) else {
            continue;
        };
        if doc.views.lightmap.is_none() {
            return Some(path);
        }
    }
    None
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sfkit-ui-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch");
    dir
}

fn base_params(map: &Path) -> Value {
    let mut params = json!({
        "map": map.to_string_lossy(),
        "frames": 6,
        "fps": 30,
        "run_dir": "run",
    });
    if let Some(install) = install() {
        if let Some(object) = params.as_object_mut() {
            object.insert("install".to_string(), json!(install.to_string_lossy()));
        }
    }
    params
}
#[test]
fn the_hud_and_the_minimap_are_drawn_at_the_measured_metrics_and_captured() {
    let Some(corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some((map, markers)) = map_with_markers(&corpus) else {
        eprintln!("skip: no corpus map with 0x35 markers");
        return;
    };
    let dir = scratch("draw");
    let ctx = Context::new_cli(&dir);
    let params = base_params(&map);
    let value = dispatch(&ctx, "ui.run", &params).expect("ui.run draws");
    let run_root = dir.join("run");
    // The capture is under the run directory: image and sidecar, both real files.
    let image = value
        .pointer("/capture/image")
        .and_then(Value::as_str)
        .expect("the capture names its image");
    let metadata = value
        .pointer("/capture/metadata")
        .and_then(Value::as_str)
        .expect("the capture names its sidecar");
    assert!(Path::new(image).starts_with(&run_root), "{image}");
    assert!(Path::new(image).is_file());
    assert!(Path::new(metadata).is_file());
    // The metrics are the measured ones, not a guessed line height.
    assert_eq!(
        value.pointer("/font/line_step").and_then(Value::as_u64),
        Some(31)
    );
    assert_eq!(
        value.pointer("/font/baseline_row").and_then(Value::as_u64),
        Some(31)
    );
    assert_eq!(
        value.pointer("/font/ink_top").and_then(Value::as_u64),
        Some(9)
    );
    assert_eq!(
        value.pointer("/font/line_height").and_then(Value::as_u64),
        Some(16)
    );
    assert_eq!(
        value.pointer("/hud/step_used").and_then(Value::as_u64),
        Some(31)
    );
    // Every line sits one measured step below the last, at origin 24,20.
    let lines = value
        .pointer("/hud/lines")
        .and_then(Value::as_array)
        .expect("the HUD lines");
    assert!(lines.len() >= 4);
    for (index, line) in lines.iter().enumerate() {
        let top = line.get("top").and_then(Value::as_i64).expect("a top");
        let baseline = line
            .get("baseline")
            .and_then(Value::as_i64)
            .expect("a baseline");
        let advance = line
            .get("advance")
            .and_then(Value::as_u64)
            .expect("an advance");
        assert_eq!(top, 20 + 31 * index as i64);
        // baseline_row - ink_top = 31 - 9 = 22 below the line's ink top.
        assert_eq!(baseline, top + 22);
        assert!(advance > 0, "line {index} has a measured advance");
    }
    // The minimap drew every marker the prefix holds, and its labels are the corpus' races.
    assert_eq!(
        value
            .pointer("/minimap/report/markers")
            .and_then(Value::as_u64),
        Some(markers as u64)
    );
    assert_eq!(
        value
            .pointer("/minimap/report/markers_drawn")
            .and_then(Value::as_u64),
        Some(markers as u64)
    );
    assert_eq!(
        value
            .pointer("/minimap/report/markers_outside")
            .and_then(Value::as_u64),
        Some(0)
    );
    let id_count = value
        .pointer("/labels/ids")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    assert!(id_count >= 1);
    if value.pointer("/labels/resolved").and_then(Value::as_u64) == Some(id_count as u64) {
        let legend = value
            .pointer("/labels/legend")
            .and_then(Value::as_array)
            .expect("a legend");
        let text = legend.iter().filter_map(Value::as_str).collect::<Vec<_>>();
        // Every resolved entry is `Name (id)`, and the names are the six avatar races the
        // TextID vocabulary carries (`evidence/wave-an-04-mapleft.md` §3).
        let races = ["Humans", "Elves", "Dwarves", "Trolls", "Orcs", "Darkelves"];
        assert!(
            text.iter().any(|line| races
                .iter()
                .any(|race| line.starts_with(&format!("{race} (")))),
            "a race label is drawn: {text:?}"
        );
        for line in &text {
            assert!(line.contains(" ("), "a legend line names its id: {line}");
        }
    } else {
        // The database is absent: the ids must still be reported, with the reason.
        let source = value
            .pointer("/labels/source")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(source.contains("unresolved"), "{source}");
        assert!(source.contains("GameData.cff"), "{source}");
    }
    // The cadence is stated, and a paced run is inside its tolerance.
    assert_eq!(
        value.pointer("/pacing/frames").and_then(Value::as_u64),
        Some(6)
    );
    assert_eq!(
        value.pointer("/pacing/fps").and_then(Value::as_f64),
        Some(30.0)
    );
    assert_eq!(
        value
            .pointer("/pacing/tolerance_seconds")
            .and_then(Value::as_f64),
        Some(0.083)
    );
    assert_eq!(
        value
            .pointer("/pacing/within_tolerance")
            .and_then(Value::as_bool),
        Some(true)
    );
    // The sidecar is the same evidence, written down: schema, metrics and the marker counts.
    let text = std::fs::read_to_string(metadata).expect("read the sidecar");
    let sidecar: Value = serde_json::from_str(&text).expect("the sidecar is JSON");
    assert_eq!(
        sidecar.get("schema").and_then(Value::as_str),
        Some(sf_render::UI_CAPTURE_SCHEMA)
    );
    assert_eq!(
        sidecar.get("subject").and_then(Value::as_str),
        map.file_name().and_then(|n| n.to_str())
    );
    assert_eq!(
        sidecar
            .pointer("/metrics/line_step")
            .and_then(Value::as_u64),
        Some(31)
    );
    assert_eq!(
        sidecar
            .pointer("/minimap/markers_drawn")
            .and_then(Value::as_u64),
        Some(markers as u64)
    );
    assert_eq!(
        sidecar.pointer("/hud/0/top").and_then(Value::as_i64),
        Some(20)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unpaced_run_reports_drift_beyond_the_tolerance() {
    let Some(corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some((map, _)) = map_with_markers(&corpus) else {
        eprintln!("skip: no corpus map with 0x35 markers");
        return;
    };
    let dir = scratch("unpaced");
    let ctx = Context::new_cli(&dir);
    let mut params = base_params(&map);
    if let Some(object) = params.as_object_mut() {
        object.insert("realtime".to_string(), json!(false));
    }
    let value = dispatch(&ctx, "ui.run", &params).expect("an unpaced run still draws");
    let drift = value
        .pointer("/pacing/drift_seconds")
        .and_then(Value::as_f64)
        .expect("a drift");
    let tolerance = value
        .pointer("/pacing/tolerance_seconds")
        .and_then(Value::as_f64)
        .expect("a tolerance");
    assert!(drift < -tolerance, "drift {drift} tolerance {tolerance}");
    assert_eq!(
        value
            .pointer("/pacing/within_tolerance")
            .and_then(Value::as_bool),
        Some(false)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn labels_false_draws_the_ids_and_says_so() {
    let Some(corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some((map, _)) = map_with_markers(&corpus) else {
        eprintln!("skip: no corpus map with 0x35 markers");
        return;
    };
    let dir = scratch("nolabels");
    let ctx = Context::new_cli(&dir);
    let mut params = base_params(&map);
    if let Some(object) = params.as_object_mut() {
        object.insert("labels".to_string(), json!(false));
    }
    let value = dispatch(&ctx, "ui.run", &params).expect("ui.run draws");
    assert_eq!(
        value.pointer("/labels/resolved").and_then(Value::as_u64),
        Some(0)
    );
    let legend = value
        .pointer("/labels/legend")
        .and_then(Value::as_array)
        .expect("a legend");
    assert!(!legend.is_empty());
    for line in legend.iter().filter_map(Value::as_str) {
        assert!(line.starts_with("label ("), "{line}");
    }
    let source = value
        .pointer("/labels/source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(source.contains("labels=false"), "{source}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_offscreen_run_says_it_opened_no_window_and_the_windowed_one_needs_the_main_thread() {
    let Some(corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some((map, _)) = map_with_markers(&corpus) else {
        eprintln!("skip: no corpus map with 0x35 markers");
        return;
    };
    let dir = scratch("window");
    let ctx = Context::new_cli(&dir);
    // The contract the first slice shipped: no window, no presentation block.
    let value = dispatch(&ctx, "ui.run", &base_params(&map)).expect("ui.run draws");
    assert_eq!(value.get("window").and_then(Value::as_bool), Some(false));
    assert!(value.get("presentation").is_some_and(Value::is_null));
    // The windowed path refuses **by name** on a worker thread instead of opening an event loop
    // (winit panics there), so the refusal is the contract a test can hold.
    let mut params = base_params(&map);
    if let Some(object) = params.as_object_mut() {
        object.insert("window".to_string(), json!(true));
    }
    let failure = dispatch(&ctx, "ui.run", &params).expect_err("a worker thread cannot present");
    assert!(failure.to_string().contains("main thread"), "{failure}");
    // And a presentation that claimed not to keep the cadence is refused before any work.
    if let Some(object) = params.as_object_mut() {
        object.insert("realtime".to_string(), json!(false));
    }
    let failure = dispatch(&ctx, "ui.run", &params).expect_err("an unpaced run cannot present");
    let text = failure.to_string();
    assert!(
        text.contains("realtime") || text.contains("main thread"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_map_without_a_lightmap_is_refused_by_name() {
    let Some(corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some(map) = map_without_lightmap(&corpus) else {
        eprintln!("skip: every sampled map carries 0x35");
        return;
    };
    let dir = scratch("nolightmap");
    let ctx = Context::new_cli(&dir);
    let failure = dispatch(&ctx, "ui.run", &base_params(&map)).expect_err("refused");
    let text = failure.to_string();
    assert!(text.contains("0x35"), "{text}");
    assert!(!dir.join("run").join("hud.png").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_that_is_not_a_face_is_refused_by_name() {
    let Some(corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some((map, _)) = map_with_markers(&corpus) else {
        eprintln!("skip: no corpus map with 0x35 markers");
        return;
    };
    let dir = scratch("badfont");
    let not_a_face = dir.join("not-a-face.tga");
    std::fs::write(&not_a_face, b"this is not a targa sheet").expect("write");
    let ctx = Context::new_cli(&dir);
    let mut params = base_params(&map);
    if let Some(object) = params.as_object_mut() {
        object.insert("font".to_string(), json!(not_a_face.to_string_lossy()));
    }
    let failure = dispatch(&ctx, "ui.run", &params).expect_err("refused");
    assert!(
        !failure.to_string().is_empty(),
        "the refusal must say why it is not a face"
    );
    assert!(!dir.join("run").join("hud.png").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

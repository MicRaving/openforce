// SPDX-License-Identifier: GPL-3.0-or-later
//! `render.capture` end to end through the registry (`docs/ARCHITECTURE.md` section 5).
//!
//! The command is reachable from all three fronts (the gate in `tests/fronts.rs` proves that).
//! These tests drive it in process and assert the contract the command owns: a named tick, a
//! camera, an image and a metadata sidecar on a machine with a device, and a **loud skip** with
//! no image on a machine without one — never a panic and never a fabricated frame.
//!
//! Tests that need the corpus skip with a printed reason when `SPELLFORCE_CORPUS` is absent.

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

fn files_with(dir: &Path, ext: &str) -> Vec<PathBuf> {
    fn go(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
        if depth > 5 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                go(&p, ext, out, depth.saturating_add(1));
            } else if p
                .extension()
                .map(|x| x.eq_ignore_ascii_case(ext))
                .unwrap_or(false)
            {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    go(dir, ext, &mut out, 0);
    out.sort();
    out
}

fn smallest_map(root: &Path) -> Option<PathBuf> {
    let mut maps = Vec::new();
    for rel in ["map", "Editor/maps", "Editor\\maps"] {
        let dir = root.join(rel);
        if dir.is_dir() {
            maps.extend(files_with(&dir, "map"));
        }
    }
    maps.sort_by_key(|p| {
        (
            std::fs::metadata(p).map(|m| m.len()).unwrap_or(u64::MAX),
            p.clone(),
        )
    });
    maps.into_iter().next()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sfkit-render-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch");
    dir
}

/// Without a world and without a map, the command refuses with a schema error — never the
/// "unknown command" refusal, and never a panic.
#[test]
fn render_capture_without_a_world_is_a_schema_error_not_a_miss() {
    let root = scratch("no-world");
    let ctx = Context::new(root.clone());
    let error = dispatch(&ctx, "render.capture", &serde_json::json!({}))
        .unwrap_err()
        .to_string();
    assert!(!error.contains("unknown command"), "{error}");
    assert!(error.contains("no world"), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A real map + a real `.msb` through the registry: the command reports `captured` with an image
/// and a sidecar, or `skipped` with a reason. Either way it is not an error.
#[test]
fn render_capture_over_a_real_map_captures_or_skips() {
    let Some(corpus) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let Some(map) = smallest_map(&corpus) else {
        println!("skip: no .map in the corpus");
        return;
    };
    let mesh = corpus.join("mesh").join("building_darkelf_arcanum.msb");
    if !mesh.is_file() {
        println!("skip: the golden .msb is absent");
        return;
    }

    let root = scratch("real-map");
    let ctx = Context::new(root.clone());
    dispatch(
        &ctx,
        "game.world.create",
        &serde_json::json!({ "map": map.to_string_lossy(), "install": "no-install" }),
    )
    .expect("game.world.create");
    dispatch(
        &ctx,
        "game.figure.spawn",
        &serde_json::json!({ "cell": { "x": 8, "y": 8 } }),
    )
    .expect("game.figure.spawn");

    let params = serde_json::json!({
        "path": "captures/frame.png",
        "tick": 0,
        "width": 320,
        "height": 200,
        "camera": { "name": "overview", "eye": [128.0, 260.0, -120.0], "target": [128.0, 0.0, 128.0] },
        "object_mesh": mesh.to_string_lossy(),
    });
    let result = dispatch(&ctx, "render.capture", &params).expect("render.capture");
    let status = result.get("status").and_then(Value::as_str).unwrap_or("");
    assert!(status == "captured" || status == "skipped", "{result}");
    assert!(
        result.get("sim_hash").and_then(Value::as_str).is_some(),
        "the metadata must carry the sim hash"
    );
    let stats = result.get("stats").expect("stats");
    assert_eq!(
        stats.get("object_nodes").and_then(Value::as_u64),
        Some(1),
        "the spawned figure carries the object mesh: {result}"
    );
    assert!(
        stats
            .get("drawn_triangles")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            > 0,
        "the scene must have geometry: {result}"
    );
    if status == "captured" {
        let image = result.get("image").and_then(Value::as_str).unwrap();
        let metadata = result.get("metadata").and_then(Value::as_str).unwrap();
        assert!(Path::new(image).is_file(), "the image must exist");
        assert!(Path::new(metadata).is_file(), "the sidecar must exist");
        let text = std::fs::read_to_string(metadata).unwrap();
        assert!(text.contains("openforce.render.capture.v1"), "{text}");
        println!(
            "captured: {image} ({})",
            result.get("adapter").unwrap_or(&Value::Null)
        );
    } else {
        let reason = result.get("reason").and_then(Value::as_str).unwrap_or("");
        assert!(!reason.is_empty());
        assert!(!root.join("captures").join("frame.png").exists());
        println!("skipped: {reason}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A tick that does not match the session's tick is refused — a capture cannot rewind the world.
#[test]
fn render_capture_refuses_a_tick_the_session_is_not_at() {
    let root = scratch("tick");
    let ctx = Context::new(root.clone());
    dispatch(
        &ctx,
        "game.world.create",
        &serde_json::json!({ "size": 8, "install": "no-install" }),
    )
    .expect("game.world.create");
    dispatch(&ctx, "game.step", &serde_json::json!({ "ticks": 3 })).expect("game.step");
    let error = dispatch(&ctx, "render.capture", &serde_json::json!({ "tick": 2 }))
        .unwrap_err()
        .to_string();
    assert!(error.contains("cannot rewind"), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A capture writes into its **own** run directory, never into the working directory — the
/// rule the scenario runner, the perf harness, `audio.capture` and `parity`/`mods` all had to
/// learn (`xtask rundirs` enforces it now). Whether or not this machine has a GPU, the working
/// directory must gain nothing but the run directory.
#[test]
fn a_capture_writes_into_its_own_run_directory() {
    let Some(map) = first_map() else {
        println!("skip: no .map under the corpus");
        return;
    };
    let dir = std::env::temp_dir().join(format!("sf-render-run-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let ctx = Context::new(dir.clone());
    let report = dispatch(
        &ctx,
        "render.capture",
        &json!({ "map_path": map.to_string_lossy(), "width": 64, "height": 48 }),
    )
    .expect("the capture command answers");
    let status = report["status"].as_str().unwrap_or("");
    assert!(
        status == "captured" || status == "skipped",
        "either it captured or it said why: {report}"
    );
    let entries: Vec<String> = std::fs::read_dir(&dir)
        .expect("read the working directory")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        entries,
        vec![".openforce-runs".to_string()],
        "the working directory gains nothing but the run directory"
    );
    if status == "captured" {
        let image = report["image"]
            .as_str()
            .expect("the capture names its image");
        assert!(
            image.contains(".openforce-runs"),
            "the image lives in the run directory: {image}"
        );
        assert!(std::path::Path::new(image).is_file(), "{image}");
    }

    // A run directory that escapes the session is refused, on every front.
    let escaping = dispatch(
        &ctx,
        "render.capture",
        &json!({ "map_path": map.to_string_lossy(), "run_dir": "../evil" }),
    )
    .expect_err("an escaping run_dir is refused");
    assert!(
        escaping.to_string().contains("leaves the run directory"),
        "{escaping}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The first `.map` under the corpus, or `None`.
fn first_map() -> Option<std::path::PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| {
            std::path::PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked")
        });
    let mut stack = vec![root];
    let mut found = Vec::new();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("map"))
                .unwrap_or(false)
            {
                found.push(path);
            }
        }
    }
    found.sort();
    found.into_iter().next()
}

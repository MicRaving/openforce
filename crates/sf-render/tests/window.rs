// SPDX-License-Identifier: GPL-3.0-or-later
//! The bounded windowed front, made testable (`crates/sf-render/src/window.rs`).
//!
//! A window cannot be looked at by a test, so the front's **verifiable** part is the bounded run:
//! it draws N frames through the same render path and writes the last one through the same
//! capture contract, so this suite can assert that the windowed path's frame carries the same
//! metadata as the offscreen capture at the same tick and camera.
//!
//! `run_windowed` itself is **not** exercised here: `winit` panics when an event loop is created
//! off the main thread, and a test body runs on a worker thread. The windowed presentation is
//! driven from the binary's `main` (the main thread) and recorded in
//! `evidence/wave-s-11-window.md`; what is asserted here is the artefact both paths share.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::{Figure, JobTable, MapGrid, World};
use sf_render::{
    build_scene, capture_scene, run_bounded, BoundedCapture, CaptureMetadata, CaptureOutcome,
    CaptureRequest, Scene, SceneBuildOptions,
};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sf-render-window-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch");
    dir
}

/// A world with one entity and a placeholder cube: geometry without a corpus.
fn probe_scene() -> Scene {
    let mut world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
    world.insert(1, Figure::default());
    let options = SceneBuildOptions {
        placeholder_objects: true,
        ..SceneBuildOptions::default()
    };
    build_scene(&world, &options).unwrap()
}

fn bounded(dir: &Path, stem: &str, tick: u64) -> BoundedCapture {
    BoundedCapture {
        image_path: dir.join(format!("{stem}.png")),
        metadata_path: dir.join(format!("{stem}.json")),
        width: 96,
        height: 64,
        tick,
        sim_hash: "0".repeat(16),
        build: "test".to_string(),
    }
}

/// The **frame contract** without the file name or the device description: what must match for
/// two runs to have produced the same frame (`image` names the file; `backend`/`adapter` name the
/// device, which is machine information — a machine with more than one adapter may legitimately
/// draw the two frames on different devices, and the test records that rather than asserting it).
fn contract(metadata: &CaptureMetadata) -> serde_json::Value {
    let mut value = serde_json::to_value(metadata).unwrap();
    value["image"] = serde_json::json!("<name>");
    value["backend"] = serde_json::json!("<device>");
    value["adapter"] = serde_json::json!("<device>");
    value
}

/// Field-by-field, so a failure names the field that diverged rather than only the JSON blob.
fn assert_same_contract(a: &CaptureMetadata, b: &CaptureMetadata) {
    assert_eq!(a.schema, b.schema, "schema");
    assert_eq!(a.tick, b.tick, "tick");
    assert_eq!(a.sim_hash, b.sim_hash, "sim_hash");
    assert_eq!(a.build, b.build, "build");
    assert_eq!(a.resolution, b.resolution, "resolution");
    assert_eq!(a.camera, b.camera, "camera");
    assert_eq!(a.stats, b.stats, "stats");
    assert_eq!(a.notes, b.notes, "notes");
    assert_eq!(a.frame_bytes, b.frame_bytes, "frame_bytes");
}

/// **The teeth.** The bounded windowed run's frame carries the same metadata as the offscreen
/// capture at the same tick and camera, and a different tick produces different metadata — so the
/// equality check can fail.
#[test]
fn a_bounded_run_matches_the_offscreen_capture_and_a_wrong_tick_differs() {
    let dir = scratch("match");
    let scene = probe_scene();
    assert!(scene.stats.has_geometry());

    let report = run_bounded(scene.clone(), 3, Some(bounded(&dir, "bounded", 0))).unwrap();
    if let Some(reason) = &report.skip_reason {
        println!("skip: {reason}");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    assert_eq!(report.frames_rendered, 3, "every frame must be drawn");
    assert!(!report.presented, "the bounded path opens no window");
    let result = report.capture.expect("a capture was requested");
    assert!(result.image_path.is_file(), "the image must exist");
    assert!(result.metadata_path.is_file(), "the sidecar must exist");
    let bounded_meta = result.metadata;

    let request = CaptureRequest {
        scene: scene.clone(),
        image_path: dir.join("offscreen.png"),
        metadata_path: dir.join("offscreen.json"),
        width: 96,
        height: 64,
        tick: 0,
        sim_hash: "0".repeat(16),
        build: "test".to_string(),
    };
    let offscreen_meta = match capture_scene(&request).unwrap() {
        CaptureOutcome::Captured(result) => result.metadata,
        CaptureOutcome::Skipped { reason } => {
            println!("skip: {reason}");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
    };
    assert_eq!(
        contract(&bounded_meta),
        contract(&offscreen_meta),
        "the bounded run and the offscreen capture must record the same frame contract"
    );
    assert_same_contract(&bounded_meta, &offscreen_meta);
    assert_eq!(bounded_meta.backend, "wgpu");
    assert!(!bounded_meta.adapter.is_empty(), "the device must be named");

    // The negative control: the tick is part of the contract, so a different tick must differ.
    let other = run_bounded(scene.clone(), 1, Some(bounded(&dir, "other", 7))).unwrap();
    let other_meta = other.capture.expect("a capture was requested").metadata;
    assert_ne!(
        contract(&other_meta),
        contract(&bounded_meta),
        "a different tick produced the same metadata: the equality check cannot fail"
    );
    assert_eq!(other_meta.tick, 7);

    println!(
        "bounded run matches the offscreen capture at tick 0 on {}; tick 7 differs ({} bytes \
         vs {} bytes)",
        bounded_meta.adapter, bounded_meta.frame_bytes, other_meta.frame_bytes
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A bounded run needs at least one frame; zero is refused, not silently run.
#[test]
fn a_bounded_run_needs_at_least_one_frame() {
    let e = run_bounded(probe_scene(), 0, None).unwrap_err().to_string();
    assert!(e.contains("at least one frame"), "{e}");
}

/// The negative control the capture path already owns, carried to the bounded run: an empty
/// scene is skipped with a reason and writes nothing.
#[test]
fn a_bounded_run_of_an_empty_scene_is_skipped_loudly() {
    let dir = scratch("empty");
    let world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
    let scene = build_scene(&world, &SceneBuildOptions::default()).unwrap();
    let report = run_bounded(scene, 2, Some(bounded(&dir, "empty", 0))).unwrap();
    let reason = report.skip_reason.expect("an empty scene must be skipped");
    assert!(reason.contains("no geometry"), "{reason}");
    assert!(!dir.join("empty.png").exists(), "no image may be written");
    assert!(
        !dir.join("empty.json").exists(),
        "no sidecar may be written"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The bounded run's cost on this machine, with semantics: `run_bounded` creates one device and
/// draws `frames` frames plus one readback/encode, so the per-frame figure is the render path's.
/// A machine-specific observation, **not a frame-time budget** (`docs/PARITY.md` §6.1).
#[test]
fn the_bounded_run_cost_is_measured() {
    let dir = scratch("cost");
    let scene = probe_scene();
    let frames = 5u64;
    let start = std::time::Instant::now();
    let report = run_bounded(scene, frames, Some(bounded(&dir, "cost", 0))).unwrap();
    let elapsed = start.elapsed().as_secs_f64();
    match (&report.skip_reason, &report.capture) {
        (Some(reason), _) => println!("skip: {reason}"),
        (None, Some(result)) => println!(
            "bounded run: {frames} frames at {}x{} in {:.1} ms ({:.2} ms/frame incl. device \
             creation and one readback+PNG); {} triangles; adapter {}",
            result.metadata.resolution[0],
            result.metadata.resolution[1],
            elapsed * 1000.0,
            elapsed * 1000.0 / frames as f64,
            result.metadata.stats.drawn_triangles,
            result.metadata.adapter
        ),
        (None, None) => println!("skip: the run produced no capture"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

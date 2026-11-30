// SPDX-License-Identifier: GPL-3.0-or-later
//! Capture tests (device-less): the skip is loud and the image is never faked.
//!
//! The capture is offscreen-first and needs no window. On a machine with no adapter it must
//! answer `Skipped` with a reason and write nothing; on a machine with one it must write a PNG
//! and a metadata sidecar. Neither outcome is an error and neither panics.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::{Figure, JobTable, MapGrid, World};
use sf_render::{build_scene, capture_scene, CaptureOutcome, CaptureRequest, SceneBuildOptions};

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("sf-render-capture-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch");
    dir
}

/// A world with one entity and a placeholder cube, so the scene has geometry without a corpus.
fn probe_scene() -> sf_render::Scene {
    let mut world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
    world.insert(1, Figure::default());
    let options = SceneBuildOptions {
        placeholder_objects: true,
        ..SceneBuildOptions::default()
    };
    build_scene(&world, &options).unwrap()
}

/// The negative control: an empty scene is skipped with a reason and writes no image.
#[test]
fn an_empty_scene_is_skipped_without_writing_an_image() {
    let dir = scratch("empty");
    let world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
    let scene = build_scene(&world, &SceneBuildOptions::default()).unwrap();
    let request = CaptureRequest {
        scene,
        image_path: dir.join("frame.png"),
        metadata_path: dir.join("frame.json"),
        width: 64,
        height: 48,
        tick: 0,
        sim_hash: "0".repeat(16),
        build: "test".to_string(),
    };
    let outcome = capture_scene(&request).unwrap();
    assert!(!outcome.is_captured());
    assert!(outcome.skip_reason().unwrap().contains("no geometry"));
    assert!(!dir.join("frame.png").exists());
    assert!(!dir.join("frame.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A scene with geometry either captures (a device exists) or skips loudly (it does not); never
/// an error, never a panic, and the metadata is on disk only when an image is.
#[test]
fn a_scene_with_geometry_captures_or_skips_loudly() {
    let dir = scratch("geometry");
    let scene = probe_scene();
    assert!(scene.stats.has_geometry());
    let request = CaptureRequest {
        scene,
        image_path: dir.join("frame.png"),
        metadata_path: dir.join("frame.json"),
        width: 96,
        height: 64,
        tick: 0,
        sim_hash: "0".repeat(16),
        build: "test".to_string(),
    };
    match capture_scene(&request).unwrap() {
        CaptureOutcome::Captured(result) => {
            assert!(result.image_path.is_file(), "the image must exist");
            assert!(result.metadata_path.is_file(), "the sidecar must exist");
            assert_eq!(result.metadata.resolution, [96, 64]);
            assert_eq!(result.metadata.tick, 0);
            assert!(result.metadata.frame_bytes >= 96 * 64 * 4);
            let text = std::fs::read_to_string(&result.metadata_path).unwrap();
            assert!(text.contains("openforce.render.capture.v1"), "{text}");
            println!(
                "captured on {}: {} bytes, {}",
                result.metadata.adapter,
                result.metadata.frame_bytes,
                text.len()
            );
        }
        CaptureOutcome::Skipped { reason } => {
            assert!(!reason.is_empty(), "a skip must carry its reason");
            assert!(!dir.join("frame.png").exists(), "no image may be written");
            assert!(
                !dir.join("frame.json").exists(),
                "no sidecar may be written"
            );
            println!("skipped: {reason}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The capture cost on this machine, with semantics: `capture_scene` creates a device, renders,
/// reads back and encodes a PNG, so the full-command cost is dominated by device creation. This
/// measures the **render + readback** alone by reusing one backend, so the two costs are visible
/// side by side. A machine-specific observation, **not a frame-time budget**
/// (`docs/PARITY.md` §6.1's rule).
#[test]
fn the_capture_cost_is_measured() {
    use sf_render::gpu::{RenderBackend, WgpuBackend};

    let dir = scratch("cost");
    let scene = probe_scene();
    let request = CaptureRequest {
        scene,
        image_path: dir.join("cost.png"),
        metadata_path: dir.join("cost.json"),
        width: 640,
        height: 480,
        tick: 0,
        sim_hash: "0".repeat(16),
        build: "test".to_string(),
    };
    let start = std::time::Instant::now();
    let outcome = capture_scene(&request).unwrap();
    let full = start.elapsed().as_secs_f64();
    if let CaptureOutcome::Skipped { reason } = &outcome {
        println!("capture skipped: {reason}");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }

    // Reuse one backend: this is the pass + readback with the device already up.
    let Some(backend) = WgpuBackend::create(&request.scene).unwrap() else {
        println!("capture skipped: no adapter for the render-only measurement");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    let mut render_ms = Vec::new();
    let mut bytes = 0usize;
    for _ in 0..3 {
        let start = std::time::Instant::now();
        let frame = backend.render_offscreen(&request.scene, 640, 480).unwrap();
        render_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        bytes = frame.byte_len();
    }
    let best = render_ms.iter().cloned().fold(f64::MAX, f64::min);
    println!(
        "capture 640x480: full command (device + pass + readback + png) {:.2} ms; render+readback \
         alone, best of 3 = {:.2} ms ({render_ms:?} ms), {bytes} bytes, adapter {}",
        full * 1000.0,
        best,
        backend.adapter_description()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

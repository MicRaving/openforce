// SPDX-License-Identifier: GPL-3.0-or-later
//! The UI's presented path, without a window (`crates/sf-render/src/ui_window.rs`).
//!
//! [`sf_render::run_ui_windowed`] itself is **not** exercised here: `winit` panics when an event
//! loop is created off the main thread, and a test body runs on a worker thread. What a test can
//! drive is [`sf_render::run_ui_presented`], which is the window's own presenter and its own
//! capture - no swapchain. The proofs:
//!
//! * the capture is written from the **presenter's readback**, and that readback is compared
//!   with the frame the composer produced: `equal`, every pixel, zero mismatched channels;
//! * the comparison **can** fail: a one-pixel shift and a one-value change are both seen (the
//!   unit test in the module plants them, and this suite re-checks the same rule over a frame
//!   shaped like the UI's);
//! * a machine with **no adapter** composes and captures on the CPU and says that nothing was
//!   presented - it never claims a presentation it did not make.
//!
//! The windowed run on this machine is recorded in `evidence/wave-ap-13-panel.md`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::Frame;
use sf_render::{
    compare_frames, run_ui_presented, FontAtlas, Panel, PanelRequest, Rect, UiCaptureRequest,
    UiRunRequest,
};
use std::path::PathBuf;
use std::time::Instant;

/// A 256-texel sheet whose every cell advances by 6 and paints a 3 x 2 block, with the advance
/// bar on the band's last row: the same synthetic face the crate's unit tests measure.
fn synthetic_face() -> Vec<u8> {
    const COLUMNS: usize = 16;
    const GLYPHS: usize = COLUMNS * 14;
    let sheet = 256u32;
    let cell = 16u32;
    let mut rgba = vec![0u8; (sheet * sheet * 4) as usize];
    for index in 0..GLYPHS {
        let column = u32::try_from(index % COLUMNS).unwrap();
        let row = u32::try_from(index / COLUMNS).unwrap();
        let x0 = column * cell;
        let y0 = row * cell;
        for dy in 2..4u32 {
            for dx in 2..5u32 {
                let at = (((y0 + dy) * sheet + x0 + dx) * 4) as usize;
                rgba[at + 3] = 255;
            }
        }
        let y = y0 + cell - 1;
        for step in 0..6u32 {
            let at = ((y * sheet + x0 + step) * 4) as usize;
            rgba[at + 3] = 255;
        }
    }
    rgba
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sf-render-ui-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch");
    dir
}

fn request(dir: &std::path::Path, frames: u64) -> UiRunRequest {
    let atlas = FontAtlas::from_rgba("synthetic", 256, 256, &synthetic_face()).unwrap();
    let rows = (0..9)
        .map(|index| {
            sf_render::PanelRow::new(format!("machine_{index}"), index.to_string(), "2 st  3 tr")
                .with_unlabelled_fields(1)
        })
        .collect::<Vec<_>>();
    UiRunRequest {
        atlas,
        hud_lines: vec!["OpenForce - panel".to_string()],
        hud_origin: (8, 4),
        minimap: None,
        minimap_rect: Rect::new(0, 0, 0, 0),
        legend_origin: (8, 4),
        panel: Some(PanelRequest {
            panel: Panel::new("machines", rows).with_unlabelled_reason("the words are unlabelled"),
            rect: Rect::new(8, 40, 200, 4 * 15 + 2 * 4 + 30),
            page: 0,
        }),
        width: 256,
        height: 192,
        fps: 30.0,
        frames,
        pace: false,
        capture: Some(UiCaptureRequest {
            image_path: dir.join("panel.png"),
            metadata_path: dir.join("panel.json"),
        }),
        subject: "synthetic panel".to_string(),
        tick: 3,
        sim_hash: "0123456789abcdef".to_string(),
        build: "test".to_string(),
        epoch: Instant::now(),
    }
}

/// A frame shifted one pixel down: the positive control for the equality check.
fn shifted(frame: &Frame) -> Frame {
    let row = (frame.width * 4) as usize;
    let mut rgba8 = frame.rgba8.clone();
    rgba8.rotate_right(row);
    Frame {
        width: frame.width,
        height: frame.height,
        rgba8,
    }
}

#[test]
fn the_presented_frame_is_the_captured_frame_pixel_for_pixel() {
    let dir = scratch("present");
    let report = run_ui_presented(request(&dir, 2)).expect("the panel run draws");
    let presentation = report.presentation.expect("a presented run reports itself");
    // The capture is a real file at the frame's resolution, written from the readback.
    let capture = report.capture.expect("a capture was asked for");
    assert!(capture.image_path.is_file());
    assert!(capture.metadata_path.is_file());
    assert_eq!(capture.metadata.resolution, [256, 192]);
    let reason = presentation.fallback_reason.clone();
    if reason.is_none() {
        // A device exists: the presenter ran, and its pixels are the composed frame's.
        let comparison = presentation.comparison;
        assert!(comparison.equal, "{comparison:?}");
        assert_eq!(comparison.mismatched_pixels, 0);
        assert_eq!(comparison.worst_channel_difference, 0);
        assert_eq!(comparison.compared_pixels, 256 * 192);
        // The headless path opens no window, and says so rather than implying one.
        assert!(!presentation.presented);
        assert_eq!(presentation.frames_to_window, 0);
        assert_eq!(presentation.compared_frame, 1);
        let adapter = presentation.adapter.clone().unwrap_or_default();
        assert!(!adapter.is_empty(), "the device must be named");
        assert!(
            presentation.method.contains("pixel by pixel"),
            "{}",
            presentation.method
        );
        assert!(presentation
            .not_presented
            .iter()
            .any(|line| line.contains("swapchain")));
        println!(
            "presented == captured: {} pixels, 0 mismatched, on {adapter}",
            comparison.compared_pixels
        );
    }
    if let Some(reason) = reason {
        // No adapter: the frame was composed and captured, and nothing was presented.
        assert!(reason.contains("no wgpu adapter"), "{reason}");
        println!("skip presentation: {reason}");
    }
    // The sidecar carries the panel and the same numbers.
    let text = std::fs::read_to_string(&capture.metadata_path).unwrap();
    let sidecar: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        sidecar.pointer("/panel/page").and_then(|v| v.as_u64()),
        Some(0)
    );
    assert_eq!(
        sidecar
            .pointer("/panel/unlabelled_reason")
            .and_then(|v| v.as_str()),
        Some("the words are unlabelled")
    );
    // The control: the check the run relies on sees a one-pixel shift of the *captured* frame,
    // so a presenter that moved the picture could not pass it.
    let captured = Frame {
        width: 256,
        height: 192,
        rgba8: image_bytes(&capture.image_path),
    };
    let comparison = compare_frames(&shifted(&captured), &captured);
    assert!(!comparison.equal, "a one-pixel shift must be seen");
    assert!(comparison.mismatched_pixels > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The PNG's pixels, decoded with the same encoder's counterpart (`png`), so the file on disk is
/// what is compared - not a value the run kept in memory.
fn image_bytes(path: &std::path::Path) -> Vec<u8> {
    let file = std::fs::File::open(path).expect("open the capture");
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder.read_info().expect("the capture is a PNG");
    let mut buffer = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut buffer).expect("decode the capture");
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(
        buffer.len(),
        (info.width * info.height * 4) as usize,
        "the PNG is 8-bit RGBA"
    );
    buffer
}

#[test]
fn a_run_that_composed_the_wrong_page_is_refused_by_name() {
    let dir = scratch("badpage");
    let mut req = request(&dir, 1);
    if let Some(panel) = req.panel.as_mut() {
        panel.page = 99;
    }
    let failure = run_ui_presented(req).expect_err("a page past the last is refused");
    let text = failure.to_string();
    assert!(text.contains("page 99"), "{text}");
    assert!(!dir.join("panel.png").exists(), "no image may be written");
    let _ = std::fs::remove_dir_all(&dir);
}

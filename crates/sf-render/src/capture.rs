// SPDX-License-Identifier: GPL-3.0-or-later
//! The capture: render a scene offscreen, write the image and a metadata sidecar.
//!
//! This is the contract `docs/AGENT_SURFACE.md` §3 fixes for a **caused capture**: the image is
//! produced by the real render path, and it is never the only evidence — the sidecar carries the
//! tick, the camera, the sim hash, the build id and the resolution, and the scene's own counts
//! so a capture cannot silently render an empty scene.
//!
//! **Offscreen-first.** The frame is rendered into a texture and copied to host memory; the
//! window system's swapchain is never read (`docs/AGENT_SURFACE.md` §3, rule 2). A machine with
//! no adapter returns [`CaptureOutcome::Skipped`] with a reason — never a panic and never a
//! fabricated image.

use crate::camera::CameraSpec;
use crate::error::{err, path_err, ErrorKind, R};
use crate::gpu::{Frame, RenderBackend, WgpuBackend};
use crate::scene::{Scene, SceneStats};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The metadata schema id, so a consumer can tell one sidecar revision from another.
pub const CAPTURE_METADATA_SCHEMA: &str = "openforce.render.capture.v1";

/// What to render and where to write it. The paths are resolved by the caller (the run
/// directory owns path safety).
#[derive(Clone, Debug)]
pub struct CaptureRequest {
    pub scene: Scene,
    pub image_path: PathBuf,
    pub metadata_path: PathBuf,
    pub width: u32,
    pub height: u32,
    /// The named tick the capture is taken at.
    pub tick: u64,
    /// The session's state hash, as text.
    pub sim_hash: String,
    /// The build id.
    pub build: String,
}

/// The metadata sidecar written beside the image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptureMetadata {
    pub schema: String,
    pub tick: u64,
    pub sim_hash: String,
    pub build: String,
    pub resolution: [u32; 2],
    pub camera: CameraSpec,
    pub stats: SceneStats,
    pub backend: String,
    pub adapter: String,
    /// The image's file name, relative to the metadata file.
    pub image: String,
    /// The scene's own notes: what was applied and what was not.
    pub notes: Vec<String>,
    /// How many bytes the readback carried.
    pub frame_bytes: usize,
}

/// A written capture.
#[derive(Clone, Debug)]
pub struct CaptureResult {
    pub image_path: PathBuf,
    pub metadata_path: PathBuf,
    pub metadata: CaptureMetadata,
}

/// The outcome of a capture attempt: a written capture, or a loud skip.
#[derive(Clone, Debug)]
pub enum CaptureOutcome {
    Captured(Box<CaptureResult>),
    Skipped { reason: String },
}

impl CaptureOutcome {
    pub fn is_captured(&self) -> bool {
        matches!(self, CaptureOutcome::Captured(_))
    }

    pub fn skip_reason(&self) -> Option<&str> {
        match self {
            CaptureOutcome::Captured(_) => None,
            CaptureOutcome::Skipped { reason } => Some(reason),
        }
    }
}

/// An already-rendered frame plus everything the sidecar records.
///
/// This is the **one** place an image and its metadata sidecar are produced. [`capture_scene`]
/// (the offscreen path) and the bounded windowed run (`crate::window`) both go through
/// [`write_capture`], so the windowed artefact cannot drift from the offscreen one: the two are
/// written by the same code from the same [`Scene`], differing only in which renderer drew the
/// frame (`docs/AGENT_SURFACE.md` §3, rule 4).
pub struct CaptureWrite<'a> {
    pub image_path: &'a Path,
    pub metadata_path: &'a Path,
    pub scene: &'a Scene,
    pub tick: u64,
    pub sim_hash: &'a str,
    pub build: &'a str,
    /// The backend's label, e.g. `wgpu`.
    pub backend: &'a str,
    /// The device description the frame was drawn on.
    pub adapter: &'a str,
}

/// Write a rendered frame as a capture: the PNG image and its metadata sidecar.
pub fn write_capture(frame: &Frame, write: &CaptureWrite<'_>) -> R<CaptureResult> {
    write_png(write.image_path, frame)?;
    let image_name = write
        .image_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| write.image_path.display().to_string());
    let metadata = CaptureMetadata {
        schema: CAPTURE_METADATA_SCHEMA.to_string(),
        tick: write.tick,
        sim_hash: write.sim_hash.to_string(),
        build: write.build.to_string(),
        resolution: [frame.width, frame.height],
        camera: write.scene.camera.clone(),
        stats: write.scene.stats.clone(),
        backend: write.backend.to_string(),
        adapter: write.adapter.to_string(),
        image: image_name,
        notes: write.scene.notes.clone(),
        frame_bytes: frame.byte_len(),
    };
    write_metadata(write.metadata_path, &metadata)?;
    Ok(CaptureResult {
        image_path: write.image_path.to_path_buf(),
        metadata_path: write.metadata_path.to_path_buf(),
        metadata,
    })
}

/// Serialize the GPU section of a capture, process-wide.
///
/// The GPU layer is **not re-entrant on this platform**: two `capture_scene` calls running on
/// different threads create two `wgpu` devices at once, and the driver has been observed to take an
/// access violation (`0xC0000005`) under that - measured as **1 crash in 8** parallel runs of
/// `tests/capture_corpus.rs` against **0 in 8** serial runs. Capturing is a tooling operation, so
/// serializing it costs nothing that matters and turns an intermittent abort into a wait.
///
/// The lock is **poisoning-tolerant**: a panicking caller must not poison every later capture, so a
/// poisoned lock is still taken (the GPU state it protected is rebuilt per call anyway).
pub(crate) fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    match LOCK.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// A test's hold on the process-wide render switches: the GPU lock plus a reset of every switch
/// the lib's tests set (the lighting override, Extreme, bloom, the texture tier, the post-process
/// presets and the lab rows) when it is taken and when it drops, a panicking test included, so a
/// failed test cannot leak a setting into the next one.
#[cfg(test)]
pub(crate) struct SwitchesGuard(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

#[cfg(test)]
fn reset_switches() {
    crate::quality::set_light_override(None);
    crate::quality::set_extreme_lights(false);
    crate::quality::set_bloom(false);
    crate::quality::set_texture_low(false);
    crate::quality::set_post_aa(crate::post_aa::Preset::Off);
    crate::quality::set_sharpness(crate::post_aa::Sharpness::Off);
    crate::devtweak::reset_lab_all();
}

#[cfg(test)]
impl Drop for SwitchesGuard {
    fn drop(&mut self) {
        reset_switches();
    }
}

/// Take [`gpu_lock`] as a [`SwitchesGuard`].
#[cfg(test)]
pub(crate) fn switches_lock() -> SwitchesGuard {
    let guard = gpu_lock();
    reset_switches();
    SwitchesGuard(guard)
}

/// Render the scene offscreen and write the image and the metadata sidecar.
pub fn capture_scene(request: &CaptureRequest) -> R<CaptureOutcome> {
    if request.width == 0 || request.height == 0 {
        return Err(err(
            ErrorKind::Schema,
            "capture width and height must both be non-zero",
        ));
    }
    if !request.scene.stats.has_geometry() {
        return Ok(CaptureOutcome::Skipped {
            reason: format!(
                "the scene has no geometry ({} nodes, {} drawn triangles, {} entities); refusing \
                 to write a capture that would claim geometry",
                request.scene.nodes.len(),
                request.scene.stats.drawn_triangles,
                request.scene.stats.entities
            ),
        });
    }
    // One capture at a time: see `gpu_lock` for the measurement behind it. Held until this function
    // returns, so the device, its resources and the readback are the only GPU work in flight.
    let _gpu = gpu_lock();
    let Some(backend) = WgpuBackend::create(&request.scene)? else {
        return Ok(CaptureOutcome::Skipped {
            reason: "no wgpu adapter is available on this machine; the capture was skipped, not \
                     faked"
                .to_string(),
        });
    };
    let frame = backend.render_offscreen(&request.scene, request.width, request.height)?;
    let result = write_capture(
        &frame,
        &CaptureWrite {
            image_path: &request.image_path,
            metadata_path: &request.metadata_path,
            scene: &request.scene,
            tick: request.tick,
            sim_hash: &request.sim_hash,
            build: &request.build,
            backend: backend.kind().label(),
            adapter: &backend.adapter_description(),
        },
    )?;
    Ok(CaptureOutcome::Captured(Box::new(result)))
}

pub fn write_png(path: &Path, frame: &Frame) -> R<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| path_err(ErrorKind::Io, parent, e))?;
    }
    let file = std::fs::File::create(path).map_err(|e| path_err(ErrorKind::Io, path, e))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| path_err(ErrorKind::Io, path, e))?;
    writer
        .write_image_data(&frame.rgba8)
        .map_err(|e| path_err(ErrorKind::Io, path, e))?;
    writer
        .finish()
        .map_err(|e| path_err(ErrorKind::Io, path, e))?;
    Ok(())
}

fn write_metadata(path: &Path, metadata: &CaptureMetadata) -> R<()> {
    let text = serde_json::to_string_pretty(metadata).map_err(|e| {
        err(
            ErrorKind::Internal,
            format!("serialise capture metadata: {e}"),
        )
    })?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| path_err(ErrorKind::Io, parent, e))?;
    }
    let mut file = std::fs::File::create(path).map_err(|e| path_err(ErrorKind::Io, path, e))?;
    file.write_all(text.as_bytes())
        .map_err(|e| path_err(ErrorKind::Io, path, e))?;
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::camera::Camera;
    use crate::math::Vec3;
    use crate::scene::{SceneBuildOptions, SceneStats};
    use sf_game::{JobTable, MapGrid, World};

    fn empty_request(dir: &Path) -> CaptureRequest {
        let world = World::new(MapGrid::flat(0), JobTable::from_millis(&[]));
        let scene = crate::scene::build_scene(&world, &SceneBuildOptions::default()).unwrap();
        CaptureRequest {
            scene,
            image_path: dir.join("capture.png"),
            metadata_path: dir.join("capture.json"),
            width: 64,
            height: 64,
            tick: 0,
            sim_hash: "0".repeat(16),
            build: "test".to_string(),
        }
    }

    /// The negative control: an empty scene must not produce a capture that claims geometry.
    #[test]
    fn an_empty_scene_is_skipped_with_a_reason() {
        let dir = std::env::temp_dir().join(format!("sf-render-empty-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let outcome = capture_scene(&empty_request(&dir)).unwrap();
        assert!(!outcome.is_captured());
        let reason = outcome.skip_reason().unwrap();
        assert!(reason.contains("no geometry"), "{reason}");
        assert!(!dir.join("capture.png").exists(), "no image may be written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zero_sized_capture_is_refused() {
        let dir = std::env::temp_dir().join(format!("sf-render-zero-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut request = empty_request(&dir);
        request.width = 0;
        assert!(capture_scene(&request).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The metadata shape is the contract; this pins its fields.
    #[test]
    fn the_metadata_carries_the_contract_fields() {
        let metadata = CaptureMetadata {
            schema: CAPTURE_METADATA_SCHEMA.to_string(),
            tick: 7,
            sim_hash: "abc".to_string(),
            build: "dev".to_string(),
            resolution: [640, 480],
            camera: CameraSpec::named(
                "auto",
                Camera::look_at(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), Vec3::Y),
            ),
            stats: SceneStats::default(),
            backend: "wgpu".to_string(),
            adapter: "test".to_string(),
            image: "capture.png".to_string(),
            notes: Vec::new(),
            frame_bytes: 640 * 480 * 4,
        };
        let value = serde_json::to_value(&metadata).unwrap();
        for field in ["tick", "sim_hash", "build", "resolution", "camera", "stats"] {
            assert!(value.get(field).is_some(), "metadata is missing {field}");
        }
    }
}

/// A picture squeezed to `side` x `side` (box average, the aspect not kept: the save-info
/// chunk's display export is the whole screen in a square, SAVE-01) as BGR bytes, `side * side * 3`.
/// `bgra` says the source lanes are B, G, R, A (a window surface) rather than R, G, B, A.
pub fn squeeze_bgr(rgba8: &[u8], width: u32, height: u32, bgra: bool, side: u32) -> Vec<u8> {
    let (w, h, side_n) = (width as usize, height as usize, side as usize);
    let mut out = Vec::with_capacity(side_n * side_n * 3);
    if w == 0 || h == 0 || side_n == 0 || rgba8.len() < w * h * 4 {
        out.resize(side_n * side_n * 3, 0);
        return out;
    }
    for oy in 0..side_n {
        let (y0, y1) = (
            oy * h / side_n,
            ((oy + 1) * h / side_n).max(oy * h / side_n + 1),
        );
        for ox in 0..side_n {
            let (x0, x1) = (
                ox * w / side_n,
                ((ox + 1) * w / side_n).max(ox * w / side_n + 1),
            );
            let mut sum = [0u64; 3];
            let mut n = 0u64;
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let at = (y * w + x) * 4;
                    if let Some(&[c0, c1, c2]) = rgba8.get(at..at + 3) {
                        // Stored order is B, G, R: a BGRA surface already has it.
                        let (b, g, r) = if bgra { (c0, c1, c2) } else { (c2, c1, c0) };
                        sum[0] += u64::from(b);
                        sum[1] += u64::from(g);
                        sum[2] += u64::from(r);
                        n += 1;
                    }
                }
            }
            let n = n.max(1);
            out.extend(sum.iter().map(|s| (s / n) as u8));
        }
    }
    out
}

#[cfg(test)]
mod squeeze_tests {
    use super::squeeze_bgr;

    #[test]
    fn a_flat_picture_squeezes_to_its_colour_in_bgr_order() {
        let rgba: Vec<u8> = (0..16 * 8).flat_map(|_| [10u8, 20, 30, 255]).collect();
        let out = squeeze_bgr(&rgba, 16, 8, false, 4);
        assert_eq!(out.len(), 4 * 4 * 3);
        assert!(out.chunks(3).all(|p| p == [30, 20, 10]));
        // A BGRA surface already has the stored order.
        let bgra: Vec<u8> = (0..16 * 8).flat_map(|_| [30u8, 20, 10, 255]).collect();
        assert_eq!(squeeze_bgr(&bgra, 16, 8, true, 4), out);
    }

    #[test]
    fn two_halves_keep_their_side() {
        let mut rgba = Vec::new();
        for _y in 0..4 {
            for x in 0..8 {
                rgba.extend_from_slice(if x < 4 {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 0, 255, 255]
                });
            }
        }
        let out = squeeze_bgr(&rgba, 8, 4, false, 2);
        assert_eq!(out.get(0..3), Some(&[0u8, 0, 255][..]));
        assert_eq!(out.get(3..6), Some(&[255u8, 0, 0][..]));
    }
}

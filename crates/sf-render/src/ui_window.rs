// SPDX-License-Identifier: GPL-3.0-or-later
//! The UI's windowed presentation (WP-13): the **same** composed frame, shown, and captured.
//!
//! # Three paths, one composition
//!
//! * [`crate::hud::run_ui`] composes every frame on the CPU and writes the last one through the
//!   capture path. No device, no window: this is the offscreen path the first slice shipped.
//! * [`run_ui_presented`] composes with the same [`crate::hud::compose_ui_frame`], draws each
//!   frame through [`UiPresenter`] into an offscreen surface-format target, and **captures the
//!   frame it drew** - then asserts that the drawn pixels and the composed frame are the same
//!   pixels. It is the half a test can drive: a swapchain image cannot be read back (the
//!   project's own rule, `docs/PLAN.md` T11.10), so the window's draw and this one are the same
//!   pipeline over the same upload.
//! * [`run_ui_windowed`] opens a window, presents every frame at the run's cadence through that
//!   same presenter, and at the last frame draws it again offscreen and writes the capture from
//!   that readback, with the same comparison. `presented` says whether frames reached a window
//!   surface; `fallback_reason` says why when they did not.
//!
//! # What "the presented frame equals the captured one" means here
//!
//! It is **asserted, not assumed**, and in three links that are each checkable:
//!
//! 1. the capture is written from the presenter's **readback**, not from the CPU surface, so the
//!    artefact is the pixels the presenter produced;
//! 2. the readback is compared **pixel by pixel** with the composed frame
//!    ([`compare_frames`]), and a single differing channel is a named refusal - after the
//!    capture is written, so the difference can be looked at;
//! 3. the window and the offscreen target are drawn by the same shader from the same uploaded
//!    texture; only the target's format differs, and both are 8-bit sRGB, so the sRGB decode
//!    and encode round-trip is the identity on the 256 codes.
//!
//! What is **not** proven: that the surface looks right on a screen nobody is watching
//! ([`NOT_PRESENTED`]), and that a scaled window's nearest-sampled pixels are the 1:1 pixels -
//! the capture is the frame at the composition's own size.

use crate::capture::gpu_lock;
use crate::error::{err, Error, ErrorKind, R};
use crate::gpu::{read_texture_rgba8, Frame, GpuContext};
use crate::hud::{
    compose_ui_frame, plan_ui, ui_run_report, wait_for_slot, write_ui_capture, MinimapReport,
    Surface, UiCaptureResult, UiFrames, UiRunReport, UiRunRequest, UiTiming,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

/// The schema id of the presentation block a capture's sidecar and a run's report carry.
pub const UI_PRESENTATION_SCHEMA: &str = "openforce.ui.presentation.v1";

/// The shader the UI is presented with: one full-screen triangle, one nearest-sampled texture.
///
/// It draws the frame the composer produced and nothing else - no tint, no blend, no scaling
/// filter - so the readback can be compared with the composed frame channel by channel.
pub const UI_PRESENT_SHADER_WGSL: &str = r#"
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    let p = corners[index];
    var out: VsOut;
    out.clip = vec4<f32>(p, 0.0, 1.0);
    // The composed frame is top row first, so v runs the other way.
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

@group(0) @binding(0) var t_frame: texture_2d<f32>;
@group(0) @binding(1) var s_point: sampler;

// The in-game menu dims what is under it (the HUD picture included). The CPU path multiplied the
// picture in the sRGB-encoded values; the texture is decoded and the target encodes, so the
// product is taken in the encoded space here too and the layers agree pixel for pixel.
override dim: f32 = 0.0;

fn to_encoded(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055), c * 12.92, c <= vec3<f32>(0.0031308));
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

// What stays of the scene under the veil. The original blends in the encoded values (no sRGB write),
// so a veil keeping `k` of every encoded value leaves `k` of the scene; the swap chain here blends in
// linear light, where the same blend would keep far more (k = 0.25 shows as 0.56). A constant linear
// factor cannot be exact for every pixel; this one is exact for the mid grey (encoded 0.5) and within a
// few encoded steps of the rest, which is where the veil's dark result lives.
fn keep_linear(k: f32) -> f32 {
    let mid = vec3<f32>(0.5);
    return to_linear(mid * k).x / to_linear(mid).x;
}

@fragment
fn fs_dim(in: VsOut) -> @location(0) vec4<f32> {
    let p = textureSampleLevel(t_frame, s_point, in.uv, 0.0);
    let keep = 1.0 - dim;
    return vec4<f32>(to_linear(to_encoded(p.rgb) * keep), 1.0 - keep_linear((1.0 - p.a) * keep));
}

// The in-game menu composite (menuperf3-r59): the HUD picture under the veil, then the dialog
// layer over it, in the integer arithmetic of the CPU compositor (`Surface::blend` for the veil,
// `Surface::blend_premultiplied` for the layer), so the GPU and the CPU path agree to one step.
@group(0) @binding(2) var t_hud_raw: texture_2d<f32>;
@group(0) @binding(3) var t_menu_raw: texture_2d<f32>;

fn px8(t: texture_2d<f32>, at: vec2<i32>) -> vec4<u32> {
    return vec4<u32>(round(textureLoad(t, at, 0) * 255.0));
}

fn over8(src: vec4<u32>, dst: vec4<u32>) -> vec4<u32> {
    if (src.a == 255u) { return src; }
    if (src.a == 0u) { return dst; }
    let inv = 255u - src.a;
    return min(src + (dst * inv + vec4<u32>(127u)) / 255u, vec4<u32>(255u));
}

@fragment
fn fs_menu(in: VsOut) -> @location(0) vec4<f32> {
    let at = vec2<i32>(in.clip.xy);
    let d = u32(round(dim * 255.0));
    let inv = 255u - d;
    let h = px8(t_hud_raw, at);
    let veiled = vec4<u32>(
        (h.rgb * inv + vec3<u32>(127u)) / 255u,
        min((d * 255u + h.a * inv + 127u) / 255u, 255u),
    );
    let c = over8(px8(t_menu_raw, at), veiled);
    return vec4<f32>(
        to_linear(vec3<f32>(c.rgb) / 255.0),
        1.0 - keep_linear(1.0 - f32(c.a) / 255.0),
    );
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // One output pixel is one source texel: nearest, at level 0. The presenter draws the frame;
    // it does not filter it, tint it or blend it with anything.
    return textureSampleLevel(t_frame, s_point, in.uv, 0.0);
}
"#;

/// What a window cannot prove, repeated in the report and the sidecar.
pub const NOT_PRESENTED: &[&str] = &[
    "the appearance of the window on a screen: a machine nobody is watching proves the pipeline \
     ran, not that it looked right",
    "a swapchain image is not read back (GDI cannot read a Vulkan client area); the capture is \
     the same presenter drawing the same uploaded texture into an offscreen target",
    "a window larger than the composed frame shows a nearest-sampled enlargement; the capture is \
     the frame at the composition's own size",
    "the frame rate is the compose-and-present rate of this run, not a GPU present rate and not \
     the retail game's",
];

/// The result of comparing the pixels a presenter drew with the frame it was given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameComparison {
    /// Pixels compared: both frames' pixel count when their sizes agree, else `0`.
    pub compared_pixels: u64,
    /// Pixels whose RGB (or alpha) differed by any amount.
    pub mismatched_pixels: u64,
    /// The largest per-channel difference over the whole frame.
    pub worst_channel_difference: u32,
    /// Whether the two are the same pixels: same size, no mismatched pixel.
    pub equal: bool,
    /// The two frames' sizes when they are not the same frame, so the refusal can say so.
    pub size_mismatch: Option<[[u32; 2]; 2]>,
}

/// Compare the pixels a presenter produced with the frame it was given.
///
/// A check that cannot fail is not a check: [`compare_frames`] reports every differing pixel and
/// the worst channel, and the tests plant a one-row shift and a one-value change to prove both
/// are seen.
pub fn compare_frames(presented: &Frame, composed: &Frame) -> FrameComparison {
    if presented.width != composed.width || presented.height != composed.height {
        return FrameComparison {
            compared_pixels: 0,
            mismatched_pixels: 0,
            worst_channel_difference: 0,
            equal: false,
            size_mismatch: Some([
                [presented.width, presented.height],
                [composed.width, composed.height],
            ]),
        };
    }
    let mut comparison = FrameComparison {
        compared_pixels: u64::from(presented.width).saturating_mul(u64::from(presented.height)),
        ..FrameComparison::default()
    };
    let left = presented.rgba8.as_chunks::<4>().0;
    let right = composed.rgba8.as_chunks::<4>().0;
    for (drawn, composed) in left.iter().zip(right.iter()) {
        let mut worst = 0u32;
        for channel in 0..4 {
            let (Some(a), Some(b)) = (drawn.get(channel), composed.get(channel)) else {
                worst = worst.max(255);
                continue;
            };
            worst = worst.max(u32::from(a.abs_diff(*b)));
        }
        if worst > 0 {
            comparison.mismatched_pixels = comparison.mismatched_pixels.saturating_add(1);
            comparison.worst_channel_difference = comparison.worst_channel_difference.max(worst);
        }
    }
    comparison.equal = comparison.mismatched_pixels == 0;
    comparison
}

/// What the presentation did, and how the capture was proven to be its pixels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresentationReport {
    /// Whether frames reached a **window surface** on this machine.
    pub presented: bool,
    /// Frames drawn to a window surface (`0` when no window was opened).
    pub frames_to_window: u64,
    /// Why the window was not used, when it was not.
    pub fallback_reason: Option<String>,
    /// The device the frames were drawn on, when there was one.
    pub adapter: Option<String>,
    /// The frame both the presented run and the capture describe.
    pub compared_frame: u64,
    /// The comparison between what the presenter drew and the composed frame.
    pub comparison: FrameComparison,
    /// How the equality was established, in words, so it cannot be read as an assumption.
    pub method: String,
    /// What a window cannot prove.
    pub not_presented: Vec<String>,
}

impl PresentationReport {
    /// A run that drew nothing: the frame was composed and captured, and shown nowhere.
    fn skipped(reason: impl Into<String>) -> Self {
        Self {
            presented: false,
            frames_to_window: 0,
            fallback_reason: Some(reason.into()),
            adapter: None,
            compared_frame: 0,
            comparison: FrameComparison::default(),
            method: method_text(),
            not_presented: not_presented(),
        }
    }
}

fn method_text() -> String {
    "the capture is written from the presenter's own readback (the presenter draws the composed \
     frame through one nearest-sampled shader), and that readback is compared with the composed \
     frame pixel by pixel; a window presents the same uploaded texture through the same shader"
        .to_string()
}

fn not_presented() -> Vec<String> {
    NOT_PRESENTED.iter().map(|s| (*s).to_string()).collect()
}

/// A HUD picture laid over the 3D view, shared with the window and revised in place: the app keeps
/// one surface-sized picture and repaints only what changed, and says which rectangles changed in
/// which revision, so the window uploads those and nothing more.
#[derive(Clone, Debug)]
pub struct HudLayer {
    /// The revision of `frame`; it grows whenever a pixel changed.
    pub rev: u64,
    /// `changes` lists every change after this revision up to `rev`. A window that last showed an
    /// older revision (or none) uploads the whole picture.
    pub base_rev: u64,
    /// The picture, premultiplied RGBA at the surface's size.
    pub frame: Arc<Frame>,
    /// The rectangles repainted, with the revision that repainted them, oldest first.
    pub changes: Vec<(u64, crate::hud::Rect)>,
}

/// The in-game menu (menuperf2-r59): a HUD-sized picture of the dialog, laid over the HUD, and the
/// veil that dims everything under it. The window dims the HUD picture and the scene in the
/// shader and uploads only the boxes of the picture that changed, so opening the menu repaints
/// no pixel of the HUD on the CPU.
#[derive(Clone, Debug)]
pub struct MenuLayer {
    /// The veil, 0..=255 (the alpha of a black fill over the whole window).
    pub dim: u8,
    /// The dialog and what is drawn over it, premultiplied, at the size of the window.
    pub layer: HudLayer,
    /// The box that holds every non-transparent pixel: the part a window with no texture yet
    /// uploads (a new texture is transparent).
    pub fresh_box: crate::hud::Rect,
}

impl MenuLayer {
    /// The box a window whose texture holds `held` reads from this layer.
    fn upload_box(&self, held: Option<u64>) -> Option<crate::hud::Rect> {
        match held {
            None => Some(self.fresh_box),
            Some(_) => self.layer.upload_box(held),
        }
    }

    /// The layer as an immutable picture for one hand-over: [`HudLayer::frozen`] with the
    /// fresh-texture rule above.
    pub fn frozen(&self, held: Option<u64>, scratch: &mut std::sync::Arc<Frame>) -> MenuLayer {
        let Some(box_) = self.upload_box(held) else {
            return self.clone();
        };
        let image = &*self.layer.frame;
        let needed = (image.width as usize)
            .saturating_mul(image.height as usize)
            .saturating_mul(4);
        if scratch.width != image.width
            || scratch.height != image.height
            || scratch.rgba8.len() != needed
        {
            *scratch = std::sync::Arc::new(Frame {
                width: image.width,
                height: image.height,
                rgba8: vec![0; needed],
            });
        }
        let target = std::sync::Arc::make_mut(scratch);
        copy_box_rows(image, target, box_);
        MenuLayer {
            dim: self.dim,
            layer: HudLayer {
                rev: self.layer.rev,
                base_rev: held.unwrap_or(0),
                frame: std::sync::Arc::clone(scratch),
                changes: vec![(self.layer.rev, box_)],
            },
            fresh_box: box_,
        }
    }
}

/// A small premultiplied picture laid over the 3D view, under the HUD: the rings and bars of
/// the figures. The picture covers the whole target (its transparent pixels leave the scene
/// unchanged); the window uploads only what changed each frame (perf2-r45 — the marks of a
/// fight spread over most of the window, and the whole-picture upload was a 6 MiB copy per
/// frame). `drawn` is the box this picture drew; the window keeps the previous layer's box,
/// because the texture must lose what the previous layer drew even when this frame's buffer
/// came from the pool already cleared (the pool holds several buffers — the correction set
/// belongs to the texture, not to whichever buffer this frame got).
#[derive(Clone, Debug)]
pub struct MarksLayer {
    pub width: u32,
    pub height: u32,
    pub frame: std::sync::Arc<Frame>,
    /// The box this picture drew (the union of its primitives' boxes).
    pub drawn: crate::hud::Rect,
    /// The boxes this frame drew, for the overlay pool's next clear (handed back on drop).
    pub(crate) dirty: Vec<(u32, u32, u32, u32)>,
    /// The picture is a kept one the caller hands over as it is ([`MarksLayer::covering_shared`]):
    /// the window uploads it once per picture, not once per frame.
    pub(crate) shared: bool,
}

impl Drop for MarksLayer {
    /// The pixels go back to the marks overlay's pool (ours, perf4-r40, `crate::marks`).
    fn drop(&mut self) {
        // The last reference's buffer is recycled; a kept copy (the developer menu's held
        // picture) keeps the pixels alive and recycles them when it is replaced.
        let frame = std::mem::replace(
            &mut self.frame,
            std::sync::Arc::new(crate::gpu::Frame {
                width: 0,
                height: 0,
                rgba8: Vec::new(),
            }),
        );
        if let Ok(frame) = std::sync::Arc::try_unwrap(frame) {
            crate::marks::recycle_layer(
                self.width,
                self.height,
                frame.rgba8,
                std::mem::take(&mut self.dirty),
            );
        }
    }
}

impl MarksLayer {
    /// A layer whose picture covers the whole target and uploads all of it: the callers that
    /// build a full-window picture themselves (the cloak's veil, the travel bar) and draw
    /// nothing else. The clear list is the whole picture: when the buffer is recycled, the
    /// next overlay wipes every pixel of it (the picture's own pixels are everywhere).
    pub fn covering(frame: Frame) -> Self {
        let (width, height) = (frame.width, frame.height);
        Self {
            width,
            height,
            frame: std::sync::Arc::new(frame),
            drawn: crate::hud::Rect::new(0, 0, width, height),
            dirty: vec![(0, 0, width, height)],
            shared: false,
        }
    }

    /// [`MarksLayer::covering`] for a picture the caller keeps (a popup's kept layer, UI-TREE-17):
    /// no copy is made, and the window, which remembers the picture it uploaded last, uploads
    /// nothing while the caller hands over the same `Arc` (an unchanged frame). A changed picture
    /// is a new `Arc` and uploads whole, as `covering` does.
    pub fn covering_shared(frame: std::sync::Arc<Frame>) -> Self {
        let (width, height) = (frame.width, frame.height);
        Self {
            width,
            height,
            frame,
            drawn: crate::hud::Rect::new(0, 0, width, height),
            dirty: vec![(0, 0, width, height)],
            shared: true,
        }
    }
}

impl HudLayer {
    /// The box a window whose texture holds `held` would read from this layer: the union of the
    /// changes after `held`, or the whole picture when the window holds nothing that far back.
    /// `None` when the window is already at this revision and reads nothing.
    pub fn upload_box(&self, held: Option<u64>) -> Option<crate::hud::Rect> {
        let image = &*self.frame;
        let whole = || Some(crate::hud::Rect::new(0, 0, image.width, image.height));
        let Some(held) = held else {
            return whole();
        };
        if held == self.rev {
            return None;
        }
        if held < self.base_rev || held > self.rev {
            return whole();
        }
        let mut dirty: Option<(i64, i64, i64, i64)> = None;
        for (_, r) in self.changes.iter().filter(|(at, _)| *at > held) {
            let (x0, y0) = (i64::from(r.x), i64::from(r.y));
            let (x1, y1) = (x0 + i64::from(r.w), y0 + i64::from(r.h));
            dirty = Some(match dirty {
                None => (x0, y0, x1, y1),
                Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
            });
        }
        let (x0, y0, x1, y1) = dirty?;
        let clamp = |v: i64, hi: u32| v.clamp(0, i64::from(hi)) as u32;
        let (x0, y0) = (clamp(x0, image.width), clamp(y0, image.height));
        let (x1, y1) = (clamp(x1, image.width), clamp(y1, image.height));
        Some(crate::hud::Rect::new(
            x0 as i32,
            y0 as i32,
            x1.saturating_sub(x0),
            y1.saturating_sub(y0),
        ))
    }

    /// The rectangles a window whose texture holds `held` would read: the changes after `held`,
    /// the ones that overlap or touch merged (a union of far-apart changes is most of the
    /// picture: the avatar, the portrait and the minimap together were 13 M texels a frame at
    /// 4K for 0.4 M changed). More than eight leave one union box.
    pub fn upload_rects(&self, held: Option<u64>) -> Vec<crate::hud::Rect> {
        let image = &*self.frame;
        let whole = || vec![crate::hud::Rect::new(0, 0, image.width, image.height)];
        let Some(held) = held else {
            return whole();
        };
        if held == self.rev {
            return Vec::new();
        }
        if held < self.base_rev || held > self.rev {
            return whole();
        }
        let mut out: Vec<(i64, i64, i64, i64)> = Vec::new();
        for (_, r) in self.changes.iter().filter(|(at, _)| *at > held) {
            let (w, h) = (i64::from(image.width), i64::from(image.height));
            let mut b = (
                i64::from(r.x).clamp(0, w),
                i64::from(r.y).clamp(0, h),
                (i64::from(r.x) + i64::from(r.w)).clamp(0, w),
                (i64::from(r.y) + i64::from(r.h)).clamp(0, h),
            );
            if b.0 >= b.2 || b.1 >= b.3 {
                continue;
            }
            // Merge with everything it overlaps or touches, until nothing more does.
            loop {
                let hit = out
                    .iter()
                    .position(|o| b.0 <= o.2 && o.0 <= b.2 && b.1 <= o.3 && o.1 <= b.3);
                match hit {
                    Some(i) => {
                        let o = out.swap_remove(i);
                        b = (b.0.min(o.0), b.1.min(o.1), b.2.max(o.2), b.3.max(o.3));
                    }
                    None => break,
                }
            }
            out.push(b);
        }
        if out.len() > 8 {
            let u = out
                .iter()
                .copied()
                .reduce(|a, o| (a.0.min(o.0), a.1.min(o.1), a.2.max(o.2), a.3.max(o.3)));
            out = u.into_iter().collect();
        }
        out.into_iter()
            .map(|(x0, y0, x1, y1)| {
                crate::hud::Rect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32)
            })
            .collect()
    }

    /// The layer as an **immutable** picture for one hand-over (perf-r47): the box a window at
    /// `held` will read is copied into `scratch`, the window's own buffer, so the app may repaint
    /// its surface while the render half uploads this frame. The app's layer keeps one surface
    /// sized picture that it revises in place; without the copy the upload could read the next
    /// revision's pixels (a torn HUD). The copy is only the box, and the two scratch buffers
    /// ping-pong, so a frame in flight never shares one with the frame being frozen.
    pub fn frozen(&self, held: Option<u64>, scratch: &mut std::sync::Arc<Frame>) -> HudLayer {
        let image = &*self.frame;
        let rects = self.upload_rects(held);
        if rects.is_empty() {
            // The window holds this revision: it reads nothing, so the shared picture is safe.
            return HudLayer {
                rev: self.rev,
                base_rev: self.base_rev,
                frame: std::sync::Arc::clone(&self.frame),
                changes: Vec::new(),
            };
        }
        let needed = (image.width as usize)
            .saturating_mul(image.height as usize)
            .saturating_mul(4);
        if scratch.width != image.width
            || scratch.height != image.height
            || scratch.rgba8.len() != needed
        {
            *scratch = std::sync::Arc::new(Frame {
                width: image.width,
                height: image.height,
                rgba8: vec![0; needed],
            });
        }
        let target = std::sync::Arc::make_mut(scratch);
        for r in &rects {
            copy_box_rows(image, target, *r);
        }
        HudLayer {
            rev: self.rev,
            base_rev: held.unwrap_or(0),
            frame: std::sync::Arc::clone(scratch),
            changes: rects.into_iter().map(|r| (self.rev, r)).collect(),
        }
    }
}

/// Copy the rows of `box` from `from` into `to` (two pictures of one size).
fn copy_box_rows(from: &Frame, to: &mut Frame, box_: crate::hud::Rect) {
    if from.width != to.width || from.height != to.height {
        return;
    }
    let stride = from.width as usize * 4;
    let x0 = (box_.x.max(0) as usize).min(from.width as usize);
    let y0 = (box_.y.max(0) as usize).min(from.height as usize);
    let x1 = (box_.x.max(0) as usize + box_.w as usize).min(from.width as usize);
    let y1 = (box_.y.max(0) as usize + box_.h as usize).min(from.height as usize);
    for row in y0..y1 {
        let (start, end) = (row * stride + x0 * 4, row * stride + x1 * 4);
        if let (Some(src), Some(dst)) = (from.rgba8.get(start..end), to.rgba8.get_mut(start..end)) {
            dst.copy_from_slice(src);
        }
    }
}

/// The GPU side of the presentation: the composed frame as a texture and the shader that draws it.
pub struct UiPresenter {
    device: wgpu::Device,
    queue: wgpu::Queue,
    sampler: wgpu::Sampler,
    layout: wgpu::BindGroupLayout,
    /// The pipeline for the surface the run presents to.
    surface_pipeline: wgpu::RenderPipeline,
    /// The pipeline for the offscreen target the capture is read from (RGBA8, sRGB).
    capture_pipeline: wgpu::RenderPipeline,
    /// The surface pipeline with premultiplied-alpha blending, for a HUD laid over a scene.
    over_pipeline: wgpu::RenderPipeline,
    uploaded: Option<Uploaded>,
    /// The picture the texture above holds when it came from [`UiPresenter::present_shared`]:
    /// the same picture again is not uploaded again (kept alive here, so its address cannot be
    /// reused by another picture, and never mutated: it is shared).
    shown: Option<std::sync::Arc<Frame>>,
    /// The rectangle of the texture a patch was written over (restored from the picture when the
    /// next frame has no patch, or another one).
    patched: Option<(u32, u32, u32, u32)>,
    /// The HUD layer's own texture and the revision it holds.
    hud: Option<(Uploaded, u64)>,
    /// The marks layer's texture (recreated when its size changes) and the box it last
    /// uploaded: the next sync erases exactly that box before drawing the new picture.
    marks: Option<Uploaded>,
    marks_prev: Vec<(u32, u32, u32, u32)>,
    /// The shared picture the marks texture holds ([`MarksLayer::covering_shared`]); the same
    /// picture again is not uploaded again. Kept alive here so its address cannot be reused.
    marks_src: Option<std::sync::Arc<Frame>>,
    /// The top layer's texture: drawn after the HUD (the developer menu), with its own
    /// last-uploaded box for the same reason.
    top: Option<Uploaded>,
    top_prev: Vec<(u32, u32, u32, u32)>,
    /// The texture of the menu layer and the revision it holds (dropped when the menu closes).
    menu: Option<(Uploaded, u64)>,
    /// The HUD pipeline that dims (built for the veil in use), and what it is built from.
    dim_pipeline: Option<(u8, wgpu::RenderPipeline)>,
    /// The one-pass menu composite (HUD under the veil + dialog layer; both read as whole bytes).
    menu_layout: wgpu::BindGroupLayout,
    menu_pipeline_layout: wgpu::PipelineLayout,
    menu_pipeline: Option<(u8, wgpu::RenderPipeline)>,
    shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    surface_format: wgpu::TextureFormat,
}

/// The one box covering both of two boxes (the marks tests model the old whole-box upload).
#[cfg(test)]
pub(crate) fn union_rect(a: crate::hud::Rect, b: crate::hud::Rect) -> crate::hud::Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.w as i32).max(b.x + b.w as i32);
    let y1 = (a.y + a.h as i32).max(b.y + b.h as i32);
    crate::hud::Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
}

/// The uploaded frame and the bind group that reads it.
struct Uploaded {
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    /// The same texels as plain UNORM (no sRGB decode): the menu composite reads whole bytes.
    raw_view: wgpu::TextureView,
}

impl UiPresenter {
    /// Build a presenter for a surface of `surface_format`, plus the capture pipeline.
    pub fn new(context: &GpuContext, surface_format: wgpu::TextureFormat) -> R<Self> {
        let device = &context.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render ui shader"),
            source: wgpu::ShaderSource::Wgsl(UI_PRESENT_SHADER_WGSL.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render ui layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render ui pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let raw_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let menu_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render ui menu layout"),
            entries: &[raw_entry(2), raw_entry(3)],
        });
        let menu_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render ui menu pipeline layout"),
            bind_group_layouts: &[Some(&menu_layout)],
            immediate_size: 0,
        });
        let surface_pipeline = create_ui_pipeline(
            device,
            &shader,
            &pipeline_layout,
            surface_format,
            wgpu::BlendState::REPLACE,
            "fs_main",
            &[],
        );
        let capture_pipeline = create_ui_pipeline(
            device,
            &shader,
            &pipeline_layout,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::BlendState::REPLACE,
            "fs_main",
            &[],
        );
        let over_pipeline = create_ui_pipeline(
            device,
            &shader,
            &pipeline_layout,
            surface_format,
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            "fs_main",
            &[],
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render ui sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            // Nearest: every output pixel is exactly one source texel.
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        Ok(Self {
            device: context.device.clone(),
            queue: context.queue.clone(),
            sampler,
            layout,
            surface_pipeline,
            capture_pipeline,
            over_pipeline,
            uploaded: None,
            shown: None,
            patched: None,
            hud: None,
            marks: None,
            marks_prev: Vec::new(),
            marks_src: None,
            top: None,
            top_prev: Vec::new(),
            menu: None,
            dim_pipeline: None,
            menu_layout,
            menu_pipeline_layout,
            menu_pipeline: None,
            shader,
            pipeline_layout,
            surface_format,
        })
    }

    /// Build a presenter for the offscreen capture target (RGBA8, sRGB).
    pub fn for_capture(context: &GpuContext) -> R<Self> {
        Self::new(context, wgpu::TextureFormat::Rgba8UnormSrgb)
    }

    /// Draw a composed frame into `target` (a window surface, or an offscreen target).
    pub fn present(&mut self, image: &Frame, target: &wgpu::TextureView) -> R<()> {
        self.upload(image)?;
        let pipeline = self.surface_pipeline.clone();
        self.draw(target, &pipeline, wgpu::LoadOp::Clear(wgpu::Color::BLACK))
    }

    /// [`UiPresenter::present`] for a picture the app keeps and hands over again unchanged (a
    /// menu): the texture is written only when the picture is not the one it holds, so a still
    /// menu costs the frame one draw and no 33 MB copy at 4K.
    pub fn present_shared(
        &mut self,
        image: &std::sync::Arc<Frame>,
        patch: Option<&crate::live_window::ImagePatch>,
        target: &wgpu::TextureView,
    ) -> R<()> {
        let same = self.uploaded.is_some()
            && self
                .shown
                .as_ref()
                .is_some_and(|held| std::sync::Arc::ptr_eq(held, image));
        if !same {
            self.upload(image)?;
            self.shown = Some(std::sync::Arc::clone(image));
            self.patched = None;
        }
        let wanted = patch.map(|p| (p.x, p.y, p.frame.width, p.frame.height));
        if let (Some(old), Some(uploaded)) = (self.patched, &self.uploaded) {
            if wanted != Some(old) {
                // A patch the picture no longer has: the picture's own pixels go back.
                let (x, y, w, h) = old;
                self.write_rect(
                    &uploaded.texture,
                    image,
                    crate::hud::Rect::new(x as i32, y as i32, w, h),
                );
                self.patched = None;
            }
        }
        if let (Some(p), Some(uploaded)) = (patch, &self.uploaded) {
            if p.frame.rgba8.len() == p.frame.width as usize * p.frame.height as usize * 4
                && p.x + p.frame.width <= image.width
                && p.y + p.frame.height <= image.height
            {
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &uploaded.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: p.x,
                            y: p.y,
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &p.frame.rgba8,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(p.frame.width * 4),
                        rows_per_image: Some(p.frame.height),
                    },
                    wgpu::Extent3d {
                        width: p.frame.width,
                        height: p.frame.height,
                        depth_or_array_layers: 1,
                    },
                );
                self.patched = wanted;
            }
        }
        let pipeline = self.surface_pipeline.clone();
        self.draw(target, &pipeline, wgpu::LoadOp::Clear(wgpu::Color::BLACK))
    }

    /// Draw a frame **over** what `target` already holds, blending its premultiplied alpha: a
    /// HUD laid over a rendered scene. The target is loaded, not cleared.
    pub fn present_over(&mut self, image: &Frame, target: &wgpu::TextureView) -> R<()> {
        self.upload(image)?;
        let pipeline = self.over_pipeline.clone();
        self.draw(target, &pipeline, wgpu::LoadOp::Load)
    }

    /// Draw a composed frame offscreen and read it back: the capture that proves it was drawn.
    ///
    /// This is the window's own shader and the window's own upload; only the target differs.
    pub fn capture(&mut self, image: &Frame) -> R<Frame> {
        self.upload(image)?;
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render ui capture"),
            size: wgpu::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let pipeline = self.capture_pipeline.clone();
        self.draw(&view, &pipeline, wgpu::LoadOp::Clear(wgpu::Color::BLACK))?;
        let rgba8 = read_texture_rgba8(
            &self.device,
            &self.queue,
            &target,
            image.width,
            image.height,
        )?;
        Ok(Frame {
            width: image.width,
            height: image.height,
            rgba8,
        })
    }

    /// Upload the frame, recreating the texture when its size changed.
    fn upload(&mut self, image: &Frame) -> R<()> {
        self.shown = None;
        let needed = (image.width as usize)
            .checked_mul(image.height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| {
                err(
                    ErrorKind::Limit,
                    "the presented frame has no representable byte size",
                )
            })?;
        if image.rgba8.len() != needed {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "the presented frame is {}x{} needing {needed} bytes, but holds {}",
                    image.width,
                    image.height,
                    image.rgba8.len()
                ),
            ));
        }
        if image.width == 0 || image.height == 0 {
            return Err(err(
                ErrorKind::Schema,
                "a presented frame needs a non-zero size",
            ));
        }
        let rebuild = match &self.uploaded {
            Some(uploaded) => uploaded.width != image.width || uploaded.height != image.height,
            None => true,
        };
        if rebuild {
            self.uploaded = Some(self.new_uploaded(image.width, image.height));
        }
        let Some(uploaded) = &self.uploaded else {
            return Err(err(ErrorKind::Internal, "the UI frame was not uploaded"));
        };
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &uploaded.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &image.rgba8,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.width * 4),
                rows_per_image: Some(image.height),
            },
            wgpu::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
        );
        Ok(())
    }

    /// A texture of `width x height` and the bind group that reads it.
    fn new_uploaded(&self, width: u32, height: u32) -> Uploaded {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render ui frame"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
        });
        let raw_view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(wgpu::TextureFormat::Rgba8Unorm),
            ..Default::default()
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render ui frame"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Uploaded {
            width,
            height,
            texture,
            bind_group,
            raw_view,
        }
    }

    /// Copy the pixels of `rect` (cut to the picture) from `image` into `texture`.
    fn write_rect(&self, texture: &wgpu::Texture, image: &Frame, rect: crate::hud::Rect) {
        let (x0, y0) = (rect.x.max(0) as u32, rect.y.max(0) as u32);
        let x1 = (i64::from(rect.x) + i64::from(rect.w)).clamp(0, i64::from(image.width)) as u32;
        let y1 = (i64::from(rect.y) + i64::from(rect.h)).clamp(0, i64::from(image.height)) as u32;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let offset = (u64::from(y0) * u64::from(image.width) + u64::from(x0)) * 4;
        layer_span_note(4, f64::from(x1 - x0) * f64::from(y1 - y0));
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: x0, y: y0, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &image.rgba8,
            wgpu::TexelCopyBufferLayout {
                offset,
                bytes_per_row: Some(image.width * 4),
                rows_per_image: Some(image.height),
            },
            wgpu::Extent3d {
                width: x1 - x0,
                height: y1 - y0,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Draw the marks (when there are any) and then the HUD (when there is one) over what `target`
    /// holds, blending their premultiplied alpha. The HUD texture is brought up to date by uploading only the
    /// rectangles that changed since the revision it holds. `size` is the target's size.
    /// The HUD revision the presenter's texture holds (`None`: nothing uploaded yet), so the window
    /// can hand over only what the next upload will read (perf-r47).
    pub fn hud_rev(&self) -> Option<u64> {
        self.hud.as_ref().map(|(_, rev)| *rev)
    }

    pub fn present_layers_over(
        &mut self,
        hud: Option<&HudLayer>,
        marks: Option<&MarksLayer>,
        menu: Option<&MenuLayer>,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) -> R<()> {
        let t0 = std::time::Instant::now();
        if let Some(hud) = hud {
            self.sync_hud(hud)?;
        }
        let t1 = std::time::Instant::now();
        self.sync_marks(marks);
        let t2 = std::time::Instant::now();
        layer_span_note(0, (t1 - t0).as_secs_f64() * 1000.0);
        layer_span_note(1, (t2 - t1).as_secs_f64() * 1000.0);
        match menu {
            Some(menu) => {
                self.sync_menu(menu);
                let dim = menu.dim;
                if dim > 0 && self.dim_pipeline.as_ref().map(|(d, _)| *d) != Some(dim) {
                    let pipeline = create_ui_pipeline(
                        &self.device,
                        &self.shader,
                        &self.pipeline_layout,
                        self.surface_format,
                        wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                        "fs_dim",
                        &[("dim", f64::from(dim) / 255.0)],
                    );
                    self.dim_pipeline = Some((dim, pipeline));
                }
            }
            None => self.menu = None,
        }
        // The one-draw composite needs the HUD and the menu texture at the target's size and a
        // veil; otherwise the two-draw path above runs.
        let mut composite = None;
        if let (Some(menu), Some(_), Some((hud_up, _)), Some((menu_up, _))) =
            (menu, hud, &self.hud, &self.menu)
        {
            let same = |u: &Uploaded| u.width == size.0 && u.height == size.1;
            if menu.dim > 0 && same(hud_up) && same(menu_up) {
                if self.menu_pipeline.as_ref().map(|(d, _)| *d) != Some(menu.dim) {
                    let pipeline = create_ui_pipeline(
                        &self.device,
                        &self.shader,
                        &self.menu_pipeline_layout,
                        self.surface_format,
                        wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                        "fs_menu",
                        &[("dim", f64::from(menu.dim) / 255.0)],
                    );
                    self.menu_pipeline = Some((menu.dim, pipeline));
                }
                composite = Some(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("sf-render ui menu composite"),
                    layout: &self.menu_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&hud_up.raw_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&menu_up.raw_view),
                        },
                    ],
                }));
            }
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sf-render ui layers encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render ui layers pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.over_pipeline);
            if let (Some(_), Some(up)) = (marks, &self.marks) {
                // The marks picture covers the whole target now (perf2-r45): one fullscreen
                // draw; its transparent pixels leave the scene unchanged. A layer from before
                // a resize is skipped this frame (the next frame's layer is the new size).
                if up.width == size.0 && up.height == size.1 {
                    pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
                    pass.set_bind_group(0, &up.bind_group, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
            if let Some(group) = &composite {
                // HUD under the veil and the dialog over it, in one draw (integer arithmetic of
                // the CPU compositor).
                if let Some((_, pipeline)) = &self.menu_pipeline {
                    pass.set_pipeline(pipeline);
                    pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
                    pass.set_bind_group(0, group, &[]);
                    pass.draw(0..3, 0..1);
                    pass.set_pipeline(&self.over_pipeline);
                }
            }
            if let (Some(_), Some((hud_up, _)), None) = (hud, &self.hud, &composite) {
                // Under the menu the HUD picture is drawn dimmed (its transparent pixels dim the
                // scene and the marks under it).
                match (menu, &self.dim_pipeline) {
                    (Some(m), Some((_, dim))) if m.dim > 0 => pass.set_pipeline(dim),
                    _ => {}
                }
                pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
                pass.set_bind_group(0, &hud_up.bind_group, &[]);
                pass.draw(0..3, 0..1);
                pass.set_pipeline(&self.over_pipeline);
            }
            if let (Some(_), Some((up, _)), None) = (menu, &self.menu, &composite) {
                if up.width == size.0 && up.height == size.1 {
                    pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
                    pass.set_bind_group(0, &up.bind_group, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
        }
        let t3 = std::time::Instant::now();
        self.queue.submit(Some(encoder.finish()));
        layer_span_note(2, (t3 - t2).as_secs_f64() * 1000.0);
        layer_span_note(3, t3.elapsed().as_secs_f64() * 1000.0);
        Ok(())
    }

    /// Bring the HUD texture up to the layer's revision.
    fn sync_hud(&mut self, hud: &HudLayer) -> R<()> {
        let image = &*hud.frame;
        let needed = (image.width as usize)
            .checked_mul(image.height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        if image.width == 0 || image.height == 0 || needed != Some(image.rgba8.len()) {
            return Err(err(
                ErrorKind::Schema,
                "the HUD layer is not a whole RGBA8 picture",
            ));
        }
        let held = self.hud.as_ref().and_then(|(up, rev)| {
            (up.width == image.width && up.height == image.height).then_some(*rev)
        });
        // One rule for what a window at `held` reads (perf-r47: the window freezes the same boxes).
        let rects = hud.upload_rects(held);
        if rects.is_empty() {
            return Ok(());
        }
        let whole = rects
            .iter()
            .any(|r| r.x == 0 && r.y == 0 && r.w == image.width && r.h == image.height);
        let up = match self.hud.take() {
            Some((up, _)) if !whole && up.width == image.width && up.height == image.height => up,
            Some((up, _)) if whole && up.width == image.width && up.height == image.height => up,
            _ => self.new_uploaded(image.width, image.height),
        };
        for rect in rects {
            self.write_rect(&up.texture, image, rect);
        }
        self.hud = Some((up, hud.rev));
        Ok(())
    }

    /// The revision of the menu layer the texture holds (`None`: no texture).
    pub fn menu_rev(&self) -> Option<u64> {
        self.menu.as_ref().map(|(_, rev)| *rev)
    }

    /// Bring the menu texture up to the revision of the layer (a new texture takes the box of
    /// the non-transparent pixels; the rest of it is transparent already).
    fn sync_menu(&mut self, menu: &MenuLayer) {
        let image = &*menu.layer.frame;
        let whole = (image.width as usize)
            .checked_mul(image.height as usize)
            .and_then(|p| p.checked_mul(4))
            == Some(image.rgba8.len());
        if image.width == 0 || image.height == 0 || !whole {
            return;
        }
        let held = self.menu.as_ref().and_then(|(up, rev)| {
            (up.width == image.width && up.height == image.height).then_some(*rev)
        });
        let Some(rect) = menu.upload_box(held) else {
            return;
        };
        let up = match self.menu.take() {
            Some((up, _)) if held.is_some() => up,
            _ => self.new_uploaded(image.width, image.height),
        };
        self.write_rect(&up.texture, image, rect);
        self.menu = Some((up, menu.layer.rev));
    }

    /// Upload the marks picture (its texture is recreated when its size changes).
    fn sync_marks(&mut self, marks: Option<&MarksLayer>) {
        let Some(m) = marks else {
            return;
        };
        // The same kept picture as the texture holds: nothing to upload (a popup's idle frame).
        if m.shared
            && self.marks.is_some()
            && self
                .marks_src
                .as_ref()
                .is_some_and(|held| std::sync::Arc::ptr_eq(held, &m.frame))
        {
            return;
        }
        let held = self.marks.take();
        let mut prev = std::mem::take(&mut self.marks_prev);
        self.marks = self.sync_layer(held, m, &mut prev);
        self.marks_prev = prev;
        self.marks_src = m.shared.then(|| std::sync::Arc::clone(&m.frame));
    }

    /// Bring the marks texture up to `m`: the texture is the picture's own size and is kept
    /// across frames; the window uploads the union of the previous layer's drawn box and this
    /// one's (the texture must lose exactly what the previous frame drew, even when this
    /// frame's buffer came from the pool already cleared — the correction set belongs to the
    /// texture, not to whichever buffer this frame got).
    fn sync_layer(
        &mut self,
        held: Option<Uploaded>,
        m: &MarksLayer,
        prev: &mut Vec<(u32, u32, u32, u32)>,
    ) -> Option<Uploaded> {
        let f = &*m.frame;
        let whole = (f.width as usize)
            .checked_mul(f.height as usize)
            .and_then(|p| p.checked_mul(4))
            == Some(f.rgba8.len());
        if f.width == 0 || f.height == 0 || !whole {
            return held;
        }
        let up = match held {
            Some(up) if up.width == f.width && up.height == f.height => up,
            _ => self.new_uploaded(f.width, f.height),
        };
        // The boxes the texture must change: what the previous layer drew (to be wiped) and what
        // this one draws, each written alone when they are apart (their union was a third of the
        // picture for a fight spread over the window: 7 ms a frame at 4K).
        let mut boxes: Vec<(u32, u32, u32, u32)> = prev.clone();
        let now: Vec<(u32, u32, u32, u32)> = if m.dirty.is_empty() {
            let d = m.drawn;
            vec![(
                d.x.max(0) as u32,
                d.y.max(0) as u32,
                (d.x.max(0) as u32).saturating_add(d.w),
                (d.y.max(0) as u32).saturating_add(d.h),
            )]
        } else {
            m.dirty.clone()
        };
        let first_layer = prev.is_empty();
        boxes.extend(now.iter().copied());
        *prev = now;
        if first_layer {
            // Nothing is known of what the texture holds: the whole drawn box.
            self.write_rect(&up.texture, f, m.drawn);
            return Some(up);
        }
        for b in merge_boxes(boxes) {
            let r = crate::hud::Rect::new(
                b.0 as i32,
                b.1 as i32,
                b.2.saturating_sub(b.0),
                b.3.saturating_sub(b.1),
            );
            self.write_rect(&up.texture, f, r);
        }
        Some(up)
    }

    /// Draw one more picture over what `target` holds, **after** the HUD: the developer menu,
    /// which must sit above every other layer. Its box is laid at its place, one texel per
    /// pixel; a box that would leave the target is skipped.
    pub fn present_top_over(
        &mut self,
        top: &MarksLayer,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) -> R<()> {
        let began = std::time::Instant::now();
        let held = self.top.take();
        let mut prev = std::mem::take(&mut self.top_prev);
        self.top = self.sync_layer(held, top, &mut prev);
        self.top_prev = prev;
        layer_span_note(5, began.elapsed().as_secs_f64() * 1000.0);
        let Some(up) = &self.top else {
            return Ok(());
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sf-render ui top layer encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render ui top layer pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.over_pipeline);
            // The top layer's picture covers the whole target (perf2-r45); a layer from before
            // a resize is skipped this frame.
            if up.width == size.0 && up.height == size.1 {
                pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
                pass.set_bind_group(0, &up.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Encode the pass that draws the frame.
    fn draw(
        &self,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> R<()> {
        let Some(uploaded) = &self.uploaded else {
            return Err(err(ErrorKind::Internal, "the UI frame was not uploaded"));
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sf-render ui encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render ui pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &uploaded.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }
}

/// The presenter's span sums (`OPENFORCE_LAYER_SPANS=1`, perf-hud-r61): the HUD sync, the marks
/// sync, the encoding and the submit, in milliseconds, printed as a mean every 120 frames; slot 4
/// counts the texels `write_rect` copied.
fn layer_span_note(slot: usize, value: f64) {
    thread_local! {
        static SUMS: std::cell::RefCell<([f64; 6], u32)> = const { std::cell::RefCell::new(([0.0; 6], 0)) };
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("OPENFORCE_LAYER_SPANS").is_some()) {
        return;
    }
    SUMS.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(v) = s.0.get_mut(slot) {
            *v += value;
        }
        if slot == 3 {
            s.1 += 1;
            if s.1 >= 120 {
                let n = f64::from(s.1);
                eprintln!(
                    "layer spans (mean of {} frames): hud_sync {:.2} marks_sync {:.2} encode {:.2} submit {:.2} ms, copied {:.0} kTexels, top {:.2} ms",
                    s.1,
                    s.0[0] / n,
                    s.0[1] / n,
                    s.0[2] / n,
                    s.0[3] / n,
                    s.0[4] / n / 1000.0,
                    s.0[5] / n
                );
                *s = ([0.0; 6], 0);
            }
        }
    });
}

/// The boxes `(x0, y0, x1, y1)` merged where they overlap or touch, until nothing more does; more
/// than 64 left collapse into their union (perf-r68: the marks' previous and current lists are
/// up to ~25 boxes each in a 4K fight, and their union was most of the window).
fn merge_boxes(boxes: Vec<(u32, u32, u32, u32)>) -> Vec<(u32, u32, u32, u32)> {
    let mut out: Vec<(u32, u32, u32, u32)> = Vec::new();
    for mut b in boxes {
        if b.0 >= b.2 || b.1 >= b.3 {
            continue;
        }
        loop {
            let hit = out
                .iter()
                .position(|o| b.0 <= o.2 && o.0 <= b.2 && b.1 <= o.3 && o.1 <= b.3);
            match hit {
                Some(i) => {
                    let o = out.swap_remove(i);
                    b = (b.0.min(o.0), b.1.min(o.1), b.2.max(o.2), b.3.max(o.3));
                }
                None => break,
            }
        }
        out.push(b);
    }
    if out.len() > 64 {
        return out
            .iter()
            .copied()
            .reduce(|a, o| (a.0.min(o.0), a.1.min(o.1), a.2.max(o.2), a.3.max(o.3)))
            .into_iter()
            .collect();
    }
    out
}

/// The one pipeline the UI presenter needs: a full-screen triangle and the pass-through shader.
fn create_ui_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    blend: wgpu::BlendState,
    fragment: &str,
    constants: &[(&str, f64)],
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sf-render ui pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants,
                ..Default::default()
            },
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// The headless presentation: compose, draw through the presenter, capture what it drew, and
/// assert the drawn pixels are the composed frame.
///
/// This is the path a test drives; [`run_ui_windowed`] adds the window and nothing else.
pub fn run_ui_presented(request: UiRunRequest) -> R<UiRunReport> {
    let frames = plan_ui(&request)?;
    let _gpu = gpu_lock();
    let Some(context) = GpuContext::create()? else {
        // No adapter: the composed frame is still drawable on the CPU, so the capture stands -
        // and the report says nothing was presented.
        let mut report = crate::hud::run_ui(request)?;
        let mut presentation = PresentationReport::skipped(
            "no wgpu adapter is available on this machine; the frame was composed and captured, \
             and presented nowhere",
        );
        presentation.compared_frame = report.frames_presented.saturating_sub(1);
        report.presentation = Some(presentation);
        return Ok(report);
    };
    let adapter = context.description();
    let mut presenter = UiPresenter::for_capture(&context)?;
    let started = Instant::now();
    let mut last: Option<(Surface, u64, MinimapReport)> = None;
    let mut drawn = 0u64;
    for index in 0..request.frames {
        if request.pace {
            wait_for_slot(started, index, request.fps);
        }
        let (surface, painted, minimap) = compose_ui_frame(&request, &frames)?;
        let image = surface.clone().into_frame();
        let target = offscreen_target(&context, &image)?;
        presenter.present(&image, &target)?;
        drawn = drawn.saturating_add(1);
        last = Some((surface, painted, minimap));
    }
    let timing = UiTiming::after(
        request.frames,
        started.elapsed().as_secs_f64(),
        request.fps,
        request.pace,
    );
    let (surface, glyph_texels, minimap) =
        last.ok_or_else(|| err(ErrorKind::Internal, "the UI run composed no frame"))?;
    let composed = surface.into_frame();
    let captured = presenter.capture(&composed)?;
    let comparison = compare_frames(&captured, &composed);
    let mut report = ui_run_report(&request, &frames, &minimap, glyph_texels, timing);
    // The artefact is the presenter's own pixels, written before the verdict so a difference can
    // be looked at.
    report.capture = write_ui_capture(&request, &frames, &minimap, &captured, timing)?;
    report.presentation = Some(PresentationReport {
        presented: false,
        frames_to_window: 0,
        fallback_reason: None,
        adapter: Some(adapter),
        compared_frame: drawn.saturating_sub(1),
        comparison,
        method: method_text(),
        not_presented: not_presented(),
    });
    refuse_unequal(&report)?;
    Ok(report)
}

/// An offscreen target at the composed frame's size, so the presented draw and the capture share
/// one pixel grid.
fn offscreen_target(context: &GpuContext, image: &Frame) -> R<wgpu::TextureView> {
    let texture = context.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sf-render ui presented"),
        size: wgpu::Extent3d {
            width: image.width,
            height: image.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    Ok(texture.create_view(&wgpu::TextureViewDescriptor::default()))
}

/// Refuse a run whose presented frame and capture are not the same pixels.
pub fn refuse_unequal(report: &UiRunReport) -> R<()> {
    let Some(presentation) = &report.presentation else {
        return Ok(());
    };
    if presentation.comparison.equal {
        return Ok(());
    }
    let comparison = presentation.comparison;
    let sizes = match comparison.size_mismatch {
        Some([[pw, ph], [cw, ch]]) => format!(
            "the presented frame is {pw}x{ph} and the composed frame is {cw}x{ch}, so they are \
             not the same frame"
        ),
        None => format!(
            "{} of {} pixels differ, the worst channel by {}",
            comparison.mismatched_pixels,
            comparison.compared_pixels,
            comparison.worst_channel_difference
        ),
    };
    Err(err(
        ErrorKind::Internal,
        format!(
            "the presented frame and the capture are not the same pixels: {sizes}; the capture \
             was written so the difference can be looked at"
        ),
    ))
}

/// Present the frames in a window at the run's cadence, and write the capture of the last one.
pub fn run_ui_windowed(request: UiRunRequest) -> R<UiRunReport> {
    if !crate::video::on_main_thread() {
        return Err(err(
            ErrorKind::Unsupported,
            "the windowed UI presentation needs the main thread: winit's event loop panics on a \
             worker thread",
        ));
    }
    if !request.pace {
        return Err(err(
            ErrorKind::Schema,
            "a windowed UI run presents at its cadence; params.realtime=false is the unpaced \
             control of the offscreen run and cannot present",
        ));
    }
    let frames = plan_ui(&request)?;
    let _gpu = gpu_lock();
    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(e) => {
            let mut report = run_ui_presented(request)?;
            if let Some(presentation) = report.presentation.as_mut() {
                presentation.fallback_reason = Some(format!("winit event loop: {e}"));
            }
            return Ok(report);
        }
    };
    let mut app = UiApp::new(request, frames);
    let outcome = match event_loop.run_app(&mut app) {
        Ok(()) => app.outcome.clone(),
        Err(e) => UiOutcome::FellBack(format!("winit run: {e}")),
    };
    match outcome {
        UiOutcome::Presented(report) => Ok(*report),
        UiOutcome::Failed(message) => Err(Error::new(ErrorKind::Internal).context(message)),
        UiOutcome::FellBack(reason) => {
            // Release the window and its device before a second device is created.
            app.state = None;
            let mut report = run_ui_presented(app.request)?;
            if let Some(presentation) = report.presentation.as_mut() {
                presentation.fallback_reason = Some(reason);
            }
            Ok(report)
        }
    }
}

/// The outcome of a windowed run.
#[derive(Clone, Debug)]
enum UiOutcome {
    Presented(Box<UiRunReport>),
    FellBack(String),
    Failed(String),
}

/// The window, the surface and the presenter.
struct UiState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    context: GpuContext,
    presenter: UiPresenter,
    config: wgpu::SurfaceConfiguration,
}

impl UiState {
    fn draw(&mut self, image: &Frame) -> R<()> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            // A suboptimal frame is still drawn; every other state means "skip this frame".
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            _ => return Ok(()),
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.presenter.present(image, &view)?;
        self.context.queue.present(frame);
        Ok(())
    }
}

/// The windowed run's event handler.
struct UiApp {
    request: UiRunRequest,
    frames: UiFrames,
    state: Option<UiState>,
    started: Option<Instant>,
    composed: u64,
    presented: u64,
    glyph_texels: u64,
    minimap: MinimapReport,
    capture: Option<UiCaptureResult>,
    comparison: Option<FrameComparison>,
    adapter: Option<String>,
    outcome: UiOutcome,
}

impl UiApp {
    fn new(request: UiRunRequest, frames: UiFrames) -> Self {
        Self {
            request,
            frames,
            state: None,
            started: None,
            composed: 0,
            presented: 0,
            glyph_texels: 0,
            minimap: MinimapReport::default(),
            capture: None,
            comparison: None,
            adapter: None,
            outcome: UiOutcome::FellBack("the window never opened".to_string()),
        }
    }

    /// The report of a finished run.
    fn report(&self) -> UiRunReport {
        let wall = self
            .started
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        let timing = UiTiming::after(self.composed.max(1), wall, self.request.fps, true);
        let mut report = ui_run_report(
            &self.request,
            &self.frames,
            &self.minimap,
            self.glyph_texels,
            timing,
        );
        report.capture = self.capture.clone();
        report.presentation = Some(PresentationReport {
            presented: self.presented > 0,
            frames_to_window: self.presented,
            fallback_reason: None,
            adapter: self.adapter.clone(),
            compared_frame: self.composed.saturating_sub(1),
            comparison: self.comparison.unwrap_or_default(),
            method: method_text(),
            not_presented: not_presented(),
        });
        report
    }

    /// Compose, present and (on the last frame) capture and compare one frame.
    fn present_next(&mut self, event_loop: &ActiveEventLoop) {
        let Some(mut state) = self.state.take() else {
            self.outcome = UiOutcome::FellBack("the window never opened".to_string());
            event_loop.exit();
            return;
        };
        if self.composed >= self.request.frames {
            self.state = Some(state);
            self.outcome = UiOutcome::Presented(Box::new(self.report()));
            event_loop.exit();
            return;
        }
        let started = *self.started.get_or_insert_with(Instant::now);
        wait_for_slot(started, self.composed, self.request.fps);
        let composed = match compose_ui_frame(&self.request, &self.frames) {
            Ok(frame) => frame,
            Err(e) => {
                self.outcome = UiOutcome::Failed(format!("compose: {e}"));
                event_loop.exit();
                return;
            }
        };
        let (surface, painted, minimap) = composed;
        let image = surface.into_frame();
        if let Err(e) = state.draw(&image) {
            eprintln!("sf-render ui draw: {e}");
        } else {
            self.presented = self.presented.saturating_add(1);
        }
        self.glyph_texels = painted;
        self.minimap = minimap;
        self.composed = self.composed.saturating_add(1);
        if self.composed >= self.request.frames {
            // The capture is the presenter's own readback of the same upload the window drew,
            // and it is compared with the composed frame before the run is called a pass.
            match state.presenter.capture(&image) {
                Ok(captured) => {
                    self.comparison = Some(compare_frames(&captured, &image));
                    let timing = UiTiming::after(
                        self.composed,
                        started.elapsed().as_secs_f64(),
                        self.request.fps,
                        true,
                    );
                    match write_ui_capture(
                        &self.request,
                        &self.frames,
                        &self.minimap,
                        &captured,
                        timing,
                    ) {
                        Ok(capture) => self.capture = capture,
                        Err(e) => {
                            self.outcome = UiOutcome::Failed(format!("capture: {e}"));
                            event_loop.exit();
                            return;
                        }
                    }
                }
                Err(e) => {
                    self.outcome = UiOutcome::Failed(format!("capture: {e}"));
                    event_loop.exit();
                    return;
                }
            }
            let report = self.report();
            if report
                .presentation
                .as_ref()
                .is_some_and(|p| !p.comparison.equal)
            {
                self.state = Some(state);
                let comparison = report
                    .presentation
                    .as_ref()
                    .map(|p| p.comparison)
                    .unwrap_or_default();
                self.outcome = UiOutcome::Failed(format!(
                    "the presented frame and the capture are not the same pixels: {} of {} \
                     pixels differ, the worst channel by {}",
                    comparison.mismatched_pixels,
                    comparison.compared_pixels,
                    comparison.worst_channel_difference
                ));
            } else {
                self.state = Some(state);
                self.outcome = UiOutcome::Presented(Box::new(report));
            }
            event_loop.exit();
            return;
        }
        state.window.request_redraw();
        self.state = Some(state);
    }
}

impl ApplicationHandler for UiApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        match build_state(event_loop, &self.request) {
            Ok(state) => {
                self.adapter = Some(state.context.description());
                state.window.request_redraw();
                self.state = Some(state);
            }
            Err(e) => {
                self.outcome = UiOutcome::FellBack(format!("create window: {e}"));
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.outcome = UiOutcome::Presented(Box::new(self.report()));
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Some(state) = self.state.as_mut() {
                    if size.width > 0 && size.height > 0 {
                        state.config.width = size.width;
                        state.config.height = size.height;
                        state
                            .surface
                            .configure(&state.context.device, &state.config);
                        state.window.request_redraw();
                    }
                }
            }
            WindowEvent::RedrawRequested => self.present_next(event_loop),
            _ => {}
        }
    }
}

/// Open the window and build the presenter for it.
fn build_state(event_loop: &ActiveEventLoop, request: &UiRunRequest) -> R<UiState> {
    let attributes = Window::default_attributes()
        .with_title(format!("OpenForce — {}", request.subject))
        .with_inner_size(LogicalSize::new(
            f64::from(request.width),
            f64::from(request.height),
        ));
    let window = Arc::new(
        event_loop
            .create_window(attributes)
            .map_err(|e| err(ErrorKind::Io, format!("create window: {e}")))?,
    );
    let size = window.inner_size();
    let Some(context) = GpuContext::create()? else {
        return Err(err(
            ErrorKind::Unsupported,
            "no wgpu adapter is available on this machine",
        ));
    };
    let surface = context
        .instance
        .create_surface(window.clone())
        .map_err(|e| err(ErrorKind::Io, format!("create surface: {e}")))?;
    let capabilities = surface.get_capabilities(&context.adapter);
    let format = capabilities
        .formats
        .first()
        .copied()
        .unwrap_or(wgpu::TextureFormat::Bgra8UnormSrgb);
    let max_dimension = context.device.limits().max_texture_dimension_2d.max(1);
    let width = size.width.clamp(1, max_dimension);
    let height = size.height.clamp(1, max_dimension);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        color_space: wgpu::SurfaceColorSpace::Srgb,
        width,
        height,
        // The run **is** its cadence: a vsync-locked queue would pace the frames by the display's
        // refresh instead, and a display slower than the run's stated rate would then be reported
        // as the run being late. `AutoNoVsync` prefers a non-blocking presentation mode and falls
        // back to `Fifo` when the surface has nothing else (see `present_mode`).
        present_mode: present_mode(&capabilities),
        alpha_mode: capabilities
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto),
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&context.device, &config);
    let presenter = UiPresenter::new(&context, format)?;
    Ok(UiState {
        window,
        surface,
        context,
        presenter,
        config,
    })
}

/// The present mode a paced UI run asks for: one that does not pace the run by the display.
fn present_mode(capabilities: &wgpu::SurfaceCapabilities) -> wgpu::PresentMode {
    let preferred = [
        wgpu::PresentMode::AutoNoVsync,
        wgpu::PresentMode::Mailbox,
        wgpu::PresentMode::Immediate,
    ];
    preferred
        .into_iter()
        .find(|mode| capabilities.present_modes.contains(mode))
        .unwrap_or(wgpu::PresentMode::Fifo)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    /// The in-game menu composite equals the CPU compositor (menuperf3-r59): the HUD picture
    /// under the veil (`Surface::fill_rect` black) and the dialog layer over it
    /// (`Surface::blend_premultiplied`), then the GPU's own blend over the scene (premultiplied,
    /// in linear light from the sRGB-decoded bytes), within one step.
    #[test]
    fn the_gpu_menu_composite_equals_the_cpu_compositor() {
        let _gpu = gpu_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return; // no adapter on this machine
        };
        let (w, h) = (64u32, 48u32);
        let dim = 192u8;
        let mut scene = frame(w, h, 0);
        let mut hud = frame(w, h, 0);
        let mut layer = frame(w, h, 0);
        for y in 0..h {
            for x in 0..w {
                let at = ((y * w + x) * 4) as usize;
                scene.rgba8[at..at + 4].copy_from_slice(&[
                    (x * 4) as u8,
                    (y * 5) as u8,
                    ((x + y) * 2) as u8,
                    255,
                ]);
                // A premultiplied HUD of every alpha, transparent in a quarter of the window.
                let ha = if x < w / 4 {
                    0
                } else {
                    ((x * 7 + y) % 256) as u8
                };
                let hc = |v: u32| ((v * u32::from(ha)) / 255) as u8;
                hud.rgba8[at..at + 4].copy_from_slice(&[hc(180), hc(60 + x), hc(20 + y * 3), ha]);
                let la = ((x + y * 3) % 256) as u8;
                let lc = |v: u32| ((v * u32::from(la)) / 255) as u8;
                layer.rgba8[at..at + 4].copy_from_slice(&[lc(200), lc(90 + x), lc(30 + y * 4), la]);
            }
        }
        let texture = context.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("menu equality target"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut presenter = UiPresenter::for_capture(&context).unwrap();
        presenter.present(&scene, &view).unwrap();
        let whole = crate::hud::Rect::new(0, 0, w, h);
        let hud_layer = HudLayer {
            rev: 1,
            base_rev: 0,
            frame: Arc::new(hud.clone()),
            changes: vec![(1, whole)],
        };
        let menu = MenuLayer {
            dim,
            layer: HudLayer {
                rev: 1,
                base_rev: 0,
                frame: Arc::new(layer.clone()),
                changes: vec![(1, whole)],
            },
            fresh_box: whole,
        };
        presenter
            .present_layers_over(Some(&hud_layer), None, Some(&menu), &view, (w, h))
            .unwrap();
        let got = read_texture_rgba8(&context.device, &context.queue, &texture, w, h).unwrap();

        // The CPU side: the same integer blends the compositor uses.
        let mut picture = crate::hud::Surface::from_frame(hud.clone()).ok().unwrap();
        picture.fill_rect(whole, [0, 0, 0, dim]);
        for y in 0..h {
            for x in 0..w {
                let at = ((y * w + x) * 4) as usize;
                let mut p = [0u8; 4];
                p.copy_from_slice(&layer.rgba8[at..at + 4]);
                picture.blend_premultiplied(x, y, p);
            }
        }
        let cpu = picture.into_frame();
        let decode = |v: u8| {
            let c = f64::from(v) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let encode = |c: f64| {
            let e = if c <= 0.0031308 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            };
            (e.clamp(0.0, 1.0) * 255.0).round() as i32
        };
        let mut worst = 0i32;
        for i in 0..(w * h) as usize {
            // What the scene keeps: the original blends the encoded values, so the layer's alpha
            // is the encoded keep and the linear blend here keeps `keep_linear` of it (Q7).
            let a = 1.0 - keep_linear_ref(1.0 - f64::from(cpu.rgba8[i * 4 + 3]) / 255.0);
            for c in 0..3 {
                let lin = decode(cpu.rgba8[i * 4 + c]) + (1.0 - a) * decode(scene.rgba8[i * 4 + c]);
                worst = worst.max((encode(lin) - i32::from(got[i * 4 + c])).abs());
            }
        }
        assert!(worst <= 1, "largest channel difference {worst}");
    }

    /// The linear keep of an encoded keep `k`, as the shader states it (exact at encoded 0.5).
    fn keep_linear_ref(k: f64) -> f64 {
        let d = |e: f64| {
            if e <= 0.04045 {
                e / 12.92
            } else {
                ((e + 0.055) / 1.055).powf(2.4)
            }
        };
        d(0.5 * k) / d(0.5)
    }

    /// Q7: under the Esc menu's dim the world keeps the same fraction of its encoded brightness
    /// as the HUD picture (the original blends encoded values: 0xC0 black keeps 0.25 of both).
    /// A fully transparent HUD pixel over a grey scene is the world's case.
    #[test]
    fn the_world_under_the_dim_keeps_what_the_hud_keeps() {
        let _gpu = gpu_lock();
        let Some(context) = GpuContext::create().unwrap() else {
            return;
        };
        let (w, h) = (8u32, 4u32);
        let dim = 192u8;
        let greys = [64u8, 128, 192, 255];
        let mut scene = frame(w, h, 0);
        for y in 0..h {
            for x in 0..w {
                let at = ((y * w + x) * 4) as usize;
                let g = greys[(x / 2) as usize];
                scene.rgba8[at..at + 4].copy_from_slice(&[g, g, g, 255]);
            }
        }
        let hud = frame(w, h, 0); // transparent everywhere: the world's case
        let layer = frame(w, h, 0);
        let texture = context.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dim target"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut presenter = UiPresenter::for_capture(&context).unwrap();
        presenter.present(&scene, &view).unwrap();
        let whole = crate::hud::Rect::new(0, 0, w, h);
        let hud_layer = HudLayer {
            rev: 1,
            base_rev: 0,
            frame: Arc::new(hud),
            changes: vec![(1, whole)],
        };
        let menu = MenuLayer {
            dim,
            layer: HudLayer {
                rev: 1,
                base_rev: 0,
                frame: Arc::new(layer),
                changes: vec![(1, whole)],
            },
            fresh_box: whole,
        };
        presenter
            .present_layers_over(Some(&hud_layer), None, Some(&menu), &view, (w, h))
            .unwrap();
        let got = read_texture_rgba8(&context.device, &context.queue, &texture, w, h).unwrap();
        let keep = 1.0 - f64::from(dim) / 255.0;
        for (i, g) in greys.iter().enumerate() {
            let at = i * 2 * 4;
            let want = f64::from(*g) * keep;
            let have = f64::from(got[at]);
            assert!(
                // The linear blend's constant keep is exact at the mid grey and 10 steps off at
                // white; the linear blend it replaces showed 143 for white (0.56).
                (have - want).abs() <= 12.0,
                "grey {g}: the world shows {have}, the encoded product is {want:.1}"
            );
        }
    }

    /// The hand-over's immutability (perf-r47): the frozen frame carries the revision that was
    /// in the app's surface when the frame was handed over, even after the app paints the next
    /// one into its own picture - the race the copy closes, checked with the revision stamped
    /// into the pixels.
    #[test]
    fn a_frozen_hud_carries_its_own_revision_not_the_apps_next_paint() {
        let stamp = |rev: u8| {
            let mut f = frame(6, 4, 0);
            // Revision stamped into the changed box (1,1,3,2) and nowhere else.
            for y in 1..3 {
                for x in 1..4 {
                    let at = ((y * 6 + x) * 4) as usize;
                    f.rgba8[at] = rev;
                }
            }
            f
        };
        let box_ = crate::hud::Rect::new(1, 1, 3, 2);
        let layer = HudLayer {
            rev: 7,
            base_rev: 6,
            frame: std::sync::Arc::new(stamp(7)),
            changes: vec![(7, box_)],
        };
        // The window holds revision 6, so it reads revision 7's box.
        assert_eq!(layer.upload_box(Some(6)), Some(box_));
        assert_eq!(layer.upload_box(Some(7)), None);
        assert_eq!(
            layer.upload_box(None),
            Some(crate::hud::Rect::new(0, 0, 6, 4))
        );

        let mut scratch = std::sync::Arc::new(frame(0, 0, 0));
        let frozen = layer.frozen(Some(6), &mut scratch);
        assert_eq!(frozen.rev, 7);
        assert_eq!(frozen.base_rev, 6);
        assert_eq!(frozen.changes, vec![(7, box_)]);
        let stamped = |f: &Frame| f.rgba8[(6 + 1) * 4];
        assert_eq!(stamped(&frozen.frame), 7);

        // The app paints revision 8 into its surface (a new picture, as the HUD cache publishes).
        let next = HudLayer {
            rev: 8,
            base_rev: 7,
            frame: std::sync::Arc::new(stamp(8)),
            changes: vec![(8, box_)],
        };
        assert_eq!(stamped(&next.frame), 8);
        // The frame handed over still carries revision 7, and its box is what the window uploads.
        assert_eq!(stamped(&frozen.frame), 7);
        assert_eq!(frozen.upload_box(Some(6)), Some(box_));
        // A window that already holds 7 reads only revision 8's change.
        assert_eq!(next.upload_box(Some(7)), Some(box_));
    }

    /// The app's own pattern (perf-r47): a picture it hands over is published as a new `Arc`, and
    /// `Arc::make_mut` copies when the hand-over still holds it - which is what makes the layer
    /// it gave away immutable.
    #[test]
    fn a_shared_picture_is_copied_before_the_app_paints_it() {
        let mut picture = std::sync::Arc::new(frame(2, 1, 3));
        let handed_over = std::sync::Arc::clone(&picture);
        *std::sync::Arc::make_mut(&mut picture) = frame(2, 1, 4);
        assert_eq!(handed_over.rgba8[0], 3);
        assert_eq!(picture.rgba8[0], 4);
    }

    fn frame(width: u32, height: u32, value: u8) -> Frame {
        Frame {
            width,
            height,
            rgba8: vec![value; (width * height * 4) as usize],
        }
    }

    /// A frame whose every pixel encodes its own coordinate, so a shift cannot be invisible.
    fn encoded_frame(width: u32, height: u32) -> Frame {
        let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                rgba8.push(u8::try_from(x).unwrap_or(0));
                rgba8.push(u8::try_from(y).unwrap_or(0));
                rgba8.push(0);
                rgba8.push(255);
            }
        }
        Frame {
            width,
            height,
            rgba8,
        }
    }

    #[test]
    fn the_comparison_sees_a_planted_shift_and_a_planted_value() {
        let composed = encoded_frame(8, 8);
        // The check cannot be always-false: the same frame compares equal to itself.
        let same = compare_frames(&composed, &composed);
        assert!(same.equal);
        assert_eq!(same.mismatched_pixels, 0);
        assert_eq!(same.compared_pixels, 64);
        assert_eq!(same.worst_channel_difference, 0);
        // A one-value change is seen.
        let mut tweaked = composed.clone();
        tweaked.rgba8[0] = 41;
        let changed = compare_frames(&tweaked, &composed);
        assert!(!changed.equal);
        assert_eq!(changed.mismatched_pixels, 1);
        assert_eq!(changed.worst_channel_difference, 41);
        // A one-pixel shift is seen, and a one-row shift is seen on every row it moves.
        let mut shifted = composed.clone();
        shifted.rgba8.rotate_right(4);
        let shifted_comparison = compare_frames(&shifted, &composed);
        assert!(!shifted_comparison.equal);
        assert_eq!(shifted_comparison.mismatched_pixels, 64);
        let mut one_row = composed.clone();
        one_row.rgba8.rotate_right(4 * 8);
        let row_comparison = compare_frames(&one_row, &composed);
        assert!(!row_comparison.equal);
        assert_eq!(row_comparison.mismatched_pixels, 64);
        // A frame of another size is not the same frame, and the sizes are named.
        let other = frame(8, 4, 40);
        let size = compare_frames(&other, &composed);
        assert!(!size.equal);
        assert_eq!(size.size_mismatch, Some([[8, 4], [8, 8]]));
    }
}

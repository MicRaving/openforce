// SPDX-License-Identifier: GPL-3.0-or-later
//! Cutscene video: a decoded picture in, a drawn frame out.
//!
//! The decode itself is `sf_io`'s business - `sf_io::av1` (rav1d) for this round's OBU pair,
//! `sf_io::h264` (openh264) for an older install - and [`decode_stream`] picks the reader from the
//! stream's first bytes. What lives here is the **presentation** half:
//!
//! * [`YuvFrame`] - one picture in the form the decoder hands out (4:2:0 planar YUV), with the
//!   two measurements a presentation claim needs: its mean luma (is it black?) and its
//!   hash-derived signature (is it *this* frame?).
//! * [`VideoPresenter`] - the GPU side: three `r8unorm` textures, one shader that turns the
//!   planes into pixels, and a full-screen triangle that draws them.
//! * [`run_video_windowed`] / [`run_video_bounded`] - the paced run: frames are presented at the
//!   stream's cadence, and the run reports what it presented, how long it took and how far it
//!   drifted from the cadence.
//!
//! # Why the decode is repeated here
//!
//! The readers hand out a *hash* per frame (`sf_io::av1`'s `FrameInfo` from a census, the H.264
//! one from its own), and the renderer needs the pixels. The reader stays the authority on the
//! format; this module owns the presentation of the pictures it produces. The one thing that must
//! not drift is the **frame hash**, so [`YuvFrame::hash`] uses the same definition (FNV-1a over
//! the visible Y, U and V planes, in that order) and the AV1 path checks its own totals against
//! `sf_io::av1`'s after every decode (and a test compares the H.264 decoders frame by frame).
//!
//! # The colour contract
//!
//! The cutscenes are SD (720x576 and 640x480) and encoded in **BT.601 studio swing** (limited
//! range): luma 16..235, chroma 16..240 around 128. The shader expands that to full range and
//! converts to BT.601 RGB; the result is already display-referred, so it is linearised before
//! it is written to an sRGB target, which stores it back as the same R'G'B' bytes. The expected
//! value of a drawn pixel is therefore computable on the host, which is what makes "the capture
//! matches the decoded frame" a check with teeth rather than an impression.

use crate::capture::write_png;
use crate::error::{err, ErrorKind, R};
use crate::gpu::{read_texture_rgba8, Frame as GpuFrame, GpuContext};
use crate::window::WindowOptions;
use openh264::formats::YUVSource;
use serde::{Deserialize, Serialize};
use sf_core::fnv1a64;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// The metadata schema id of a video frame capture, so a consumer can tell one revision from
/// another.
pub const VIDEO_CAPTURE_SCHEMA: &str = "openforce.render.video.frame.v1";

/// The shader that turns the decoded planes into pixels.
///
/// The picture is drawn as one full-screen triangle (no vertex buffer, no index buffer) and
/// sampled with a **nearest** sampler, so every output pixel is exactly one source texel: the
/// chroma is replicated 2x2, which is what the host-side expectation computes, so a capture can
/// be compared with the decoded picture pixel by pixel.
pub const VIDEO_SHADER_WGSL: &str = r#"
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
    // The planes are top row first, so v runs the other way.
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

@group(0) @binding(0) var t_y: texture_2d<f32>;
@group(0) @binding(1) var t_u: texture_2d<f32>;
@group(0) @binding(2) var t_v: texture_2d<f32>;
@group(0) @binding(3) var s_point: sampler;

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let y = textureSampleLevel(t_y, s_point, in.uv, 0.0).r;
    // The chroma textures are half-sized, so their normalized coordinates are the picture's
    // coordinates: the nearest sampler then replicates every chroma texel over 2x2 pixels.
    let u = textureSampleLevel(t_u, s_point, in.uv, 0.0).r;
    let v = textureSampleLevel(t_v, s_point, in.uv, 0.0).r;
    // BT.601 studio swing: luma 16..235, chroma 16..240 around 128.
    let yy = (y - 16.0 / 255.0) / (219.0 / 255.0);
    let uu = (u - 0.5) / (224.0 / 255.0);
    let vv = (v - 0.5) / (224.0 / 255.0);
    let rgb = clamp(
        vec3<f32>(
            yy + 1.402 * vv,
            yy - 0.344136 * uu - 0.714136 * vv,
            yy + 1.772 * uu,
        ),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    // The picture is already display-referred; the sRGB target encodes it back.
    return vec4<f32>(srgb_to_linear(rgb), 1.0);
}
"#;

/// The colour conversion the shader performs, on the host, so a drawn pixel has an expected
/// value: BT.601 limited range, display-referred (sRGB-encoded) RGB.
///
/// The three channels are the R'G'B' values in `0..1`.
pub fn bt601_limited_rgb(y: u8, u: u8, v: u8) -> [f64; 3] {
    let yy = (f64::from(y) - 16.0) / 219.0;
    let uu = (f64::from(u) - 128.0) / 224.0;
    let vv = (f64::from(v) - 128.0) / 224.0;
    [
        yy + 1.402 * vv,
        yy - 0.344_136 * uu - 0.714_136 * vv,
        yy + 1.772 * uu,
    ]
    .map(|c| c.clamp(0.0, 1.0))
}

/// One decoded picture: 4:2:0 planar YUV, the planes as the decoder hands them out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct YuvFrame {
    /// Picture width in pixels.
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// The luma plane, `width * height` bytes, top row first.
    pub y: Vec<u8>,
    /// The Cb plane, `chroma_width * chroma_height` bytes.
    pub u: Vec<u8>,
    /// The Cr plane, `chroma_width * chroma_height` bytes.
    pub v: Vec<u8>,
}

impl YuvFrame {
    /// Build a picture, refusing one whose planes do not match its size.
    pub fn new(width: u32, height: u32, y: Vec<u8>, u: Vec<u8>, v: Vec<u8>) -> R<Self> {
        if width == 0 || height == 0 {
            return Err(err(ErrorKind::Schema, "a picture needs a non-zero size"));
        }
        let chroma_width = width.div_ceil(2);
        let chroma_height = height.div_ceil(2);
        let want_y = (width as usize).saturating_mul(height as usize);
        let want_c = (chroma_width as usize).saturating_mul(chroma_height as usize);
        if y.len() != want_y {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "the luma plane is {} bytes; a {width}x{height} picture needs {want_y}",
                    y.len()
                ),
            ));
        }
        if u.len() != want_c || v.len() != want_c {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "the chroma planes are {} and {} bytes; a {width}x{height} picture needs {want_c} \
                     each",
                    u.len(),
                    v.len()
                ),
            ));
        }
        Ok(Self {
            width,
            height,
            y,
            u,
            v,
        })
    }

    /// The chroma plane's width (half the picture, rounded up).
    pub fn chroma_width(&self) -> u32 {
        self.width.div_ceil(2)
    }

    /// The chroma plane's height (half the picture, rounded up).
    pub fn chroma_height(&self) -> u32 {
        self.height.div_ceil(2)
    }

    /// The mean of the luma plane, `0..1` over the *code* range.
    ///
    /// A black frame scores `0`; the studio black of a cutscene (code 16) scores `16/255`.
    pub fn mean_luma(&self) -> f64 {
        if self.y.is_empty() {
            return 0.0;
        }
        let sum: u64 = self.y.iter().map(|&b| u64::from(b)).sum();
        sum as f64 / (self.y.len() as f64 * 255.0)
    }

    /// The frame's hash-derived signature: FNV-1a over the visible Y, U and V planes, in that
    /// order - the same definition `sf_io::h264::FrameInfo` uses.
    pub fn hash(&self) -> u64 {
        let mut buffer = Vec::with_capacity(self.y.len() + self.u.len() + self.v.len());
        buffer.extend_from_slice(&self.y);
        buffer.extend_from_slice(&self.u);
        buffer.extend_from_slice(&self.v);
        fnv1a64(&buffer)
    }

    /// The whole picture as RGBA8 at its own size (BT.601 studio swing, opaque), for a presenter
    /// that stretches it over the window itself: the CPU converts `width x height` pixels once per
    /// picture instead of a window-sized canvas.
    pub fn to_rgba(&self) -> GpuFrame {
        let (w, h) = (self.width as usize, self.height as usize);
        let chroma_w = self.chroma_width() as usize;
        let mut rgba8 = vec![255u8; w.saturating_mul(h).saturating_mul(4)];
        for (row, out) in rgba8.chunks_exact_mut(w.max(1) * 4).enumerate().take(h) {
            let y_row = row * w;
            let c_row = (row / 2) * chroma_w;
            for (col, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let y = self.y.get(y_row + col).copied().unwrap_or(16);
                let u = self.u.get(c_row + col / 2).copied().unwrap_or(128);
                let v = self.v.get(c_row + col / 2).copied().unwrap_or(128);
                let [r, g, b] = studio_rgb(y, u, v);
                *pixel = [r, g, b, 255];
            }
        }
        GpuFrame {
            width: self.width,
            height: self.height,
            rgba8,
        }
    }

    /// The picture as RGBA8 on a `width` x `height` canvas: scaled to fit with its aspect kept
    /// (nearest sample), the rest black. BT.601 studio swing, the same expansion the GPU shader
    /// applies, so the CPU-drawn shell and the presenter show the same colours.
    ///
    /// A zero-sized canvas yields an empty frame rather than a panic.
    pub fn to_letterboxed_rgba(&self, width: u32, height: u32) -> GpuFrame {
        let mut rgba8 = vec![
            0u8;
            (width as usize)
                .saturating_mul(height as usize)
                .saturating_mul(4)
        ];
        for pixel in rgba8.as_chunks_mut::<4>().0.iter_mut() {
            if let Some(alpha) = pixel.get_mut(3) {
                *alpha = 255;
            }
        }
        if width == 0 || height == 0 {
            return GpuFrame {
                width,
                height,
                rgba8,
            };
        }
        // The fitted size: the larger scale that still fits both axes.
        let (sw, sh) = (u64::from(self.width), u64::from(self.height));
        let (cw, ch) = (u64::from(width), u64::from(height));
        let (fit_w, fit_h) = if cw * sh <= ch * sw {
            (cw, (sh * cw / sw).max(1))
        } else {
            ((sw * ch / sh).max(1), ch)
        };
        let off_x = (cw - fit_w.min(cw)) / 2;
        let off_y = (ch - fit_h.min(ch)) / 2;
        let chroma_w = self.chroma_width() as usize;
        let columns: Vec<(usize, usize)> = (0..fit_w)
            .map(|x| {
                let sx = ((x * sw) / fit_w).min(sw - 1) as usize;
                (sx, sx / 2)
            })
            .collect();
        for dy in 0..fit_h.min(ch) {
            let sy = ((dy * sh) / fit_h).min(sh - 1) as usize;
            let y_row = sy * self.width as usize;
            let c_row = (sy / 2) * chroma_w;
            let out_row = ((dy + off_y) * cw + off_x) as usize * 4;
            let Some(out) = rgba8.get_mut(out_row..out_row + columns.len() * 4) else {
                continue;
            };
            for (pixel, &(sx, cx)) in out.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
                let y = self.y.get(y_row + sx).copied().unwrap_or(16);
                let u = self.u.get(c_row + cx).copied().unwrap_or(128);
                let v = self.v.get(c_row + cx).copied().unwrap_or(128);
                let [pr, pg, pb, _] = pixel;
                [*pr, *pg, *pb] = studio_rgb(y, u, v);
            }
        }
        GpuFrame {
            width,
            height,
            rgba8,
        }
    }

    /// Is the picture black? The threshold is on the mean luma of the code range.
    pub fn is_black(&self, threshold: f64) -> bool {
        self.mean_luma() <= threshold
    }
}

/// One picture on its way to the screen, with the index the stream gave it.
#[derive(Clone, Debug)]
pub struct VideoFrame {
    /// The frame's position in the stream, counted from zero.
    pub index: u64,
    /// The picture itself.
    pub picture: YuvFrame,
}

/// What a whole stream decoded to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedVideo {
    /// Pictures the decoder produced.
    pub frames: u64,
    /// Picture width in pixels.
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// FNV-1a over every frame hash in order: the determinism chain.
    pub hash_chain: u64,
    /// The first frame's hash.
    pub first_hash: Option<u64>,
    /// The last frame's hash.
    pub last_hash: Option<u64>,
}

impl DecodedVideo {
    /// True when the first and last frames differ, i.e. the stream is not a still picture.
    pub fn first_differs_from_last(&self) -> bool {
        match (self.first_hash, self.last_hash) {
            (Some(first), Some(last)) => first != last,
            _ => false,
        }
    }
}

/// One BT.601 studio-swing pixel to RGB. Fixed point, 8 fractional bits: 1.164, 1.596, 0.392,
/// 0.813, 2.017.
fn studio_rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let y = i32::from(y);
    let u = i32::from(u) - 128;
    let v = i32::from(v) - 128;
    let luma = 298 * (y - 16);
    let r = (luma + 409 * v + 128) >> 8;
    let g = (luma - 100 * u - 208 * v + 128) >> 8;
    let b = (luma + 516 * u + 128) >> 8;
    [
        r.clamp(0, 255) as u8,
        g.clamp(0, 255) as u8,
        b.clamp(0, 255) as u8,
    ]
}

/// Decode a cutscene stream into pictures, handing each one to `on_frame`.
///
/// The form is read from the stream's first bytes, so the H.264 pair the converter writes and
/// the round-50 AV1 pair an earlier install holds both play: [`decode_h264`] or [`decode_av1`].
/// The per-frame hash is [`YuvFrame::hash`] either way, so the reader and the presenter can be
/// compared frame by frame.
pub fn decode_stream<F>(bytes: &[u8], on_frame: F) -> R<DecodedVideo>
where
    F: FnMut(VideoFrame) -> R<()>,
{
    if sf_io::av1::is_av1(bytes) {
        decode_av1(bytes, on_frame)
    } else {
        decode_h264(bytes, on_frame)
    }
}

/// Decode a low-overhead OBU AV1 stream into pictures, handing each one to `on_frame`.
///
/// The format and the picture planes are `sf_io::av1`'s (rav1d); this function only counts and
/// hashes what came out, and its totals must agree with the reader's own.
fn decode_av1<F>(bytes: &[u8], mut on_frame: F) -> R<DecodedVideo>
where
    F: FnMut(VideoFrame) -> R<()>,
{
    let mut state = DecodeState::new();
    let report = sf_io::av1::decode_pictures(bytes, |planes| {
        let picture = YuvFrame {
            width: planes.width,
            height: planes.height,
            y: planes.y,
            u: planes.u,
            v: planes.v,
        };
        state.emit_at(planes.index, picture, &mut on_frame)
    })?;
    let decoded = state.finish();
    if decoded.frames != report.frames || decoded.hash_chain != report.hash_chain {
        return Err(err(
            ErrorKind::Internal,
            format!(
                "AV1: the presenter and the reader disagree ({} vs {} frames, hash chain {:016x} \
                 vs {:016x})",
                decoded.frames, report.frames, decoded.hash_chain, report.hash_chain
            ),
        ));
    }
    Ok(decoded)
}

/// Decode an Annex-B H.264 stream into pictures, handing each one to `on_frame`.
///
/// The access-unit split is `sf_io::h264`'s (the format authority); the decoder is `openh264`'s.
/// The per-frame hash is [`YuvFrame::hash`], so the two decoders can be compared - and a test
/// does compare them, frame by frame.
fn decode_h264<F>(bytes: &[u8], mut on_frame: F) -> R<DecodedVideo>
where
    F: FnMut(VideoFrame) -> R<()>,
{
    let units = sf_io::h264::split_access_units(bytes)?;
    let config = openh264::decoder::DecoderConfig::new()
        .flush_after_decode(openh264::decoder::Flush::NoFlush);
    let mut decoder =
        openh264::decoder::Decoder::with_api_config(openh264::OpenH264API::from_source(), config)
            .map_err(|e| {
            err(
                ErrorKind::Unsupported,
                format!("openh264 could not create a decoder: {e}"),
            )
        })?;
    let mut state = DecodeState::new();
    for (index, unit) in units.iter().enumerate() {
        let packet = bytes.get(unit.clone()).ok_or_else(|| {
            err(
                ErrorKind::Internal,
                format!("access unit {index} lies outside the stream"),
            )
        })?;
        match decoder.decode(packet) {
            Ok(Some(picture)) => state.emit(&picture, &mut on_frame)?,
            Ok(None) => {}
            Err(e) => {
                return Err(err(
                    ErrorKind::Parse,
                    format!("H.264: decode failed at access unit {index}: {e}"),
                ))
            }
        }
    }
    let remaining = decoder.flush_remaining().map_err(|e| {
        err(
            ErrorKind::Parse,
            format!("H.264: the decoder failed to drain the stream: {e}"),
        )
    })?;
    for picture in &remaining {
        state.emit(picture, &mut on_frame)?;
    }
    Ok(state.finish())
}

/// The accumulator inside [`decode_stream`].
struct DecodeState {
    frames: u64,
    width: u32,
    height: u32,
    first: Option<u64>,
    last: Option<u64>,
    hashes: Vec<u8>,
}

impl DecodeState {
    fn new() -> Self {
        Self {
            frames: 0,
            width: 0,
            height: 0,
            first: None,
            last: None,
            hashes: Vec::new(),
        }
    }

    fn emit<F>(&mut self, yuv: &openh264::decoder::DecodedYUV<'_>, on_frame: &mut F) -> R<()>
    where
        F: FnMut(VideoFrame) -> R<()>,
    {
        let picture = to_yuv(yuv)?;
        let index = self.frames;
        self.emit_at(index, picture, on_frame)
    }

    /// Take one picture that already knows its stream index, count and hash it, and show it.
    fn emit_at<F>(&mut self, index: u64, picture: YuvFrame, on_frame: &mut F) -> R<()>
    where
        F: FnMut(VideoFrame) -> R<()>,
    {
        if self.frames == 0 {
            self.width = picture.width;
            self.height = picture.height;
        } else if picture.width != self.width || picture.height != self.height {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "the stream changes picture size mid-stream: frame {} is {}x{}, frame 0 was {}x{}",
                    self.frames, picture.width, picture.height, self.width, self.height
                ),
            ));
        }
        let hash = picture.hash();
        if self.first.is_none() {
            self.first = Some(hash);
        }
        self.last = Some(hash);
        self.hashes.extend_from_slice(&hash.to_le_bytes());
        self.frames = self.frames.saturating_add(1);
        on_frame(VideoFrame { index, picture })
    }

    fn finish(self) -> DecodedVideo {
        DecodedVideo {
            frames: self.frames,
            width: self.width,
            height: self.height,
            hash_chain: fnv1a64(&self.hashes),
            first_hash: self.first,
            last_hash: self.last,
        }
    }
}

/// Copy one decoded picture out of the decoder, dropping the stride padding.
fn to_yuv(yuv: &openh264::decoder::DecodedYUV<'_>) -> R<YuvFrame> {
    let (width, height) = yuv.dimensions();
    let (chroma_width, chroma_height) = yuv.dimensions_uv();
    if width == 0 || height == 0 {
        return Err(err(ErrorKind::Parse, "a decoded frame has no dimensions"));
    }
    let (y_stride, u_stride, v_stride) = yuv.strides();
    let mut y = Vec::with_capacity(width.saturating_mul(height));
    copy_plane(&mut y, yuv.y(), height, y_stride, width)?;
    let mut u = Vec::with_capacity(chroma_width.saturating_mul(chroma_height));
    copy_plane(&mut u, yuv.u(), chroma_height, u_stride, chroma_width)?;
    let mut v = Vec::with_capacity(chroma_width.saturating_mul(chroma_height));
    copy_plane(&mut v, yuv.v(), chroma_height, v_stride, chroma_width)?;
    YuvFrame::new(
        u32::try_from(width).map_err(|_| err(ErrorKind::Limit, "a frame is wider than 32 bits"))?,
        u32::try_from(height)
            .map_err(|_| err(ErrorKind::Limit, "a frame is taller than 32 bits"))?,
        y,
        u,
        v,
    )
}

/// Copy the first `width` bytes of `rows` rows from a strided plane into a packed buffer.
fn copy_plane(out: &mut Vec<u8>, plane: &[u8], rows: usize, stride: usize, width: usize) -> R<()> {
    if stride < width {
        return Err(err(
            ErrorKind::Parse,
            format!("a plane stride {stride} is shorter than its width {width}"),
        ));
    }
    for row in 0..rows {
        let start = row
            .checked_mul(stride)
            .ok_or_else(|| err(ErrorKind::Limit, "a plane row offset overflows"))?;
        let end = start
            .checked_add(width)
            .ok_or_else(|| err(ErrorKind::Limit, "a plane row end overflows"))?;
        let slice = plane.get(start..end).ok_or_else(|| {
            err(
                ErrorKind::Parse,
                "a decoded plane is shorter than its own stride and height",
            )
        })?;
        out.extend_from_slice(slice);
    }
    Ok(())
}

/// The GPU side of the presentation: the three planes as textures and the shader that draws them.
pub struct VideoPresenter {
    device: wgpu::Device,
    queue: wgpu::Queue,
    sampler: wgpu::Sampler,
    layout: wgpu::BindGroupLayout,
    /// The pipeline for the surface the run presents to.
    surface_pipeline: wgpu::RenderPipeline,
    /// The pipeline for the offscreen capture target (RGBA8, sRGB).
    capture_pipeline: wgpu::RenderPipeline,
    planes: Option<Planes>,
}

/// The uploaded planes, and the bind group that reads them.
struct Planes {
    width: u32,
    height: u32,
    y: wgpu::Texture,
    u: wgpu::Texture,
    v: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

impl VideoPresenter {
    /// Build a presenter for a surface of `surface_format`, plus the capture pipeline.
    pub fn new(context: &GpuContext, surface_format: wgpu::TextureFormat) -> R<Self> {
        let device = &context.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render video shader"),
            source: wgpu::ShaderSource::Wgsl(VIDEO_SHADER_WGSL.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render video layout"),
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
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render video pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let surface_pipeline =
            create_video_pipeline(device, &shader, &pipeline_layout, surface_format);
        let capture_pipeline = create_video_pipeline(
            device,
            &shader,
            &pipeline_layout,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render video sampler"),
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
            planes: None,
        })
    }

    /// Build a presenter for the offscreen capture target (RGBA8, sRGB).
    ///
    /// The headless path and the tests use this: no surface format to choose, and the capture
    /// reads back the same bytes the window shows.
    pub fn for_capture(context: &GpuContext) -> R<Self> {
        Self::new(context, wgpu::TextureFormat::Rgba8UnormSrgb)
    }

    /// Draw a picture into `target`.
    pub fn present(&mut self, picture: &YuvFrame, target: &wgpu::TextureView) -> R<()> {
        self.upload(picture)?;
        self.draw(target, &self.surface_pipeline.clone())
    }

    /// Draw a picture offscreen and read it back, for the capture that proves it was drawn.
    pub fn capture(&mut self, picture: &YuvFrame) -> R<GpuFrame> {
        let width = picture.width;
        let height = picture.height;
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sf-render video capture"),
            size: wgpu::Extent3d {
                width,
                height,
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
        self.upload(picture)?;
        self.draw(&view, &self.capture_pipeline.clone())?;
        let rgba8 = read_texture_rgba8(&self.device, &self.queue, &target, width, height)?;
        Ok(GpuFrame {
            width,
            height,
            rgba8,
        })
    }

    /// Upload the planes, recreating the textures when the picture size changed.
    fn upload(&mut self, picture: &YuvFrame) -> R<()> {
        let needs_new = match &self.planes {
            Some(planes) => planes.width != picture.width || planes.height != picture.height,
            None => true,
        };
        if needs_new {
            let y = create_plane_texture(
                &self.device,
                &self.queue,
                "sf-render video luma",
                picture.width,
                picture.height,
            )?;
            let u = create_plane_texture(
                &self.device,
                &self.queue,
                "sf-render video cb",
                picture.chroma_width(),
                picture.chroma_height(),
            )?;
            let v = create_plane_texture(
                &self.device,
                &self.queue,
                "sf-render video cr",
                picture.chroma_width(),
                picture.chroma_height(),
            )?;
            let views = [
                y.create_view(&wgpu::TextureViewDescriptor::default()),
                u.create_view(&wgpu::TextureViewDescriptor::default()),
                v.create_view(&wgpu::TextureViewDescriptor::default()),
            ];
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sf-render video planes"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&views[0]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&views[1]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&views[2]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            self.planes = Some(Planes {
                width: picture.width,
                height: picture.height,
                y,
                u,
                v,
                bind_group,
            });
        }
        let Some(planes) = &self.planes else {
            return Err(err(
                ErrorKind::Internal,
                "the video planes were not uploaded",
            ));
        };
        write_plane(
            &self.queue,
            &planes.y,
            picture.width,
            picture.height,
            &picture.y,
        )?;
        write_plane(
            &self.queue,
            &planes.u,
            picture.chroma_width(),
            picture.chroma_height(),
            &picture.u,
        )?;
        write_plane(
            &self.queue,
            &planes.v,
            picture.chroma_width(),
            picture.chroma_height(),
            &picture.v,
        )?;
        Ok(())
    }

    /// Encode the pass that draws the picture.
    fn draw(&mut self, target: &wgpu::TextureView, pipeline: &wgpu::RenderPipeline) -> R<()> {
        let Some(planes) = &self.planes else {
            return Err(err(
                ErrorKind::Internal,
                "the video planes were not uploaded",
            ));
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sf-render video encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render video pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &planes.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }
}

/// The one pipeline the video presenter needs: a full-screen triangle and the YUV shader.
fn create_video_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sf-render video pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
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

/// One plane as an `r8unorm` texture the shader can sample.
fn create_plane_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
) -> R<wgpu::Texture> {
    if width == 0 || height == 0 {
        return Err(err(ErrorKind::Schema, "a plane needs a non-zero size"));
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    // The planes are written whole before the first draw, so the texture starts black.
    let zero = vec![0u8; (width as usize).saturating_mul(height as usize)];
    write_plane(queue, &texture, width, height, &zero)?;
    Ok(texture)
}

/// Copy one plane into its texture.
fn write_plane(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    data: &[u8],
) -> R<()> {
    let want = (width as usize).saturating_mul(height as usize);
    if data.len() != want {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "a plane of {width}x{height} needs {want} bytes, got {}",
                data.len()
            ),
        ));
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    Ok(())
}

/// The mean luma of a drawn RGBA8 frame, `0..1`, measured the way a picture is measured: the
/// Rec.709 luma of the display-referred bytes.
pub fn captured_mean_luma(frame: &GpuFrame) -> f64 {
    if frame.rgba8.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut pixels = 0.0f64;
    let w = crate::math::LUMA_WEIGHTS.map(f64::from);
    for pixel in frame.rgba8.as_chunks::<4>().0 {
        let (Some(r), Some(g), Some(b)) = (pixel.first(), pixel.get(1), pixel.get(2)) else {
            continue;
        };
        sum += w[0] * f64::from(*r) + w[1] * f64::from(*g) + w[2] * f64::from(*b);
        pixels += 1.0;
    }
    if pixels == 0.0 {
        return 0.0;
    }
    sum / (pixels * 255.0)
}

/// What a video frame capture records.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VideoCaptureMetadata {
    /// The schema id.
    pub schema: String,
    /// The frame's index in the stream - the name the evidence is filed under.
    pub frame_index: u64,
    /// The decoded frame's hash-derived signature (FNV-1a over the visible planes).
    pub source_hash: String,
    /// The mean luma of the drawn frame, `0..1`.
    pub captured_mean_luma: f64,
    /// The mean luma of the decoded picture, `0..1` (over the code range).
    pub decoded_mean_luma: f64,
    /// The drawn frame's size.
    pub resolution: [u32; 2],
    /// The backend that drew it.
    pub backend: String,
    /// The device it was drawn on.
    pub adapter: String,
    /// The image's file name, relative to the metadata file.
    pub image: String,
    /// The build id.
    pub build: String,
    /// When the frame was presented, in seconds from the start of the run.
    pub presented_at_seconds: f64,
}

/// A written video frame capture.
#[derive(Clone, Debug)]
pub struct VideoCaptureResult {
    pub image_path: PathBuf,
    pub metadata_path: PathBuf,
    pub metadata: VideoCaptureMetadata,
}

/// What to capture, and where.
#[derive(Clone, Debug)]
pub struct VideoCaptureRequest {
    pub image_path: PathBuf,
    pub metadata_path: PathBuf,
    /// The frame to capture.
    pub frame_index: u64,
    /// The build id.
    pub build: String,
}

/// Write a drawn frame as a capture: the PNG image and its metadata sidecar.
pub fn write_video_capture(
    frame: &GpuFrame,
    metadata: &VideoCaptureMetadata,
    image_path: &std::path::Path,
    metadata_path: &std::path::Path,
) -> R<VideoCaptureResult> {
    write_png(image_path, frame)?;
    let text = serde_json::to_string_pretty(metadata).map_err(|e| {
        err(
            ErrorKind::Internal,
            format!("serialise video metadata: {e}"),
        )
    })?;
    if let Some(parent) = metadata_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| crate::error::path_err(ErrorKind::Io, parent, e))?;
    }
    std::fs::write(metadata_path, text.as_bytes())
        .map_err(|e| crate::error::path_err(ErrorKind::Io, metadata_path, e))?;
    Ok(VideoCaptureResult {
        image_path: image_path.to_path_buf(),
        metadata_path: metadata_path.to_path_buf(),
        metadata: metadata.clone(),
    })
}

/// What a presentation run did. Every count names what it counts.
#[derive(Clone, Debug)]
pub struct VideoRunReport {
    /// Frames drawn (to a window surface when `presented`, offscreen otherwise).
    pub frames_presented: u64,
    /// The frame count the stream was expected to hold (the container's count).
    pub expected_frames: u64,
    /// Frames drawn to a real window surface (`0` when the run fell back).
    pub frames_to_window: u64,
    /// Whether a window presented frames on this machine.
    pub presented: bool,
    /// Whether the run ended because the window was closed (the stream was not finished).
    pub closed_early: bool,
    /// Why the window was not presented, when it was not.
    pub fallback_reason: Option<String>,
    /// Why the run was skipped (no adapter).
    pub skip_reason: Option<String>,
    /// The device the frames were drawn on.
    pub adapter: Option<String>,
    /// The wall time the run took, from the first frame's slot to the last frame's draw.
    pub wall_seconds: f64,
    /// The stream position the run reached, in seconds (`(frames - 1) / fps`).
    pub stream_position_seconds: f64,
    /// The drift against the cadence, in seconds: how late the last frame was.
    pub drift_seconds: f64,
    /// The drift against the cadence, in frames.
    pub drift_frames: f64,
    /// When the first frame was presented, in seconds from the run's clock origin.
    pub started_at_seconds: f64,
    /// The written capture, when one was asked for and the frame was presented.
    pub capture: Option<VideoCaptureResult>,
    /// The frame index the capture names.
    pub captured_frame_index: Option<u64>,
    /// The cutscene this run showed: the trigger that asked for it and the file it named.
    ///
    /// `None` when the run presented a stream that no cue asked for.
    pub cutscene: Option<crate::cutscene::CutsceneCue>,
}

impl VideoRunReport {
    /// Is the drift inside `tolerance_seconds`?
    pub fn drift_within(&self, tolerance_seconds: f64) -> bool {
        self.drift_seconds.abs() <= tolerance_seconds
    }
}

/// A paced presentation: the frames, the cadence, and what to capture.
pub struct VideoRunRequest {
    /// The pictures to present, in stream order.
    pub frames: Receiver<VideoFrame>,
    /// The stream's cadence, in frames per second.
    pub fps: f64,
    /// How many frames the stream holds (the container's count).
    pub expected_frames: u64,
    /// The window to present into.
    pub window: WindowOptions,
    /// The capture to take, when the named frame is presented.
    pub capture: Option<VideoCaptureRequest>,
    /// Stop after this many frames (`None` = until the stream ends).
    pub limit: Option<u64>,
    /// The clock origin the run's times are measured from.
    pub epoch: Instant,
    /// Opened when the first frame is presented, so the audio can start with the picture.
    pub start_gate: Option<std::sync::mpsc::Sender<()>>,
    /// The cutscene this run shows: the trigger that asked for it and the file it named.
    pub cutscene: Option<crate::cutscene::CutsceneCue>,
}

impl VideoRunRequest {
    /// A request that presents every frame of the stream.
    pub fn new(frames: Receiver<VideoFrame>, fps: f64, expected_frames: u64) -> Self {
        Self {
            frames,
            fps,
            expected_frames,
            window: WindowOptions::default(),
            capture: None,
            limit: None,
            epoch: Instant::now(),
            start_gate: None,
            cutscene: None,
        }
    }

    /// A request that names the cutscene it shows, so the run report can say which cue
    /// asked for it and which file it named.
    pub fn with_cutscene(mut self, cutscene: crate::cutscene::CutsceneCue) -> Self {
        self.cutscene = Some(cutscene);
        self
    }

    /// A request with nothing to present: the placeholder a moved-out request leaves behind.
    fn empty() -> Self {
        Self::new(std::sync::mpsc::channel().1, 25.0, 0)
    }
}

/// The tolerance a presentation run is held to, in seconds.
///
/// One frame period of slack plus a fixed 50 ms for the draw and the present: a run that keeps
/// up with the cadence stays far inside it, and a run that cannot keep up is refused by name
/// rather than reported as a warning.
pub fn drift_tolerance_seconds(fps: f64) -> f64 {
    let period = if fps.is_finite() && fps > 0.0 {
        1.0 / fps
    } else {
        0.04
    };
    period + 0.05
}

/// Is this the main thread? `winit` panics when an event loop is created off it, so the
/// windowed run asks first and refuses by name instead.
pub fn on_main_thread() -> bool {
    std::thread::current().name() == Some("main")
}

/// Present the frames offscreen, with no window: the headless path, and the one a test can run.
pub fn run_video_bounded(request: VideoRunRequest) -> R<VideoRunReport> {
    let _gpu = crate::capture::gpu_lock();
    run_video_bounded_locked(request)
}

/// The headless run, with the GPU lock already held.
fn run_video_bounded_locked(request: VideoRunRequest) -> R<VideoRunReport> {
    let Some(context) = GpuContext::create()? else {
        return Ok(VideoRunReport {
            frames_presented: 0,
            expected_frames: request.expected_frames,
            frames_to_window: 0,
            presented: false,
            closed_early: false,
            fallback_reason: None,
            skip_reason: Some(
                "no wgpu adapter is available on this machine; the video presentation was skipped, \
                 not faked"
                    .to_string(),
            ),
            adapter: None,
            wall_seconds: 0.0,
            stream_position_seconds: 0.0,
            drift_seconds: 0.0,
            drift_frames: 0.0,
            started_at_seconds: 0.0,
            capture: None,
            captured_frame_index: None,
            cutscene: request.cutscene.clone(),
        });
    };
    let adapter = context.description();
    let mut presenter = VideoPresenter::new(&context, wgpu::TextureFormat::Rgba8UnormSrgb)?;
    let mut target: Option<wgpu::TextureView> = None;
    let mut started: Option<Instant> = None;
    let mut count = 0u64;
    let mut capture: Option<VideoCaptureResult> = None;
    let mut captured_frame_index = None;
    loop {
        if let Some(limit) = request.limit {
            if count >= limit {
                break;
            }
        }
        let frame = match request.frames.recv() {
            Ok(frame) => frame,
            // The producer is done: the stream ended.
            Err(_) => break,
        };
        if started.is_none() {
            started = Some(Instant::now());
            if let Some(gate) = &request.start_gate {
                let _ = gate.send(());
            }
        }
        let since = started.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        let wait = (frame.index as f64 / request.fps) - since;
        if wait > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(wait));
        }
        // The offscreen target follows the picture, so the draw is 1:1.
        if target.is_none() {
            target = Some(
                context
                    .device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("sf-render video target"),
                        size: wgpu::Extent3d {
                            width: frame.picture.width,
                            height: frame.picture.height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rgba8UnormSrgb,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    })
                    .create_view(&wgpu::TextureViewDescriptor::default()),
            );
        }
        let view = target
            .as_ref()
            .ok_or_else(|| err(ErrorKind::Internal, "the video target was not created"))?;
        presenter.present(&frame.picture, view)?;
        count = count.saturating_add(1);
        if let Some(request_capture) = &request.capture {
            if request_capture.frame_index == frame.index && capture.is_none() {
                let drawn = presenter.capture(&frame.picture)?;
                let metadata = VideoCaptureMetadata {
                    schema: VIDEO_CAPTURE_SCHEMA.to_string(),
                    frame_index: frame.index,
                    source_hash: format!("{:016x}", frame.picture.hash()),
                    captured_mean_luma: captured_mean_luma(&drawn),
                    decoded_mean_luma: frame.picture.mean_luma(),
                    resolution: [drawn.width, drawn.height],
                    backend: "wgpu".to_string(),
                    adapter: adapter.clone(),
                    image: request_capture
                        .image_path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| request_capture.image_path.display().to_string()),
                    build: request_capture.build.clone(),
                    presented_at_seconds: started.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0),
                };
                capture = Some(write_video_capture(
                    &drawn,
                    &metadata,
                    &request_capture.image_path,
                    &request_capture.metadata_path,
                )?);
                captured_frame_index = Some(frame.index);
            }
        }
    }
    let wall = started.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
    let position = if count > 0 {
        (count as f64 - 1.0) / request.fps
    } else {
        0.0
    };
    Ok(VideoRunReport {
        frames_presented: count,
        expected_frames: request.expected_frames,
        frames_to_window: 0,
        presented: false,
        closed_early: false,
        fallback_reason: None,
        skip_reason: None,
        adapter: Some(adapter),
        wall_seconds: wall,
        stream_position_seconds: position,
        drift_seconds: wall - position,
        drift_frames: (wall - position) * request.fps,
        started_at_seconds: started
            .map(|t| t.duration_since(request.epoch).as_secs_f64())
            .unwrap_or(0.0),
        capture,
        captured_frame_index,
        cutscene: request.cutscene.clone(),
    })
}

/// Present the frames in a window, at the stream's cadence.
pub fn run_video_windowed(request: VideoRunRequest) -> R<VideoRunReport> {
    if !on_main_thread() {
        return Err(err(
            ErrorKind::Unsupported,
            "the windowed video presentation needs the main thread: winit's event loop panics on \
             a worker thread",
        ));
    }
    if !request.fps.is_finite() || request.fps <= 0.0 {
        return Err(err(
            ErrorKind::Schema,
            "the presentation needs a usable frame rate",
        ));
    }
    let _gpu = crate::capture::gpu_lock();
    let event_loop = match winit::event_loop::EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(e) => {
            let mut report = run_video_bounded_locked(request)?;
            report.fallback_reason = Some(format!("winit event loop: {e}"));
            return Ok(report);
        }
    };
    let mut app = VideoApp::new(request);
    let outcome = match event_loop.run_app(&mut app) {
        Ok(()) => app.outcome.clone(),
        Err(e) => VideoOutcome::FellBack(format!("winit run: {e}")),
    };
    match outcome {
        VideoOutcome::Presented(report) => Ok(*report),
        VideoOutcome::FellBack(reason) => {
            // The window could not be opened: take the frames back and present them offscreen
            // instead, so the run still shows the cutscene.
            let request = std::mem::replace(&mut app.request, VideoRunRequest::empty());
            // Drop the app (and with it the window's device) before a second device is created.
            drop(app);
            let mut report = run_video_bounded_locked(request)?;
            report.fallback_reason = Some(reason);
            Ok(report)
        }
    }
}

/// The outcome of a windowed run.
#[derive(Clone, Debug)]
enum VideoOutcome {
    Presented(Box<VideoRunReport>),
    FellBack(String),
}

/// The window, the surface and the presenter.
struct VideoState {
    window: std::sync::Arc<winit::window::Window>,
    surface: wgpu::Surface<'static>,
    context: GpuContext,
    presenter: VideoPresenter,
    config: wgpu::SurfaceConfiguration,
}

impl VideoState {
    fn draw(&mut self, picture: &YuvFrame) -> R<()> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            // A suboptimal frame is still drawn; every other state means "skip this frame".
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            _ => return Ok(()),
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.presenter.present(picture, &view)?;
        self.context.queue.present(frame);
        Ok(())
    }
}

/// The windowed run's event handler.
struct VideoApp {
    request: VideoRunRequest,
    state: Option<VideoState>,
    outcome: VideoOutcome,
    started: Option<Instant>,
    count: u64,
    capture: Option<VideoCaptureResult>,
    captured_frame_index: Option<u64>,
    frames_to_window: u64,
    adapter: Option<String>,
    closed_early: bool,
}

impl VideoApp {
    fn new(request: VideoRunRequest) -> Self {
        Self {
            request,
            state: None,
            outcome: VideoOutcome::FellBack("the window never opened".to_string()),
            started: None,
            count: 0,
            capture: None,
            captured_frame_index: None,
            frames_to_window: 0,
            adapter: None,
            closed_early: false,
        }
    }

    /// The report of a finished run.
    fn report(&self) -> VideoRunReport {
        let wall = self
            .started
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        let position = if self.count > 0 {
            (self.count as f64 - 1.0) / self.request.fps
        } else {
            0.0
        };
        VideoRunReport {
            frames_presented: self.count,
            expected_frames: self.request.expected_frames,
            frames_to_window: self.frames_to_window,
            presented: self.frames_to_window > 0,
            closed_early: self.closed_early,
            fallback_reason: None,
            skip_reason: None,
            adapter: self.adapter.clone(),
            wall_seconds: wall,
            stream_position_seconds: position,
            drift_seconds: wall - position,
            drift_frames: (wall - position) * self.request.fps,
            started_at_seconds: self
                .started
                .map(|t| t.duration_since(self.request.epoch).as_secs_f64())
                .unwrap_or(0.0),
            capture: self.capture.clone(),
            captured_frame_index: self.captured_frame_index,
            cutscene: self.request.cutscene.clone(),
        }
    }
}

impl winit::application::ApplicationHandler for VideoApp {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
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
                self.outcome = VideoOutcome::FellBack(format!("create window: {e}"));
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        _id: winit::window::WindowId,
        event: winit::event::WindowEvent,
    ) {
        match event {
            winit::event::WindowEvent::CloseRequested => {
                self.closed_early = true;
                self.outcome = VideoOutcome::Presented(Box::new(self.report()));
                event_loop.exit();
            }
            winit::event::WindowEvent::Resized(size) => {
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
            winit::event::WindowEvent::RedrawRequested => {
                self.present_next(event_loop);
            }
            _ => {}
        }
    }
}

impl VideoApp {
    /// Take the next frame, wait for its slot, and draw it.
    fn present_next(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        let Some(mut state) = self.state.take() else {
            // The window never opened: the run is over.
            self.outcome = VideoOutcome::FellBack("the window never opened".to_string());
            event_loop.exit();
            return;
        };
        if let Some(limit) = self.request.limit {
            if self.count >= limit {
                self.state = Some(state);
                self.outcome = VideoOutcome::Presented(Box::new(self.report()));
                event_loop.exit();
                return;
            }
        }
        let frame = match self.request.frames.recv() {
            Ok(frame) => frame,
            Err(_) => {
                // The stream ended: the run is over.
                self.state = Some(state);
                self.outcome = VideoOutcome::Presented(Box::new(self.report()));
                event_loop.exit();
                return;
            }
        };
        if self.started.is_none() {
            self.started = Some(Instant::now());
            if let Some(gate) = &self.request.start_gate {
                let _ = gate.send(());
            }
        }
        let since = self
            .started
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        let wait = (frame.index as f64 / self.request.fps) - since;
        if wait > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(wait));
        }
        if let Err(e) = state.draw(&frame.picture) {
            eprintln!("sf-render video draw: {e}");
        }
        self.count = self.count.saturating_add(1);
        self.frames_to_window = self.frames_to_window.saturating_add(1);
        if let Some(request_capture) = &self.request.capture {
            if request_capture.frame_index == frame.index && self.capture.is_none() {
                match state.presenter.capture(&frame.picture) {
                    Ok(drawn) => {
                        let metadata = VideoCaptureMetadata {
                            schema: VIDEO_CAPTURE_SCHEMA.to_string(),
                            frame_index: frame.index,
                            source_hash: format!("{:016x}", frame.picture.hash()),
                            captured_mean_luma: captured_mean_luma(&drawn),
                            decoded_mean_luma: frame.picture.mean_luma(),
                            resolution: [drawn.width, drawn.height],
                            backend: "wgpu".to_string(),
                            adapter: self.adapter.clone().unwrap_or_default(),
                            image: request_capture
                                .image_path
                                .file_name()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_else(|| {
                                    request_capture.image_path.display().to_string()
                                }),
                            build: request_capture.build.clone(),
                            presented_at_seconds: self
                                .started
                                .map(|t| t.elapsed().as_secs_f64())
                                .unwrap_or(0.0),
                        };
                        self.capture = write_video_capture(
                            &drawn,
                            &metadata,
                            &request_capture.image_path,
                            &request_capture.metadata_path,
                        )
                        .ok();
                        self.captured_frame_index = Some(frame.index);
                    }
                    Err(e) => eprintln!("sf-render video capture: {e}"),
                }
            }
        }
        state.window.request_redraw();
        self.state = Some(state);
    }
}

/// Open the window and build the presenter for it.
fn build_state(
    event_loop: &winit::event_loop::ActiveEventLoop,
    request: &VideoRunRequest,
) -> R<VideoState> {
    let attributes = winit::window::Window::default_attributes()
        .with_title(request.window.title.clone())
        .with_inner_size(winit::dpi::LogicalSize::new(
            request.window.width as f64,
            request.window.height as f64,
        ));
    let window = std::sync::Arc::new(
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
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: capabilities
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto),
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&context.device, &config);
    let presenter = VideoPresenter::new(&context, format)?;
    Ok(VideoState {
        window,
        surface,
        context,
        presenter,
        config,
    })
}

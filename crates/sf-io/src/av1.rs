// SPDX-License-Identifier: GPL-3.0-or-later
//! AV1 (video-r50): the engine-side cutscene stream form and its in-process decode.
//!
//! `video.extract` now writes the video half of the engine pair as an **AV1** elementary stream
//! in the *low-overhead bitstream format* (each OBU is length-prefixed; ffmpeg's `-f obu`), and
//! this module decodes it with **rav1d**, the pure-Rust port of dav1d (the sanctioned AV1 decoder:
//! "an AV1 decoder in-process (dav1d via a Rust binding, or `rav1d`)"). No demuxer is needed - the
//! decoder takes the OBU stream whole, exactly as `sf_io::h264`'s Annex-B form takes NAL units for
//! `openh264`.
//!
//! # Why this form, and why rav1d
//!
//! * The **low-overhead OBU format** is what `dav1d` (and its Rust port) consumes: a run of
//!   length-prefixed OBUs, the first being a temporal delimiter or a sequence header. Annex B
//!   (start-code) framing would need stripping here; the OBU form needs none.
//! * **rav1d** is built with the `asm` feature off (pure Rust, no nasm) and `bitdepth_8` only:
//!   the cutscenes are 8-bit 4:2:0, so nothing wider is ever decoded, and the crate needs no C
//!   toolchain beyond what `openh264` already used.
//!
//! # The hash, and the shared report
//!
//! Each decoded frame is hashed over its **visible** Y, U and V planes (stride padding excluded)
//! with the project's FNV-1a, the same definition `sf_io::h264` uses - so the AV1 and the H.264
//! readers share [`FrameInfo`], [`VideoReport`], [`verify`] and [`problems`] (re-exported here),
//! and "deterministic" stays measurable: two decodes of the same stream produce the same
//! sequence. (A movie that fades in from black and out to black can start and end on the same
//! picture, so "first differs from last" is not a general still test; the count of distinct
//! pictures is.)
//!
//! # The frame count
//!
//! [`count_frames`] counts the temporal-delimiter OBUs of the stream - libaom writes one at the
//! head of every coded frame - which is the cheap write-time check `video.extract` runs before
//! the full decode of [`decode_stream`] (the authoritative count). A stream with a forbidden bit
//! set, a bad OBU type, or more than [`MAX_FRAMES`] pictures is refused **by name**.

pub use crate::h264::{problems, verify, ExpectedVideo, FrameInfo, VideoReport};

use rav1d::include::dav1d::data::Dav1dData;
use rav1d::include::dav1d::dav1d::{Dav1dContext, Dav1dSettings};
use rav1d::include::dav1d::headers::{
    DAV1D_PIXEL_LAYOUT_I400, DAV1D_PIXEL_LAYOUT_I420, DAV1D_PIXEL_LAYOUT_I422,
    DAV1D_PIXEL_LAYOUT_I444,
};
use rav1d::include::dav1d::picture::Dav1dPicture;
use rav1d::src::lib::{
    dav1d_close, dav1d_data_create, dav1d_default_settings, dav1d_get_picture, dav1d_open,
    dav1d_picture_unref, dav1d_send_data,
};
use sf_core::error::{Error, ErrorKind, R};
use sf_core::fnv1a64;
use std::ffi::c_void;
use std::ptr::NonNull;

/// The most pictures one stream may hold. The longest cutscene is 9,901 frames, so this is two
/// orders of magnitude of slack and still a hard bound on a crafted file.
pub const MAX_FRAMES: usize = 1_000_000;

/// The largest stream file this reader will decode (2 GiB). The largest produced video is a few
/// tens of megabytes; the bound stops a crafted path from exhausting memory (`AGENTS.md`, rule "No panics on input").
pub const MAX_STREAM_BYTES: usize = 2 * 1024 * 1024 * 1024;

/// The largest picture side this reader accepts (16,384 px), and the largest visible plane set a
/// frame may produce (16 KiB x 16 KiB x 1.5), before any plane is copied.
const MAX_SIDE: usize = 16_384;
const MAX_FRAME_BYTES: usize = 1 << 30;

/// `errno` `EAGAIN` (11 on Windows and Linux, the two targets): `dav1d_get_picture` returns
/// `-EAGAIN` when no further picture is ready - "drain done", not an error.
const RAV1D_EAGAIN: i32 = 11;

/// True when `bytes` begins with an AV1 OBU rather than an H.264 Annex-B start code.
///
/// The check is the OBU header's own invariants: the forbidden bit (bit 7) must be clear, the
/// reserved bit (bit 0) must be clear, and the type (bits 6..3) must be one of the coded OBU
/// types. A temporal delimiter (`0x12`) or a sequence header (`0x0A`) opens the stream.
pub fn is_av1(bytes: &[u8]) -> bool {
    let Some(&head) = bytes.first() else {
        return false;
    };
    if head & 0x81 != 0 {
        return false;
    }
    matches!((head >> 3) & 0x0f, 1..=8)
}

/// True when `bytes` begins with an H.264 Annex-B start code (`00 00 01` or `00 00 00 01`).
///
/// The pair with [`is_av1`] decides which decoder a caller uses, so the two must never overlap:
/// an OBU never starts with `00 00 01`, and an Annex-B stream never starts with an OBU header.
pub fn is_h264(bytes: &[u8]) -> bool {
    bytes.get(..3) == Some(&[0u8, 0, 1][..]) || bytes.get(..4) == Some(&[0u8, 0, 0, 1][..])
}

/// Count the temporal-delimiter OBUs of a low-overhead OBU stream.
///
/// libaom writes one temporal delimiter (OBU type 2) at the head of every coded frame, so the
/// count is the frame count - the cheap check `video.extract` runs before the decode. Every OBU
/// is length-prefixed (`-f obu`), so the walk is a bounded `leb128` skip, never an allocation.
pub fn count_frames(bytes: &[u8]) -> R<usize> {
    let mut at = 0usize;
    let mut frames = 0usize;
    while at < bytes.len() {
        let header = *bytes
            .get(at)
            .ok_or_else(|| malformed("an OBU header is truncated"))?;
        if header & 0x81 != 0 {
            return Err(malformed("an OBU has its forbidden or reserved bit set"));
        }
        let obu_type = (header >> 3) & 0x0f;
        if !(1..=8).contains(&obu_type) {
            return Err(malformed("an OBU has a reserved type"));
        }
        let has_size = header & 0x02 != 0;
        if !has_size {
            // `-f obu` always writes a size field; a stream without one is not our form.
            return Err(malformed("an OBU has no size field"));
        }
        let (size, used) = leb128(bytes, at.saturating_add(1))?;
        let payload = at
            .saturating_add(1)
            .saturating_add(used)
            .saturating_add(size);
        if payload > bytes.len() {
            return Err(malformed("an OBU runs past the end of the stream"));
        }
        if obu_type == 2 {
            frames = frames.saturating_add(1);
            if frames > MAX_FRAMES {
                return Err(Error::new(ErrorKind::Limit)
                    .context(format!("the stream has more than {MAX_FRAMES} frames")));
            }
        }
        at = payload;
    }
    if frames == 0 {
        return Err(malformed("the stream has no temporal delimiter (no frame)"));
    }
    Ok(frames)
}

/// Read a `leb128` value and how many bytes it took, from `at`.
fn leb128(bytes: &[u8], at: usize) -> R<(usize, usize)> {
    let mut value = 0usize;
    let mut shift = 0u32;
    let mut used = 0usize;
    while used < 5 {
        let byte = *bytes
            .get(at.saturating_add(used))
            .ok_or_else(|| malformed("an OBU size field is truncated"))?;
        let chunk = usize::from(byte & 0x7f);
        if shift >= usize::BITS {
            return Err(malformed("an OBU size field overflows"));
        }
        value |= chunk
            .checked_shl(shift)
            .ok_or_else(|| malformed("an OBU size field overflows"))?;
        used = used.saturating_add(1);
        if byte & 0x80 == 0 {
            return Ok((value, used));
        }
        shift = shift.saturating_add(7);
    }
    Err(malformed("an OBU size field is longer than five bytes"))
}

/// One decoded picture's visible planes, copied out of the decoder's strided buffers.
///
/// `y` holds `width * height` bytes row by row, `u` and `v` hold `chroma_width * chroma_height`
/// each ([`Planes::chroma_width`]); a monochrome picture leaves the chroma planes empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planes {
    /// The picture's position in the stream, counted from zero.
    pub index: u64,
    /// Picture width in pixels.
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// Luma, `width * height` bytes, no stride padding.
    pub y: Vec<u8>,
    /// Cb, `chroma_width * chroma_height` bytes (empty for monochrome).
    pub u: Vec<u8>,
    /// Cr, `chroma_width * chroma_height` bytes (empty for monochrome).
    pub v: Vec<u8>,
}

impl Planes {
    /// The chroma plane's width (half the picture, rounded up).
    pub fn chroma_width(&self) -> u32 {
        self.width.div_ceil(2)
    }

    /// The chroma plane's height (half the picture, rounded up).
    pub fn chroma_height(&self) -> u32 {
        self.height.div_ceil(2)
    }

    /// FNV-1a over the visible Y, U and V planes, in that order - the same definition
    /// [`FrameInfo::hash`] uses.
    pub fn hash(&self) -> u64 {
        let mut plane = Vec::with_capacity(self.y.len() + self.u.len() + self.v.len());
        plane.extend_from_slice(&self.y);
        plane.extend_from_slice(&self.u);
        plane.extend_from_slice(&self.v);
        fnv1a64(&plane)
    }
}

/// Decode a low-overhead OBU stream, handing each picture's **planes** to `on_frame`.
///
/// This is the pixel reader a presenter uses (`sf-render`'s cutscene path); the planes are
/// copied out of the decoder's strided buffers once and then owned by the callback. Frames come
/// out in presentation order (the decoder reorders show-existing frames itself).
pub fn decode_pictures<F>(bytes: &[u8], mut on_frame: F) -> R<VideoReport>
where
    F: FnMut(Planes) -> R<()>,
{
    if bytes.len() > MAX_STREAM_BYTES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "the stream is {} bytes; the reader is bounded at {MAX_STREAM_BYTES}",
            bytes.len()
        )));
    }
    let mut decoder = Decoder::open()?;
    decoder.send(bytes)?;
    let mut state = State::new();
    // Drain the pictures the whole-buffer send produced, before the flush (dav1d refuses a
    // second send while its input queue still holds data).
    drain_all(&mut decoder, &mut state, &mut on_frame)?;
    // An empty send is the end-of-stream signal: after it the decoder releases what it holds.
    decoder.send(&[])?;
    drain_all(&mut decoder, &mut state, &mut on_frame)?;
    Ok(state.finish())
}

/// Decode a low-overhead OBU stream, handing each frame's **hash** to `on_frame`.
///
/// The callback is where a player paces the frames; a decode census passes a closure that ignores
/// them. This is [`decode_pictures`] without the pixels leaving the reader.
pub fn decode_stream<F>(bytes: &[u8], mut on_frame: F) -> R<VideoReport>
where
    F: FnMut(&FrameInfo) -> R<()>,
{
    decode_pictures(bytes, |planes| {
        let info = FrameInfo {
            index: planes.index,
            width: planes.width,
            height: planes.height,
            hash: planes.hash(),
        };
        on_frame(&info)
    })
}

/// Drain every picture the decoder has ready, emitting each to `on_frame`.
fn drain_all<F>(decoder: &mut Decoder, state: &mut State, on_frame: &mut F) -> R<()>
where
    F: FnMut(Planes) -> R<()>,
{
    while let Some(mut picture) = decoder.next_picture()? {
        let planes = frame_planes(state.frames, &picture)?;
        unref_picture(&mut picture);
        state.emit(planes, on_frame)?;
    }
    Ok(())
}

/// Release a picture's buffers back to the decoder's pool (exactly once per picture).
fn unref_picture(picture: &mut Dav1dPicture) {
    // SAFETY: `picture` was filled by `dav1d_get_picture` and is unref'd exactly once.
    unsafe { dav1d_picture_unref(NonNull::new(picture)) };
}

/// The accumulator inside [`decode_stream`], mirroring `sf_io::h264`'s.
struct State {
    frames: u64,
    width: u32,
    height: u32,
    first: Option<u64>,
    last: Option<u64>,
    hashes: Vec<u8>,
}

impl State {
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

    fn emit<F>(&mut self, planes: Planes, on_frame: &mut F) -> R<()>
    where
        F: FnMut(Planes) -> R<()>,
    {
        if self.frames == 0 {
            self.width = planes.width;
            self.height = planes.height;
        } else if planes.width != self.width || planes.height != self.height {
            return Err(Error::new(ErrorKind::Schema)
                .context("the stream changes picture size mid-stream")
                .context(format!(
                    "frame {} is {}x{}, frame 0 was {}x{}",
                    planes.index, planes.width, planes.height, self.width, self.height
                )));
        }
        if self.frames >= MAX_FRAMES as u64 {
            return Err(Error::new(ErrorKind::Limit)
                .context(format!("the stream has more than {MAX_FRAMES} frames")));
        }
        self.frames = self.frames.saturating_add(1);
        let hash = planes.hash();
        if self.first.is_none() {
            self.first = Some(hash);
        }
        self.last = Some(hash);
        self.hashes.extend_from_slice(&hash.to_le_bytes());
        on_frame(planes)
    }

    fn finish(self) -> VideoReport {
        VideoReport {
            frames: self.frames,
            access_units: usize::try_from(self.frames).unwrap_or(usize::MAX),
            width: self.width,
            height: self.height,
            first_hash: self.first,
            last_hash: self.last,
            hash_chain: fnv1a64(&self.hashes),
        }
    }
}

/// Copy one decoded frame's visible planes out of the decoder's strided buffers.
fn frame_planes(index: u64, pic: &Dav1dPicture) -> R<Planes> {
    if pic.p.w <= 0 || pic.p.h <= 0 {
        return Err(Error::new(ErrorKind::Parse).context("a decoded AV1 frame has no dimensions"));
    }
    let width = pic.p.w as usize;
    let height = pic.p.h as usize;
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "a decoded frame is {width}x{height}, over the {MAX_SIDE}-pixel side bound"
        )));
    }
    let (ss_hor, ss_ver, monochrome) = match pic.p.layout {
        DAV1D_PIXEL_LAYOUT_I400 => (0u32, 0u32, true),
        DAV1D_PIXEL_LAYOUT_I420 => (1, 1, false),
        DAV1D_PIXEL_LAYOUT_I422 => (1, 0, false),
        DAV1D_PIXEL_LAYOUT_I444 => (0, 0, false),
        other => {
            return Err(Error::new(ErrorKind::Unsupported).context(format!(
                "an AV1 frame uses pixel layout {other}, which the cutscenes do not"
            )));
        }
    };
    let chroma_w = width.div_ceil(1usize << ss_hor);
    let chroma_h = height.div_ceil(1usize << ss_ver);

    let y = read_plane(plane(pic, 0), stride(pic, 0), height, width)?;
    let (u, v) = if monochrome {
        (Vec::new(), Vec::new())
    } else {
        (
            read_plane(plane(pic, 1), stride(pic, 1), chroma_h, chroma_w)?,
            read_plane(plane(pic, 2), stride(pic, 1), chroma_h, chroma_w)?,
        )
    };
    if y.len()
        .checked_add(u.len())
        .and_then(|n| n.checked_add(v.len()))
        .is_none_or(|n| n > MAX_FRAME_BYTES)
    {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "a {width}x{height} frame exceeds the {MAX_FRAME_BYTES}-byte bound"
        )));
    }
    Ok(Planes {
        index,
        width: u32::try_from(width).map_err(|_| {
            Error::new(ErrorKind::Limit).context("a decoded frame is wider than 32 bits")
        })?,
        height: u32::try_from(height).map_err(|_| {
            Error::new(ErrorKind::Limit).context("a decoded frame is taller than 32 bits")
        })?,
        y,
        u,
        v,
    })
}

/// The `idx`-th plane pointer of a picture, when present.
fn plane(pic: &Dav1dPicture, idx: usize) -> Option<NonNull<c_void>> {
    pic.data.get(idx).copied().flatten()
}

/// The `idx`-th stride of a picture, in bytes (0 when absent).
fn stride(pic: &Dav1dPicture, idx: usize) -> isize {
    pic.stride.get(idx).copied().unwrap_or(0)
}

/// Copy the first `width` bytes of `rows` rows from a strided plane into a packed buffer.
fn read_plane(
    ptr: Option<NonNull<c_void>>,
    stride: isize,
    rows: usize,
    width: usize,
) -> R<Vec<u8>> {
    if width == 0 {
        return Ok(Vec::new());
    }
    let ptr = ptr
        .ok_or_else(|| Error::new(ErrorKind::Parse).context("a decoded plane pointer is absent"))?;
    if stride < 0 || (stride as usize) < width {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "a plane stride {stride} is shorter than its width {width}"
        )));
    }
    let base = ptr.as_ptr().cast::<u8>();
    let mut out = Vec::with_capacity(rows.saturating_mul(width));
    for row in 0..rows {
        let start = row
            .checked_mul(stride as usize)
            .ok_or_else(|| Error::new(ErrorKind::Limit).context("a plane row offset overflows"))?;
        // SAFETY: `base` points to a plane valid for the picture's lifetime, at least
        // `stride * rows` bytes long (dav1d's contract), so `start..start+width` with
        // `stride >= width` stays inside it for every `row < rows`.
        let slice = unsafe { std::slice::from_raw_parts(base.add(start), width) };
        out.extend_from_slice(slice);
    }
    Ok(out)
}

fn malformed(what: &str) -> Error {
    Error::new(ErrorKind::Parse)
        .context("the stream is not a readable AV1 OBU stream")
        .context(what.to_string())
}

/// A rav1d decoder, owned and closed exactly once.
struct Decoder {
    ctx: Option<Dav1dContext>,
}

impl Decoder {
    fn open() -> R<Self> {
        // SAFETY: `dav1d_default_settings` fully writes `settings` before it is read.
        let mut settings = std::mem::MaybeUninit::<Dav1dSettings>::uninit();
        let settings_ptr = NonNull::new(settings.as_mut_ptr()).ok_or_else(|| {
            Error::new(ErrorKind::Internal).context("rav1d settings pointer is null")
        })?;
        unsafe { dav1d_default_settings(settings_ptr) };
        let mut settings = unsafe { settings.assume_init() };
        // Single-threaded: the decode is fully synchronous (no worker threads to flush), which
        // keeps the whole-stream driver deterministic. SD cutscenes decode fast enough on one
        // core without the frame-threading flush machinery.
        settings.n_threads = 1;
        let mut ctx: Option<Dav1dContext> = None;
        // SAFETY: `settings` is a fully-initialised default, `ctx` is writable.
        let res = unsafe { dav1d_open(NonNull::new(&mut ctx), NonNull::new(&mut settings)) };
        if res.0 != 0 {
            return Err(Error::new(ErrorKind::Unsupported)
                .context(format!("rav1d could not open a decoder (result {})", res.0)));
        }
        let ctx = ctx.ok_or_else(|| {
            Error::new(ErrorKind::Unsupported).context("rav1d opened no decoder context")
        })?;
        Ok(Self { ctx: Some(ctx) })
    }

    /// Feed `bytes` to the decoder. An empty slice is the end-of-stream flush.
    fn send(&mut self, bytes: &[u8]) -> R<()> {
        let ctx = self
            .ctx
            .ok_or_else(|| Error::new(ErrorKind::Internal).context("rav1d is already closed"))?;
        let mut data = Dav1dData::default();
        if !bytes.is_empty() {
            // SAFETY: `dav1d_data_create` allocates a `len`-byte buffer and stores its owner in
            // `data`; the returned pointer is that buffer.
            let ptr = unsafe { dav1d_data_create(NonNull::new(&mut data), bytes.len()) };
            if ptr.is_null() {
                return Err(
                    Error::new(ErrorKind::Limit).context("rav1d could not allocate a data buffer")
                );
            }
            // SAFETY: `ptr` is a valid, writable `bytes.len()`-byte buffer.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len()) };
        }
        // SAFETY: `data` is a valid `Dav1dData` (owned buffer, or the empty flush), `ctx` is open.
        let res = unsafe { dav1d_send_data(Some(ctx), NonNull::new(&mut data)) };
        if res.0 == -RAV1D_EAGAIN {
            // A full input queue is not an error in this whole-stream driver; the next send
            // is only ever the flush, which happens after every picture is drained.
            return Err(
                Error::new(ErrorKind::Internal).context("rav1d accepted no data before the flush")
            );
        }
        if res.0 < 0 {
            return Err(Error::new(ErrorKind::Parse)
                .context("an AV1 stream was rejected by rav1d")
                .context(format!("result {}", res.0)));
        }
        Ok(())
    }

    /// One decoded picture, or `None` when the decoder has nothing more (end of stream).
    fn next_picture(&mut self) -> R<Option<Dav1dPicture>> {
        let ctx = self
            .ctx
            .ok_or_else(|| Error::new(ErrorKind::Internal).context("rav1d is already closed"))?;
        let mut picture = Dav1dPicture::default();
        // SAFETY: `picture` is writable, `ctx` is open.
        let res = unsafe { dav1d_get_picture(Some(ctx), NonNull::new(&mut picture)) };
        if res.0 == -RAV1D_EAGAIN {
            return Ok(None);
        }
        if res.0 < 0 {
            return Err(Error::new(ErrorKind::Parse)
                .context("an AV1 frame failed to decode in rav1d")
                .context(format!("result {}", res.0)));
        }
        Ok(Some(picture))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        if let Some(ctx) = self.ctx.take() {
            let mut holder = Some(ctx);
            // SAFETY: `holder` is the same context `dav1d_open` produced, closed exactly once.
            unsafe { dav1d_close(NonNull::new(&mut holder)) };
        }
    }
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

    #[test]
    fn an_h264_and_an_av1_stream_are_told_apart() {
        assert!(is_h264(&[0, 0, 0, 1, 0x67]));
        assert!(is_h264(&[0, 0, 1, 0x41]));
        assert!(!is_h264(&[0x12, 0x00]));
        assert!(is_av1(&[0x12, 0x00])); // temporal delimiter, size 0
        assert!(is_av1(&[0x0a])); // sequence header (size field follows)
        assert!(!is_av1(&[0x80])); // forbidden bit
        assert!(!is_av1(&[]));
        assert!(!is_av1(&[0, 0, 0, 1, 0x67])); // an Annex-B start code is not an OBU
    }

    #[test]
    fn a_stream_without_a_size_field_is_refused_by_name() {
        // 0x0a = sequence header with has_size_field clear.
        let err = count_frames(&[0x08]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Parse);
        assert!(err.to_string().contains("no size field"), "{err}");
    }

    #[test]
    fn a_temporal_delimiter_is_counted_once_per_frame() {
        // Two frames: temporal delimiter (type 2, size 0) then a frame header each.
        let bytes = [
            0x12, 0x00, // TD, size 0
            0x32, 0x01, 0x00, // frame header (type 6, size 1, payload 0x00)
            0x12, 0x00, // TD
            0x32, 0x01, 0x00, // frame header
        ];
        assert_eq!(count_frames(&bytes).unwrap(), 2);
    }

    #[test]
    fn a_truncated_obu_is_refused() {
        assert!(count_frames(&[0x12]).is_err());
        assert!(count_frames(&[0x12, 0x00, 0x0a, 0x05, 0x01]).is_err());
    }

    #[test]
    fn an_empty_stream_is_not_av1() {
        assert!(!is_av1(&[]));
        assert!(count_frames(&[]).is_err());
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Annex-B H.264: the engine-side cutscene stream form, its access units, and its decode.
//!
//! `docs/DECISIONS.md` **D22** rules that the engine plays the cutscenes **in-tree**, with
//! `openh264` for the video and the existing `symphonia` for the audio. The dependency budget is
//! bounded to those two, so the stream form is chosen to need **no demuxer**:
//!
//! * **Annex-B H.264** - a bare elementary stream of NAL units separated by `00 00 01` start
//!   codes. `openh264` takes NAL units directly, so nothing here parses an MP4 box tree,
//!   sample table or edit list.
//! * **ADTS AAC** - the audio half, read in `sf-audio` by `symphonia`'s ADTS reader. ADTS
//!   frames are self-delimiting, so the audio needs no demuxer either.
//!
//! `video.extract` (the front) has ffmpeg write that pair from the same `.bik` the MP4
//! artefact comes from; the MP4 stays the file for external players (D21a), and this pair is
//! what the engine reads. The choice is stated here because it is the load-bearing one: an
//! in-house MP4 demuxer would be more untrusted parsing for no gain, and any third demuxer
//! crate is outside the sanctioned budget.
//!
//! # The access-unit splitter, and why it is ours
//!
//! `openh264`'s decoder takes **one access unit** per call (`Decoder::decode`), so the stream
//! must be cut into them first. The cut is not a byte count: an access unit is a run of NAL
//! units ending at the next picture. This module cuts at the first of:
//!
//! * an **access unit delimiter** (NAL type 9), when the encoder wrote one;
//! * a **slice** (type 1 or 5) whose `first_mb_in_slice` is `0`, once the current unit already
//!   holds a slice - the definition of a new primary coded picture in H.264 §7.4.1.2.4.
//!
//! ffmpeg's x264 output writes no delimiter by default (measured: 0 type-9 NALs in the
//! `intro3` stream), which is why the slice rule is the one that matters. Everything is
//! bounds-checked and bounded: a crafted stream cannot drive an unbounded loop or allocation
//! (`AGENTS.md`, rule "No panics on input"), and a stream without a start code, with a set forbidden bit, or
//! with more than [`MAX_ACCESS_UNITS`] pictures is refused **by name**.
//!
//! # The hash
//!
//! Each decoded frame is hashed over its **visible** Y, U and V planes (stride padding
//! excluded), with the project's FNV-1a ([`sf_core::fnv1a64`]). The hash is what makes
//! "deterministic" measurable: two decodes of the same stream must produce the same sequence,
//! and the first and last frame must differ (a stream that is a still picture is not the
//! cutscene). The hash covers the picture, not the timestamps; timing comes from the
//! container's `frames / fps` (25 fps for all seven).

use openh264::decoder::{Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource;
use openh264::OpenH264API;
use sf_core::error::{Error, ErrorKind, R};
use sf_core::fnv1a64;
use std::ops::Range;

/// The most access units one stream may hold. The longest cutscene is 9,901 frames, so this is
/// two orders of magnitude of slack and still a hard bound on a crafted file.
pub const MAX_ACCESS_UNITS: usize = 1_000_000;

/// The largest visible plane set a frame may produce, in bytes (16 KiB x 16 KiB x 1.5).
const MAX_FRAME_BYTES: usize = 1 << 30;

/// The largest picture side this reader accepts. The corpus is 720x576 / 640x480; a crafted SPS
/// claiming more is refused before any plane is copied.
const MAX_SIDE: usize = 16_384;

/// One decoded picture, identified by its index and its visible-pixel hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameInfo {
    /// Zero-based presentation index, in decode output order.
    pub index: u64,
    /// Picture width in pixels.
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// FNV-1a of the visible Y, U and V planes, in that order.
    pub hash: u64,
}

/// What a whole stream decoded to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoReport {
    /// Pictures the decoder produced.
    pub frames: u64,
    /// Access units the splitter found (one picture per access unit on an encoder's output).
    pub access_units: usize,
    /// Picture width in pixels (`0` when no frame decoded).
    pub width: u32,
    /// Picture height in pixels (`0` when no frame decoded).
    pub height: u32,
    /// Hash of the first frame.
    pub first_hash: Option<u64>,
    /// Hash of the last frame.
    pub last_hash: Option<u64>,
    /// FNV-1a over every frame hash in order: the determinism chain.
    pub hash_chain: u64,
}

impl VideoReport {
    /// True when the first and last frames differ, i.e. the stream is not a still picture.
    pub fn first_differs_from_last(&self) -> bool {
        match (self.first_hash, self.last_hash) {
            (Some(first), Some(last)) => first != last,
            _ => false,
        }
    }
}

/// The container's side of the comparison: what the `.bik` index states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpectedVideo {
    /// Frames in the container's index.
    pub frames: u64,
    /// Picture width the container states.
    pub width: u32,
    /// Picture height the container states.
    pub height: u32,
}

/// Split an Annex-B stream into its access units, as byte ranges of the input.
///
/// The ranges begin at the `00 00 01` start code of the unit's first NAL and run to the start
/// code of the next unit (or to the end of the input), so concatenating them reconstructs the
/// stream apart from leading zeros before the first code.
pub fn split_access_units(bytes: &[u8]) -> R<Vec<Range<usize>>> {
    let units = split_inner(bytes)?;
    if units.is_empty() {
        return Err(Error::new(ErrorKind::Parse)
            .context("the stream has no access unit")
            .context("an H.264 stream needs an SPS and at least one slice"));
    }
    Ok(units)
}

/// The number of access units without decoding anything: the cheap frame-count check.
pub fn count_access_units(bytes: &[u8]) -> R<usize> {
    Ok(split_access_units(bytes)?.len())
}

/// One NAL unit: where its start code begins, where its header byte is, and where it ends.
struct Nal {
    start_code: usize,
    header_at: usize,
    kind: u8,
}

/// The start-code positions of a stream, in order.
fn start_codes(bytes: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at.saturating_add(3) <= bytes.len() {
        let window = bytes.get(at..at.saturating_add(3));
        if window == Some(&[0u8, 0, 1][..]) {
            out.push(at);
            at = at.saturating_add(3);
        } else {
            at = at.saturating_add(1);
        }
    }
    out
}

/// Every NAL unit, with the forbidden bit checked.
fn nal_units(bytes: &[u8]) -> R<Vec<Nal>> {
    let codes = start_codes(bytes);
    if codes.is_empty() {
        return Err(Error::new(ErrorKind::Parse)
            .context("the stream is not Annex-B H.264: no 00 00 01 start code")
            .context("expected an Annex-B H.264 stream (an older install's converted pair)"));
    }
    if codes.len() > MAX_ACCESS_UNITS.saturating_mul(64) {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "the stream has more than {} NAL units",
            codes.len()
        )));
    }
    let mut out = Vec::with_capacity(codes.len());
    for (index, &start_code) in codes.iter().enumerate() {
        let header_at = start_code.saturating_add(3);
        let header = *bytes.get(header_at).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context("a start code ends the stream with no NAL header")
        })?;
        if header & 0x80 != 0 {
            return Err(Error::new(ErrorKind::Parse)
                .context(format!("NAL unit {index} has the forbidden_zero_bit set"))
                .context("the stream is corrupted, not merely truncated"));
        }
        let _ = index;
        out.push(Nal {
            start_code,
            header_at,
            kind: header & 0x1f,
        });
    }
    Ok(out)
}

/// Is the `first_mb_in_slice` of the slice starting at `at` the value 0?
///
/// `first_mb_in_slice` is the first unsigned Exp-Golomb value of the slice header (H.264
/// §7.3.2.1). Zero leading zero bits is the code for the value `0`, so the first bit being `1`
/// is the whole test; any leading `0` means a longer code and a non-zero value. A truncated
/// header answers `false`; the decoder refuses the corrupt picture.
fn first_mb_is_zero(bytes: &[u8], at: usize) -> bool {
    // `at` is a byte offset; `bit_at` takes a bit offset.
    bit_at(bytes, at.saturating_mul(8)) == Some(1)
}

/// Bit `pos` of `bytes`, most significant bit first.
fn bit_at(bytes: &[u8], pos: usize) -> Option<u8> {
    let byte = *bytes.get(pos / 8)?;
    let shift = 7u32.saturating_sub(u32::try_from(pos % 8).unwrap_or(0));
    Some((byte >> shift) & 1)
}

fn split_inner(bytes: &[u8]) -> R<Vec<Range<usize>>> {
    let nals = nal_units(bytes)?;
    let mut units: Vec<Range<usize>> = Vec::new();
    let mut unit_start: Option<usize> = None;
    let mut has_slice = false;
    for nal in &nals {
        let is_delimiter = nal.kind == 9;
        let is_slice = nal.kind == 1 || nal.kind == 5;
        let starts_picture =
            is_slice && has_slice && first_mb_is_zero(bytes, nal.header_at.saturating_add(1));
        if is_delimiter || starts_picture {
            if let Some(start) = unit_start {
                units.push(start..nal.start_code);
                if units.len() > MAX_ACCESS_UNITS {
                    return Err(Error::new(ErrorKind::Limit).context(format!(
                        "the stream has more than {MAX_ACCESS_UNITS} access units"
                    )));
                }
            }
            unit_start = Some(nal.start_code);
            has_slice = false;
        } else if unit_start.is_none() {
            unit_start = Some(nal.start_code);
        }
        if is_slice {
            has_slice = true;
        }
    }
    if let Some(start) = unit_start {
        units.push(start..bytes.len());
    }
    Ok(units)
}

/// Decode an Annex-B stream, handing each frame to `on_frame` as it is produced.
///
/// The callback is where a player paces the frames; a decode census passes a closure that
/// ignores them. Frames come out in presentation order (openh264 reorders B-frames itself).
pub fn decode_stream<F>(bytes: &[u8], mut on_frame: F) -> R<VideoReport>
where
    F: FnMut(&FrameInfo) -> R<()>,
{
    let units = split_access_units(bytes)?;
    // No automatic flushing: openh264's own docs warn that flushing after every decode is the
    // source of spurious errors when a stream is fed one access unit at a time, and the frames
    // still buffered for B-frame reordering are drained once, after the last unit.
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    let mut decoder =
        Decoder::with_api_config(OpenH264API::from_source(), config).map_err(|e| {
            Error::new(ErrorKind::Unsupported)
                .context("openh264 could not create a decoder")
                .context(e.to_string())
        })?;
    let mut state = State::new();
    for (index, unit) in units.iter().enumerate() {
        let packet = bytes.get(unit.clone()).ok_or_else(|| {
            Error::new(ErrorKind::Internal)
                .context(format!("access unit {index} lies outside the stream"))
        })?;
        match decoder.decode(packet) {
            Ok(Some(frame)) => state.emit(&frame, &mut on_frame)?,
            Ok(None) => {}
            Err(e) => return Err(decode_error(index, &e)),
        }
    }
    let remaining = decoder
        .flush_remaining()
        .map_err(|e| decode_error(units.len(), &e))?;
    for frame in &remaining {
        state.emit(frame, &mut on_frame)?;
    }
    Ok(state.finish(units.len()))
}

/// Turn an `openh264` error into ours, naming the access unit that produced it.
fn decode_error(unit: usize, error: &openh264::Error) -> Error {
    Error::new(ErrorKind::Parse)
        .context(format!("H.264: decode failed at access unit {unit}"))
        .context(error.to_string())
}

/// The accumulator inside [`decode_stream`].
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

    fn emit<F>(&mut self, yuv: &openh264::decoder::DecodedYUV<'_>, on_frame: &mut F) -> R<()>
    where
        F: FnMut(&FrameInfo) -> R<()>,
    {
        let info = frame_info(self.frames, yuv)?;
        if self.frames == 0 {
            self.width = info.width;
            self.height = info.height;
        } else if info.width != self.width || info.height != self.height {
            return Err(Error::new(ErrorKind::Schema)
                .context("the stream changes picture size mid-stream")
                .context(format!(
                    "frame {} is {}x{}, frame 0 was {}x{}",
                    info.index, info.width, info.height, self.width, self.height
                )));
        }
        self.frames = self.frames.saturating_add(1);
        if self.first.is_none() {
            self.first = Some(info.hash);
        }
        self.last = Some(info.hash);
        self.hashes.extend_from_slice(&info.hash.to_le_bytes());
        on_frame(&info)
    }

    fn finish(self, access_units: usize) -> VideoReport {
        VideoReport {
            frames: self.frames,
            access_units,
            width: self.width,
            height: self.height,
            first_hash: self.first,
            last_hash: self.last,
            hash_chain: fnv1a64(&self.hashes),
        }
    }
}

/// Hash one decoded frame's visible planes, and read its size.
fn frame_info(index: u64, yuv: &openh264::decoder::DecodedYUV<'_>) -> R<FrameInfo> {
    let (width, height) = yuv.dimensions();
    let (uv_width, uv_height) = yuv.dimensions_uv();
    let (y_stride, u_stride, v_stride) = yuv.strides();
    if width == 0 || height == 0 || uv_width == 0 || uv_height == 0 {
        return Err(Error::new(ErrorKind::Parse).context("a decoded frame has no dimensions"));
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "a decoded frame is {width}x{height}, over the {MAX_SIDE}-pixel side bound"
        )));
    }
    let wanted = width
        .checked_mul(height)
        .and_then(|luma| {
            uv_width
                .checked_mul(uv_height)
                .and_then(|chroma| luma.checked_add(chroma.saturating_mul(2)))
        })
        .filter(|&n| n <= MAX_FRAME_BYTES)
        .ok_or_else(|| {
            Error::new(ErrorKind::Limit).context(format!(
                "a {width}x{height} frame exceeds the {MAX_FRAME_BYTES}-byte bound"
            ))
        })?;
    let mut plane: Vec<u8> = Vec::with_capacity(wanted);
    copy_plane(&mut plane, yuv.y(), height, y_stride, width)?;
    copy_plane(&mut plane, yuv.u(), uv_height, u_stride, uv_width)?;
    copy_plane(&mut plane, yuv.v(), uv_height, v_stride, uv_width)?;
    Ok(FrameInfo {
        index,
        width: u32::try_from(width).map_err(|_| {
            Error::new(ErrorKind::Limit).context("a decoded frame is wider than 32 bits")
        })?,
        height: u32::try_from(height).map_err(|_| {
            Error::new(ErrorKind::Limit).context("a decoded frame is taller than 32 bits")
        })?,
        hash: fnv1a64(&plane),
    })
}

/// Copy the first `width` bytes of `rows` rows from a strided plane into a packed buffer.
fn copy_plane(out: &mut Vec<u8>, plane: &[u8], rows: usize, stride: usize, width: usize) -> R<()> {
    if stride < width {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "a plane stride {stride} is shorter than its width {width}"
        )));
    }
    for row in 0..rows {
        let start = row
            .checked_mul(stride)
            .ok_or_else(|| Error::new(ErrorKind::Limit).context("a plane row offset overflows"))?;
        let end = start
            .checked_add(width)
            .ok_or_else(|| Error::new(ErrorKind::Limit).context("a plane row end overflows"))?;
        let slice = plane.get(start..end).ok_or_else(|| {
            Error::new(ErrorKind::Parse)
                .context("a decoded plane is shorter than its own stride and height")
        })?;
        out.extend_from_slice(slice);
    }
    Ok(())
}

/// Every disagreement between the decoded stream and the container, named.
pub fn problems(report: &VideoReport, expected: &ExpectedVideo) -> Vec<String> {
    let mut out = Vec::new();
    if report.frames != expected.frames {
        out.push(format!(
            "frames: container states {} frames, the stream decoded {}",
            expected.frames, report.frames
        ));
    }
    if report.width != expected.width || report.height != expected.height {
        out.push(format!(
            "picture: container states {}x{}, the stream decoded {}x{}",
            expected.width, expected.height, report.width, report.height
        ));
    }
    out
}

/// Refuse, by the name of the field, when a decoded stream disagrees with the container.
pub fn verify(report: &VideoReport, expected: &ExpectedVideo) -> R<()> {
    let named = problems(report, expected);
    if named.is_empty() {
        return Ok(());
    }
    Err(Error::new(ErrorKind::Schema)
        .context("the decoded video stream does not agree with the Bink container")
        .context(named.join("; ")))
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
    use openh264::encoder::Encoder;
    use openh264::formats::YUVBuffer;

    /// A synthetic Annex-B stream: `frames` pictures, the first dark and the rest bright, so the
    /// first and last frame must hash differently. Encoded by the sanctioned decoder's own
    /// sibling encoder, so no game-derived bitstream is committed.
    fn synthetic(frames: usize) -> Vec<u8> {
        let (width, height) = (64usize, 48usize);
        let mut encoder = Encoder::new().unwrap();
        let mut out = Vec::new();
        for index in 0..frames {
            let luma = if index == 0 { 16u8 } else { 235u8 };
            let mut yuv = vec![128u8; 3 * width * height / 2];
            for slot in yuv.iter_mut().take(width * height) {
                *slot = luma;
            }
            let buffer = YUVBuffer::from_vec(yuv, width, height);
            let bitstream = encoder.encode(&buffer).unwrap();
            out.extend_from_slice(&bitstream.to_vec());
        }
        out
    }

    #[test]
    fn a_start_code_is_found_and_a_stream_without_one_is_refused_by_name() {
        let bytes = synthetic(2);
        assert!(bytes.starts_with(&[0, 0, 0, 1]) || bytes.starts_with(&[0, 0, 1]));
        let err = split_access_units(b"not a video stream").unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Parse);
        assert!(err.to_string().contains("start code"), "{err}");
    }

    #[test]
    fn each_encoded_picture_is_one_access_unit() {
        for frames in [1usize, 2, 5] {
            let bytes = synthetic(frames);
            assert_eq!(count_access_units(&bytes).unwrap(), frames);
        }
    }

    #[test]
    fn a_second_decode_of_the_same_stream_is_hash_identical() {
        let bytes = synthetic(3);
        let first = decode_stream(&bytes, |_| Ok(())).unwrap();
        let second = decode_stream(&bytes, |_| Ok(())).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.frames, 3);
        assert_eq!((first.width, first.height), (64, 48));
    }

    #[test]
    fn the_first_and_last_frames_differ_so_the_stream_is_not_a_still() {
        let bytes = synthetic(3);
        let report = decode_stream(&bytes, |_| Ok(())).unwrap();
        assert!(report.first_differs_from_last());
        assert_ne!(report.first_hash, report.last_hash);
    }

    #[test]
    fn a_truncated_stream_decodes_fewer_frames_and_is_refused_by_the_frame_count() {
        let bytes = synthetic(5);
        let units = split_access_units(&bytes).unwrap();
        let keep = units.last().unwrap().start;
        let truncated = bytes.get(..keep).unwrap();
        let report = decode_stream(truncated, |_| Ok(())).unwrap();
        assert_eq!(report.frames, 4);

        let expected = ExpectedVideo {
            frames: 5,
            width: 64,
            height: 48,
        };
        let err = verify(&report, &expected).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Schema);
        assert!(
            err.to_string().contains("frames: container states 5"),
            "{err}"
        );
    }

    #[test]
    fn a_corrupted_first_access_unit_is_refused_not_silently_skipped() {
        let bytes = synthetic(3);
        let mut corrupt = bytes.clone();
        // Break the last byte of the SPS's start code: no NAL can begin there any more.
        corrupt[2] = 0x02;
        let err = decode_stream(&corrupt, |_| Ok(())).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Parse);
    }

    #[test]
    fn the_callback_sees_every_frame_in_order() {
        let bytes = synthetic(4);
        let mut seen = Vec::new();
        let report = decode_stream(&bytes, |frame| {
            seen.push(frame.index);
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, vec![0, 1, 2, 3]);
        assert_eq!(report.frames, 4);
        assert_eq!(report.access_units, 4);
    }

    #[test]
    fn a_wrong_picture_size_is_named_in_the_verification() {
        let bytes = synthetic(2);
        let report = decode_stream(&bytes, |_| Ok(())).unwrap();
        let err = verify(
            &report,
            &ExpectedVideo {
                frames: 2,
                width: 720,
                height: 576,
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("picture:"), "{err}");
    }
}

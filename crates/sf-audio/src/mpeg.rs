// SPDX-License-Identifier: GPL-3.0-or-later
//! MPEG audio framing — the ID3v2 skip and the first-frame sync, `docs/FORMATS.md` §11.
//!
//! **The corpus MP3 payloads are not raw frames.** Of the 15,853 audio entries the main-game
//! PAK archives carry (`[RW]`, re-measured in `tests/census_pak.rs`), 13,348 begin with an ID3v2
//! tag and 13,347 of those have the tag at **offset 1024**, so those payloads carry a 1 KiB
//! prefix the MPEG stream does not own. The remaining 1,318 are raw or short-prefixed. A reader
//! that assumes offset 0 therefore mis-frames most of the corpus — that is the finding this
//! module exists to keep from coming back.
//!
//! What this module does, and does not, claim:
//!
//! * it locates an ID3v2 tag **header** (`ID3`, version 2/3/4, a 28-bit syncsafe size) inside a
//!   bounded prefix window, and computes where the tag ends;
//! * it then scans for the first **valid MPEG audio frame header**. A header alone is not
//!   proof: the frame length derived from it must land on another valid header, and a candidate
//!   is confirmed by the frames that follow it. False sync bytes inside an ID3 payload are
//!   rejected by that cross-check.
//! * it does **not** decode, and it does not implement MPEG audio. `symphonia` does
//!   ([`crate::decode`]).

/// An ID3v2 tag header found inside the prefix window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Id3Tag {
    /// Byte offset of the `ID3` marker.
    pub offset: usize,
    /// Version major byte (2, 3 or 4).
    pub version_major: u8,
    /// Flags byte, as stored.
    pub flags: u8,
    /// The syncsafe size field — the tag body length in bytes.
    pub body_size: u32,
    /// First byte past the whole tag: `offset + 10 + body_size`.
    pub end: usize,
}

/// How far into a payload we look for a leading ID3v2 tag. The corpus tags sit at 0 or 1024; the
/// window is generous but **bounded**, so a damaged file cannot make the scan unbounded.
pub const ID3_SEARCH_WINDOW: usize = 64 * 1024;

/// The four syncsafe bytes of an ID3v2 header, decoded (7 bits each, high bit clear).
pub fn syncsafe(bytes: &[u8]) -> Option<u32> {
    let four = bytes.get(0..4)?;
    let mut value: u32 = 0;
    for &b in four {
        if b & 0x80 != 0 {
            // Any set high bit means the size field is not syncsafe — the tag is unusable.
            return None;
        }
        value = (value << 7) | u32::from(b);
    }
    Some(value)
}

/// Read the ID3v2 header at `at`, if a well-formed one sits there.
pub fn id3_tag_at(bytes: &[u8], at: usize) -> Option<Id3Tag> {
    if bytes.get(at..at.saturating_add(3))? != b"ID3" {
        return None;
    }
    let version_major = *bytes.get(at.saturating_add(3))?;
    let version_minor = *bytes.get(at.saturating_add(4))?;
    let flags = *bytes.get(at.saturating_add(5))?;
    if !(2..=4).contains(&version_major) || version_minor == 0xFF {
        return None;
    }
    let body_size = syncsafe(bytes.get(at.saturating_add(6)..at.saturating_add(10))?)?;
    Some(Id3Tag {
        offset: at,
        version_major,
        flags,
        body_size,
        end: at
            .saturating_add(10)
            .saturating_add(usize::try_from(body_size).unwrap_or(usize::MAX)),
    })
}

/// The first ID3v2 tag header inside [`ID3_SEARCH_WINDOW`] bytes of the start, if any.
///
/// A tag at 0 is returned immediately. Otherwise the window is walked; the first `ID3` that
/// parses as a tag header wins. The scan stops at the window, so a byte run inside an MPEG frame
/// cannot drag the search across a whole file. Whether a tag found this way *really* precedes the
/// audio is settled by [`framing`], which requires the tag to end at or before the first frame.
pub fn find_id3(bytes: &[u8]) -> Option<Id3Tag> {
    let limit = bytes.len().min(ID3_SEARCH_WINDOW);
    let window = bytes.get(0..limit)?;
    let mut at = 0usize;
    while let Some(&b) = window.get(at) {
        if b == b'I' {
            if let Some(tag) = id3_tag_at(bytes, at) {
                return Some(tag);
            }
        }
        at = at.saturating_add(1);
    }
    None
}

/// The MPEG audio version family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    /// 2.5 (the unofficial extension).
    V2_5,
    /// 2.
    V2,
    /// 1.
    V1,
}

/// The MPEG audio layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// Layer I.
    Layer1,
    /// Layer II.
    Layer2,
    /// Layer III.
    Layer3,
}

/// A decoded MPEG audio frame header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameParams {
    pub version: Version,
    pub layer: Layer,
    /// True when the protection bit is clear, i.e. a CRC word follows the header.
    pub crc_protected: bool,
    /// Bitrate in kbit/s (the units the MPEG tables use).
    pub bitrate_kbps: u32,
    pub sample_rate: u32,
    /// Whether the header's padding bit is set.
    pub padding: bool,
    /// 0 = stereo, 1 = joint stereo, 2 = dual channel, 3 = mono.
    pub channel_mode: u8,
    /// Samples contained in one frame.
    pub samples_per_frame: u32,
}

/// Bitrate table index 0 and 15 are "free" and "bad"; every table lists them as 0 here and the
/// caller rejects them.
const BITRATE_V1_L1: [u32; 16] = [
    0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448, 0,
];
const BITRATE_V1_L23: [u32; 16] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
];
const BITRATE_V2_L1: [u32; 16] = [
    0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256, 0,
];
const BITRATE_V2_L23: [u32; 16] = [
    0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
];

/// Decode a candidate frame header at `at`, or `None` when it is not one.
///
/// The sync, version, layer, bitrate index and sampling-rate index must all be legal and
/// non-reserved; the derived sample rate must be a real MPEG rate. That is the cheap half of the
/// check — [`frame_length`] and [`framing`] supply the half that makes it trustworthy.
pub fn frame_parameters(bytes: &[u8], at: usize) -> Option<FrameParams> {
    let b0 = *bytes.get(at)?;
    let b1 = *bytes.get(at.saturating_add(1))?;
    if b0 != 0xFF || (b1 & 0xE0) != 0xE0 {
        return None; // 11-bit frame sync
    }
    let version_bits = (b1 >> 3) & 0x03;
    let layer_bits = (b1 >> 1) & 0x03;
    if version_bits == 0b01 || layer_bits == 0b00 {
        return None; // reserved version / reserved layer
    }
    let b2 = *bytes.get(at.saturating_add(2))?;
    let bitrate_index = usize::from((b2 >> 4) & 0x0F);
    let sample_index = (b2 >> 2) & 0x03;
    let padding = (b2 >> 1) & 0x01;
    if bitrate_index == 0 || bitrate_index == 0x0F || sample_index == 0b11 {
        return None; // free / bad bitrate, reserved rate index
    }
    let b3 = *bytes.get(at.saturating_add(3))?;

    let version = match version_bits {
        0b00 => Version::V2_5,
        0b10 => Version::V2,
        _ => Version::V1,
    };
    let layer = match layer_bits {
        0b01 => Layer::Layer3,
        0b10 => Layer::Layer2,
        _ => Layer::Layer1,
    };

    let bitrate_kbps = match (version, layer) {
        (Version::V1, Layer::Layer1) => BITRATE_V1_L1.get(bitrate_index).copied(),
        (Version::V1, Layer::Layer2) | (Version::V1, Layer::Layer3) => {
            BITRATE_V1_L23.get(bitrate_index).copied()
        }
        (Version::V2, Layer::Layer1) | (Version::V2_5, Layer::Layer1) => {
            BITRATE_V2_L1.get(bitrate_index).copied()
        }
        (Version::V2, Layer::Layer2)
        | (Version::V2, Layer::Layer3)
        | (Version::V2_5, Layer::Layer2)
        | (Version::V2_5, Layer::Layer3) => BITRATE_V2_L23.get(bitrate_index).copied(),
    }?;
    if bitrate_kbps == 0 {
        return None;
    }

    let sample_rate = match (version, sample_index) {
        (Version::V1, 0b00) => 44_100,
        (Version::V1, 0b01) => 48_000,
        (Version::V1, 0b10) => 32_000,
        (Version::V2, 0b00) | (Version::V2_5, 0b00) => 22_050,
        (Version::V2, 0b01) | (Version::V2_5, 0b01) => 24_000,
        (Version::V2, 0b10) | (Version::V2_5, 0b10) => 16_000,
        _ => return None,
    };

    let samples_per_frame = match (version, layer) {
        (_, Layer::Layer1) => 384,
        (Version::V1, Layer::Layer2) | (Version::V1, Layer::Layer3) => 1152,
        (_, Layer::Layer2) => 1152,
        _ => 576, // Layer III in MPEG 2 / 2.5
    };

    Some(FrameParams {
        version,
        layer,
        crc_protected: b1 & 0x01 == 0,
        bitrate_kbps,
        sample_rate,
        padding: padding == 1,
        channel_mode: (b3 >> 6) & 0x03,
        samples_per_frame,
    })
}

/// Byte length of one frame, from its parameters. `None` when the arithmetic cannot yield one.
///
/// `floor(samples_per_frame / 8 · bitrate / sample_rate) + padding` — the coefficient is 48 for
/// Layer I (384 samples), 144 for Layer II and MPEG 1 Layer III (1152), 72 for MPEG 2/2.5
/// Layer III (576).
pub fn frame_length(params: &FrameParams) -> Option<usize> {
    if params.bitrate_kbps == 0 || params.sample_rate == 0 {
        return None;
    }
    let coefficient = match (params.layer, params.version) {
        (Layer::Layer1, _) => 48u64,
        (Layer::Layer2, _) => 144,
        (Layer::Layer3, Version::V1) => 144,
        _ => 72,
    };
    let numerator = coefficient
        .saturating_mul(1000)
        .saturating_mul(u64::from(params.bitrate_kbps));
    let len = numerator / u64::from(params.sample_rate) + u64::from(params.padding);
    usize::try_from(len).ok()
}

/// How many consecutive frames must confirm a candidate before we believe it. Two rejects the
/// `0xFF 0xFA` sequences that occur inside ID3 text frames; a damaged tail can only ever remove
/// a confirmation, never invent one.
const CONFIRM_FRAMES: usize = 2;

/// Whether `at` begins a run of at least [`CONFIRM_FRAMES`] frames that chain by length.
fn confirmed_run(bytes: &[u8], at: usize) -> bool {
    let mut pos = at;
    for _ in 0..CONFIRM_FRAMES {
        let Some(params) = frame_parameters(bytes, pos) else {
            return false;
        };
        let Some(len) = frame_length(&params) else {
            return false;
        };
        if len == 0 {
            return false;
        }
        pos = pos.saturating_add(len);
    }
    true
}

/// The first offset at or after `from` that begins a confirmed run of MPEG frames.
fn scan_sync(bytes: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    while let Some(b) = bytes.get(at) {
        if *b == 0xFF {
            if let Some(len) = frame_parameters(bytes, at).and_then(|p| frame_length(&p)) {
                if len > 0 && confirmed_run(bytes, at) {
                    return Some(at);
                }
            }
        }
        at = at.saturating_add(1);
    }
    None
}

/// The framing of an MP3 payload, in one pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Framing {
    /// Offset of the ID3v2 tag that precedes the audio, or `None` when there is none.
    pub tag_offset: Option<usize>,
    /// Offset of the first confirmed MPEG frame, or `None` when the payload does not frame.
    pub frame_offset: Option<usize>,
}

/// Where the MPEG audio starts, skipping an ID3v2 tag that really is in front of it.
///
/// The order matters. A tag at offset 0 is authoritative: the scan starts at its end (or just
/// past its 10-byte header when the size field runs off the buffer — one corrupt size must not
/// hide the frames behind it). A tag found further in has to earn its place, so the scan runs
/// from 0 first and only a tag that **ends at or before** the first confirmed frame is accepted.
/// That is what separates a 1 KiB-prefixed payload from a raw MP3 that happens to contain the
/// letters `ID3` in its frame data.
pub fn framing(bytes: &[u8]) -> Framing {
    if let Some(tag) = id3_tag_at(bytes, 0) {
        let start = if tag.end <= bytes.len() {
            tag.end
        } else {
            tag.offset.saturating_add(10)
        };
        return Framing {
            tag_offset: Some(tag.offset),
            frame_offset: scan_sync(bytes, start).or_else(|| scan_sync(bytes, 0)),
        };
    }
    let frame = scan_sync(bytes, 0);
    let tag = find_id3(bytes).filter(|t| frame.is_some_and(|f| t.end <= f));
    Framing {
        tag_offset: tag.map(|t| t.offset),
        frame_offset: frame,
    }
}

/// The offset of the first MPEG audio frame, skipping any leading ID3v2 tag. `None` when the
/// payload contains no confirmed frame run.
pub fn frame_offset(bytes: &[u8]) -> Option<usize> {
    framing(bytes).frame_offset
}

/// The parameters of the first frame, when the payload frames.
pub fn first_frame(bytes: &[u8]) -> Option<FrameParams> {
    let at = frame_offset(bytes)?;
    frame_parameters(bytes, at)
}

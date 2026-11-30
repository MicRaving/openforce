// SPDX-License-Identifier: GPL-3.0-or-later
//! Wave AE — the Bink 1 container (`.bik`): header, frame index, and the summary a
//! transcoder needs.
//!
//! **The codec is out of scope.** `docs/DECISIONS.md` D7 sanctions a conversion path
//! ("transcode the 7 Bink cutscenes"), not a Bink decoder, so this module reads only what
//! the *container* states: where each frame starts and ends, what the picture size and
//! frame rate are, whether an audio track is present, and how long the clip runs. Nothing
//! here interprets a frame's payload — that is the codec's business (`docs/FORMATS.md` §11).
//!
//! # Layout (little-endian; measured on all seven shipped files)
//!
//! ```text
//! +0x00 u32 "BIKi"            container tag; the last byte is the Bink version letter
//! +0x04 u32 declared size - 8 (value + 8 == the real file length, 7/7)
//! +0x08 u32 frame count
//! +0x0C u32 largest frame     (== the longest frame extent, 7/7 — an exact cross-check)
//! +0x10 u32 frame count again (== +0x08, 7/7)
//! +0x14 u32 width
//! +0x18 u32 height
//! +0x1C u32 frame-rate numerator
//! +0x20 u32 frame-rate denominator  (rate = numerator / denominator; 25/1 in 7/7)
//! +0x24 u32 video flags       (0 in 7/7; their effect on the header is NOT established)
//! +0x28 u32 audio track count (0 or 1 in 7/7; 1 only in the six files that carry sound)
//! +0x2C      audio track record, 12 bytes per track:
//!              +0 u32 word 0        (0x21C00 / 0x23A00 in the six; role unknown)
//!              +4 u32 flags + rate  (low 16 bits 44100 or 48000; high 16 bits 0x7000)
//!              +8 u32 word 2        (0 in the six; role unknown)
//! +0x2C+12·tracks  u32[frames]     frame offsets, ABSOLUTE in the file
//!                  u32             index terminator == the file length (7/7)
//!                  (one byte, unestablished, then the frame data)
//! frame i occupies [index[i], index[i + 1]); the last frame ends at end of file.
//! ```
//!
//! Audio has **no section offset**: there is no trailing audio block to point at. The last
//! frame's extent is only 116–120 bytes in all seven files — small enough that a trailing
//! audio section of any use cannot follow it — and the terminator equals the file length, so
//! the last frame ends exactly at end of file. The per-frame ranges are therefore all a
//! transcoder needs.
//!
//! # What a frame's payload looks like — observed, not modelled
//!
//! A frame's leading `u32` is **not** its length: it is smaller than the frame in 5,973/5,974
//! `credits.bik` frames and in every frame of the six audio files, and in `credits.bik` frame 0
//! it is `0x5C000000` (1,543,503,872) against a 295-byte frame. In most frames of the six
//! files that carry audio, the bytes after that word begin `1E 00`; in `credits.bik` (no audio
//! track) **no** frame does. Bytes between the leading word and the frame end run from 60
//! (`credits.bik`) to 51,352 (`intro.bik`). Nothing here is modelled: the sub-frame split is
//! codec-owned, and this module refuses to invent it.
//!
//! # What this module refuses, by name
//!
//! * any tag other than `BIKi` — a different Bink version's header is not this header;
//! * an audio track count above 1 — the 12-byte record is only observed for 0 and 1;
//! * non-zero video flags — the flags are 0 in every shipped file, so their layout effect
//!   is unknown, not assumed;
//! * an index that is not strictly increasing, a terminator that is not the file length, a
//!   frame longer than the `0x0C` largest-frame field, or an index that runs into frame 0.
//!
//! [`Layout`] is public so a test can misread the same bytes with a wrong width or offset
//! and show that these checks then fail (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).

use sf_core::error::{Error, ErrorKind, R};

/// The container tag of Bink 1: `BIK` plus the version letter `i`.
pub const BIK1_MAGIC: [u8; 4] = *b"BIKi";

/// Header length before any audio track record.
pub const BINK1_HEADER_LEN: usize = 0x2C;

/// Length of one audio track record in the header.
pub const AUDIO_TRACK_LEN: usize = 12;

const OFF_MAGIC: usize = 0x00;
const OFF_SIZE: usize = 0x04;
const OFF_FRAME_COUNT: usize = 0x08;
const OFF_LARGEST_FRAME: usize = 0x0C;
const OFF_FRAME_COUNT_AGAIN: usize = 0x10;
const OFF_WIDTH: usize = 0x14;
const OFF_HEIGHT: usize = 0x18;
const OFF_FPS_NUMERATOR: usize = 0x1C;
const OFF_FPS_DENOMINATOR: usize = 0x20;
const OFF_FLAGS: usize = 0x24;
const OFF_AUDIO_TRACKS: usize = 0x28;

/// The `0x04` field stores the file length minus these eight bytes.
const SIZE_BIAS: u64 = 8;

/// Highest audio-track count the 12-byte record is established for (observed 0 and 1).
const MAX_TRACKS_ESTABLISHED: u32 = 1;

/// Plausibility bounds for a picture side. Both shipped sizes (720x576, 640x480) pass; a
/// misread offset that lands on the frame rate (25) does not.
const MIN_SIDE: u32 = 16;
const MAX_SIDE: u32 = 8_192;

const MAX_FPS_NUMERATOR: u32 = 240;
const MAX_FPS_DENOMINATOR: u32 = 1_000;
const MAX_FRAMES_PER_SECOND: f64 = 120.0;

// --- non-panicking primitive readers --------------------------------------------------------

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    let mut arr = [0u8; 4];
    for (dst, src) in arr.iter_mut().zip(four.iter()) {
        *dst = *src;
    }
    Some(u32::from_le_bytes(arr))
}

/// A hex rendering of `n` bytes at `at`, for the "show the bytes" half of a refusal.
fn hex_at(bytes: &[u8], at: usize, n: usize) -> String {
    let end = at.saturating_add(n).min(bytes.len());
    let slice = bytes.get(at..end).unwrap_or(&[]);
    let mut out = String::with_capacity(slice.len() * 3);
    for (i, byte) in slice.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{byte:02X}"));
    }
    out
}

/// The four tag bytes as text: printable ASCII kept, everything else as `.`.
fn tag_text(tag: &[u8]) -> String {
    let mut out = String::with_capacity(tag.len());
    for &b in tag {
        out.push(if (0x20..0x7F).contains(&b) {
            b as char
        } else {
            '.'
        });
    }
    out
}

// --- the field layout -----------------------------------------------------------------------

/// Which field layout to read.
///
/// Only [`Layout::bink1`] is established, and [`Bik::parse`] always uses it. The fields are
/// public for one reason: the null test in `tests/bik.rs` reads the *same* bytes with a wrong
/// entry width, size bias, count offset or width offset and asserts that a check fails.
/// Production callers must not build anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Bytes per audio track record.
    pub audio_track_len: usize,
    /// Bytes per frame-index entry.
    pub index_entry_len: usize,
    /// What the `0x04` size field is biased by (the real length is the value plus this).
    pub size_bias: u64,
    /// Where the frame count lives.
    pub count_offset: usize,
    /// Where the width lives.
    pub width_offset: usize,
}

impl Layout {
    /// The one established layout (Bink 1, `u32` index entries, `size - 8`, count at `0x08`).
    pub const fn bink1() -> Self {
        Self {
            audio_track_len: AUDIO_TRACK_LEN,
            index_entry_len: 4,
            size_bias: SIZE_BIAS,
            count_offset: OFF_FRAME_COUNT,
            width_offset: OFF_WIDTH,
        }
    }

    fn header_len(&self, audio_tracks: u32) -> Option<usize> {
        let records = usize::try_from(audio_tracks)
            .ok()?
            .checked_mul(self.audio_track_len)?;
        BINK1_HEADER_LEN.checked_add(records)
    }
}

// --- verification report --------------------------------------------------------------------

/// One flag per check the container must pass, computed from the raw bytes without refusing.
///
/// [`Bik::parse`] runs these and turns a failure into an error naming the check; the flags
/// exist so a census can print *which* check a bad file failed, and so the null test can show
/// that a misread layout flips exactly one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verification {
    /// Tag is `BIKi`.
    pub magic: bool,
    /// The `0x04` field, plus its bias, equals the real file length.
    pub declared_size: bool,
    /// The two frame-count fields agree and the count is not zero.
    pub frame_count_pair: bool,
    /// The header, the index and its terminator fit inside the file.
    pub index_fits: bool,
    /// Frame offsets strictly increase and frame 0 starts after the index.
    pub offsets_monotone: bool,
    /// The index terminator equals the file length (the last frame ends at end of file).
    pub terminator_is_eof: bool,
    /// No frame is longer than the `0x0C` largest-frame field.
    pub largest_frame: bool,
    /// Picture sides are even and inside [`MIN_SIDE`]..=[`MAX_SIDE`].
    pub dimensions: bool,
    /// Frame rate is a sane numerator/denominator pair.
    pub frame_rate: bool,
}

impl Verification {
    /// Every check passed.
    pub fn all(&self) -> bool {
        self.failed().is_empty()
    }

    /// The names of the checks that failed, in a stable order.
    pub fn failed(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.magic {
            out.push("magic is not 'BIKi'");
        }
        if !self.declared_size {
            out.push("0x04 size field does not match the file length");
        }
        if !self.frame_count_pair {
            out.push("the two frame-count fields disagree");
        }
        if !self.index_fits {
            out.push("the frame index does not fit in the file");
        }
        if !self.offsets_monotone {
            out.push("frame offsets are not strictly increasing");
        }
        if !self.terminator_is_eof {
            out.push("the frame-index terminator is not the file length");
        }
        if !self.largest_frame {
            out.push("a frame is longer than the 0x0C largest-frame field");
        }
        if !self.dimensions {
            out.push("picture dimensions are not plausible");
        }
        if !self.frame_rate {
            out.push("the frame rate is not plausible");
        }
        out
    }
}

/// Most bytes [`Bik::summarize_file`] reads (a 20-minute movie at 30 fps indexes in 0.2 MiB).
const MAX_SUMMARY_HEAD: usize = 8 << 20;

/// Run every check over `bytes` without refusing. Cheap, read-only, never panics.
pub fn verify(bytes: &[u8], layout: Layout) -> Verification {
    verify_sized(bytes, bytes.len() as u64, layout)
}

/// [`verify`] over the head of a file whose whole length is `total` bytes: the size and
/// end-of-file checks use `total`, every other check reads inside `bytes`.
fn verify_sized(bytes: &[u8], total: u64, layout: Layout) -> Verification {
    let len = total;
    let magic = bytes.get(OFF_MAGIC..OFF_MAGIC.saturating_add(4)) == Some(&BIK1_MAGIC[..]);

    let declared = le32(bytes, OFF_SIZE).map(u64::from);
    let declared_size = matches!(
        declared.and_then(|v| v.checked_add(layout.size_bias)),
        Some(size) if size == len
    );

    let count = match le32(bytes, layout.count_offset) {
        Some(c) if c > 0 => c,
        _ => {
            return Verification {
                magic,
                declared_size,
                frame_count_pair: false,
                index_fits: false,
                offsets_monotone: false,
                terminator_is_eof: false,
                largest_frame: false,
                dimensions: dimensions_plausible(bytes, layout),
                frame_rate: frame_rate_plausible(bytes),
            }
        }
    };
    let frame_count_pair = le32(bytes, OFF_FRAME_COUNT_AGAIN) == Some(count);

    let index = index_span(bytes, layout, count);
    let index_fits = index.is_some();

    let mut offsets_monotone = false;
    let mut terminator_is_eof = false;
    let mut largest_frame = false;
    if let Some((at, entries)) = index {
        let mut previous: Option<u32> = None;
        let mut monotone = true;
        let mut longest = 0u32;
        for i in 0..=entries {
            let Some(value) = le32(
                bytes,
                at.saturating_add(i.saturating_mul(layout.index_entry_len)),
            ) else {
                monotone = false;
                break;
            };
            if let Some(prev) = previous {
                if value <= prev {
                    monotone = false;
                }
                longest = longest.max(value.saturating_sub(prev));
            } else if u64::from(value)
                < (at as u64) + ((entries as u64 + 1) * layout.index_entry_len as u64)
            {
                // frame 0 may not start before the index it was read from ends
                monotone = false;
            }
            previous = Some(value);
        }
        if let Some(last) = previous {
            terminator_is_eof = u64::from(last) == len;
        }
        // the terminator's own value is the file length, so the final frame is measured to it
        let largest_field = le32(bytes, OFF_LARGEST_FRAME).unwrap_or(0);
        largest_frame = monotone && longest != 0 && longest == largest_field;
        offsets_monotone = monotone;
    }

    Verification {
        magic,
        declared_size,
        frame_count_pair,
        index_fits,
        offsets_monotone,
        terminator_is_eof,
        largest_frame,
        dimensions: dimensions_plausible(bytes, layout),
        frame_rate: frame_rate_plausible(bytes),
    }
}

/// Where the index starts and how many frame entries it holds (without the terminator).
fn index_span(bytes: &[u8], layout: Layout, count: u32) -> Option<(usize, usize)> {
    let tracks = le32(bytes, OFF_AUDIO_TRACKS)?;
    let at = layout.header_len(tracks)?;
    let entries = usize::try_from(count).ok()?;
    let bytes_needed = entries
        .checked_add(1)?
        .checked_mul(layout.index_entry_len)?;
    let end = at.checked_add(bytes_needed)?;
    if end > bytes.len() {
        return None;
    }
    Some((at, entries))
}

fn dimensions_plausible(bytes: &[u8], layout: Layout) -> bool {
    let width = le32(bytes, layout.width_offset).unwrap_or(0);
    let height = le32(bytes, OFF_HEIGHT).unwrap_or(0);
    // Coded video sizes are always even on both axes; an odd side means we are not looking at a
    // Bink 1 picture header.
    let ok = |side: u32| (MIN_SIDE..=MAX_SIDE).contains(&side) && side.is_multiple_of(2);
    ok(width) && ok(height)
}

fn frame_rate_plausible(bytes: &[u8]) -> bool {
    let numerator = le32(bytes, OFF_FPS_NUMERATOR).unwrap_or(0);
    let denominator = le32(bytes, OFF_FPS_DENOMINATOR).unwrap_or(0);
    if numerator == 0 || denominator == 0 {
        return false;
    }
    if numerator > MAX_FPS_NUMERATOR || denominator > MAX_FPS_DENOMINATOR {
        return false;
    }
    let rate = f64::from(numerator) / f64::from(denominator);
    rate.is_finite() && (1.0..=MAX_FRAMES_PER_SECOND).contains(&rate)
}

// --- the model ------------------------------------------------------------------------------

/// One audio track record from the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioTrack {
    /// File offset of the record.
    pub at: usize,
    /// The first word of the record (role unknown; 0x21C00 / 0x23A00 in the shipped files).
    pub word0: u32,
    /// The second word. Its low 16 bits are 44100 or 48000 in the six files that carry audio,
    /// and its high 16 bits are 0x7000 in all six — carried verbatim, not interpreted.
    pub flags_and_rate: u32,
    /// The third word (0 in all six).
    pub word2: u32,
}

impl AudioTrack {
    /// The low 16 bits of [`flags_and_rate`](Self::flags_and_rate) when they read as a sample
    /// rate (8 kHz..192 kHz), i.e. 44100 or 48000 on the shipped corpus.
    ///
    /// **Status: reported.** The field's high half is constant 0x7000 and unexplained; the
    /// value is exposed for a transcoder and not used by any decision in this module.
    pub fn sample_rate_hz(&self) -> Option<u32> {
        let rate = self.flags_and_rate & 0xFFFF;
        (8_000..=192_000).contains(&rate).then_some(rate)
    }
}

/// One frame's byte range inside the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Absolute offset of the frame's first byte.
    pub offset: usize,
    /// Frame length in bytes (the next frame's offset minus this one's).
    pub len: usize,
}

impl Frame {
    /// One past the frame's last byte.
    pub fn end(&self) -> usize {
        self.offset.saturating_add(self.len)
    }
}

/// What a transcoder needs to schedule one file, without any codec knowledge.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    /// Number of frames in the index.
    pub frames: usize,
    /// Picture width in pixels.
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// Frame-rate numerator.
    pub fps_numerator: u32,
    /// Frame-rate denominator.
    pub fps_denominator: u32,
    /// Whether the header declares an audio track.
    pub audio: bool,
    /// The low 16 bits of the audio record's second word, when it reads as a sample rate.
    pub audio_sample_rate_hz: Option<u32>,
    /// `frames · denominator / numerator`, in seconds.
    pub duration_seconds: f64,
}

impl Summary {
    /// One line for a census run.
    pub fn line(&self) -> String {
        format!(
            "{} frames, {}x{}, {}/{} fps, audio {}, {:.3} s",
            self.frames,
            self.width,
            self.height,
            self.fps_numerator,
            self.fps_denominator,
            if self.audio { "yes" } else { "no" },
            self.duration_seconds
        )
    }
}

/// A parsed Bink 1 container. Borrows the input; nothing is decoded, reordered or rewritten.
#[derive(Debug)]
pub struct Bik<'a> {
    bytes: &'a [u8],
    layout: Layout,
    declared_size: u32,
    largest_frame: u32,
    width: u32,
    height: u32,
    fps_numerator: u32,
    fps_denominator: u32,
    flags: u32,
    tracks: Vec<AudioTrack>,
    index_at: usize,
    frames: Vec<Frame>,
    terminator: u32,
    preamble_len: usize,
}

impl<'a> Bik<'a> {
    /// Parse one container with the established layout.
    pub fn parse(bytes: &'a [u8]) -> R<Bik<'a>> {
        Bik::parse_with(bytes, Layout::bink1())
    }

    /// Parse with an explicit layout. Only [`Layout::bink1`] is established; see its docs.
    pub fn parse_with(bytes: &'a [u8], layout: Layout) -> R<Bik<'a>> {
        Bik::parse_sized(bytes, bytes.len() as u64, layout)
    }

    /// The header summary of the Bink file at `path`, read from its head only: the header, the
    /// audio records and the frame index (a few hundred kilobytes of a file of up to hundreds
    /// of megabytes). Every structural check of [`Bik::parse`] runs, against the file's real
    /// length, so a damaged file is refused the same way.
    pub fn summarize_file(path: &std::path::Path) -> R<Summary> {
        use std::io::Read;
        let io = |what: &str, e: std::io::Error| {
            Error::new(ErrorKind::Io)
                .context(format!("{what} {}", path.display()))
                .context(e.to_string())
        };
        let mut file = std::fs::File::open(path).map_err(|e| io("open", e))?;
        let total = file.metadata().map_err(|e| io("stat", e))?.len();
        // The index ends at header + records + (frames + 1) entries; the frame count is in the
        // fixed header, so read that first and then exactly as much as the index needs.
        let layout = Layout::bink1();
        let mut head = vec![0u8; usize::try_from(total.min(4096)).unwrap_or(4096)];
        file.read_exact(&mut head).map_err(|e| io("read", e))?;
        let want = le32(&head, OFF_FRAME_COUNT)
            .zip(le32(&head, OFF_AUDIO_TRACKS))
            .and_then(|(count, tracks)| {
                let at = layout.header_len(tracks)?;
                let index = usize::try_from(count)
                    .ok()?
                    .checked_add(1)?
                    .checked_mul(layout.index_entry_len)?;
                at.checked_add(index)
            })
            .unwrap_or(head.len())
            // A bound, not a promise: a corrupt count cannot make this read a whole big file.
            .min(MAX_SUMMARY_HEAD);
        if want > head.len() {
            let have = head.len();
            head.resize(want.min(usize::try_from(total).unwrap_or(want)), 0);
            if let Some(rest) = head.get_mut(have..) {
                file.read_exact(rest).map_err(|e| io("read", e))?;
            }
        }
        Ok(Bik::parse_sized(&head, total, layout)?.summary())
    }

    fn parse_sized(bytes: &'a [u8], total: u64, layout: Layout) -> R<Bik<'a>> {
        let len = bytes.len();
        if len < BINK1_HEADER_LEN {
            return Err(Error::new(ErrorKind::Parse)
                .context(format!(
                    "file is {len} bytes, shorter than the Bink 1 header (0x{BINK1_HEADER_LEN:X})"
                ))
                .context(format!("bytes at 0x00: {}", hex_at(bytes, 0, len.min(16)))));
        }

        let tag = bytes
            .get(OFF_MAGIC..OFF_MAGIC.saturating_add(4))
            .unwrap_or(&[]);
        if tag != BIK1_MAGIC {
            return Err(Error::new(ErrorKind::Unsupported)
                .context(format!(
                    "Bink container tag '{}' is not the Bink 1 tag 'BIKi'",
                    tag_text(tag)
                ))
                .context("a different Bink version's header is not this header".to_string())
                .context(format!("bytes at 0x00: {}", hex_at(bytes, 0, 4))));
        }

        let tracks = le32(bytes, OFF_AUDIO_TRACKS).unwrap_or(0);
        if tracks > MAX_TRACKS_ESTABLISHED {
            return Err(Error::new(ErrorKind::Unsupported)
                .context(format!(
                    "audio track count {tracks} is not established (observed 0 and 1)"
                ))
                .context(format!(
                    "the 12-byte record is only measured for one track; bytes at 0x28..: {}",
                    hex_at(bytes, OFF_AUDIO_TRACKS, 16)
                )));
        }

        let flags = le32(bytes, OFF_FLAGS).unwrap_or(0);
        if flags != 0 {
            return Err(Error::new(ErrorKind::Unsupported)
                .context(format!(
                    "video flags 0x{flags:08X} are not established (0 in every shipped file)"
                ))
                .context("the flags may change the header that follows; not assumed".to_string())
                .context(format!("bytes at 0x24: {}", hex_at(bytes, OFF_FLAGS, 8))));
        }

        let report = verify_sized(bytes, total, layout);
        if !report.all() {
            return Err(Error::new(ErrorKind::Parse)
                .context(format!(
                    "Bink 1 container failed {} of 9 structural checks",
                    report.failed().len()
                ))
                .context(report.failed().join("; "))
                .context(format!("bytes at 0x00: {}", hex_at(bytes, 0, 16))));
        }

        let count = le32(bytes, OFF_FRAME_COUNT).unwrap_or(0);
        let (index_at, entries) =
            index_span(bytes, layout, count).ok_or_else(|| missing_index(len, count))?;
        let declared_size = le32(bytes, OFF_SIZE).unwrap_or(0);
        let largest_frame = le32(bytes, OFF_LARGEST_FRAME).unwrap_or(0);
        let width = le32(bytes, layout.width_offset).unwrap_or(0);
        let height = le32(bytes, OFF_HEIGHT).unwrap_or(0);
        let fps_numerator = le32(bytes, OFF_FPS_NUMERATOR).unwrap_or(0);
        let fps_denominator = le32(bytes, OFF_FPS_DENOMINATOR).unwrap_or(0);

        let mut track_records = Vec::with_capacity(usize::try_from(tracks).unwrap_or(0));
        for t in 0..usize::try_from(tracks).unwrap_or(0) {
            let at = BINK1_HEADER_LEN
                .checked_add(t.saturating_mul(layout.audio_track_len))
                .ok_or_else(|| missing_index(len, count))?;
            track_records.push(AudioTrack {
                at,
                word0: le32(bytes, at).unwrap_or(0),
                flags_and_rate: le32(bytes, at.saturating_add(4)).unwrap_or(0),
                word2: le32(bytes, at.saturating_add(8)).unwrap_or(0),
            });
        }

        let mut offsets = Vec::with_capacity(entries.saturating_add(1));
        for i in 0..=entries {
            let at = index_at.saturating_add(i.saturating_mul(layout.index_entry_len));
            offsets.push(le32(bytes, at).ok_or_else(|| missing_index(len, count))?);
        }
        let terminator = offsets.pop().unwrap_or(0);

        let mut frames = Vec::with_capacity(entries);
        let mut starts = offsets;
        starts.push(terminator);
        for pair in starts.windows(2) {
            let (start, end) = match pair {
                [a, b] => (*a as usize, *b as usize),
                _ => continue,
            };
            frames.push(Frame {
                offset: start,
                len: end.saturating_sub(start),
            });
        }
        let preamble_len = frames
            .first()
            .map(|f| {
                f.offset.saturating_sub(
                    index_at.saturating_add(
                        entries
                            .saturating_add(1)
                            .saturating_mul(layout.index_entry_len),
                    ),
                )
            })
            .unwrap_or(0);

        Ok(Bik {
            bytes,
            layout,
            declared_size,
            largest_frame,
            width,
            height,
            fps_numerator,
            fps_denominator,
            flags,
            tracks: track_records,
            index_at,
            frames,
            terminator,
            preamble_len,
        })
    }

    /// Number of frames in the index.
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Every frame range, in order.
    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    /// One frame range.
    pub fn frame(&self, index: usize) -> Option<Frame> {
        self.frames.get(index).copied()
    }

    /// The bytes of one frame, or `None` when the index is outside the input.
    pub fn frame_bytes(&self, index: usize) -> Option<&'a [u8]> {
        let frame = self.frames.get(index)?;
        self.bytes.get(frame.offset..frame.end())
    }

    /// Picture width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Picture height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Frame-rate numerator.
    pub fn fps_numerator(&self) -> u32 {
        self.fps_numerator
    }

    /// Frame-rate denominator.
    pub fn fps_denominator(&self) -> u32 {
        self.fps_denominator
    }

    /// Frames per second (`numerator / denominator`).
    pub fn frames_per_second(&self) -> f64 {
        if self.fps_denominator == 0 {
            return 0.0;
        }
        f64::from(self.fps_numerator) / f64::from(self.fps_denominator)
    }

    /// Clip length in seconds: `frames · denominator / numerator`.
    pub fn duration_seconds(&self) -> f64 {
        if self.fps_numerator == 0 {
            return 0.0;
        }
        (self.frames.len() as f64) * f64::from(self.fps_denominator) / f64::from(self.fps_numerator)
    }

    /// The audio track records; empty when the header declares no audio.
    pub fn audio_tracks(&self) -> &[AudioTrack] {
        &self.tracks
    }

    /// Whether the header declares an audio track.
    pub fn has_audio(&self) -> bool {
        !self.tracks.is_empty()
    }

    /// The raw `0x24` video-flags field (always 0 in the corpus; non-zero is refused).
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// The raw `0x04` size field (the file length minus eight).
    pub fn declared_size(&self) -> u32 {
        self.declared_size
    }

    /// The longest frame extent, as the file's own `0x0C` field states it.
    pub fn largest_frame(&self) -> u32 {
        self.largest_frame
    }

    /// Offset of the frame index (the first `u32` frame offset).
    pub fn index_offset(&self) -> usize {
        self.index_at
    }

    /// Offset of the first frame's first byte.
    pub fn frame_data_offset(&self) -> usize {
        self.frames.first().map(|f| f.offset).unwrap_or(0)
    }

    /// Bytes between the index terminator and frame 0. One byte in all seven shipped files;
    /// its meaning is not established, so it is reported rather than skipped silently.
    pub fn preamble_len(&self) -> usize {
        self.preamble_len
    }

    /// The index terminator, which equals the file length in every shipped file.
    pub fn terminator(&self) -> u32 {
        self.terminator
    }

    /// The layout this file was read with.
    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// The per-file summary a transcoder schedules from.
    pub fn summary(&self) -> Summary {
        Summary {
            frames: self.frames.len(),
            width: self.width,
            height: self.height,
            fps_numerator: self.fps_numerator,
            fps_denominator: self.fps_denominator,
            audio: !self.tracks.is_empty(),
            audio_sample_rate_hz: self.tracks.first().and_then(|t| t.sample_rate_hz()),
            duration_seconds: self.duration_seconds(),
        }
    }
}

fn missing_index(len: usize, count: u32) -> Error {
    Error::new(ErrorKind::Parse)
        .context(format!(
            "the frame index ({count} entries plus a terminator) does not fit in {len} bytes"
        ))
        .context(format!("file is {len} bytes"))
}

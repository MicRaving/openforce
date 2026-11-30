// SPDX-License-Identifier: GPL-3.0-or-later
//! RIFF/WAVE inspection — `docs/FORMATS.md` §11.
//!
//! The corpus carries **1,187 `.wav` audio payloads inside the PAK archives** and 1,058 loose
//! `.wav` files; every one of them measured here is plain RIFF/PCM (844 × 44.1 kHz stereo
//! 16-bit and 333 × 44.1 kHz mono 8-bit in the archive population; the loose files are the same
//! two shapes). The reader below is deliberately *not* a decoder: it walks the chunk list,
//! records the exact span the `data` chunk declares, and reports the gap between that span and
//! the bytes actually present. `docs/FORMATS.md` §11 records that **five speech files have
//! damaged tails** — the gap is reported as
//! [`WavInfo::truncated_tail_bytes`], never folded into a silent "clean" end.
//!
//! `symphonia` does the PCM decode ([`crate::decode`]); this module answers the questions the
//! decoder cannot: the declared shape, the chunk map, and how many bytes of sample data the
//! file promised but does not carry.

/// One RIFF sub-chunk, as stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkSpan {
    /// Four-character chunk id (e.g. `fmt `, `data`).
    pub id: [u8; 4],
    /// The size field exactly as stored.
    pub size: u32,
    /// Offset of the chunk's payload (first byte after the 8-byte chunk header).
    pub payload_offset: u64,
    /// Bytes of that payload the file actually carries (`min(size, file_end - payload_offset)`).
    pub bytes_present: u64,
}

/// Everything a RIFF/WAVE header declares, plus the measured gap on the `data` chunk.
#[derive(Clone, Debug)]
pub struct WavInfo {
    /// The `0x04` size field (the RIFF chunk payload length, stored as-is).
    pub riff_size: u32,
    /// The `0x08` form tag (`WAVE` for the corpus; anything else is `refuted` and refused).
    pub form: [u8; 4],
    /// Every sub-chunk found, in file order.
    pub chunks: Vec<ChunkSpan>,
    /// `fmt ` format tag: 1 = PCM.
    pub format_tag: u16,
    /// Channel count.
    pub channels: u16,
    /// Samples per second.
    pub sample_rate: u32,
    /// Average bytes per second (as stored; not re-derived, §4.3).
    pub byte_rate: u32,
    /// Block align (as stored).
    pub block_align: u16,
    /// Bit depth.
    pub bits_per_sample: u16,
    /// `fmt ` chunk size field.
    pub fmt_size: u32,
    /// The `data` chunk's declared size.
    pub data_declared: u32,
    /// Offset of the first `data` payload byte.
    pub data_offset: u64,
    /// `data` payload bytes the file actually carries.
    pub data_present: u64,
    /// `data_declared - data_present` when positive — the damaged tail.
    pub truncated_tail_bytes: u64,
    /// Bytes between the end of the `data` payload and EOF (trailing chunks / padding).
    pub trailing_bytes: u64,
    /// Bytes of the file not accounted for by any chunk walk (a bad size field).
    pub unaccounted_bytes: u64,
}

/// Little-endian `u32` at `at`, bounds-checked.
fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    let mut arr = [0u8; 4];
    for (dst, src) in arr.iter_mut().zip(four.iter()) {
        *dst = *src;
    }
    Some(u32::from_le_bytes(arr))
}

/// Little-endian `u16` at `at`, bounds-checked.
fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    let two = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([
        two.first().copied()?,
        two.get(1).copied()?,
    ]))
}

/// Saturating `usize -> u64`, so a wrapped offset cannot hide inside a narrowed cast.
fn wide(v: usize) -> u64 {
    u64::try_from(v).unwrap_or(u64::MAX)
}

fn bad(what: &str) -> sf_core::error::Error {
    sf_core::error::Error::new(sf_core::error::ErrorKind::Parse).context(format!("wav: {what}"))
}

/// Does the buffer start with a RIFF/WAVE signature? Magic-only; the structural check is
/// [`parse`]. Kept separate so the error for a `.wav` payload in a PAK can name which exact
/// expectation failed (§4.3: a report, not a guess).
pub fn is_riff_wave(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && bytes.get(0..4) == Some(b"RIFF") && bytes.get(8..12) == Some(b"WAVE")
}

/// Walk the RIFF chunk list. Returns the declared shape and the measured `data` gap.
///
/// A file shorter than 12 bytes, a non-`RIFF`/`WAVE` signature, a `data` chunk whose payload
/// starts past EOF, or a `fmt ` chunk that is too small to hold the standard 16-byte header are
/// `Parse` errors naming the failure. A `data` chunk that declares more bytes than the file
/// carries is **not** an error here — that is the damaged tail this module exists to measure.
pub fn parse(bytes: &[u8]) -> sf_core::error::R<WavInfo> {
    let len = wide(bytes.len());
    if len < 12 {
        return Err(bad("shorter than a RIFF header"));
    }
    if bytes.get(0..4) != Some(b"RIFF") {
        return Err(bad("no 'RIFF' signature"));
    }
    if bytes.get(8..12) != Some(b"WAVE") {
        return Err(bad("'RIFF' form is not 'WAVE'"));
    }

    let riff_size = le32(bytes, 4).ok_or_else(|| bad("missing the RIFF size field"))?;
    let form_raw = bytes
        .get(8..12)
        .ok_or_else(|| bad("missing the RIFF form tag"))?;
    let mut form = [0u8; 4];
    for (dst, src) in form.iter_mut().zip(form_raw.iter()) {
        *dst = *src;
    }

    // Walk sub-chunks from 0x0C. Each is { id (4), size (4), payload (size, padded to even) }.
    let mut chunks: Vec<ChunkSpan> = Vec::new();
    let mut cursor: u64 = 12;
    let mut walked: u64 = 12;
    while cursor.saturating_add(8) <= len {
        let at = cursor as usize;
        let Some(id_raw) = bytes.get(at..at.saturating_add(4)) else {
            break;
        };
        let mut id = [0u8; 4];
        id.copy_from_slice(id_raw);
        let Some(size) = le32(bytes, at + 4) else {
            break;
        };
        let payload_offset = cursor + 8;
        let available = len.saturating_sub(payload_offset);
        let present = u64::from(size).min(available);
        chunks.push(ChunkSpan {
            id,
            size,
            payload_offset,
            bytes_present: present,
        });
        // Advance past the payload plus the even-padding byte the format requires.
        let step = 8u64
            .saturating_add(u64::from(size))
            .saturating_add(u64::from(size & 1));
        cursor = cursor.saturating_add(step);
        walked = cursor.min(len);
        if size == 0 && id == *b"data" {
            break;
        }
    }

    // The declared shape.
    let fmt = chunks
        .iter()
        .find(|c| c.id == *b"fmt ")
        .ok_or_else(|| bad("no 'fmt ' chunk"))?;
    let fmt_at = fmt.payload_offset as usize;
    let fmt_size = fmt.size;
    if fmt.bytes_present < 16 {
        return Err(bad("'fmt ' chunk is shorter than the 16-byte PCM header"));
    }
    let format_tag = le16(bytes, fmt_at).ok_or_else(|| bad("missing the format tag"))?;
    let channels = le16(bytes, fmt_at + 2).ok_or_else(|| bad("missing the channel count"))?;
    let sample_rate = le32(bytes, fmt_at + 4).ok_or_else(|| bad("missing the sample rate"))?;
    let byte_rate = le32(bytes, fmt_at + 8).ok_or_else(|| bad("missing the byte rate"))?;
    let block_align = le16(bytes, fmt_at + 12).ok_or_else(|| bad("missing the block align"))?;
    let bits_per_sample = le16(bytes, fmt_at + 14).ok_or_else(|| bad("missing the bit depth"))?;
    // MP3 in a WAV (tag 0x55) states no bit depth; every other tag does.
    let depth_missing = bits_per_sample == 0 && format_tag != 0x0055;
    if channels == 0 || sample_rate == 0 || depth_missing {
        return Err(bad("'fmt ' chunk declares a zero dimension"));
    }

    let data = chunks
        .iter()
        .find(|c| c.id == *b"data")
        .ok_or_else(|| bad("no 'data' chunk"))?;
    let data_declared = data.size;
    let data_offset = data.payload_offset;
    let data_present = data.bytes_present;
    let truncated_tail_bytes = u64::from(data_declared).saturating_sub(data_present);
    let data_end = data_offset.saturating_add(data_present);
    let trailing_bytes = len.saturating_sub(data_end);
    // Anything before the first chunk that the walk could not attribute (should be none).
    let last_end = chunks
        .last()
        .map(|c| c.payload_offset.saturating_add(c.bytes_present))
        .unwrap_or(12);
    let unaccounted_bytes = last_end.min(len).saturating_sub(walked.min(len));

    Ok(WavInfo {
        riff_size,
        form,
        chunks,
        format_tag,
        channels,
        sample_rate,
        byte_rate,
        block_align,
        bits_per_sample,
        fmt_size,
        data_declared,
        data_offset,
        data_present,
        truncated_tail_bytes,
        trailing_bytes,
        unaccounted_bytes,
    })
}

/// Expected sample-frame count from a **clean** file: `data_present / block_align`. Used to
/// cross-check symphonia's own count; a short file yields fewer and is reported by
/// [`WavInfo::truncated_tail_bytes`] instead.
pub fn expected_frames(info: &WavInfo) -> u64 {
    let align = u64::from(info.block_align.max(1));
    info.data_present / align
}

/// The shape key the census pins: (sample rate, channels, bit depth).
pub fn shape_key(info: &WavInfo) -> (u32, u16, u16) {
    (info.sample_rate, info.channels, info.bits_per_sample)
}

/// The largest `data` chunk [`encode_wav`] will write: the RIFF size field is 32-bit, so the
/// whole file must fit in one.
pub const MAX_WAV_DATA_BYTES: usize = 0xFFFF_FFFF - 44;

/// Write interleaved 16-bit PCM as a plain RIFF/WAVE file — the capture format.
///
/// One `fmt ` chunk (PCM, tag 1, 16-bit) and one `data` chunk, no trailing chunks: the shape
/// `docs/FORMATS.md` §11 measured for every corpus WAV this crate reads, so a capture is the
/// same container the engine ships. The sample bytes are the caller's, verbatim — this function
/// does no conversion (`AGENTS.md`, rule "No panics on input": the size is bounded before the header is built).
pub fn encode_wav(sample_rate: u32, channels: u16, samples: &[i16]) -> sf_core::error::R<Vec<u8>> {
    if sample_rate == 0 || channels == 0 {
        return Err(bad("cannot write a WAV with a zero rate or channel count"));
    }
    let data_bytes = samples
        .len()
        .checked_mul(2)
        .ok_or_else(|| bad("the sample count overflows the byte length"))?;
    if data_bytes > MAX_WAV_DATA_BYTES {
        return Err(bad(&format!(
            "{data_bytes} bytes of sample data exceed the RIFF size field"
        )));
    }
    let block_align = channels
        .checked_mul(2)
        .ok_or_else(|| bad("the channel count overflows the block align"))?;
    let byte_rate = sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| bad("the shape overflows the byte rate"))?;
    let data_len = u32::try_from(data_bytes).map_err(|_| bad("the data length is not 32-bit"))?;
    let riff_size = data_len
        .checked_add(36)
        .ok_or_else(|| bad("the RIFF size field overflows"))?;

    let mut out = Vec::with_capacity(data_bytes.saturating_add(44));
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(out)
}

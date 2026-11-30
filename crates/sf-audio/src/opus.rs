// SPDX-License-Identifier: GPL-3.0-or-later
//! Ogg Opus: the converted audio the setup writes (`docs/MODERNISATION.md` 3.2).
//!
//! `symphonia` has no Opus decoder, so this module binds libopus (`opus` crate) and reads/writes
//! the Ogg packets itself (`ogg` crate), following RFC 7845: an `OpusHead` page, an `OpusTags`
//! page, then 20 ms audio packets whose granule position counts 48 kHz samples **including** the
//! pre-skip. The decoder drops the pre-skip and honours the last granule position, so a
//! round trip returns the source's length.
//!
//! The encoder always works at 48 kHz (Opus' native rate): other source rates are resampled
//! linearly first, which is enough for speech and music that the original played through a
//! 44.1 kHz mixer.

use std::io::Cursor;

use ogg::reading::PacketReader;
use ogg::writing::{PacketWriteEndInfo, PacketWriter};
use opus::{Application, Bitrate, Channels, Decoder, Encoder};
use sf_core::error::{Error, ErrorKind, R};

use crate::decode::{AudioFormat, DecodedAudio};

/// Opus' native rate; every encode and decode runs here.
pub const OPUS_RATE: u32 = 48_000;
/// The highest complexity libopus offers; every encode here uses it unless told otherwise
/// (the owner's order of 11-08: Opus is always encoded at the highest quality).
pub const OPUS_COMPLEXITY: u32 = 10;
/// One packet is 20 ms: 960 sample frames at 48 kHz.
const FRAME: usize = 960;
/// The largest packet an Opus decoder can yield per channel (120 ms).
const MAX_FRAME: usize = 5760;
/// The Ogg stream serial of every file this crate writes (fixed, so output is deterministic).
const SERIAL: u32 = 0x5346_4F50;
/// The refusal bound on one file's decoded length (samples per channel): one hour.
const MAX_FRAMES: u64 = 48_000 * 3600;

/// What the audio is, which picks the encoder's tuning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// Speech and sound effects.
    Speech,
    /// Music.
    Music,
}

/// Whether the payload is an Ogg stream whose first packet is an `OpusHead`.
pub fn is_ogg_opus(bytes: &[u8]) -> bool {
    if bytes.get(..4) != Some(b"OggS".as_slice()) {
        return false;
    }
    // The first page is at most 27 + 255 header bytes plus a 255-byte-segment body.
    let head = bytes.get(..bytes.len().min(400)).unwrap_or(&[]);
    head.windows(8).any(|w| w == b"OpusHead")
}

fn parse_err(what: &str) -> Error {
    Error::new(ErrorKind::Parse).context(format!("opus: {what}"))
}

fn channels_of(count: u16) -> R<Channels> {
    match count {
        1 => Ok(Channels::Mono),
        2 => Ok(Channels::Stereo),
        other => Err(Error::new(ErrorKind::Unsupported).context(format!(
            "opus: {other} channels (the game's audio is mono or stereo)"
        ))),
    }
}

/// Decode an Ogg Opus payload to interleaved 16-bit PCM at 48 kHz.
pub fn decode_opus(bytes: &[u8]) -> R<DecodedAudio> {
    let mut reader = PacketReader::new(Cursor::new(bytes));
    let head = reader
        .read_packet()
        .map_err(|e| parse_err(&format!("ogg: {e}")))?
        .ok_or_else(|| parse_err("empty ogg stream"))?;
    let h = head.data;
    if h.get(..8) != Some(b"OpusHead".as_slice()) {
        return Err(parse_err("the first packet is not an OpusHead"));
    }
    let channels = u16::from(*h.get(9).ok_or_else(|| parse_err("short OpusHead"))?);
    let pre_skip = h
        .get(10..12)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(|b| usize::from(u16::from_le_bytes(b)))
        .ok_or_else(|| parse_err("short OpusHead"))?;
    let mut decoder =
        Decoder::new(OPUS_RATE, channels_of(channels)?).map_err(|e| parse_err(&e.to_string()))?;
    let ch = usize::from(channels);
    let mut pcm: Vec<i16> = Vec::new();
    let mut buf = vec![0i16; MAX_FRAME * ch];
    let mut final_granule: Option<u64> = None;
    let mut seen_tags = false;
    loop {
        let packet = match reader.read_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(e) => return Err(parse_err(&format!("ogg: {e}"))),
        };
        if !seen_tags {
            seen_tags = true;
            if packet.data.get(..8) == Some(b"OpusTags".as_slice()) {
                continue;
            }
        }
        let n = decoder
            .decode(&packet.data, &mut buf, false)
            .map_err(|e| parse_err(&format!("decode: {e}")))?;
        pcm.extend_from_slice(buf.get(..n * ch).unwrap_or(&[]));
        if u64::try_from(pcm.len() / ch.max(1)).unwrap_or(u64::MAX) > MAX_FRAMES {
            return Err(Error::new(ErrorKind::Limit).context("opus: stream longer than an hour"));
        }
        if packet.last_in_stream() {
            final_granule = Some(packet.absgp_page());
        }
    }
    let total = pcm.len() / ch.max(1);
    let mut start = pre_skip.min(total);
    let mut end = total;
    if let Some(g) = final_granule {
        let want = usize::try_from(g)
            .unwrap_or(usize::MAX)
            .saturating_sub(pre_skip);
        end = (start + want).min(total);
    }
    if start > end {
        start = end;
    }
    let samples = pcm.get(start * ch..end * ch).unwrap_or(&[]);
    let mut raw = Vec::with_capacity(samples.len() * 2);
    for s in samples {
        raw.extend_from_slice(&s.to_le_bytes());
    }
    Ok(DecodedAudio {
        format: AudioFormat::Opus,
        sample_rate: OPUS_RATE,
        channels,
        frames: (end - start) as u64,
        skipped_bytes: 0,
        raw,
    })
}

/// Linear resample of interleaved samples to 48 kHz (a copy when already 48 kHz).
fn to_48k(samples: &[i16], channels: usize, rate: u32) -> Vec<i16> {
    if rate == OPUS_RATE || rate == 0 || channels == 0 {
        return samples.to_vec();
    }
    let frames = samples.len() / channels;
    let out_frames = (frames as u64 * u64::from(OPUS_RATE) / u64::from(rate)) as usize;
    let mut out = Vec::with_capacity(out_frames * channels);
    for i in 0..out_frames {
        let pos = i as f64 * f64::from(rate) / f64::from(OPUS_RATE);
        let i0 = pos.floor() as usize;
        let frac = pos - i0 as f64;
        let i1 = (i0 + 1).min(frames.saturating_sub(1));
        for c in 0..channels {
            let a = f64::from(samples.get(i0 * channels + c).copied().unwrap_or(0));
            let b = f64::from(samples.get(i1 * channels + c).copied().unwrap_or(0));
            out.push((a + (b - a) * frac).round().clamp(-32768.0, 32767.0) as i16);
        }
    }
    out
}

/// An Ogg Opus stream decoded in chunks.
///
/// The cutscene player starts its sound from the first chunk instead of decoding the whole track
/// first: the campaign intro's 44 s of Opus cost about a second and a half of decode, and the
/// picture clock waits for the sound (video21 measured 2.8 s from the trigger to the first moving
/// picture on the owner's install; the whole-track decode was 1.4 s of that). The pre-skip is
/// dropped from the first chunk (RFC 7845) and the last chunk is trimmed to the granule position
/// the stream's last page states, so reading the whole stream in chunks gives the same samples as
/// [`decode_opus`].
pub struct Stream<'a> {
    reader: PacketReader<Cursor<&'a [u8]>>,
    decoder: Decoder,
    channels: u16,
    /// Encoder-delay frames the stream's first samples still carry (the `OpusHead` pre-skip).
    skip: usize,
    /// The `OpusTags` packet is the head's neighbour and is skipped once.
    tags_pending: bool,
    /// Samples handed out so far, in frames, and the stream's own length once its last page
    /// is known (`granule - pre-skip`).
    delivered: u64,
    pre_skip: u64,
    length: Option<u64>,
    /// One packet's decoded samples, reused.
    buffer: Vec<i16>,
}

impl<'a> Stream<'a> {
    /// Open the stream: read and check the `OpusHead`.
    pub fn open(bytes: &'a [u8]) -> R<Self> {
        let mut reader = PacketReader::new(Cursor::new(bytes));
        let head = reader
            .read_packet()
            .map_err(|e| parse_err(&format!("ogg: {e}")))?
            .ok_or_else(|| parse_err("empty ogg stream"))?;
        let h = head.data;
        if h.get(..8) != Some(b"OpusHead".as_slice()) {
            return Err(parse_err("the first packet is not an OpusHead"));
        }
        let channels = u16::from(*h.get(9).ok_or_else(|| parse_err("short OpusHead"))?);
        let pre_skip = h
            .get(10..12)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map(u16::from_le_bytes)
            .ok_or_else(|| parse_err("short OpusHead"))?;
        let layout = channels_of(channels)?;
        let decoder = Decoder::new(OPUS_RATE, layout).map_err(|e| parse_err(&e.to_string()))?;
        Ok(Self {
            reader,
            decoder,
            channels,
            skip: usize::from(pre_skip),
            tags_pending: true,
            delivered: 0,
            pre_skip: u64::from(pre_skip),
            length: None,
            buffer: vec![0i16; MAX_FRAME * usize::from(channels)],
        })
    }

    /// The decoded rate: Opus always decodes at 48 kHz.
    pub fn sample_rate(&self) -> u32 {
        OPUS_RATE
    }

    /// The stream's channel count.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Decode and return the next `frames` sample frames (the stream's own packets decide the
    /// actual count: 20 ms each, so a chunk is a whole number of packets). `None` at the end.
    pub fn read(&mut self, frames: usize) -> R<Option<DecodedAudio>> {
        let ch = usize::from(self.channels).max(1);
        let mut pcm: Vec<i16> = Vec::with_capacity(frames.saturating_mul(ch));
        while pcm.len() / ch < frames {
            let packet = match self.reader.read_packet() {
                Ok(Some(p)) => p,
                Ok(None) => break,
                Err(e) => return Err(parse_err(&format!("ogg: {e}"))),
            };
            if self.tags_pending {
                self.tags_pending = false;
                if packet.data.get(..8) == Some(b"OpusTags".as_slice()) {
                    continue;
                }
            }
            let n = self
                .decoder
                .decode(&packet.data, &mut self.buffer, false)
                .map_err(|e| parse_err(&format!("decode: {e}")))?;
            if packet.last_in_stream() {
                self.length = Some(packet.absgp_page());
            }
            let mut got = self.buffer.get(..n * ch).unwrap_or(&[]);
            if self.skip > 0 {
                let drop = self.skip.min(n);
                self.skip -= drop;
                got = got.get(drop * ch..).unwrap_or(&[]);
            }
            pcm.extend_from_slice(got);
        }
        // The last page states the stream's length including the pre-skip: trim this chunk so the
        // samples handed out over all chunks end exactly there.
        if let Some(length) = self.length {
            let want = length.saturating_sub(self.pre_skip);
            let have = self.delivered + (pcm.len() / ch) as u64;
            if have > want {
                let keep = usize::try_from(want.saturating_sub(self.delivered))
                    .unwrap_or(0)
                    .min(pcm.len() / ch);
                pcm.truncate(keep * ch);
            }
        }
        if pcm.is_empty() {
            return Ok(None);
        }
        let frames = pcm.len() / ch;
        self.delivered = self.delivered.saturating_add(frames as u64);
        let mut raw = Vec::with_capacity(pcm.len() * 2);
        for sample in &pcm {
            raw.extend_from_slice(&sample.to_le_bytes());
        }
        Ok(Some(DecodedAudio {
            format: AudioFormat::Opus,
            sample_rate: OPUS_RATE,
            channels: self.channels,
            frames: frames as u64,
            skipped_bytes: 0,
            raw,
        }))
    }
}

/// Encode interleaved 16-bit PCM to an Ogg Opus file at `bitrate_bps` (constrained by libopus to
/// 6000..=510000). Mono or stereo only; any sample rate (resampled to 48 kHz). `complexity` is
/// libopus' encoder effort (0..=10, 10 the highest); the caller passes it, defaulting to
/// [`OPUS_COMPLEXITY`].
pub fn encode_opus(
    samples: &[i16],
    channels: u16,
    sample_rate: u32,
    bitrate_bps: u32,
    content: Content,
    complexity: u32,
) -> R<Vec<u8>> {
    let ch = usize::from(channels);
    let layout = channels_of(channels)?;
    let application = match content {
        Content::Speech => Application::Voip,
        Content::Music => Application::Audio,
    };
    let mut encoder = Encoder::new(OPUS_RATE, layout, application)
        .map_err(|e| Error::new(ErrorKind::Unsupported).context(format!("opus encoder: {e}")))?;
    let bits = i32::try_from(bitrate_bps.clamp(6_000, 510_000)).unwrap_or(32_000);
    encoder
        .set_bitrate(Bitrate::Bits(bits))
        .map_err(|e| Error::new(ErrorKind::Unsupported).context(format!("opus bitrate: {e}")))?;
    encoder
        .set_complexity(i32::try_from(complexity.min(10)).unwrap_or(10))
        .map_err(|e| Error::new(ErrorKind::Unsupported).context(format!("opus complexity: {e}")))?;
    // Music is constant bitrate so the file delivers the bitrate asked for (VBR undershoots a
    // 128 kbps request to about half of it); speech stays variable-rate.
    if content == Content::Music {
        encoder
            .set_vbr(false)
            .map_err(|e| Error::new(ErrorKind::Unsupported).context(format!("opus cbr: {e}")))?;
    }
    let pre_skip = encoder
        .get_lookahead()
        .ok()
        .and_then(|v| u16::try_from(v).ok())
        .unwrap_or(312);
    let pcm = to_48k(samples, ch, sample_rate);
    let frames = pcm.len() / ch;

    let mut writer = PacketWriter::new(Vec::new());
    let io = |e: std::io::Error| Error::new(ErrorKind::Io).context(format!("ogg write: {e}"));
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(channels as u8);
    head.extend_from_slice(&pre_skip.to_le_bytes());
    head.extend_from_slice(&sample_rate.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes());
    head.push(0);
    writer
        .write_packet(head, SERIAL, PacketWriteEndInfo::EndPage, 0)
        .map_err(io)?;
    let mut tags = Vec::new();
    tags.extend_from_slice(b"OpusTags");
    let vendor = b"openforce";
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0u32.to_le_bytes());
    writer
        .write_packet(tags, SERIAL, PacketWriteEndInfo::EndPage, 0)
        .map_err(io)?;

    // The packets cover the pre-skip's worth of encoder delay at the end too: pad with silence
    // until the lookahead is flushed, so the decoder can drop `pre_skip` and still reach `frames`.
    let total_needed = frames + usize::from(pre_skip);
    let packets = total_needed.div_ceil(FRAME).max(1);
    let mut frame_buf = vec![0i16; FRAME * ch];
    let mut out = vec![0u8; 4000];
    for p in 0..packets {
        frame_buf.fill(0);
        let from = p * FRAME * ch;
        if let Some(src) = pcm.get(from..) {
            let n = src.len().min(frame_buf.len());
            if let (Some(dst), Some(s)) = (frame_buf.get_mut(..n), src.get(..n)) {
                dst.copy_from_slice(s);
            }
        }
        let n = encoder
            .encode(&frame_buf, &mut out)
            .map_err(|e| Error::new(ErrorKind::Parse).context(format!("opus encode: {e}")))?;
        let last = p + 1 == packets;
        let granule = if last {
            (frames + usize::from(pre_skip)) as u64
        } else {
            ((p + 1) * FRAME) as u64
        };
        let info = if last {
            PacketWriteEndInfo::EndStream
        } else if (p + 1) % 50 == 0 {
            PacketWriteEndInfo::EndPage
        } else {
            PacketWriteEndInfo::NormalPacket
        };
        writer
            .write_packet(out.get(..n).unwrap_or(&[]).to_vec(), SERIAL, info, granule)
            .map_err(io)?;
    }
    Ok(writer.into_inner())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::chunks_exact_to_as_chunks
)]
mod tests {
    use super::*;

    fn tone(frames: usize, rate: u32, channels: usize) -> Vec<i16> {
        let mut v = Vec::new();
        for i in 0..frames {
            let s = (i as f64 * 440.0 * std::f64::consts::TAU / f64::from(rate)).sin() * 12000.0;
            for _ in 0..channels {
                v.push(s as i16);
            }
        }
        v
    }

    fn rms(x: &[i16]) -> f64 {
        (x.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    #[test]
    fn a_tone_round_trips_with_its_length_and_level() {
        for (rate, ch, content, bps) in [
            (48_000u32, 1usize, Content::Speech, 32_000u32),
            (44_100, 1, Content::Speech, 32_000),
            (44_100, 2, Content::Music, 320_000),
        ] {
            let src = tone(rate as usize, rate, ch);
            let file =
                encode_opus(&src, ch as u16, rate, bps, content, OPUS_COMPLEXITY).expect("encode");
            assert!(is_ogg_opus(&file));
            let back = decode(&file);
            assert_eq!(back.sample_rate, OPUS_RATE);
            assert_eq!(usize::from(back.channels), ch);
            let want = 48_000i64;
            assert!(
                (back.frames as i64 - want).abs() <= 1,
                "frames {}",
                back.frames
            );
            let samples: Vec<i16> = back
                .raw
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect();
            let (a, b) = (rms(&src), rms(&samples));
            assert!((a - b).abs() / a < 0.1, "level {a} vs {b}");
        }
    }

    fn decode(file: &[u8]) -> DecodedAudio {
        decode_opus(file).expect("decode")
    }

    /// The streaming reader gives the same samples as the whole-track decoder, chunked.
    #[test]
    fn the_stream_reader_matches_the_whole_decode() {
        let src = tone(48_000 * 3, 48_000, 2);
        let file =
            encode_opus(&src, 2, 48_000, 96_000, Content::Music, OPUS_COMPLEXITY).expect("encode");
        let whole = decode_opus(&file).expect("decode");
        for chunk in [960usize, 4_800, 48_000, 1_000_000] {
            let mut stream = Stream::open(&file).expect("open");
            assert_eq!(stream.sample_rate(), OPUS_RATE);
            assert_eq!(stream.channels(), 2);
            let mut raw = Vec::new();
            let mut frames = 0u64;
            while let Some(part) = stream.read(chunk).expect("read") {
                assert!(part.frames > 0);
                frames += part.frames;
                raw.extend_from_slice(&part.raw);
            }
            assert_eq!(frames, whole.frames, "chunk {chunk}");
            assert!(raw == whole.raw, "chunk {chunk}: samples differ");
        }
    }

    /// A head-only stream (no audio packet) reads nothing instead of failing.
    #[test]
    fn a_stream_without_packets_reads_nothing() {
        let src = tone(0, 48_000, 1);
        let file =
            encode_opus(&src, 1, 48_000, 32_000, Content::Speech, OPUS_COMPLEXITY).expect("encode");
        let mut stream = Stream::open(&file).expect("open");
        let first = stream.read(960).expect("read");
        // One packet of encoder padding is all a zero-length cue carries; the granule trim
        // leaves it empty and the reader reports the end.
        assert!(first.is_none() || first.is_some_and(|p| p.frames == 0));
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Decode a `.wav` or `.mp3` payload to interleaved PCM samples — `docs/FORMATS.md` §11.
//!
//! The decode is `symphonia` (owner decision D7 in `docs/DECISIONS.md`; only the `wav`, `mp3`
//! and `pcm` backends are compiled, because they are the only ones the corpus needs). What this
//! module adds around that library is the part the corpus needs and a naive call gets wrong:
//!
//! * **the MPEG stream is seeked past everything that is not a frame.** An ID3v2 tag and, for
//!   13,347 of the 13,348 tagged PAK payloads, a 1 KiB prefix in front of it, all come out.
//!   [`mpeg::frame_offset`] decides where the frames start; the `MediaSourceStream` is seeked
//!   there before the probe sees a byte, so `symphonia` never has to guess.
//! * **`skipped_bytes` is reported, never hidden.** For MPEG that is the length of the non-audio
//!   region in front of the frames; for WAV it is the gap between what the `data` chunk declared
//!   and what the file carries — the damaged tail `docs/FORMATS.md` §11 records for five speech
//!   files.
//! * **nothing is assumed about the sample format.** Whatever the decoder yields is converted to
//!   interleaved `i16`, so `raw` is one fixed shape a playback backend can push straight into a
//!   device buffer, and `frames` is a sample-frame count, not a byte count.

use sf_core::error::{Error, ErrorKind, R};

use crate::mpeg;
use crate::riff;

/// The audio containers this crate reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioFormat {
    /// RIFF/WAVE.
    Wav,
    /// MPEG audio (Layer I–III), with or without a leading ID3v2 tag or prefix.
    Mp3,
    /// ADTS AAC: the cutscene audio `video.extract` writes (`docs/DECISIONS.md` D22).
    Aac,
    /// Ogg Opus: the converted audio the setup writes (crate::opus).
    Opus,
    /// Ogg Vorbis: decoded by `symphonia` (the `ogg` and `vorbis` features). The importer checks
    /// and keeps it; the playback front reads it like the other containers.
    Vorbis,
    /// FLAC: the lossless sources a player may drop in for the converter.
    Flac,
    /// Neither signature. Reported rather than guessed at.
    Unknown,
}

impl AudioFormat {
    /// The label the census prints.
    pub fn label(&self) -> &'static str {
        match self {
            AudioFormat::Wav => "wav",
            AudioFormat::Mp3 => "mp3",
            AudioFormat::Aac => "aac",
            AudioFormat::Opus => "opus",
            AudioFormat::Vorbis => "vorbis",
            AudioFormat::Flac => "flac",
            AudioFormat::Unknown => "unknown",
        }
    }
}

/// A decoded payload.
#[derive(Clone, Debug)]
pub struct DecodedAudio {
    /// Which container the input was.
    pub format: AudioFormat,
    /// Samples per second.
    pub sample_rate: u32,
    /// Channel count (1 = mono, 2 = stereo).
    pub channels: u16,
    /// Sample frames decoded (one frame = one sample per channel).
    pub frames: u64,
    /// Bytes of the input the decoder could not read as audio: an ID3v2 tag and its prefix for
    /// MPEG, a truncated `data` chunk for WAV.
    pub skipped_bytes: u64,
    /// Interleaved 16-bit signed samples, `frames · channels · 2` bytes.
    pub raw: Vec<u8>,
}

impl DecodedAudio {
    /// Duration in microseconds, derived from the sample rate and frame count. `None` only when
    /// the rate is 0, which cannot happen for a payload that decoded.
    pub fn duration_us(&self) -> Option<u64> {
        if self.sample_rate == 0 {
            return None;
        }
        Some(self.frames.saturating_mul(1_000_000) / u64::from(self.sample_rate))
    }

    /// Bytes of decoded sample data — the RFC-format size of [`raw`](Self::raw).
    pub fn pcm_bytes(&self) -> usize {
        self.raw.len()
    }
}

/// Which container the payload is, from its signature alone.
///
/// `Wav` needs a structurally valid RIFF/WAVE header; `Mp3` needs an ID3v2 tag header or a
/// confirmed MPEG frame run. Everything else is `Unknown`, which is a real answer (a `.bik`, a
/// `.tga`, a truncated file) and not an error.
pub fn detect(bytes: &[u8]) -> AudioFormat {
    if riff::is_riff_wave(bytes) {
        return AudioFormat::Wav;
    }
    if crate::opus::is_ogg_opus(bytes) {
        return AudioFormat::Opus;
    }
    if is_ogg_vorbis(bytes) {
        return AudioFormat::Vorbis;
    }
    if bytes.get(..4) == Some(b"fLaC".as_slice()) {
        return AudioFormat::Flac;
    }
    // ADTS first: its 12-bit sync word is a superset of the MPEG frame's 11 bits, so an AAC
    // frame must not be mistaken for an MPEG audio frame by the looser test.
    if crate::adts::is_adts(bytes) {
        return AudioFormat::Aac;
    }
    if mpeg::id3_tag_at(bytes, 0).is_some() || mpeg::frame_offset(bytes).is_some() {
        return AudioFormat::Mp3;
    }
    AudioFormat::Unknown
}

/// Decode a payload to interleaved 16-bit PCM.
///
/// Errors: an unrecognised signature, a structurally broken WAV, or a decode failure. A damaged
/// tail is **not** an error — it comes back as [`DecodedAudio::skipped_bytes`], which is the
/// whole point: five speech files in the corpus are damaged and must still play.
/// The cheap classification: signature, framing prefix and shapes, **no** decode.
///
/// This is what a census uses when it needs the *counts* and not the PCM: it answers "is this
/// WAV or MP3, does the MP3 carry an ID3v2 tag, what shape is the RIFF" in microseconds, while a
/// full [`decode`] costs ~0.2 s per file. The returned `frames` is 0 by construction, so a
/// reader can tell classification from decode without a flag.
pub fn classify(bytes: &[u8]) -> DecodedAudio {
    let format = detect(bytes);
    let (sample_rate, channels) = match format {
        AudioFormat::Wav => riff::parse(bytes)
            .map(|i| (i.sample_rate, i.channels))
            .unwrap_or((0, 0)),
        // The MPEG framing facts live in `census` (which needs them); `classify` reports the
        // signature only, because a frame header's rate word is not a decoded sample rate.
        AudioFormat::Mp3 => (0, 0),
        // The ADTS header states a rate, but the decoded length is what a caller verifies; a
        // classification-only read reports no shape, like MPEG.
        AudioFormat::Aac => (0, 0),
        AudioFormat::Opus | AudioFormat::Vorbis | AudioFormat::Flac => (0, 0),
        AudioFormat::Unknown => (0, 0),
    };
    DecodedAudio {
        format,
        sample_rate,
        channels,
        frames: 0,
        skipped_bytes: 0,
        raw: Vec::new(),
    }
}

pub fn decode(bytes: &[u8]) -> R<DecodedAudio> {
    match detect(bytes) {
        AudioFormat::Wav => decode_wav(bytes),
        AudioFormat::Mp3 => decode_mp3(bytes),
        AudioFormat::Aac => decode_adts(bytes),
        AudioFormat::Opus => crate::opus::decode_opus(bytes),
        AudioFormat::Vorbis => decode_vorbis(bytes),
        AudioFormat::Flac => decode_flac(bytes),
        AudioFormat::Unknown => Err(Error::new(ErrorKind::Parse)
            .context("audio: payload is neither RIFF/WAVE nor a leading ID3v2 tag or MPEG frame")
            .context(format!("first bytes: {}", hex_head(bytes, 16)))),
    }
}

/// Decode a WAV payload.
pub fn decode_wav(bytes: &[u8]) -> R<DecodedAudio> {
    let info = riff::parse(bytes)?;
    // Tags the decode reads: 1 PCM, 0xFFFE extensible, 2 MS ADPCM, 0x11 IMA ADPCM, 3 IEEE float,
    // 6/7 A-law/mu-law (symphonia's WAV reader + `adpcm`/`pcm` codecs), and 0x55 MP3 carried in
    // a WAV (the frames of the `data` chunk decode through the MPEG path). The shipped corpus is
    // PCM only; the others are formats mods may bring.
    if info.format_tag == WAVE_FORMAT_MPEGLAYER3 {
        return decode_wav_mp3(bytes, &info);
    }
    if !matches!(info.format_tag, 1 | 2 | 3 | 6 | 7 | 0x11 | 0xFFFE) {
        return Err(Error::new(ErrorKind::Unsupported).context(format!(
            "wav: format tag {:#06x} is not one the decoder reads (PCM, ADPCM, float, A/mu-law, MP3)",
            info.format_tag
        )));
    }
    let decoded = demux(bytes, 0, "wav")?;
    Ok(DecodedAudio {
        format: AudioFormat::Wav,
        // The RIFF header is the authority for the declared shape; symphonia confirms it. On a
        // damaged payload symphonia's own view can be the only one that survives.
        sample_rate: if decoded.sample_rate == 0 {
            info.sample_rate
        } else {
            decoded.sample_rate
        },
        channels: if decoded.channels == 0 {
            info.channels
        } else {
            decoded.channels
        },
        frames: decoded.frames,
        skipped_bytes: info.truncated_tail_bytes,
        raw: decoded.raw,
    })
}

/// WAVE format tag of MPEG Layer 3 carried in a RIFF/WAVE (`WAVE_FORMAT_MPEGLAYER3`).
const WAVE_FORMAT_MPEGLAYER3: u16 = 0x0055;

/// MP3 inside a WAV: the `data` chunk holds ordinary MPEG frames. The result is reported as
/// `Wav` (the container the caller handed over); the shape comes from the MPEG frames.
fn decode_wav_mp3(bytes: &[u8], info: &riff::WavInfo) -> R<DecodedAudio> {
    let start = usize::try_from(info.data_offset).unwrap_or(usize::MAX);
    let len = usize::try_from(info.data_present).unwrap_or(usize::MAX);
    let data = bytes
        .get(start..)
        .and_then(|rest| rest.get(..len.min(rest.len())))
        .unwrap_or(&[]);
    let inner = decode_mp3(data)?;
    Ok(DecodedAudio {
        format: AudioFormat::Wav,
        skipped_bytes: info
            .truncated_tail_bytes
            .saturating_add(inner.skipped_bytes),
        ..inner
    })
}

/// Decode an MPEG payload, skipping any ID3v2 tag and the prefix in front of it.
pub fn decode_mp3(bytes: &[u8]) -> R<DecodedAudio> {
    let offset = mpeg::frame_offset(bytes).ok_or_else(|| {
        Error::new(ErrorKind::Parse).context("mp3: no confirmed MPEG frame in the payload")
    })?;
    let decoded = demux(bytes, offset, "mp3")?;
    Ok(DecodedAudio {
        format: AudioFormat::Mp3,
        sample_rate: decoded.sample_rate,
        channels: decoded.channels,
        frames: decoded.frames,
        skipped_bytes: u64::try_from(offset).unwrap_or(u64::MAX),
        raw: decoded.raw,
    })
}

/// Decode an ADTS AAC payload: the cutscene audio `video.extract` writes.
///
/// `symphonia`'s ADTS reader takes the stream from offset 0 (an ADTS file has no ID3 preamble),
/// and the AAC-LC decoder yields interleaved `i16` through the same [`demux`] the WAV and MP3
/// paths use - one decode path, not a second one for cutscenes.
pub fn decode_adts(bytes: &[u8]) -> R<DecodedAudio> {
    if !crate::adts::is_adts(bytes) {
        return Err(Error::new(ErrorKind::Parse)
            .context("aac: the payload does not start with an ADTS sync word")
            .context(format!("first bytes: {}", hex_head(bytes, 16))));
    }
    let decoded = demux(bytes, 0, "aac")?;
    Ok(DecodedAudio {
        format: AudioFormat::Aac,
        sample_rate: decoded.sample_rate,
        channels: decoded.channels,
        frames: decoded.frames,
        skipped_bytes: 0,
        raw: decoded.raw,
    })
}

/// Is the payload an Ogg Vorbis stream? The Vorbis identification packet (`\x01vorbis`) opens
/// the stream, in the first Ogg page, so it sits in the first 512 bytes.
pub fn is_ogg_vorbis(bytes: &[u8]) -> bool {
    bytes.starts_with(b"OggS")
        && bytes
            .get(..512)
            .is_some_and(|head| head.windows(7).any(|w| w == b"\x01vorbis"))
}

/// Decode an Ogg Vorbis payload through `symphonia`'s Ogg demuxer and Vorbis decoder.
pub fn decode_vorbis(bytes: &[u8]) -> R<DecodedAudio> {
    let decoded = demux(bytes, 0, "vorbis")?;
    Ok(DecodedAudio {
        format: AudioFormat::Vorbis,
        sample_rate: decoded.sample_rate,
        channels: decoded.channels,
        frames: decoded.frames,
        skipped_bytes: 0,
        raw: decoded.raw,
    })
}

/// Decode a FLAC payload (a lossless source for the Opus converter).
pub fn decode_flac(bytes: &[u8]) -> R<DecodedAudio> {
    let decoded = demux(bytes, 0, "flac")?;
    Ok(DecodedAudio {
        format: AudioFormat::Flac,
        sample_rate: decoded.sample_rate,
        channels: decoded.channels,
        frames: decoded.frames,
        skipped_bytes: 0,
        raw: decoded.raw,
    })
}

/// What the demuxer produced: the shape it settled on and the interleaved `i16` samples.
struct Demuxed {
    sample_rate: u32,
    channels: u16,
    frames: u64,
    raw: Vec<u8>,
}

/// Build a `MediaSourceStream` over the audio region, probe for a format reader and decode every
/// packet into an interleaved `i16` buffer.
///
/// The `audio_start` slice is the [RW] finding in one line: without it a reader handed the tagged
/// corpus payloads fails, because `symphonia`'s MPEG reader requires the first frame at offset 0.
fn demux(bytes: &[u8], audio_start: usize, what: &str) -> R<Demuxed> {
    // `MediaSourceStream` owns its source as a `Box<dyn MediaSource + 'static>`, so the borrow of
    // the caller's payload cannot be handed to it directly. Copying the audio region is the
    // honest way out (leaking the caller's buffer for the process lifetime would be worse, and
    // every path here is transient). The copy starts at `audio_start`, so a tag or prefix is
    // never duplicated — and it is small next to the PCM the decode produces anyway.
    let audio = bytes.get(audio_start..).unwrap_or(&[]);
    let owned: Vec<u8> = audio.to_vec();
    let cursor = std::io::Cursor::new(owned);
    // symphonia requires a power-of-two buffer above its 32 KiB maximum read block.
    let options = symphonia::core::io::MediaSourceStreamOptions {
        buffer_len: 64 * 1024,
    };
    let stream = symphonia::core::io::MediaSourceStream::new(Box::new(cursor), options);

    let hint = symphonia::core::probe::Hint::new();
    let format_options = symphonia::core::formats::FormatOptions::default();
    let metadata_options = symphonia::core::meta::MetadataOptions::default();
    let probe = symphonia::default::get_probe();
    let mut reader = probe
        .format(&hint, stream, &format_options, &metadata_options)
        .map_err(|e| {
            Error::new(ErrorKind::Parse)
                .context(format!(
                    "{what}: no symphonia format reader accepted the payload"
                ))
                .context(e.to_string())
        })?
        .format;

    let track = reader.tracks().first().cloned().ok_or_else(|| {
        Error::new(ErrorKind::Parse).context(format!("{what}: the container has no audio track"))
    })?;
    let track_id = track.id;

    let mut decoder = symphonia::default::get_codecs()
        .make(
            &track.codec_params,
            &symphonia::core::codecs::DecoderOptions::default(),
        )
        .map_err(|e| {
            Error::new(ErrorKind::Unsupported)
                .context(format!("{what}: no decoder for this codec"))
                .context(e.to_string())
        })?;

    let mut sample_rate = track.codec_params.sample_rate.unwrap_or(0);
    let mut channels = track
        .codec_params
        .channels
        .map(|c| u16::try_from(c.count()).unwrap_or(0))
        .unwrap_or(0);
    let mut frames: u64 = 0;
    let mut raw: Vec<u8> = Vec::new();
    // Bounded so a crafted file cannot drive the decoder into an unbounded loop.
    let mut packets: u64 = 0;
    const PACKET_LIMIT: u64 = 1 << 22;

    let outcome: Result<(), sf_core::error::Error> = loop {
        let packet = match reader.next_packet() {
            Ok(packet) => packet,
            Err(_) => break Ok(()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        packets = packets.saturating_add(1);
        if packets > PACKET_LIMIT {
            break Err(Error::new(ErrorKind::Limit).context(format!(
                "{what}: exceeded the {PACKET_LIMIT}-packet decode bound"
            )));
        }
        match decoder.decode(&packet) {
            Ok(audio) => {
                if sample_rate == 0 {
                    sample_rate = audio.spec().rate;
                }
                if channels == 0 {
                    channels = u16::try_from(audio.spec().channels.count()).unwrap_or(0);
                }
                frames = frames.saturating_add(u64::try_from(audio.frames()).unwrap_or(u64::MAX));
                // Interleave into i16 so a playback backend sees one fixed shape.
                let capacity = u64::try_from(audio.capacity()).unwrap_or(u64::MAX);
                let mut buffer =
                    symphonia::core::audio::RawSampleBuffer::<i16>::new(capacity, *audio.spec());
                buffer.copy_interleaved_ref(audio);
                raw.extend_from_slice(buffer.as_bytes());
            }
            Err(err) => break Err(decode_err(what, err)),
        }
    };

    outcome.map_err(|e| {
        Error::new(ErrorKind::Parse)
            .context(format!("{what}: decode stopped after {frames} frames"))
            .context(e.to_string())
    })?;

    if sample_rate == 0 {
        return Err(
            Error::new(ErrorKind::Parse).context(format!("{what}: decoded without a sample rate"))
        );
    }
    if channels == 0 {
        return Err(Error::new(ErrorKind::Parse)
            .context(format!("{what}: decoded without a channel count")));
    }

    Ok(Demuxed {
        sample_rate,
        channels,
        frames,
        raw,
    })
}

/// Turn a symphonia decode error into ours, naming the container that produced it.
fn decode_err(what: &str, err: symphonia::core::errors::Error) -> Error {
    Error::new(ErrorKind::Parse)
        .context(format!("{what}: decode failed"))
        .context(err.to_string())
}

/// A short hex rendering of a payload's head, for the "neither signature" error.
fn hex_head(bytes: &[u8], count: usize) -> String {
    let head = bytes.get(..count).unwrap_or(bytes);
    let mut out = String::with_capacity(head.len().saturating_mul(3));
    for (i, b) in head.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{b:02x}"));
    }
    out
}

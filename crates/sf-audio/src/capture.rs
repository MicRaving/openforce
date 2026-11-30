// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline capture: what *would* be played, written as a WAV — the audio analogue of a
//! screenshot (`docs/AGENT_SURFACE.md` §3, `docs/PARITY.md` §5).
//!
//! A capture is the **verifiable, audible** form of the same render the device is fed from: it
//! calls [`playback::render`] exactly as [`crate::sink::play_into`] does, and then writes the
//! resulting interleaved `i16` as a plain RIFF/PCM file ([`riff::encode_wav`]). There is no
//! second decoder and no second render path, so "the capture is what the device gets" is a
//! property of the code, not of a promise.
//!
//! A capture deliberately does **not** consult the machine's device: it renders at the format
//! asked for (by default, the cue's own decoded format), so two machines produce the same bytes
//! and a review sheet is reproducible. That is the "deterministic offline mix" of
//! `docs/PARITY.md` §5.

use sf_core::error::R;
use sf_core::hash::fnv1a64;

use crate::decode::DecodedAudio;
use crate::playback::{self, Listener, OutputFormat, PositionalRule, RenderReport, Source};
use crate::riff;

/// A rendered cue, as WAV bytes, with the report of how it was produced.
#[derive(Clone, Debug)]
pub struct Capture {
    /// The complete RIFF/WAVE file.
    pub wav: Vec<u8>,
    /// The shape the WAV carries.
    pub format: OutputFormat,
    /// Sample frames in the WAV.
    pub frames: u64,
    /// Bytes of PCM in the WAV (`frames · channels · 2`).
    pub pcm_bytes: u64,
    /// FNV-1a of the rendered interleaved `i16` — the identity a sidecar records.
    pub pcm_hash: u64,
    /// What the render did (the exactness statement).
    pub report: RenderReport,
}

/// Render a decoded cue and encode it as a WAV.
pub fn capture(
    audio: &DecodedAudio,
    format: OutputFormat,
    source: Option<&Source>,
    listener: Option<&Listener>,
    rule: PositionalRule,
) -> R<Capture> {
    let rendered = playback::render(
        audio,
        &playback::RenderOptions {
            format,
            source,
            listener,
            rule,
        },
    )?;
    let wav = riff::encode_wav(
        rendered.format.sample_rate,
        rendered.format.channels,
        &rendered.samples,
    )?;
    let pcm_bytes = u64::try_from(rendered.samples.len())
        .unwrap_or(u64::MAX)
        .saturating_mul(2);
    Ok(Capture {
        wav,
        format: rendered.format,
        frames: rendered.report.frames,
        pcm_bytes,
        pcm_hash: hash_samples(&rendered.samples),
        report: rendered.report,
    })
}

/// The FNV-1a hash of interleaved `i16` samples, little-endian — the same hash family the sim
/// uses, so a capture's PCM identity is comparable across runs and machines.
pub fn hash_samples(samples: &[i16]) -> u64 {
    let mut bytes = Vec::with_capacity(samples.len().saturating_mul(2));
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    fnv1a64(&bytes)
}

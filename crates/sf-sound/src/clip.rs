// SPDX-License-Identifier: GPL-3.0-or-later
//! A decoded sound held in memory, in the shape the mixer reads.

use std::sync::Arc;

use sf_audio::{samples_i16, DecodedAudio};
use sf_core::error::{Error, ErrorKind, R};

/// The most `i16` samples one clip may hold (about 25 minutes of 44.1 kHz stereo, 256 MiB).
pub const MAX_CLIP_SAMPLES: usize = 1 << 27;

/// Interleaved `i16` PCM, mono or stereo, at its own sample rate. Cheap to clone (shared data).
#[derive(Clone, Debug)]
pub struct Clip {
    rate: u32,
    channels: u16,
    data: Arc<[i16]>,
}

impl Clip {
    /// A clip from raw interleaved samples.
    pub fn new(rate: u32, channels: u16, data: Vec<i16>) -> R<Self> {
        if rate == 0 {
            return Err(Error::new(ErrorKind::Schema).context("clip: sample rate is zero"));
        }
        if channels != 1 && channels != 2 {
            return Err(Error::new(ErrorKind::Unsupported)
                .context(format!("clip: {channels} channels (mono and stereo only)")));
        }
        if data.len() > MAX_CLIP_SAMPLES {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "clip: {} samples exceed the maximum of {MAX_CLIP_SAMPLES}",
                data.len()
            )));
        }
        Ok(Self {
            rate,
            channels,
            data: data.into(),
        })
    }

    /// A clip from the decoder's output.
    pub fn from_decoded(audio: &DecodedAudio) -> R<Self> {
        let mut samples = samples_i16(audio);
        // A damaged tail may leave a partial frame; drop it rather than misalign the channels.
        let channels = usize::from(audio.channels.max(1));
        samples.truncate(samples.len() - samples.len() % channels);
        Self::new(audio.sample_rate, audio.channels, samples)
    }

    /// Samples per second.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Channels (1 or 2).
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Sample frames.
    pub fn frames(&self) -> usize {
        self.data.len() / usize::from(self.channels)
    }

    /// The clip's size in bytes (two per `i16` sample), the engine's sample size the cache adds
    /// to its used-byte counter (`0x0095BFD0`, the sample's `+0xC`).
    pub fn bytes(&self) -> usize {
        self.data.len().saturating_mul(2)
    }

    /// Length in milliseconds.
    pub fn length_ms(&self) -> i64 {
        let frames = i64::try_from(self.frames()).unwrap_or(i64::MAX);
        frames.saturating_mul(1000) / i64::from(self.rate)
    }

    /// One frame as `(left, right)` in `[-1, 1)`; a mono clip returns the same value twice.
    /// Past the end it is silence.
    pub fn frame(&self, index: usize) -> (f32, f32) {
        const SCALE: f32 = 1.0 / 32_768.0;
        if self.channels == 1 {
            let s = self.data.get(index).copied().map_or(0.0, f32::from) * SCALE;
            (s, s)
        } else {
            let base = index.saturating_mul(2);
            let l = self.data.get(base).copied().map_or(0.0, f32::from) * SCALE;
            let r = self
                .data
                .get(base.saturating_add(1))
                .copied()
                .map_or(0.0, f32::from)
                * SCALE;
            (l, r)
        }
    }
}

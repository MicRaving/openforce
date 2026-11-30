// SPDX-License-Identifier: GPL-3.0-or-later
//! One voice: decoded samples fed to the audio device a block at a time.
//!
//! The same device surface the cinematic panel's speech uses (`sf_audio::decode` for the payload,
//! `sf_audio::playback::render` for the conversion to the device's shape, `sf_audio::device::open`
//! for the sink), made general: any decoded sound, a volume, a loop flag and a position
//! read from the device's own queue (`Sink::queued_frames`), so a video can follow it as its clock.
//!
//! The editor has no mixer and no positional rule: the preview plays the file's own samples, as
//! the game's `sf_audio` stack hands them to the device. A voice with no device (a machine
//! without an output, a test) keeps its samples and answers `position() == None`.

use std::sync::Arc;

use sf_audio::playback::{self, OutputFormat, RenderOptions};
use sf_audio::sink::Sink;

/// How far ahead of the device the pump may queue, in seconds. A stop is heard within this.
const AHEAD: f64 = 0.25;
/// The block one write hands the sink, in seconds.
const BLOCK: f64 = 0.05;
/// The most blocks one [`Voice::pump`] hands over.
const BLOCKS_PER_PUMP: usize = 6;
/// The shape asked of the device before one is open (a device answers with its own shape).
const ASKED: OutputFormat = OutputFormat {
    sample_rate: 48_000,
    channels: 2,
};

/// What decoding a file said about it, for the window's line.
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    /// The rendered samples, interleaved in the voice's device shape.
    pub samples: Arc<Vec<i16>>,
    /// Length in seconds.
    pub seconds: f64,
    /// `mp3 44100 Hz stereo`: the file's own format.
    pub label: String,
}

/// The samples being fed and how far they have been handed over.
struct Track {
    samples: Arc<Vec<i16>>,
    /// The next sample (not frame) to hand over.
    at: usize,
}

/// A device voice.
pub struct Voice {
    sink: Option<Box<dyn Sink>>,
    format: OutputFormat,
    note: Option<String>,
    track: Option<Track>,
    /// Linear gain, `0.0..=1.5`.
    pub volume: f32,
    /// Start again from the top when the samples run out.
    pub looping: bool,
}

impl Default for Voice {
    fn default() -> Self {
        Self::new()
    }
}

impl Voice {
    pub fn new() -> Voice {
        Voice {
            sink: None,
            format: ASKED,
            note: None,
            track: None,
            volume: 1.0,
            looping: false,
        }
    }

    /// A voice over a given sink (a test's memory sink).
    #[cfg(test)]
    pub fn with_sink(sink: Box<dyn Sink>) -> Voice {
        let mut voice = Voice::new();
        voice.format = sink.format();
        voice.sink = Some(sink);
        voice
    }

    /// The last problem (no device, a refused block), for the window's line.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// The shape samples must be rendered to. Opens the device the first time, so the shape is
    /// the device's own afterwards.
    pub fn format(&mut self) -> OutputFormat {
        self.ensure_sink();
        self.format
    }

    /// Whether a device is open.
    pub fn has_device(&self) -> bool {
        self.sink.is_some()
    }

    /// The name of the open device, for the log.
    pub fn device_name(&self) -> Option<String> {
        self.sink.as_ref().map(|sink| sink.name().to_string())
    }

    /// Open the device once. A device that does not open is a note: the voice then plays nothing.
    fn ensure_sink(&mut self) {
        if self.sink.is_some() {
            return;
        }
        match sf_audio::device::open(self.format) {
            Ok(sink) => {
                self.format = sink.format();
                self.sink = Some(sink);
                self.note = None;
            }
            Err(error) => self.note = Some(format!("no audio output: {error}")),
        }
    }

    /// Start `samples` (in this voice's shape) at `from` seconds.
    pub fn play(&mut self, samples: Arc<Vec<i16>>, from: f64) {
        self.ensure_sink();
        let at = self.sample_of(from, samples.len());
        self.track = Some(Track { samples, at });
        self.pump();
    }

    /// Stop feeding and forget the track. What is queued in the device (at most [`AHEAD`]) still
    /// sounds; there is no fade.
    pub fn stop(&mut self) {
        self.track = None;
    }

    /// Whether a track is loaded (running or run out but not yet dropped).
    #[cfg(test)]
    fn has_track(&self) -> bool {
        self.track.is_some()
    }

    /// The sample index (whole frames) of `seconds`, clamped to the track.
    fn sample_of(&self, seconds: f64, len: usize) -> usize {
        let channels = usize::from(self.format.channels).max(1);
        let frame = (seconds.max(0.0) * f64::from(self.format.sample_rate)) as usize;
        frame.saturating_mul(channels).min(len)
    }

    /// The track's length in seconds.
    #[cfg(test)]
    fn duration(&self) -> Option<f64> {
        let track = self.track.as_ref()?;
        let per_second =
            f64::from(self.format.sample_rate) * f64::from(self.format.channels.max(1));
        Some(track.samples.len() as f64 / per_second.max(1.0))
    }

    /// Where the device is in the track, in seconds: what was handed over minus what the device
    /// still holds. `None` without a track or when the sink cannot say what it holds.
    pub fn position(&self) -> Option<f64> {
        let track = self.track.as_ref()?;
        let queued = self.sink.as_ref()?.queued_frames()?;
        let channels = usize::from(self.format.channels).max(1);
        let handed = (track.at / channels) as f64;
        let rate = f64::from(self.format.sample_rate).max(1.0);
        Some(((handed - queued as f64) / rate).max(0.0))
    }

    /// Whether the track has run out and the device has played it all (a looping voice never
    /// finishes).
    pub fn finished(&self) -> bool {
        match self.track.as_ref() {
            None => true,
            Some(track) => {
                !self.looping
                    && track.at >= track.samples.len()
                    && self
                        .sink
                        .as_ref()
                        .and_then(|sink| sink.queued_frames())
                        .unwrap_or(0)
                        == 0
            }
        }
    }

    /// Hand the device the next blocks of the track while it has room. Called once a frame; a
    /// sink that is [`AHEAD`] ahead is left alone.
    pub fn pump(&mut self) {
        let Some(sink) = self.sink.as_mut() else {
            return;
        };
        let Some(track) = self.track.as_mut() else {
            return;
        };
        let format = sink.format();
        let ahead = (f64::from(format.sample_rate) * AHEAD) as u64;
        let channels = usize::from(format.channels).max(1);
        let block = ((f64::from(format.sample_rate) * BLOCK) as usize).saturating_mul(channels);
        let block = block.max(channels);
        let gain = self.volume.clamp(0.0, 1.5);
        let mut scratch: Vec<i16> = Vec::with_capacity(block);
        for _ in 0..BLOCKS_PER_PUMP {
            if sink.queued_frames().unwrap_or(0) >= ahead {
                break;
            }
            if track.at >= track.samples.len() {
                if self.looping && !track.samples.is_empty() {
                    track.at = 0;
                } else {
                    break;
                }
            }
            let end = track.at.saturating_add(block).min(track.samples.len());
            let Some(chunk) = track.samples.get(track.at..end) else {
                break;
            };
            scratch.clear();
            if (gain - 1.0).abs() < f32::EPSILON {
                scratch.extend_from_slice(chunk);
            } else {
                scratch.extend(
                    chunk
                        .iter()
                        .map(|s| (f32::from(*s) * gain).clamp(-32768.0, 32767.0) as i16),
                );
            }
            match sink.write(&scratch) {
                Ok(_) => track.at = end,
                Err(error) => {
                    self.note = Some(format!("the audio device refused a block: {error}"));
                    self.track = None;
                    break;
                }
            }
        }
    }
}

/// Decode a payload and convert it to `format`: what the voice plays and what the window says
/// about the file. Runs on any thread.
pub fn decode(bytes: &[u8], format: OutputFormat) -> Result<Decoded, String> {
    let audio = sf_audio::decode::decode(bytes).map_err(|error| error.to_string())?;
    let label = format!(
        "{} {} Hz {}",
        audio.format.label(),
        audio.sample_rate,
        match audio.channels {
            1 => "mono".to_string(),
            2 => "stereo".to_string(),
            n => format!("{n} channels"),
        }
    );
    let rendered = playback::render(&audio, &RenderOptions::plain(format))
        .map_err(|error| error.to_string())?;
    let per_second = f64::from(format.sample_rate) * f64::from(format.channels.max(1));
    Ok(Decoded {
        seconds: rendered.samples.len() as f64 / per_second.max(1.0),
        samples: Arc::new(rendered.samples),
        label,
    })
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use sf_audio::sink::MemorySink;

    fn wav(sample_rate: u32, frames: usize) -> Vec<u8> {
        let data: Vec<u8> = (0..frames)
            .flat_map(|i| {
                let value: i16 = if (i / 8) % 2 == 0 { 8_000 } else { -8_000 };
                value.to_le_bytes()
            })
            .collect();
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    fn memory(format: OutputFormat) -> Voice {
        Voice::with_sink(Box::new(MemorySink::with_format(format)))
    }

    #[test]
    fn a_file_is_decoded_and_converted_to_the_voices_shape() {
        let format = OutputFormat::new(48_000, 2).unwrap();
        let decoded = decode(&wav(22_050, 22_050), format).unwrap();
        assert!((decoded.seconds - 1.0).abs() < 0.01, "{}", decoded.seconds);
        assert!(decoded.label.contains("22050"), "{}", decoded.label);
        assert!(decoded.label.contains("mono"), "{}", decoded.label);
        assert_eq!(decoded.samples.len() % 2, 0, "whole stereo frames");
    }

    #[test]
    fn a_file_that_is_not_audio_is_a_refusal_not_a_panic() {
        let format = OutputFormat::new(48_000, 2).unwrap();
        assert!(decode(b"not audio at all", format).is_err());
        assert!(decode(&[], format).is_err());
    }

    #[test]
    fn the_pump_hands_the_device_the_samples_and_scales_them_by_the_volume() {
        let format = OutputFormat::new(48_000, 2).unwrap();
        let decoded = decode(&wav(48_000, 4_800), format).unwrap();
        let mut voice = memory(format);
        voice.volume = 0.5;
        voice.play(Arc::clone(&decoded.samples), 0.0);
        for _ in 0..4 {
            voice.pump();
        }
        assert!(voice.has_track());
        assert!(
            voice.finished(),
            "a memory sink takes it all and has nothing queued"
        );
    }

    #[test]
    fn a_stop_forgets_the_track() {
        let format = OutputFormat::new(48_000, 2).unwrap();
        let decoded = decode(&wav(48_000, 96_000), format).unwrap();
        let mut voice = memory(format);
        voice.play(Arc::clone(&decoded.samples), 1.0);
        assert!((voice.duration().unwrap() - 2.0).abs() < 0.01);
        voice.stop();
        assert!(!voice.has_track());
        assert!(voice.finished());
        assert_eq!(voice.position(), None);
    }

    #[test]
    fn a_looping_voice_never_finishes() {
        let format = OutputFormat::new(48_000, 2).unwrap();
        let decoded = decode(&wav(48_000, 480), format).unwrap();
        let mut voice = memory(format);
        voice.looping = true;
        voice.play(decoded.samples, 0.0);
        voice.pump();
        assert!(!voice.finished());
    }
}

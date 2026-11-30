// SPDX-License-Identifier: GPL-3.0-or-later
//! The sink abstraction: where the rendered samples go, and how a device is found.
//!
//! A [`Sink`] is the whole device surface the playback front knows: a name, the
//! [`OutputFormat`] it wants, a `write` of interleaved `i16`, and a `finish`. Everything above
//! it — the decode, the positional rule, the channel/rate conversion — is device-free, which is
//! what lets a headless build and every test run without a sound card: they use [`MemorySink`],
//! a sink that records what it was handed and plays nothing.
//!
//! The real device ([`crate::device`], feature `device`) is one implementation of this trait.
//! Nothing else in the crate knows cpal exists.

use sf_core::error::{Error, ErrorKind, R};

use crate::decode::DecodedAudio;
use crate::playback::{self, Listener, OutputFormat, PositionalRule, RenderReport, Source};

/// A place interleaved `i16` frames can be sent.
///
/// The samples handed to [`Sink::write`] are in [`Sink::format`]; a sink never resamples or
/// re-gains them itself — any conversion is [`crate::playback::render`]'s, and it is reported.
pub trait Sink {
    /// The device's or sink's name, for the report.
    fn name(&self) -> &str;

    /// The shape [`Sink::write`] expects.
    fn format(&self) -> OutputFormat;

    /// The sample type the underlying device consumes after this trait's `i16` handoff, for the
    /// report. `"i16"` means no further conversion.
    fn sample_format(&self) -> &'static str;

    /// Accept interleaved `i16` frames. Returns how many frames were accepted.
    fn write(&mut self, samples: &[i16]) -> R<usize>;

    /// Frames handed to the sink that the device has not consumed yet (`None` when the sink cannot
    /// say). With the frames written so far this gives the playback position: the audio clock a
    /// video follows.
    fn queued_frames(&self) -> Option<u64> {
        None
    }

    /// Called once after the last [`Sink::write`]: flush and, for a device, wait for the buffer
    /// to drain so the sound is heard before the caller returns.
    fn finish(&mut self) -> R<()>;
}

/// What a play path did, whether the sink was a device or memory.
#[derive(Clone, Debug)]
pub struct PlayReport {
    /// The sink's name.
    pub sink: String,
    /// The sample type beyond the `i16` handoff (`"i16"` = none).
    pub sample_format: String,
    /// The shape the samples were handed over at.
    pub format: OutputFormat,
    /// Frames the sink accepted.
    pub accepted: usize,
    /// What the render did (the exactness statement lives here).
    pub render: RenderReport,
}

/// A sink that records what it was handed and plays nothing.
///
/// This is the headless path (`audio.play` with `device: false`) and the sink every test uses, so
/// "the exact decoded samples reach the device" is asserted without a device.
pub struct MemorySink {
    name: String,
    format: OutputFormat,
    samples: Vec<i16>,
    finished: bool,
    capacity: usize,
}

impl MemorySink {
    /// A memory sink that will accept at most `capacity` samples; beyond that it refuses, so a
    /// run cannot grow without bound.
    pub fn new(format: OutputFormat, capacity: usize) -> Self {
        Self {
            name: "memory".to_string(),
            format,
            samples: Vec::new(),
            finished: false,
            capacity,
        }
    }

    /// A memory sink with the default capacity (10 minutes of 48 kHz stereo).
    pub fn with_format(format: OutputFormat) -> Self {
        Self::new(format, 48_000 * 2 * 600)
    }

    /// Everything the sink was handed, in order.
    pub fn samples(&self) -> &[i16] {
        &self.samples
    }

    /// Frames accepted.
    pub fn frames(&self) -> u64 {
        let channels = usize::from(self.format.channels).max(1);
        u64::try_from(self.samples.len() / channels).unwrap_or(u64::MAX)
    }

    pub fn finished(&self) -> bool {
        self.finished
    }
}

impl Sink for MemorySink {
    fn name(&self) -> &str {
        &self.name
    }

    fn format(&self) -> OutputFormat {
        self.format
    }

    fn sample_format(&self) -> &'static str {
        "i16"
    }

    fn write(&mut self, samples: &[i16]) -> R<usize> {
        let after = self.samples.len().saturating_add(samples.len());
        if after > self.capacity {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "memory sink: {} samples would exceed its {}-sample capacity",
                after, self.capacity
            )));
        }
        self.samples.extend_from_slice(samples);
        Ok(samples.len() / usize::from(self.format.channels).max(1))
    }

    fn finish(&mut self) -> R<()> {
        self.finished = true;
        Ok(())
    }
}

/// Render a decoded cue and hand it to a sink. The one play path both the device and the memory
/// sink use, so the two cannot drift.
pub fn play_into(
    sink: &mut dyn Sink,
    audio: &DecodedAudio,
    source: Option<&Source>,
    listener: Option<&Listener>,
    rule: PositionalRule,
) -> R<PlayReport> {
    let format = sink.format();
    let rendered = playback::render(
        audio,
        &playback::RenderOptions {
            format,
            source,
            listener,
            rule,
        },
    )?;
    let accepted = sink.write(&rendered.samples)?;
    sink.finish()?;
    Ok(PlayReport {
        sink: sink.name().to_string(),
        sample_format: sink.sample_format().to_string(),
        format,
        accepted,
        render: rendered.report,
    })
}

/// The result of looking for the machine's default output device.
///
/// `sink` is `None` when there is no device — and then `reason` says why, in words a report can
/// print. This is the "skip loudly" surface: a caller that finds no sink must carry the reason,
/// never silently do nothing.
pub struct OutputProbe {
    pub sink: Option<Box<dyn Sink>>,
    pub reason: String,
}

impl OutputProbe {
    /// A probe that found nothing, with the reason.
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            sink: None,
            reason: reason.into(),
        }
    }

    /// True when a device was found.
    pub fn is_available(&self) -> bool {
        self.sink.is_some()
    }

    /// The device name, when one was found.
    pub fn name(&self) -> Option<&str> {
        self.sink.as_ref().map(|sink| sink.name())
    }

    /// The sample type beyond the `i16` handoff, when a device was found.
    pub fn sample_format(&self) -> Option<&'static str> {
        self.sink.as_ref().map(|sink| sink.sample_format())
    }

    /// The shape the sink will accept, when a device was found.
    pub fn format(&self) -> Option<OutputFormat> {
        self.sink.as_ref().map(|sink| sink.format())
    }
}

/// Look for a default output device that can accept `format`.
///
/// With the `device` feature this asks cpal; without it, the reason says so. The reason is always
/// non-empty when there is no sink and empty when there is — `tests/playback.rs` asserts that
/// invariant so a future refactor cannot quietly drop the explanation.
pub fn probe_default_output(format: OutputFormat) -> OutputProbe {
    #[cfg(feature = "device")]
    {
        match crate::device::open(format) {
            Ok(sink) => OutputProbe {
                sink: Some(sink),
                reason: String::new(),
            },
            Err(reason) => OutputProbe::unavailable(reason),
        }
    }
    #[cfg(not(feature = "device"))]
    {
        let _ = format;
        OutputProbe::unavailable(
            "this build has no device layer (feature `device` is off); \
             decode and capture still work",
        )
    }
}

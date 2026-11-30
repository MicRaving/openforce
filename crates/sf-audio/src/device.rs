// SPDX-License-Identifier: GPL-3.0-or-later
//! The real device layer (feature `device`): cpal behind the [`Sink`] abstraction.
//!
//! Owner decision D7 (`docs/DECISIONS.md`) fixes the stack as `symphonia` for decode plus one
//! device crate; this module is that one crate. `cpal` was picked over `rodio` and `kira`
//! because it is the lowest of the three: it hands over the device's own output buffer and does
//! no mixing, resampling or gain of its own, so the samples [`Sink::write`] receives are the
//! samples the device consumes (after at most the sample-type step this module names). `rodio`
//! and `kira` both build on `cpal` and interpose exactly the mixer/effect layer that D19 says is
//! not owed.
//!
//! # What conversion happens here, and what does not
//!
//! `open` first asks the device for a config that matches the cue's shape **in `i16`**. When one
//! exists, the sink's format is the cue's format and the samples are copied straight into the
//! device buffer with no arithmetic at all. When none exists, the device's default config is
//! used, the sink's format becomes that config's shape, and [`crate::playback::render`] does the
//! (stated) rate/channel conversion before the handoff. A device whose sample type is `f32` or
//! `u16` gets one more step inside the callback, and [`Sink::sample_format`] reports it.
//!
//! No `unsafe` is written here: cpal owns the platform FFI (`AGENTS.md` section 3, "Every number comes from the game data or an engine address",
//! `docs/ARCHITECTURE.md` §9 — "no unsafe outside audited FFI shims (device/audio libraries)").

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    SampleFormat, SampleRate, StreamConfig, SupportedStreamConfig, SupportedStreamConfigRange,
};
use sf_core::error::{Error, ErrorKind, R};

use crate::playback::OutputFormat;
use crate::sink::Sink;

/// The most samples that may sit queued for the device, so a caller cannot grow memory without
/// bound (ten minutes of 48 kHz stereo).
const MAX_QUEUED_SAMPLES: usize = 48_000 * 2 * 600;

/// The most a `finish` will wait for the buffer to drain, after the cue's own duration.
const DRAIN_SLACK: Duration = Duration::from_secs(2);

/// The shared handoff buffer between the caller and the device's callback thread.
struct Queue {
    samples: VecDeque<i16>,
    done: bool,
}

impl Queue {
    fn new() -> Self {
        Self {
            samples: VecDeque::new(),
            done: false,
        }
    }
}

/// Lock the queue, recovering from a poisoned mutex rather than panicking in an audio callback.
fn lock(queue: &Mutex<Queue>) -> std::sync::MutexGuard<'_, Queue> {
    match queue.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Fill an `i16` device buffer from the queue; silence when it runs dry.
fn fill_i16(queue: &Mutex<Queue>, out: &mut [i16]) {
    let mut guard = lock(queue);
    for slot in out.iter_mut() {
        *slot = guard.samples.pop_front().unwrap_or(0);
    }
}

/// Fill an `f32` device buffer from the queue, converting `i16` to `[-1, 1)`.
fn fill_f32(queue: &Mutex<Queue>, out: &mut [f32]) {
    let mut guard = lock(queue);
    for slot in out.iter_mut() {
        *slot = f32::from(guard.samples.pop_front().unwrap_or(0)) / 32_768.0;
    }
}

/// Fill a `u16` device buffer from the queue, converting `i16` by the `+32768` bias.
fn fill_u16(queue: &Mutex<Queue>, out: &mut [u16]) {
    let mut guard = lock(queue);
    for slot in out.iter_mut() {
        let value = i32::from(guard.samples.pop_front().unwrap_or(0)) + 32_768;
        *slot = u16::try_from(value).unwrap_or(32_768);
    }
}

/// A [`Sink`] backed by the machine's default output device.
pub struct CpalSink {
    name: String,
    format: OutputFormat,
    sample_format: &'static str,
    queue: Arc<Mutex<Queue>>,
    errors: Arc<Mutex<Vec<String>>>,
    stream: cpal::Stream,
}

impl CpalSink {
    /// How long `finish` should wait for what is still queued to be heard.
    fn drain_timeout(&self) -> Duration {
        let queued = lock(&self.queue).samples.len();
        let channels = usize::from(self.format.channels).max(1);
        let frames = u64::try_from(queued / channels).unwrap_or(u64::MAX);
        let seconds = frames / u64::from(self.format.sample_rate.max(1));
        Duration::from_secs(seconds.min(600)).saturating_add(DRAIN_SLACK)
    }
}

impl Sink for CpalSink {
    fn name(&self) -> &str {
        &self.name
    }

    fn format(&self) -> OutputFormat {
        self.format
    }

    fn sample_format(&self) -> &'static str {
        self.sample_format
    }

    fn write(&mut self, samples: &[i16]) -> R<usize> {
        let mut guard = lock(&self.queue);
        if guard.samples.len().saturating_add(samples.len()) > MAX_QUEUED_SAMPLES {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "device {}: {} queued samples would exceed the {MAX_QUEUED_SAMPLES} bound",
                self.name,
                guard.samples.len().saturating_add(samples.len())
            )));
        }
        guard.samples.extend(samples.iter().copied());
        drop(guard);
        Ok(samples.len() / usize::from(self.format.channels).max(1))
    }

    fn queued_frames(&self) -> Option<u64> {
        let queued = lock(&self.queue).samples.len();
        let channels = usize::from(self.format.channels).max(1);
        u64::try_from(queued / channels).ok()
    }

    fn finish(&mut self) -> R<()> {
        lock(&self.queue).done = true;
        let deadline = Instant::now() + self.drain_timeout();
        loop {
            if lock(&self.queue).samples.is_empty() || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // A paused stream stops consuming; the process is about to move on either way.
        let _ = self.stream.pause();
        if let Ok(errors) = self.errors.lock() {
            if let Some(first) = errors.first() {
                return Err(
                    Error::new(ErrorKind::Io).context(format!("device {}: {first}", self.name))
                );
            }
        }
        Ok(())
    }
}

/// Choose the config to build the stream with.
///
/// Preference order, best first — each step removes a conversion the render would otherwise have
/// to do:
///
/// 1. an `i16` config at exactly the requested rate and channels (no conversion anywhere);
/// 2. any sample-type config at exactly the requested rate and channels (the render is exact;
///    only the callback's `i16` → device-sample-type step remains, reported by
///    [`Sink::sample_format`]);
/// 3. any config at the requested rate (the render remixes channels but does not resample);
/// 4. the device's default config (the render does whatever the report then says).
///
/// `Ok(true)` means the config's shape equals `want`, so [`Sink::format`] can be `want`.
fn choose_config(
    device: &cpal::Device,
    want: OutputFormat,
) -> Result<(SupportedStreamConfig, bool), String> {
    // The device's own mix format first: when it already has the shape asked for, it is the
    // config every other client of the endpoint uses, and reading it is one call. Enumerating
    // the supported ranges (`supported_output_configs`) costs the cutscene 0.1-0.65 s on this
    // machine (video21's measurement) and would pick the same shape.
    let default = device.default_output_config().ok();
    if let Some(config) = default.clone() {
        if config.sample_rate().0 == want.sample_rate && config.channels() == want.channels {
            return Ok((config, true));
        }
    }
    let ranges: Vec<SupportedStreamConfigRange> = match device.supported_output_configs() {
        Ok(iter) => iter.collect(),
        Err(_) => Vec::new(),
    };
    let supports = |range: &SupportedStreamConfigRange, rate: u32| {
        range.min_sample_rate().0 <= rate && rate <= range.max_sample_rate().0
    };
    let at_want = SampleRate(want.sample_rate);

    // 1. i16 at the requested rate and channels.
    for range in &ranges {
        if range.sample_format() == SampleFormat::I16
            && range.channels() == want.channels
            && supports(range, want.sample_rate)
        {
            if let Some(config) = range.try_with_sample_rate(at_want) {
                return Ok((config, true));
            }
        }
    }
    // 2. any sample type at the requested rate and channels.
    for range in &ranges {
        if range.channels() == want.channels && supports(range, want.sample_rate) {
            if let Some(config) = range.try_with_sample_rate(at_want) {
                return Ok((config, true));
            }
        }
    }
    // 3. any sample type at the requested rate, fewest channels.
    let mut best: Option<SupportedStreamConfigRange> = None;
    for range in &ranges {
        if supports(range, want.sample_rate) {
            let better = best
                .as_ref()
                .map(|current| range.channels() < current.channels())
                .unwrap_or(true);
            if better {
                best = Some(*range);
            }
        }
    }
    if let Some(range) = best {
        if let Some(config) = range.try_with_sample_rate(at_want) {
            return Ok((config, false));
        }
    }
    // 4. the device's default config.
    let fallback = device
        .default_output_config()
        .map_err(|e| format!("cpal: the device has no default output config: {e}"))?;
    Ok((fallback, false))
}

/// Open the default output device, ready to accept `format`, or return why it could not.
///
/// The returned sink's [`Sink::format`] is the shape to hand it; when it differs from `format`
/// the caller's render converts, and the report says so.
pub fn open(format: OutputFormat) -> Result<Box<dyn Sink>, String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "cpal: the default host reports no output device".to_string())?;
    let name = device
        .name()
        .unwrap_or_else(|_| "<unnamed output device>".to_string());
    let (config, shape_exact) = choose_config(&device, format)?;
    let sink_format = if shape_exact {
        format
    } else {
        OutputFormat::new(config.sample_rate().0, config.channels())
            .map_err(|e| format!("cpal: device {name}: {e}"))?
    };
    let sample_format = config.sample_format();
    let stream_config: StreamConfig = config.config();

    let queue = Arc::new(Mutex::new(Queue::new()));
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let error_slot = Arc::clone(&errors);
    let error_fn = move |err: cpal::StreamError| {
        if let Ok(mut slot) = error_slot.lock() {
            slot.push(err.to_string());
        }
    };

    let stream = match sample_format {
        SampleFormat::I16 => {
            let queue = Arc::clone(&queue);
            device.build_output_stream::<i16, _, _>(
                &stream_config,
                move |out, _| fill_i16(&queue, out),
                error_fn,
                None,
            )
        }
        SampleFormat::F32 => {
            let queue = Arc::clone(&queue);
            device.build_output_stream::<f32, _, _>(
                &stream_config,
                move |out, _| fill_f32(&queue, out),
                error_fn,
                None,
            )
        }
        SampleFormat::U16 => {
            let queue = Arc::clone(&queue);
            device.build_output_stream::<u16, _, _>(
                &stream_config,
                move |out, _| fill_u16(&queue, out),
                error_fn,
                None,
            )
        }
        other => return Err(format!("cpal: device {name} wants sample format {other}")),
    }
    .map_err(|e| format!("cpal: could not build an output stream on {name}: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("cpal: could not start the stream on {name}: {e}"))?;

    let sample_format = match sample_format {
        SampleFormat::I16 => "i16",
        SampleFormat::F32 => "f32",
        SampleFormat::U16 => "u16",
        _ => "other",
    };
    Ok(Box::new(CpalSink {
        name,
        format: sink_format,
        sample_format,
        queue,
        errors,
        stream,
    }))
}

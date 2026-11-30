// SPDX-License-Identifier: GPL-3.0-or-later
//! The cpal output backend (feature `device`): the device's callback pulls frames from the shared
//! mixer. The mixer runs at the device's rate; when the default output device changes to one whose
//! mix rate differs (audio20), the callback resamples so every voice keeps its own position.
//!
//! The stream handle is not `Send` on every platform, so a [`crate::SoundSystem`] built with a
//! device stays on the thread that created it (the game's main thread).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use sf_core::error::{Error, ErrorKind, R};

use crate::mixer::Mixer;
use crate::system::lock;

/// Frames mixed per pass inside the callback (the callback loops for larger buffers).
const CHUNK_FRAMES: usize = 2048;

/// What the output stream has done since it started (audio17): the proof the device pulls the mixer
/// and what level it was given, read by the game's log and by the installed-layout probe.
#[derive(Debug, Default)]
pub struct DeviceStats {
    callbacks: AtomicU64,
    completed: AtomicU64,
    rendered: AtomicU64,
    frames: AtomicU64,
    /// The loudest sample the callbacks wrote, as a 1/1000 fraction of full scale.
    peak_milli: AtomicU32,
    error: Mutex<Option<String>>,
}

/// A copy of [`DeviceStats`] at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceReport {
    /// How often the device asked for samples.
    pub callbacks: u64,
    /// Frames mixed for it.
    pub frames: u64,
    /// The loudest sample written, 0..=1.
    pub peak: f32,
    /// Callbacks that ran to their end, and render passes done.
    pub completed: u64,
    /// Render passes done.
    pub rendered: u64,
    /// The device's own error text, once it reported one.
    pub error: Option<String>,
}

impl DeviceStats {
    fn report(&self) -> DeviceReport {
        DeviceReport {
            callbacks: self.callbacks.load(Ordering::Relaxed),
            frames: self.frames.load(Ordering::Relaxed),
            peak: self.peak_milli.load(Ordering::Relaxed) as f32 / 1000.0,
            completed: self.completed.load(Ordering::Relaxed),
            rendered: self.rendered.load(Ordering::Relaxed),
            error: self.error.lock().ok().and_then(|e| e.clone()),
        }
    }
}

/// A running output stream, as the watchdog sees it ([`crate::watch`]): whether it reported an
/// error and what it pulled.
pub trait OutputHandle {
    /// Whether the device reported an error since it started.
    fn has_failed(&self) -> bool;

    /// The stream's counters since it started.
    fn report(&self) -> DeviceReport;
}

/// A stream that was opened: its identity (for following the default output device), its
/// description for the log, its rate, and the handle the watchdog watches.
pub struct OpenStream {
    /// The device's name, compared with the default device's name while the sound plays.
    pub id: String,
    /// Name, rate, channels and sample type, for the log.
    pub description: String,
    /// The device's rate, for the liveness proof (`frames` against elapsed time).
    pub rate: u32,
    /// The running stream.
    pub handle: Box<dyn OutputHandle>,
}

/// The platform's output devices, as the watchdog uses them: a way to open the current default and
/// a cheap way to ask which device that is. The game uses [`CpalBackend`]; the tests in
/// [`crate::watch`] use a scripted one.
pub trait OutputBackend {
    /// Open the current default output device, mixing from `mixer`.
    fn open(&mut self, mixer: Arc<Mutex<Mixer>>) -> R<OpenStream>;

    /// The default output device's name, if there is one (no stream is opened, no stream is
    /// touched: this is asked while the sound plays, to notice a device switch).
    fn default_id(&mut self) -> Option<String>;
}

/// The cpal backend: every open probes the Windows default output device again, so a headset that
/// was taken off, switched off or plugged in is followed without restarting the game.
pub struct CpalBackend;

impl OutputBackend for CpalBackend {
    fn open(&mut self, mixer: Arc<Mutex<Mixer>>) -> R<OpenStream> {
        let (probed, _rate) = probe()?;
        Ok(DeviceOutput::start(probed, mixer)?.into_open())
    }

    fn default_id(&mut self) -> Option<String> {
        cpal::default_host()
            .default_output_device()
            .and_then(|device| device.name().ok())
    }
}

/// A running output stream.
pub struct DeviceOutput {
    /// The device's name, and its name with rate/channels/format for the log.
    id: String,
    description: String,
    /// The device's rate (not the mixer's when the callback resamples).
    rate: u32,
    _stream: Stream,
    failed: Arc<AtomicBool>,
    stats: Arc<DeviceStats>,
}

impl DeviceOutput {
    /// Whether the device reported an error since it started.
    pub fn has_failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    /// The stream's counters since it started.
    pub fn report(&self) -> DeviceReport {
        self.stats.report()
    }

    /// What was opened, for the log.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// The same stream, as the watchdog holds it.
    pub fn into_open(self) -> OpenStream {
        let id = self.id.clone();
        let description = self.description.clone();
        OpenStream {
            id,
            description,
            rate: self.rate,
            handle: Box::new(self),
        }
    }
}

impl OutputHandle for DeviceOutput {
    fn has_failed(&self) -> bool {
        DeviceOutput::has_failed(self)
    }

    fn report(&self) -> DeviceReport {
        DeviceOutput::report(self)
    }
}

/// A chosen device and its configuration.
pub struct Probed {
    device: cpal::Device,
    config: StreamConfig,
    format: SampleFormat,
}

impl Probed {
    /// The device's name, as the Windows device list reports it.
    pub fn name(&self) -> String {
        cpal::traits::DeviceTrait::name(&self.device)
            .unwrap_or_else(|_| "<unnamed output device>".to_string())
    }

    /// The device's name, rate, channel count and sample type, for the log.
    pub fn describe(&self) -> String {
        format!(
            "{}, {} Hz, {} ch, {:?}",
            self.name(),
            self.config.sample_rate.0,
            self.config.channels,
            self.format
        )
    }
}

fn io_err(what: &str, e: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Io).context(format!("{what}: {e}"))
}

/// Open the default output device and read its default configuration. Returns the probed device
/// and the sample rate the mixer should run at.
pub fn probe() -> R<(Probed, u32)> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| Error::new(ErrorKind::Io).context("no default audio output device"))?;
    let supported = device
        .default_output_config()
        .map_err(|e| io_err("default output config", e))?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let rate = config.sample_rate.0;
    Ok((
        Probed {
            device,
            config,
            format,
        },
        rate,
    ))
}

/// The callback's work: render the mixer into a device buffer.
///
/// At the device's own rate the mixer writes straight into the buffer (the path the game starts
/// with). When a later default device runs at another rate (audio20: 44.1 kHz speakers after a
/// 48 kHz headset) the mixer must keep *its* rate - it holds the playing voices and their
/// positions - so the callback renders at the mixer's rate and linearly resamples to the device,
/// the same interpolation the mixer uses to resample a clip.
struct Feeder {
    mixer: Arc<Mutex<Mixer>>,
    stats: Arc<DeviceStats>,
    channels: usize,
    /// A persistent scratch for the direct path, and the resampled stereo pair.
    scratch: Vec<f32>,
    stereo: Vec<f32>,
    /// Mixer frames per device frame; `None` when both rates are equal.
    step: Option<f64>,
    resample: Resample,
}

impl Feeder {
    fn new(
        mixer: Arc<Mutex<Mixer>>,
        stats: Arc<DeviceStats>,
        channels: usize,
        mixer_rate: u32,
        device_rate: u32,
    ) -> Self {
        let step = (mixer_rate != device_rate && mixer_rate > 0 && device_rate > 0)
            .then(|| f64::from(mixer_rate) / f64::from(device_rate));
        Self {
            mixer,
            stats,
            channels,
            scratch: vec![0.0; CHUNK_FRAMES * 2],
            stereo: Vec::new(),
            step,
            resample: Resample::default(),
        }
    }

    fn feed<T>(&mut self, out: &mut [T])
    where
        T: SizedSample + FromSample<f32>,
    {
        let channels = self.channels.max(1);
        self.stats.callbacks.fetch_add(1, Ordering::Relaxed);
        self.stats
            .frames
            .fetch_add((out.len() / channels) as u64, Ordering::Relaxed);
        match self.step {
            None => self.fill_direct(out),
            Some(step) => self.fill_resampled(out, step),
        }
        self.stats.completed.fetch_add(1, Ordering::Relaxed);
    }

    fn fill_direct<T>(&mut self, out: &mut [T])
    where
        T: SizedSample + FromSample<f32>,
    {
        let channels = self.channels.max(1);
        for chunk in out.chunks_mut(CHUNK_FRAMES * channels) {
            let frames = chunk.len() / channels;
            let used = frames * 2;
            if let Some(buf) = self.scratch.get_mut(..used) {
                // One lock for both the layout and the render: the `SpeakerType` row may change
                // the layout while the audio thread runs.
                let layout = {
                    let mut guard = lock(&self.mixer);
                    let layout = guard.output_layout();
                    guard.render(buf);
                    layout
                };
                self.stats.rendered.fetch_add(1, Ordering::Relaxed);
                let peak = buf.iter().fold(0.0f32, |m, s| m.max(s.abs()));
                self.stats
                    .peak_milli
                    .fetch_max((peak * 1000.0) as u32, Ordering::Relaxed);
                for (i, frame) in chunk.chunks_mut(channels).enumerate() {
                    let l = buf.get(i * 2).copied().unwrap_or(0.0);
                    let r = buf.get(i * 2 + 1).copied().unwrap_or(0.0);
                    let spread = layout.distribute(l, r);
                    for (c, slot) in frame.iter_mut().enumerate() {
                        // A mono device hears the downmix; a device with more channels than the
                        // layout leaves the layout's unused channels (the LFE) silent.
                        let v = match (channels, c) {
                            (1, _) => (l + r) * 0.5,
                            _ => spread.get(c).copied().flatten().unwrap_or(0.0),
                        };
                        *slot = T::from_sample(v);
                    }
                }
            } else {
                for s in chunk.iter_mut() {
                    *s = T::EQUILIBRIUM;
                }
            }
        }
    }

    fn fill_resampled<T>(&mut self, out: &mut [T], step: f64)
    where
        T: SizedSample + FromSample<f32>,
    {
        let channels = self.channels.max(1);
        let frames = out.len() / channels;
        self.stereo.clear();
        self.stereo.resize(frames * 2, 0.0);
        let mixer = Arc::clone(&self.mixer);
        let stats = Arc::clone(&self.stats);
        let stereo = &mut self.stereo;
        self.resample.pull(
            frames,
            step,
            |buf| {
                lock(&mixer).render(buf);
                stats.rendered.fetch_add(1, Ordering::Relaxed);
            },
            stereo,
        );
        let peak = stereo.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        self.stats
            .peak_milli
            .fetch_max((peak * 1000.0) as u32, Ordering::Relaxed);
        let layout = lock(&self.mixer).output_layout();
        for (i, frame) in out.chunks_mut(channels).enumerate() {
            let l = stereo.get(i * 2).copied().unwrap_or(0.0);
            let r = stereo.get(i * 2 + 1).copied().unwrap_or(0.0);
            let spread = layout.distribute(l, r);
            for (c, slot) in frame.iter_mut().enumerate() {
                let v = match (channels, c) {
                    (1, _) => (l + r) * 0.5,
                    _ => spread.get(c).copied().flatten().unwrap_or(0.0),
                };
                *slot = T::from_sample(v);
            }
        }
    }
}

/// Linear interpolation from the mixer's rate to the device's, across callbacks: `buf` keeps the
/// mixer frames not yet consumed and `pos` the fractional read position in frames.
#[derive(Debug, Default)]
struct Resample {
    buf: Vec<f32>,
    pos: f64,
}

impl Resample {
    fn frame(&self, index: usize) -> (f32, f32) {
        let base = index.saturating_mul(2);
        (
            self.buf.get(base).copied().unwrap_or(0.0),
            self.buf.get(base.saturating_add(1)).copied().unwrap_or(0.0),
        )
    }

    /// Produce `frames` stereo frames of `out`, pulling mixer frames from `render` when needed.
    fn pull(
        &mut self,
        frames: usize,
        step: f64,
        mut render: impl FnMut(&mut [f32]),
        out: &mut [f32],
    ) {
        if frames == 0 || !step.is_finite() || step <= 0.0 {
            out.fill(0.0);
            return;
        }
        // The last output frame reads between `floor(pos)` and the frame after it.
        let need = ((self.pos + step * frames as f64).floor() as usize).saturating_add(2);
        let have = self.buf.len() / 2;
        if need > have {
            self.buf.resize(need * 2, 0.0);
            if let Some(tail) = self.buf.get_mut(have * 2..) {
                render(tail);
            }
        }
        for i in 0..frames {
            let index = self.pos.floor();
            let at = index as usize;
            let frac = (self.pos - index) as f32;
            let (l0, r0) = self.frame(at);
            let (l1, r1) = self.frame(at.saturating_add(1));
            if let Some(slot) = out.get_mut(i * 2) {
                *slot = l0 + (l1 - l0) * frac;
            }
            if let Some(slot) = out.get_mut(i * 2 + 1) {
                *slot = r0 + (r1 - r0) * frac;
            }
            self.pos += step;
        }
        let consumed = (self.pos.floor().max(0.0) as usize).saturating_mul(2);
        let drop = consumed.min(self.buf.len());
        self.buf.drain(..drop);
        self.pos -= (drop / 2) as f64;
    }
}

fn build<T>(
    probed: &Probed,
    mixer: Arc<Mutex<Mixer>>,
    failed: Arc<AtomicBool>,
    stats: Arc<DeviceStats>,
) -> R<Stream>
where
    T: SizedSample + FromSample<f32> + Send + 'static,
{
    let channels = usize::from(probed.config.channels);
    let mixer_rate = lock(&mixer).sample_rate();
    let mut feeder = Feeder::new(
        mixer,
        stats,
        channels,
        mixer_rate,
        probed.config.sample_rate.0,
    );
    let errors = Arc::clone(&failed);
    let reported = Arc::clone(&feeder.stats);
    probed
        .device
        .build_output_stream(
            &probed.config,
            move |out: &mut [T], _| feeder.feed(out),
            move |e| {
                if let Ok(mut slot) = reported.error.lock() {
                    *slot = Some(e.to_string());
                }
                errors.store(true, Ordering::Relaxed);
            },
            None,
        )
        .map_err(|e| io_err("build output stream", e))
}

impl DeviceOutput {
    /// Start the stream, pulling from `mixer`.
    pub fn start(probed: Probed, mixer: Arc<Mutex<Mixer>>) -> R<Self> {
        let id = probed.name();
        let description = probed.describe();
        let rate = probed.config.sample_rate.0;
        let failed = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(DeviceStats::default());
        let f = Arc::clone(&failed);
        let s = Arc::clone(&stats);
        let stream = match probed.format {
            SampleFormat::F32 => build::<f32>(&probed, mixer, f, s)?,
            SampleFormat::I16 => build::<i16>(&probed, mixer, f, s)?,
            SampleFormat::U16 => build::<u16>(&probed, mixer, f, s)?,
            other => {
                return Err(Error::new(ErrorKind::Unsupported)
                    .context(format!("output sample format {other:?}")))
            }
        };
        stream.play().map_err(|e| io_err("start stream", e))?;
        Ok(Self {
            id,
            description,
            rate,
            _stream: stream,
            failed,
            stats,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Opens the real device when there is one; a machine without audio skips.
    #[test]
    fn the_default_device_opens_when_present() {
        match probe() {
            Ok((_, rate)) => assert!(rate >= 8_000),
            Err(e) => eprintln!("SKIP the_default_device_opens_when_present: {e}"),
        }
    }

    /// A constant mixer signal stays constant through the resampler, whatever the rate pair.
    #[test]
    fn the_resampler_keeps_a_constant_signal() {
        for (mixer_rate, device_rate) in [(48_000u32, 44_100u32), (44_100, 48_000)] {
            let mut r = Resample::default();
            let step = f64::from(mixer_rate) / f64::from(device_rate);
            let mut out = vec![0.0f32; 480 * 2];
            for _ in 0..10 {
                r.pull(
                    480,
                    step,
                    |buf| {
                        for s in buf.iter_mut() {
                            *s = 0.25;
                        }
                    },
                    &mut out,
                );
                for s in &out {
                    assert!((*s - 0.25).abs() < 1e-6, "{s} is not the constant 0.25");
                }
            }
        }
    }

    /// The resampler consumes the mixer at the rate ratio: 1 s of device frames pulls 1 s of mixer
    /// frames, so a voice's position does not drift across a device change.
    #[test]
    fn the_resampler_pulls_one_second_for_one_second() {
        let mut r = Resample::default();
        let mut pulled = 0usize;
        let mut out = vec![0.0f32; 441 * 2];
        for _ in 0..10 {
            // 0.9 s of device frames at 48 kHz with the mixer at 44.1 kHz.
            r.pull(
                441,
                44_100.0 / 48_000.0,
                |buf| {
                    pulled += buf.len() / 2;
                    for (i, s) in buf.iter_mut().enumerate() {
                        *s = if i % 2 == 0 { 1.0 } else { -1.0 };
                    }
                },
                &mut out,
            );
        }
        // 4 410 device frames at 48 kHz are 4 051.7 mixer frames at 44.1 kHz; the resampler keeps
        // two frames of lookahead in `buf`, so the render count may be a couple of frames ahead.
        let expected = 4_410.0 / 48_000.0 * 44_100.0;
        let got = pulled as f64;
        assert!(
            (got - expected).abs() <= 3.0,
            "pulled {got} mixer frames for {expected} expected"
        );
    }
}

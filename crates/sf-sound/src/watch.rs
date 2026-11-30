// SPDX-License-Identifier: GPL-3.0-or-later
//! The output stream's watchdog (audio17, rewritten in audio20).
//!
//! Windows can take the output device away while the game runs: a Bluetooth headset is switched
//! off or taken off (WASAPI answers `The requested device is no longer available. For example, it
//! has been unplugged.`, the owner's log of 2026-11-24 at 340 s), the user picks another default
//! device, or a device is unplugged. A stream can also keep reporting "playing" while its callback
//! never runs again (the same log: four opens on one device delivered one callback each).
//!
//! Rules (ours - the original's Miles layer hides all of this, see `docs/spec/SOUND-01.md`
//! SOUND-01-20):
//!
//! * A stream that reported an error, or whose callback has not moved for [`STALL_AFTER`], is
//!   dead: it is dropped and the default output is opened again.
//! * Opening again never stops for the session: attempts back off from [`FIRST_RETRY`] to
//!   [`MAX_RETRY`] and go on, because a headset that was switched off may come back ten minutes
//!   later. A stream that opens and then delivers nothing counts as an attempt that did not work
//!   (the device of the 2026-11-24 log opened four times and played one callback each).
//! * A reopened stream counts as playing only once it really pulls: it must have run for
//!   [`PROVE_AFTER`] and delivered at least half the frames its rate implies. A stream that
//!   reports "playing" and delivers one callback is still lost.
//! * While the sound plays, the default output device is looked at every [`DEFAULT_POLL`]; a new
//!   default (the user switched devices) is opened on the spot.
//! * Losing and regaining the sound are log lines (the owner reads the session log), and the
//!   silence the mixer did not render is reported once ([`DeviceGuard::take_resume_gap_ms`]) so
//!   the caller can drop the one-shots queued meanwhile.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::device::{DeviceReport, OpenStream, OutputBackend};
use crate::mixer::Mixer;

/// How long a stream may go without a callback before it counts as stalled.
pub const STALL_AFTER: Duration = Duration::from_millis(2500);
/// How long a fresh stream must run, delivering real frames, before it counts as playing again.
pub const PROVE_AFTER: Duration = Duration::from_millis(1200);
/// The first retry after the stream was lost.
pub const FIRST_RETRY: Duration = Duration::from_secs(2);
/// The cap of the retry backoff: cheap, and soon enough that a headset switching back is not
/// noticed half a minute late.
pub const MAX_RETRY: Duration = Duration::from_secs(5);
/// How often the default output device is looked at while the sound plays.
pub const DEFAULT_POLL: Duration = Duration::from_secs(2);
/// How often a still-lost line is written while the retries keep failing.
pub const REPORT_EVERY: Duration = Duration::from_secs(30);
/// The first lines of one loss are always written: the device names are the diagnosis.
const REPORT_FIRST: u32 = 6;
/// A playing stream must deliver at least `1 / LIVE_DIVISOR` of the frames its rate implies.
const LIVE_DIVISOR: u64 = 2;

/// The output device's watcher: it owns the open stream, opens a new one when the old one dies or
/// the default device changes, and writes what it did as log lines.
pub struct DeviceGuard {
    backend: Box<dyn OutputBackend>,
    mixer: Arc<Mutex<Mixer>>,
    open: Option<OpenStream>,
    /// Callbacks seen at the last look, and when they last moved.
    callbacks: u64,
    moved: Instant,
    /// When the current stream was opened.
    opened: Instant,
    /// Whether the current stream has proven it pulls (see the module doc), and when the default
    /// device was last looked at.
    proven: bool,
    polled: Instant,
    /// When the mixer last received samples, while the output has no proven stream. Its duration
    /// is the silence the mixer did not see; it becomes [`DeviceGuard::take_resume_gap_ms`].
    silent_since: Option<Instant>,
    /// The device the lost stream was open on: an open on another device is always logged.
    lost_device: Option<String>,
    /// Open attempts since the last proven stream, and when the next one may run.
    attempts: u32,
    next_try: Instant,
    /// The log budget of the current loss (see [`REPORT_FIRST`] / [`REPORT_EVERY`]).
    reports: u32,
    last_report: Option<Instant>,
    resume_gap_ms: Option<i64>,
    notes: Vec<String>,
}

impl DeviceGuard {
    /// Watch `open`, opening the current default output device again through `backend` when it
    /// dies or the default changes.
    pub fn new(
        backend: Box<dyn OutputBackend>,
        open: OpenStream,
        mixer: Arc<Mutex<Mixer>>,
        now: Instant,
    ) -> Self {
        Self {
            backend,
            mixer,
            open: Some(open),
            callbacks: 0,
            moved: now,
            opened: now,
            proven: false,
            polled: now,
            silent_since: None,
            lost_device: None,
            attempts: 0,
            next_try: now,
            reports: 0,
            last_report: None,
            resume_gap_ms: None,
            notes: Vec::new(),
        }
    }

    /// The log lines since the last call (the game drains them into its log).
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// Whether a stream is open at all.
    pub fn has_stream(&self) -> bool {
        self.open.is_some()
    }

    /// Whether the open stream has proven it pulls (a stream that reports "playing" and delivers
    /// nothing is not playing).
    pub fn is_playing(&self) -> bool {
        self.open.is_some() && self.proven
    }

    /// What is open, for the scenario probe and the log.
    pub fn description(&self) -> Option<&str> {
        self.open.as_ref().map(|o| o.description.as_str())
    }

    /// The stream's counters since it started.
    pub fn report(&self) -> Option<DeviceReport> {
        self.open.as_ref().map(|o| o.handle.report())
    }

    /// The silence the mixer did not render before the sound came back, in milliseconds, once:
    /// while it lasts the mixer does not advance and the music clock is held, so the caller only
    /// drops what was queued meanwhile (the one-shots, not the loops).
    pub fn take_resume_gap_ms(&mut self) -> Option<i64> {
        self.resume_gap_ms.take()
    }

    /// Look at the output once: the stall/error check, the liveness proof, the default device and
    /// the retries. Called from `SoundSystem::update`.
    pub fn tick(&mut self, now: Instant) {
        let Some(open) = self.open.as_ref() else {
            if now >= self.next_try {
                self.attempt(now);
            }
            return;
        };
        let report = open.handle.report();
        let failed = open.handle.has_failed();
        let rate = open.rate;
        if report.callbacks != self.callbacks {
            self.callbacks = report.callbacks;
            self.moved = now;
        }
        let stalled = now.duration_since(self.moved) > STALL_AFTER;
        if failed || stalled {
            let why = match report.error.as_deref() {
                Some(e) => format!("the device reported an error: {e}"),
                None => format!(
                    "the device asked for no samples for {} ms ({} callbacks so far)",
                    now.duration_since(self.moved).as_millis(),
                    report.callbacks
                ),
            };
            self.lose(now, &why);
            return;
        }
        if !self.proven {
            self.prove(now, report.frames, rate);
        }
        if self.proven {
            self.poll_default(now);
        }
    }

    /// Drop the dead stream and announce the loss; the retries start at the next tick.
    fn lose(&mut self, now: Instant, why: &str) {
        let Some(open) = self.open.take() else {
            return;
        };
        // The mixer last received samples at the last callback: that is when the silence began. A
        // later stall of a reopened stream does not restart the silence: the music clock has been
        // frozen since the first loss of this episode, and the reported gap is that whole time.
        if self.silent_since.is_none() {
            self.silent_since = Some(self.moved);
        }
        self.lost_device = Some(open.id.clone());
        self.proven = false;
        // A stream that was opened and did not play counts for the backoff like a failed open, so a
        // device that opens and then delivers nothing (the MAYA44 of the 2026-11-24 log) is not
        // reopened every 2.5 s forever; the attempt number is not bumped (the next line says which
        // open attempt it was).
        self.next_try = now + backoff(self.attempts.saturating_add(2));
        self.note(
            now,
            format!(
                "sound: audio lost: {why} (was {}); opening the default output again every {}-{} s \
                 until it plays",
                open.description,
                FIRST_RETRY.as_secs(),
                MAX_RETRY.as_secs()
            ),
        );
    }

    /// Open the default output again (or for the first time after a loss).
    fn attempt(&mut self, now: Instant) {
        self.attempts = self.attempts.saturating_add(1);
        let silent = self.silent_since.map(|since| now.duration_since(since));
        match self.backend.open(Arc::clone(&self.mixer)) {
            Ok(open) => {
                let text = match silent {
                    Some(silent) => format!(
                        "sound: opened the output again (attempt {}, {:.1} s silent): {}",
                        self.attempts,
                        silent.as_secs_f32(),
                        open.description
                    ),
                    None => format!(
                        "sound: now playing on the new default output: {}",
                        open.description
                    ),
                };
                // An open on another device is the line the owner needs (the device the retries
                // landed on); reopening the same device again is budgeted like a failure, since a
                // stream that opens and plays nothing is one of those.
                let other_device = self.lost_device.as_deref() != Some(open.id.as_str());
                if other_device {
                    self.notes.push(text);
                } else {
                    self.note(now, text);
                }
                self.lost_device = None;
                self.open = Some(open);
                self.callbacks = 0;
                self.moved = now;
                self.opened = now;
                self.proven = false;
            }
            Err(e) => {
                self.next_try = now + backoff(self.attempts);
                let lost_for = silent.unwrap_or_default();
                self.note(
                    now,
                    format!(
                        "sound: audio still lost after {:.0} s (attempt {}): {e}",
                        lost_for.as_secs_f32(),
                        self.attempts
                    ),
                );
            }
        }
    }

    /// Whether the current stream really pulls; `frames` is what it mixed so far.
    fn prove(&mut self, now: Instant, frames: u64, rate: u32) {
        let elapsed = now.duration_since(self.opened);
        if elapsed < PROVE_AFTER {
            return;
        }
        let expected =
            u64::from(rate).saturating_mul(u64::try_from(elapsed.as_millis()).unwrap_or(0)) / 1000;
        if frames.saturating_mul(LIVE_DIVISOR) < expected {
            // It has not pulled its share: the stall check or the next tick will decide. A device
            // that delivers one callback and then nothing is dead, not playing (the 2026-11-24
            // log: four such opens in a row).
            return;
        }
        self.proven = true;
        self.attempts = 0;
        self.reports = 0;
        self.last_report = None;
        self.lost_device = None;
        let description = self
            .open
            .as_ref()
            .map(|o| o.description.clone())
            .unwrap_or_default();
        let text = match self.silent_since.take() {
            Some(since) => {
                let gap = now.duration_since(since);
                self.resume_gap_ms = Some(i64::try_from(gap.as_millis()).unwrap_or(i64::MAX));
                format!(
                    "sound: audio back on {description} after {:.1} s silent ({frames} frames mixed)",
                    gap.as_secs_f32()
                )
            }
            None => format!(
                "sound: audio playing on {description} ({frames} frames mixed in {:.1} s)",
                elapsed.as_secs_f32()
            ),
        };
        self.notes.push(text);
    }

    /// Follow the Windows default output device: when it is another device, switch to it.
    fn poll_default(&mut self, now: Instant) {
        if now.duration_since(self.polled) < DEFAULT_POLL {
            return;
        }
        self.polled = now;
        let Some(id) = self.backend.default_id() else {
            return;
        };
        let Some(current) = self.open.as_ref() else {
            return;
        };
        if id.eq_ignore_ascii_case(&current.id) {
            return;
        }
        if let Some(open) = self.open.take() {
            self.notes.push(format!(
                "sound: the default output device changed to {id} (was {}); opening it",
                open.description
            ));
            // A switch is not a silence: the mixer keeps its voices and the new stream starts at
            // once, so no music rebase and no one-shot flush.
            self.silent_since = None;
            self.callbacks = 0;
            self.moved = now;
            self.opened = now;
            self.proven = false;
            self.attempts = 0;
            self.next_try = now;
        }
    }

    /// Write a line, budgeted: the first [`REPORT_FIRST`] lines of one loss always, then one every
    /// [`REPORT_EVERY`], so a device that stays away for an hour does not fill the log.
    fn note(&mut self, now: Instant, text: String) {
        let due = self.reports < REPORT_FIRST
            || self
                .last_report
                .is_none_or(|last| now.duration_since(last) >= REPORT_EVERY);
        if due {
            self.reports = self.reports.saturating_add(1);
            self.last_report = Some(now);
            self.notes.push(text);
        }
    }
}

/// The wait after the `attempts`-th failed open: 2, 2, 3, 4, then 5 s.
fn backoff(attempts: u32) -> Duration {
    Duration::from_secs(u64::from(attempts.clamp(2, 5)))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::device::OpenStream;
    use crate::device::OutputHandle;
    use crate::mixer::MixerConfig;
    use sf_core::error::{Error, ErrorKind, R};
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    /// A scripted stream: the test drives its counters the way the device thread would.
    #[derive(Default)]
    struct Stream {
        callbacks: AtomicU64,
        frames: AtomicU64,
        failed: AtomicBool,
        error: Mutex<Option<String>>,
    }

    impl Stream {
        /// `callbacks` callbacks and `frames` mixed so far, i.e. what a playing device reports.
        fn pulls(&self, callbacks: u64, frames: u64) {
            self.callbacks.store(callbacks, Ordering::Relaxed);
            self.frames.store(frames, Ordering::Relaxed);
        }

        /// What WASAPI does when the endpoint disappears.
        fn breaks(&self, why: &str) {
            *self.error.lock().unwrap() = Some(why.to_string());
            self.failed.store(true, Ordering::Relaxed);
        }
    }

    struct Handle(Arc<Stream>);

    impl OutputHandle for Handle {
        fn has_failed(&self) -> bool {
            self.0.failed.load(Ordering::Relaxed)
        }

        fn report(&self) -> DeviceReport {
            DeviceReport {
                callbacks: self.0.callbacks.load(Ordering::Relaxed),
                frames: self.0.frames.load(Ordering::Relaxed),
                peak: 0.1,
                completed: self.0.callbacks.load(Ordering::Relaxed),
                rendered: self.0.callbacks.load(Ordering::Relaxed),
                error: self.0.error.lock().unwrap().clone(),
            }
        }
    }

    /// What an open attempt does: `Some(device)` opens it, `None` fails.
    type Attempt = Option<(String, u32, Arc<Stream>)>;

    #[derive(Default)]
    struct Backend {
        attempts: VecDeque<Attempt>,
        default: String,
        opened: Arc<AtomicU64>,
    }

    impl OutputBackend for Backend {
        fn open(&mut self, _mixer: Arc<Mutex<Mixer>>) -> R<OpenStream> {
            match self.attempts.pop_front() {
                Some(Some((id, rate, stream))) => {
                    self.opened.fetch_add(1, Ordering::Relaxed);
                    // A real probe answers with the current default, so the device it opens is the
                    // default from then on.
                    self.default = id.clone();
                    Ok(OpenStream {
                        description: format!("{id}, {rate} Hz, 2 ch, F32"),
                        id,
                        rate,
                        handle: Box::new(Handle(stream)),
                    })
                }
                _ => {
                    self.opened.fetch_add(1, Ordering::Relaxed);
                    Err(Error::new(ErrorKind::Io).context("no default audio output device"))
                }
            }
        }

        fn default_id(&mut self) -> Option<String> {
            Some(self.default.clone())
        }
    }

    fn mixer() -> Arc<Mutex<Mixer>> {
        Arc::new(Mutex::new(
            Mixer::new(MixerConfig {
                sample_rate: 48_000,
                max_voices: 8,
            })
            .unwrap(),
        ))
    }

    fn started(id: &str, stream: &Arc<Stream>) -> OpenStream {
        OpenStream {
            id: id.to_string(),
            description: format!("{id}, 48000 Hz, 2 ch, F32"),
            rate: 48_000,
            handle: Box::new(Handle(Arc::clone(stream))),
        }
    }

    /// One second of a 48 kHz device at the moment `seconds` after it opened.
    fn ticks(stream: &Stream, seconds: f64) {
        let frames = (seconds * 48_000.0) as u64;
        stream.pulls(frames / 480, frames);
    }

    #[test]
    fn a_stream_that_fails_seven_times_still_comes_back() {
        let later = Arc::new(Stream::default());
        let mut attempts = VecDeque::new();
        for _ in 0..7 {
            attempts.push_back(None);
        }
        attempts.push_back(Some(("Speakers".to_string(), 48_000, Arc::clone(&later))));
        let opens = Arc::new(AtomicU64::new(0));
        let backend = Backend {
            attempts,
            default: "Speakers".to_string(),
            opened: Arc::clone(&opens),
        };
        let first = Arc::new(Stream::default());
        let t0 = Instant::now();
        let mut guard = DeviceGuard::new(
            Box::new(backend),
            started("Headphones", &first),
            mixer(),
            t0,
        );
        // A stream that really plays is proven before the loss.
        ticks(&first, 1.5);
        guard.tick(t0 + Duration::from_millis(1_500));
        assert!(guard.is_playing());

        // The headset goes away: WASAPI's error, exactly as in the owner's log.
        first.breaks(
            "The requested device is no longer available. For example, it has been unplugged.",
        );
        guard.tick(t0 + Duration::from_millis(1_600));
        assert!(!guard.has_stream(), "the dead stream is dropped at once");

        // Retry for 60 s in 100 ms steps: the seventh failure is far past the old cap of five.
        let mut now = t0 + Duration::from_millis(1_600);
        for _ in 0..600 {
            now += Duration::from_millis(100);
            guard.tick(now);
            if guard.has_stream() {
                break;
            }
        }
        assert!(guard.has_stream(), "the eighth open is reached");
        assert!(
            guard.description().is_some_and(|d| d.contains("Speakers")),
            "it opened the new default device"
        );
        assert!(
            opens.load(Ordering::Relaxed) >= 8,
            "eight attempts were made"
        );

        // The new stream plays: it proves, and the silence is reported once.
        ticks(&later, 1.5);
        let proven = now + Duration::from_millis(1_500);
        guard.tick(proven);
        assert!(guard.is_playing());
        let gap = guard.take_resume_gap_ms().expect("the silence is reported");
        assert!(
            gap >= 5_000,
            "the gap is the real time silent, got {gap} ms"
        );
        let notes = guard.take_notes();
        let joined = notes.join("\n");
        assert!(joined.contains("audio lost"), "{joined}");
        assert!(joined.contains("opened the output again"), "{joined}");
        assert!(joined.contains("audio back"), "{joined}");
    }

    #[test]
    fn a_changed_default_device_is_followed_while_the_sound_plays() {
        let speakers = Arc::new(Stream::default());
        let backend = Backend {
            attempts: VecDeque::from([Some((
                "Speakers".to_string(),
                48_000,
                Arc::clone(&speakers),
            ))]),
            default: "Speakers".to_string(),
            ..Backend::default()
        };
        let headset = Arc::new(Stream::default());
        let t0 = Instant::now();
        let mut guard = DeviceGuard::new(
            Box::new(backend),
            started("Headphones", &headset),
            mixer(),
            t0,
        );
        ticks(&headset, 1.5);
        guard.tick(t0 + Duration::from_millis(1_500));
        assert!(guard.is_playing());

        // The new default is polled every two seconds; the open follows one tick later.
        guard.tick(t0 + Duration::from_millis(3_500));
        assert!(
            !guard.has_stream(),
            "the old stream is closed before the switch"
        );
        guard.tick(t0 + Duration::from_millis(3_600));
        assert!(
            guard.description().is_some_and(|d| d.contains("Speakers")),
            "the new default is open"
        );
        ticks(&speakers, 1.5);
        guard.tick(t0 + Duration::from_millis(5_100));
        assert!(guard.is_playing());
        assert!(
            guard.take_resume_gap_ms().is_none(),
            "a device switch is not reported as silence"
        );
        let joined = guard.take_notes().join("\n");
        assert!(
            joined.contains("the default output device changed"),
            "{joined}"
        );
        assert!(
            joined.contains("now playing on the new default output"),
            "{joined}"
        );
    }

    #[test]
    fn a_stream_whose_callback_stops_is_detected_and_reopened() {
        let again = Arc::new(Stream::default());
        let backend = Backend {
            attempts: VecDeque::from([Some((
                "Headphones".to_string(),
                48_000,
                Arc::clone(&again),
            ))]),
            default: "Headphones".to_string(),
            ..Backend::default()
        };
        let stuck = Arc::new(Stream::default());
        let t0 = Instant::now();
        let mut guard = DeviceGuard::new(
            Box::new(backend),
            started("Headphones", &stuck),
            mixer(),
            t0,
        );
        // Playing, then the callback stops without any error: no counters move.
        ticks(&stuck, 1.5);
        guard.tick(t0 + Duration::from_millis(1_500));
        assert!(guard.is_playing());
        guard.tick(t0 + Duration::from_millis(4_200));
        assert!(!guard.has_stream(), "the stalled stream is dropped");
        let joined = guard.take_notes().join("\n");
        assert!(joined.contains("asked for no samples"), "{joined}");
        assert!(joined.contains("audio lost"), "{joined}");

        // The retry opens a working stream once the backoff has passed (2 s after the loss).
        guard.tick(t0 + Duration::from_millis(4_300));
        assert!(!guard.has_stream(), "the backoff is still running");
        guard.tick(t0 + Duration::from_millis(6_300));
        assert!(guard.has_stream());
        ticks(&again, 1.5);
        guard.tick(t0 + Duration::from_millis(7_800));
        assert!(guard.is_playing());
        assert!(guard.take_resume_gap_ms().is_some());
    }

    #[test]
    fn a_reopen_that_reports_ok_and_plays_nothing_is_not_counted_as_back() {
        let one_callback = Arc::new(Stream::default());
        let good = Arc::new(Stream::default());
        let backend = Backend {
            attempts: VecDeque::from([
                Some((
                    "MAYA44 eX digital out 1&2".to_string(),
                    48_000,
                    Arc::clone(&one_callback),
                )),
                Some(("Headphones".to_string(), 48_000, Arc::clone(&good))),
            ]),
            default: "MAYA44 eX digital out 1&2".to_string(),
            ..Backend::default()
        };
        let dead = Arc::new(Stream::default());
        let t0 = Instant::now();
        let mut guard =
            DeviceGuard::new(Box::new(backend), started("Headphones", &dead), mixer(), t0);
        ticks(&dead, 1.5);
        guard.tick(t0 + Duration::from_millis(1_500));
        assert!(guard.is_playing());
        dead.breaks("The requested device is no longer available.");
        guard.tick(t0 + Duration::from_millis(1_600));
        // The first reopen waits the 2 s backoff and lands on the MAYA44.
        guard.tick(t0 + Duration::from_millis(3_700));
        assert!(guard.has_stream(), "the first reopen claims to play");

        // That stream delivers one callback and then nothing, exactly like the MAYA44 in the log.
        one_callback.pulls(1, 480);
        guard.tick(t0 + Duration::from_millis(5_000));
        assert!(
            !guard.is_playing(),
            "one callback is not proof the stream plays"
        );
        assert!(
            !guard.take_notes().join("\n").contains("audio back"),
            "nothing was reported as back"
        );

        // Soon after, the stall check drops it and the second reopen plays for real.
        guard.tick(t0 + Duration::from_millis(7_700));
        assert!(
            !guard.has_stream(),
            "the one-callback stream is dropped after 2.5 s without a callback"
        );
        guard.tick(t0 + Duration::from_millis(10_800));
        assert!(guard.has_stream(), "the second reopen happened");
        ticks(&good, 1.5);
        guard.tick(t0 + Duration::from_millis(12_300));
        assert!(guard.is_playing());
        let joined = guard.take_notes().join("\n");
        assert!(joined.contains("audio back"), "{joined}");
        assert!(joined.contains("Headphones, 48000 Hz"), "{joined}");
        assert!(guard.take_resume_gap_ms().is_some());
    }
}

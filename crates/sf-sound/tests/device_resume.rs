// SPDX-License-Identifier: GPL-3.0-or-later
//! The output device's recovery, end to end (audio20): a scripted backend whose stream dies and
//! comes back after two failed opens, with the music clock and the playing voices across the
//! silence.
#![cfg(feature = "device")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sf_audio::decode::AudioFormat;
use sf_audio::{DecodedAudio, MusicEvent, ScriptFlags};
use sf_core::error::{Error, ErrorKind, R};
use sf_sound::device::{DeviceReport, OpenStream, OutputBackend, OutputHandle};
use sf_sound::{CueKind, CueLoader, Mixer, SoundConfig, SoundSystem, StreamLibrary, Vec3};

/// A sample of half a second, a stream track of twenty seconds, both at 2 kHz (the mixer resamples).
struct Tones;

impl CueLoader for Tones {
    fn load(&mut self, kind: CueKind, name: &str) -> R<DecodedAudio> {
        let rate = 2_000u32;
        let frames: u32 = if kind == CueKind::Stream {
            40_000
        } else {
            1_000
        };
        let period = 8 + (name.len() as u32 % 11);
        let mut raw = Vec::new();
        for i in 0..frames {
            let s: i16 = if (i / period).is_multiple_of(2) {
                12_000
            } else {
                -12_000
            };
            raw.extend_from_slice(&s.to_le_bytes());
        }
        Ok(DecodedAudio {
            format: AudioFormat::Wav,
            sample_rate: rate,
            channels: 1,
            frames: u64::from(frames),
            skipped_bytes: 0,
            raw,
        })
    }
}

const TYPES: &str = r#"
SndAddTrackType{Name = "MainMenu", Priority = 112, Interrupts = { "MainMenu", "Combat" }}
SndAddTrackType{Name = "Plain", Priority = 20, Interrupts = { "Combat" }}
SndAddTrackType{Name = "Combat", Priority = 115, Interrupts = { "Plain", "MainMenu" }}
"#;
const TRACKS: &str = r#"
SndAddTrack{Id = 1, File = "menu.mp3", Type = "MainMenu", Volume = 1}
SndAddTrack{Id = 2, File = "plain_world.mp3", Type = "Plain", Volume = 1}
SndAddTrack{Id = 3, File = "combat.mp3", Type = "Combat", Volume = 1}
SndDefineMapPlain{Map = "map\\x.map", OpenerId = 2, PlainId = 2}
"#;
const TRANSITIONS: &str = r#"
SndAddTransition{
    From = "menu.mp3", To = "menu.mp3",
    Effects = {
        { Type = "FadeFrom", Start = ms(0,10,0), Stop = ms(0,11,0), Volume = 0 },
        { Type = "SetVolumeTo", Volume = 0 },
        { Type = "StartTo", Start = ms(0,10,0) },
        { Type = "FadeTo", Start = ms(0,0,0), Stop = ms(0,1,0), Volume = 1 },
    }
}
"#;

fn library() -> StreamLibrary {
    StreamLibrary::from_scripts(
        &format!("{TYPES}\n{TRACKS}"),
        TRANSITIONS,
        ScriptFlags::platinum(),
    )
    .unwrap()
}

/// A scripted stream: the test drives its counters the way the device thread would.
#[derive(Default)]
struct Stream {
    callbacks: AtomicU64,
    frames: AtomicU64,
    failed: AtomicBool,
    error: Mutex<Option<String>>,
}

impl Stream {
    /// `callbacks` callbacks and `frames` mixed so far.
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

/// A backend with a queue of streams to open and a count of failed attempts in front of them.
struct Backend {
    streams: Mutex<VecDeque<Arc<Stream>>>,
    failures: Arc<AtomicU32>,
    default: String,
}

impl OutputBackend for Backend {
    fn open(&mut self, _mixer: Arc<Mutex<Mixer>>) -> R<OpenStream> {
        let left = self.failures.load(Ordering::Relaxed);
        if left > 0 {
            self.failures.store(left - 1, Ordering::Relaxed);
            return Err(Error::new(ErrorKind::Io).context("no default audio output device"));
        }
        let stream = self
            .streams
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| Error::new(ErrorKind::Io).context("no stream left in the script"))?;
        Ok(OpenStream {
            id: self.default.clone(),
            description: format!("{}, 48000 Hz, 2 ch, F32", self.default),
            rate: 48_000,
            handle: Box::new(Handle(stream)),
        })
    }

    fn default_id(&mut self) -> Option<String> {
        Some(self.default.clone())
    }
}

#[test]
fn the_music_and_the_loops_survive_a_device_loss() {
    let first = Arc::new(Stream::default());
    let second = Arc::new(Stream::default());
    let failures = Arc::new(AtomicU32::new(0));
    let backend = Backend {
        streams: Mutex::new(VecDeque::from([Arc::clone(&first), Arc::clone(&second)])),
        failures: Arc::clone(&failures),
        default: "Speakers".to_string(),
    };
    let mut sound = SoundSystem::with_backend(
        SoundConfig::default(),
        48_000,
        Box::new(Tones),
        library(),
        Box::new(backend),
    )
    .unwrap();
    sound.set_master_volume(1.0);
    sound
        .set_listener_pose(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0))
        .unwrap();
    {
        let state = sound.music_state_mut();
        state.game_running = true;
        state.map = Some("map\\x.map".to_string());
    }
    sound.push_music_event(MusicEvent::PlatformEntered);

    // 3.2 s of a 50 ms callback period, real time (the watchdog's own clock is wall time): the
    // stream proves it pulls and the director starts the map's track.
    for i in 1..=64u64 {
        step(&mut sound, &first, i);
    }
    assert!(sound.device_report().is_some(), "a device is open");
    let track = sound
        .current_track()
        .expect("the music director started a track");
    let clock = sound.music_clock_ms();
    assert!(clock > 0, "the music clock moved while the sound played");

    // A loop at a place, playing before the loss.
    let loop_id = sound
        .play_cue_looped(CueKind::Environment, "atmo_water_loop_01")
        .unwrap();
    assert!(sound.is_playing(loop_id));

    // The endpoint disappears: WASAPI's error, exactly as in the owner's log of 2026-11-24.
    first
        .breaks("The requested device is no longer available. For example, it has been unplugged.");
    sound.update(Duration::from_millis(50));
    assert!(
        sound.device_report().is_none(),
        "the dead stream is dropped at once"
    );
    let frozen = sound.music_clock_ms();

    // A second of silence: nothing pulls the mixer, so the music clock is held and the track is
    // neither moved past its end nor replaced (the director does not run either).
    for _ in 0..20 {
        sound.update(Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        sound.music_clock_ms(),
        frozen,
        "the music clock is held while no stream plays"
    );
    assert_eq!(
        sound.current_track(),
        Some(track),
        "the track was not replaced"
    );

    // A one-shot asked for while nothing plays is stale when the sound comes back; a new loop is
    // not (it is state, not an event).
    let shot = sound.play_cue(CueKind::Environment, "env_click").unwrap();
    let late_loop = sound
        .play_cue_looped(CueKind::Environment, "atmo_fire_loop_01")
        .unwrap();

    // Two failed opens (a device that is asleep or gone), then the speakers again, then the 1.2 s
    // the reopened stream needs to prove it plays.
    failures.store(2, Ordering::Relaxed);
    for i in 1..=240u64 {
        step(&mut sound, &second, i);
        if sound.music_clock_ms() > frozen + 500 {
            break;
        }
    }
    assert!(sound.device_report().is_some(), "the output is open again");
    assert_eq!(
        sound.current_track(),
        Some(track),
        "the same track continues where it stopped"
    );
    assert!(
        sound.music_clock_ms() > frozen + 500,
        "the music clock moves again after the resume"
    );
    assert!(
        !sound.is_playing(shot),
        "the one-shot queued during the silence was dropped"
    );
    assert!(sound.is_playing(loop_id), "the ambience loop kept playing");
    assert!(
        sound.is_playing(late_loop),
        "a loop is state and survives too"
    );

    let notes = sound.take_notes().join("\n");
    assert!(notes.contains("audio lost"), "{notes}");
    assert!(notes.contains("opened the output again"), "{notes}");
    assert!(notes.contains("audio back"), "{notes}");
}

/// One 50 ms callback of `stream` and one frame of the game loop, in real time (the watchdog reads
/// `Instant::now()`).
fn step(sound: &mut SoundSystem, stream: &Stream, i: u64) {
    stream.pulls(i, i * 2_400);
    sound.update(Duration::from_millis(50));
    std::thread::sleep(Duration::from_millis(50));
}

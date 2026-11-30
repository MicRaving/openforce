// SPDX-License-Identifier: GPL-3.0-or-later
//! The movie player: a converted cutscene pair decoded with the game's own decoders, drawn as an
//! egui texture and paced by its sound.
//!
//! # What plays
//!
//! The pair the setup wrote into `videos.ofpak` (`apps/openforce/src/intro.rs` reads the same
//! entries): `<stem>.av1` (rav1d) or the older `<stem>.h264` (openh264) through
//! [`sf_render::video::decode_stream`], and `<stem>.opus` (or the older `<stem>.aac`) cut to the
//! length the `.meta` sidecar records ([`sf_audio::adts::fit_opus_window`] /
//! [`sf_audio::adts::fit_to_duration`]), the same fit the game's player applies. The pictures are
//! BT.601 studio-swing YUV ([`sf_render::video::YuvFrame::to_rgba`]).
//!
//! # The clock
//!
//! The device's own position is the clock (`Voice::position`: samples handed over minus what the
//! device still holds), as in the game's player: a picture is shown when the clock reaches its
//! slot and older pictures due at the same time are dropped, never shown late. A movie with no
//! sound, or a machine with no output, runs on the wall clock.
//!
//! # Pause and seek
//!
//! The decoder runs on its own thread behind a small bounded channel, so a pause just stops the
//! clock and the decoder waits. AV1 and H.264 here are one elementary stream with no index: a seek
//! restarts the decoder from the top and discards pictures up to the target (the window says
//! "loading" meanwhile). The sound keeps its decoded samples and is simply started at the target.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sf_core::error::{Error, ErrorKind};
use sf_render::video::{decode_stream, VideoFrame};

use super::library::{Movie, Origin};
use super::voice::Voice;

/// Pictures the decoder may run ahead of the clock.
const LOOKAHEAD: usize = 8;

/// Where the player is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The decoder is producing the first picture at the target (the start or after a seek).
    Loading,
    Playing,
    Paused,
    /// The stream ran out; the last picture stays.
    Ended,
    Failed,
}

type Samples = Result<Arc<Vec<i16>>, String>;

/// One open movie.
pub struct VideoPlayer {
    pub movie: Movie,
    fps: f64,
    duration: f64,
    frames: Option<Receiver<VideoFrame>>,
    stop: Arc<AtomicBool>,
    failure: Arc<Mutex<Option<String>>>,
    pending: Option<VideoFrame>,
    audio_rx: Option<Receiver<Samples>>,
    audio_samples: Option<Arc<Vec<i16>>>,
    audio_wait: bool,
    voice: Voice,
    phase: Phase,
    /// The media time the running clock started from, and the wall time it started at.
    base: f64,
    since: Instant,
    /// The time the decoder was asked to start at, and whether to play when it is ready.
    target: f64,
    resume_after: bool,
    shown: Option<u64>,
    size: (u32, u32),
    texture: Option<egui::TextureHandle>,
    /// Pictures put on screen since the movie was opened (a scenario's evidence).
    pub shown_count: u64,
    opened: Instant,
    pub note: Option<String>,
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl VideoPlayer {
    /// Open `movie` and start it from the top. A movie that cannot be decoded here (the Bink
    /// original) is refused with the reason.
    pub fn open(movie: Movie, mut voice: Voice) -> Result<VideoPlayer, String> {
        let Some(extension) = movie.video else {
            return Err(format!(
                "{} is the Bink original and has no converted pair: the setup's video step makes one",
                movie.stem
            ));
        };
        let (fps, duration) = match movie.meta {
            Some(meta) => (
                f64::from(meta.fps_numerator) / f64::from(meta.fps_denominator.max(1)),
                meta.duration_seconds,
            ),
            None => (25.0, 0.0),
        };
        if !fps.is_finite() || fps <= 0.0 {
            return Err(format!("{} states no usable frame rate", movie.stem));
        }
        let mut note = None;
        if movie.meta.is_none() {
            note = Some(format!(
                "{}: no .meta sidecar; the frame rate 25 is assumed and the length is unknown",
                movie.stem
            ));
        }
        // The sound: decoded on its own thread to the device's shape.
        let wants_audio = movie.audio.is_some() && movie.meta.is_none_or(|meta| meta.audio);
        let (audio_rx, audio_wait) = match movie.audio.filter(|_| wants_audio) {
            Some(audio_extension) => {
                let format = voice.format();
                let (tx, rx) = mpsc::channel();
                let origin = movie.origin.clone();
                let stem = movie.stem.clone();
                std::thread::Builder::new()
                    .name("media-video-audio".to_string())
                    .spawn(move || {
                        let _ = tx.send(decode_audio(
                            &origin,
                            &stem,
                            audio_extension,
                            duration,
                            format,
                        ));
                    })
                    .map_err(|e| format!("cannot start the audio decoder: {e}"))?;
                (Some(rx), true)
            }
            None => (None, false),
        };
        let mut player = VideoPlayer {
            movie,
            fps,
            duration,
            frames: None,
            stop: Arc::new(AtomicBool::new(false)),
            failure: Arc::new(Mutex::new(None)),
            pending: None,
            audio_rx,
            audio_samples: None,
            audio_wait,
            voice,
            phase: Phase::Loading,
            base: 0.0,
            since: Instant::now(),
            target: 0.0,
            resume_after: true,
            shown: None,
            size: (0, 0),
            texture: None,
            shown_count: 0,
            opened: Instant::now(),
            note,
        };
        player.start_decoder(extension, 0.0);
        Ok(player)
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The movie's length in seconds (0 when the sidecar is missing).
    pub fn duration(&self) -> f64 {
        self.duration
    }

    /// The frame rate the sidecar records.
    pub fn fps(&self) -> f64 {
        self.fps
    }

    /// The picture's size, once one is shown.
    pub fn picture_size(&self) -> Option<(u32, u32)> {
        (self.size.0 > 0).then_some(self.size)
    }

    /// Whether the movie has sound on this machine (a device and decoded samples).
    pub fn has_sound(&self) -> bool {
        self.audio_samples.is_some() && self.voice.has_device()
    }

    /// Whether the sound is still being decoded (the picture runs on without it meanwhile).
    pub fn sound_pending(&self) -> bool {
        self.audio_wait
    }

    /// The device voice's note (no output).
    pub fn voice_note(&self) -> Option<&str> {
        self.voice.note()
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.voice.volume = volume;
    }

    pub fn volume(&self) -> f32 {
        self.voice.volume
    }

    /// The media time now, in seconds.
    pub fn position(&self) -> f64 {
        match self.phase {
            Phase::Loading => self.target,
            Phase::Playing => self.clock(),
            Phase::Paused | Phase::Failed => self.base,
            Phase::Ended => self.duration.max(self.base),
        }
    }

    fn clock(&self) -> f64 {
        let wall = self.base + self.since.elapsed().as_secs_f64();
        if self.audio_samples.is_some() {
            if let Some(position) = self.voice.position() {
                return position;
            }
        }
        wall
    }

    /// The picture on screen, as an egui texture.
    pub fn texture(&self) -> Option<&egui::TextureHandle> {
        self.texture.as_ref()
    }

    fn start_decoder(&mut self, extension: &'static str, start_at: f64) {
        self.stop.store(true, Ordering::SeqCst);
        self.stop = Arc::new(AtomicBool::new(false));
        self.pending = None;
        let first = (start_at.max(0.0) * self.fps).floor() as u64;
        let (tx, rx) = mpsc::sync_channel::<VideoFrame>(LOOKAHEAD);
        let origin = self.movie.origin.clone();
        let stem = self.movie.stem.clone();
        let stop = Arc::clone(&self.stop);
        let failure = Arc::clone(&self.failure);
        if let Ok(mut slot) = self.failure.lock() {
            *slot = None;
        }
        let spawned = std::thread::Builder::new()
            .name("media-video-decode".to_string())
            .spawn(move || {
                let Some(bytes) = origin.read(&stem, extension) else {
                    if let Ok(mut slot) = failure.lock() {
                        *slot = Some(format!("{stem}.{extension} cannot be read"));
                    }
                    return;
                };
                let result = decode_stream(&bytes, |frame| {
                    if stop.load(Ordering::SeqCst) {
                        return Err(Error::new(ErrorKind::Internal).context("stopped"));
                    }
                    if frame.index < first {
                        return Ok(());
                    }
                    tx.send(frame)
                        .map_err(|_| Error::new(ErrorKind::Internal).context("stopped"))
                });
                if let Err(error) = result {
                    if !stop.load(Ordering::SeqCst) && !error.to_string().contains("stopped") {
                        if let Ok(mut slot) = failure.lock() {
                            *slot = Some(format!("{stem}.{extension}: {error}"));
                        }
                    }
                }
            });
        match spawned {
            Ok(_) => self.frames = Some(rx),
            Err(error) => {
                self.frames = None;
                self.fail(format!("cannot start the video decoder: {error}"));
            }
        }
    }

    fn fail(&mut self, text: String) {
        eprintln!("editor: media: {text}");
        self.note = Some(text);
        self.phase = Phase::Failed;
        self.voice.stop();
    }

    /// Seek to `seconds` (clamped to the movie). Plays on afterwards when `play`.
    pub fn seek(&mut self, seconds: f64, play: bool) {
        let Some(extension) = self.movie.video else {
            return;
        };
        let top = if self.duration > 0.0 {
            (self.duration - 1.0 / self.fps).max(0.0)
        } else {
            f64::MAX
        };
        let target = seconds.clamp(0.0, top);
        self.voice.stop();
        self.target = target;
        self.base = target;
        self.resume_after = play;
        self.phase = Phase::Loading;
        self.start_decoder(extension, target);
    }

    /// Whether the movie is running or will run when it is ready (a seek keeps that).
    pub fn wants_play(&self) -> bool {
        match self.phase {
            Phase::Playing | Phase::Ended => true,
            Phase::Loading => self.resume_after,
            Phase::Paused | Phase::Failed => false,
        }
    }

    pub fn pause(&mut self) {
        if self.phase == Phase::Playing {
            self.base = self.clock();
            self.voice.stop();
            self.phase = Phase::Paused;
        } else if self.phase == Phase::Loading {
            self.resume_after = false;
        }
    }

    pub fn resume(&mut self) {
        match self.phase {
            Phase::Paused => {
                self.since = Instant::now();
                self.start_sound(self.base);
                self.phase = Phase::Playing;
            }
            Phase::Ended => self.seek(0.0, true),
            Phase::Loading => self.resume_after = true,
            Phase::Playing | Phase::Failed => {}
        }
    }

    fn start_sound(&mut self, from: f64) {
        if let Some(samples) = self.audio_samples.as_ref() {
            self.voice.play(Arc::clone(samples), from);
        }
    }

    /// Advance to now: collect the sound, pump the device, show the newest picture whose slot has
    /// come. Returns whether the window should repaint soon.
    pub fn update(&mut self, ctx: &egui::Context) -> bool {
        self.voice.pump();
        if let Some(rx) = self.audio_rx.as_ref() {
            match rx.try_recv() {
                Ok(Ok(samples)) => {
                    eprintln!(
                        "editor: media: {} sound ready after {:.2} s",
                        self.movie.stem,
                        self.opened.elapsed().as_secs_f64()
                    );
                    self.audio_samples = Some(samples);
                    self.audio_wait = false;
                    self.audio_rx = None;
                    // The sound came after the first picture: join the running clock.
                    if self.phase == Phase::Playing {
                        let now = self.clock();
                        self.base = now;
                        self.since = Instant::now();
                        self.start_sound(now);
                    }
                }
                Ok(Err(error)) => {
                    eprintln!("editor: media: {}: sound: {error}", self.movie.stem);
                    self.note = Some(format!("no sound: {error}"));
                    self.audio_wait = false;
                    self.audio_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.audio_wait = false;
                    self.audio_rx = None;
                }
            }
        }
        match self.phase {
            Phase::Loading => {
                let over = self.fill_pending();
                if self.pending.is_some() {
                    if let Some(frame) = self.pending.take() {
                        self.show(ctx, &frame);
                    }
                    eprintln!(
                        "editor: media: {} ready at {:.1} s, {}",
                        self.movie.stem,
                        self.target,
                        if self.resume_after {
                            "playing"
                        } else {
                            "paused"
                        }
                    );
                    if self.resume_after {
                        self.base = self.target;
                        self.since = Instant::now();
                        self.start_sound(self.target);
                        self.phase = Phase::Playing;
                    } else {
                        self.phase = Phase::Paused;
                    }
                } else if over && self.pending.is_none() {
                    self.finish_stream();
                }
                true
            }
            Phase::Playing => {
                let now = self.clock();
                let mut latest: Option<VideoFrame> = None;
                let mut over;
                loop {
                    over = self.fill_pending();
                    let Some(index) = self.pending.as_ref().map(|p| p.index) else {
                        break;
                    };
                    if index as f64 / self.fps > now {
                        break;
                    }
                    latest = self.pending.take();
                }
                if let Some(frame) = latest {
                    self.show(ctx, &frame);
                }
                if over && self.pending.is_none() {
                    self.finish_stream();
                }
                true
            }
            Phase::Paused | Phase::Ended | Phase::Failed => false,
        }
    }

    /// Pull one picture into `pending` when there is room. Returns whether the decoder has
    /// finished and every picture was taken.
    fn fill_pending(&mut self) -> bool {
        if self.pending.is_some() {
            return false;
        }
        let Some(rx) = self.frames.as_ref() else {
            return true;
        };
        match rx.try_recv() {
            Ok(frame) => {
                self.pending = Some(frame);
                false
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => true,
        }
    }

    fn finish_stream(&mut self) {
        let failure = self.failure.lock().ok().and_then(|slot| slot.clone());
        match failure {
            Some(text) => self.fail(text),
            None if self.shown.is_none() => {
                self.fail(format!("{} decoded no picture", self.movie.stem));
            }
            None => {
                self.phase = Phase::Ended;
                self.voice.stop();
            }
        }
    }

    fn show(&mut self, ctx: &egui::Context, frame: &VideoFrame) {
        let rgba = frame.picture.to_rgba();
        let size = [rgba.width as usize, rgba.height as usize];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &rgba.rgba8);
        match self.texture.as_mut() {
            Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
            None => {
                self.texture =
                    Some(ctx.load_texture("media-video", image, egui::TextureOptions::LINEAR));
            }
        }
        self.size = (rgba.width, rgba.height);
        self.shown = Some(frame.index);
        self.shown_count += 1;
        if self.shown_count == 1 {
            eprintln!(
                "editor: media: {} first picture {} ({}x{}) after {:.2} s",
                self.movie.stem,
                frame.index,
                self.size.0,
                self.size.1,
                self.opened.elapsed().as_secs_f64()
            );
        }
    }

    /// The index of the picture on screen.
    #[cfg(test)]
    fn shown_index(&self) -> Option<u64> {
        self.shown
    }
}

/// Decode a movie's sound and render it to the device's shape. Runs on a thread.
fn decode_audio(
    origin: &Origin,
    stem: &str,
    extension: &str,
    duration: f64,
    format: sf_audio::playback::OutputFormat,
) -> Samples {
    let bytes = origin
        .read(stem, extension)
        .ok_or_else(|| format!("{stem}.{extension} cannot be read"))?;
    let decoded = if sf_audio::opus::is_ogg_opus(&bytes) {
        sf_audio::opus::decode_opus(&bytes).map_err(|e| e.to_string())?
    } else {
        sf_audio::decode::decode_adts(&bytes).map_err(|e| e.to_string())?
    };
    // Cut to the length the container declared, as the game's player does; without a sidecar the
    // whole stream plays.
    let fitted = if duration > 0.0 {
        let fitted = if sf_audio::opus::is_ogg_opus(&bytes) {
            sf_audio::adts::fit_opus_window(&decoded, duration)
        } else {
            sf_audio::adts::fit_to_duration(&decoded, duration)
        };
        fitted.map(|f| f.audio).map_err(|e| e.to_string())?
    } else {
        decoded
    };
    let rendered =
        sf_audio::playback::render(&fitted, &sf_audio::playback::RenderOptions::plain(format))
            .map_err(|e| e.to_string())?;
    Ok(Arc::new(rendered.samples))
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
    use crate::media::library::{list_movies, Movie};
    use std::time::Duration;

    #[test]
    fn a_bink_original_is_refused_with_the_reason() {
        let movie = Movie {
            stem: "credits".to_string(),
            origin: Origin::Dir(std::env::temp_dir()),
            video: None,
            audio: None,
            meta: None,
        };
        let refusal = VideoPlayer::open(movie, Voice::new()).err().unwrap();
        assert!(refusal.contains("Bink original"), "{refusal}");
    }

    #[test]
    fn a_stream_that_is_not_video_fails_with_a_note_not_a_panic() {
        let dir = std::env::temp_dir().join(format!("editav12-badvideo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(dir.join("videos")).unwrap();
        std::fs::write(dir.join("videos/broken.av1"), b"this is not an AV1 stream").unwrap();
        let movie = list_movies(&dir, Some(&dir))
            .into_iter()
            .next()
            .expect("the folder's movie is listed");
        assert_eq!(movie.stem, "broken");
        let ctx = egui::Context::default();
        let mut player = VideoPlayer::open(movie, Voice::new()).unwrap();
        for _ in 0..400 {
            player.update(&ctx);
            if player.phase() == Phase::Failed {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(player.phase(), Phase::Failed, "{:?}", player.note);
        assert!(player.note.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owner's converted movies, when the install has them: the first picture decodes, the
    /// clock runs, a pause holds it and a seek lands on the target. Skips without a corpus.
    #[test]
    fn a_converted_movie_plays_pauses_and_seeks() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(std::path::PathBuf::from)
        else {
            return;
        };
        let Some(movie) = list_movies(&install, None)
            .into_iter()
            .find(Movie::playable)
        else {
            return;
        };
        let ctx = egui::Context::default();
        let mut player = VideoPlayer::open(movie, Voice::new()).unwrap();
        let wait = |player: &mut VideoPlayer, want: Phase| {
            for _ in 0..3000 {
                player.update(&ctx);
                if player.phase() == want {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!(
                "never reached {want:?}: {:?} {:?}",
                player.phase(),
                player.note
            );
        };
        wait(&mut player, Phase::Playing);
        assert!(player.shown_index().is_some());
        std::thread::sleep(Duration::from_millis(400));
        player.update(&ctx);
        assert!(player.position() > 0.2, "{}", player.position());
        player.pause();
        let held = player.position();
        std::thread::sleep(Duration::from_millis(200));
        assert!((player.position() - held).abs() < 1e-9);
        player.seek(2.0, false);
        wait(&mut player, Phase::Paused);
        assert!(player.shown_index().unwrap() >= (2.0 * player.fps()) as u64);
    }
}

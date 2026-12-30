// SPDX-License-Identifier: GPL-3.0-or-later
//! The intro cutscene for the shell's Video state (M-A L7).
//!
//! The chain, all of it in-tree except the Bink step: `videos\intro.bik` -> (ffmpeg, found at run
//! time, `sf_io::bik_transcode`) an H.264 Annex-B stream (or AV1, for a pair the round-50 stage
//! wrote) plus an Ogg Opus stream in the run directory -> `openh264` (or `rav1d`) pictures
//! (`sf_render::video::decode_stream`) -> RGBA frames the live window shows -> and the Opus fed
//! into the game's own mixer (`sf_sound`'s fed stream, the one the music and effects play on). An
//! install converted by an older setup has the H.264 + AAC pair instead, and every reader is
//! chosen by the stream's own first bytes.
//!
//! # The start (video21)
//!
//! The owner's install plays the pairs the setup wrote into `videos.ofpak`, and a movie must be
//! moving with its sound a fraction of a second after its trigger. Three things cost that time
//! and are gone: the **whole audio track** used to be decoded before the sound started and the
//! picture clock followed the sound (`opus::Stream` now decodes it half a second at a time, the
//! first chunk starting the sound); a movie with **no audio track** (the credits) used to wait
//! out the 3 s audio-start patience; and the **bar measurement** used to hold every picture until
//! three lit frames arrived, even though the setup's ffmpeg pass had already cropped the pair (its
//! `<stem>.crop` sidecar says so). Measured on the owner's pack: intro 2.32 s -> 0.17 s, extro2
//! 3.38 s -> 0.31 s, credits 3.22 s -> 0.23 s to the first moving picture.
//!
//! Decoding runs on a worker thread that feeds a small bounded channel, so the window never waits
//! for a decode; the player only picks the frame whose slot has come. The worker also does the
//! YUV -> RGBA conversion, at the picture's own size: the window's presenter stretches that image
//! over the whole surface (the original fills the screen the same way), so the window thread
//! never converts or scales a pixel. (The first version converted a window-sized canvas on the
//! window thread for every picture, 20-40 ms at 1080p and more at 4K, which is what stuttered.)
//! The first frame opens a gate that starts the sound, so picture and sound begin together.
//! Dropping the player (a skip, or the window closing) stops both: the decoder's `send` fails and
//! exits, the audio thread closes its stream on the mixer.

use sf_io::bik::Bik;
use sf_io::bik_transcode::{
    Transcoder, VideoMeta, CROP_EXTENSION, META_EXTENSION, STREAM_AUDIO_EXTENSION,
    STREAM_VIDEO_EXTENSION,
};
use sf_render::gpu::Frame;
use sf_render::video::{decode_stream, VideoFrame};
use sf_render::{err, ErrorKind, R};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Decoded pictures the worker may run ahead of the window.
const LOOKAHEAD: usize = 12;

/// One picture, already RGBA at the video's own size.
struct Picture {
    index: u64,
    frame: Frame,
}

/// Lit pictures the baked-bar measurement is taken over, before the crop is fixed for the video.
const CROP_SAMPLES: usize = 3;
/// A frame counts as lit when its brightest luma reaches this (the black padding sits at 16).
const LIT_LUMA: u8 = 128;
/// A row is picture when a sample's row reaches this luma. The baked bars stay near black; the
/// picture's own edge ringing peaks around 50, so 64 leaves it with the picture.
const PICTURE_ROW_LUMA: u8 = 64;

/// Most pictures held while waiting for the crop. A video that never shows [`CROP_SAMPLES`] lit
/// pictures within this many (about 12 s at 25 fps) is left whole, so the buffer stays bounded.
const MAX_HELD: usize = 300;

/// The video's baked black rows, measured once from its first lit pictures.
///
/// Every picture is held from the first one decoded until [`CROP_SAMPLES`] lit ones have been
/// seen (or [`MAX_HELD`] pictures are waiting). The crop is then fixed and all the held pictures
/// leave cropped, so the first picture on screen already has the final size, lead-in included.
/// Nothing is held after that.
#[derive(Default)]
struct Letterbox {
    /// Rows cut from the top and from the bottom, once measured.
    crop: Option<(usize, usize)>,
    /// Per row, the brightest luma over the lit samples so far.
    row_max: Vec<u8>,
    /// Lit samples taken.
    samples: usize,
    /// Pictures held until the crop is known, in stream order.
    held: Vec<VideoFrame>,
}

impl Letterbox {
    /// Take one decoded picture; returns the pictures ready to show, in order.
    fn accept(&mut self, frame: VideoFrame) -> Vec<Picture> {
        if let Some((top, bottom)) = self.crop {
            return vec![cropped(frame, top, bottom)];
        }
        if frame.picture.y.iter().any(|&luma| luma >= LIT_LUMA) {
            self.samples += 1;
            let rows = row_maxima(&frame.picture);
            if self.row_max.len() < rows.len() {
                self.row_max.resize(rows.len(), 0);
            }
            for (seen, luma) in self.row_max.iter_mut().zip(rows) {
                *seen = (*seen).max(luma);
            }
        }
        self.held.push(frame);
        if self.samples < CROP_SAMPLES && self.held.len() < MAX_HELD {
            return Vec::new();
        }
        // With no lit picture at all, `measure_bars` finds no picture rows and the frame stays whole.
        let (top, bottom) = measure_bars(&self.row_max);
        self.crop = Some((top, bottom));
        std::mem::take(&mut self.held)
            .into_iter()
            .map(|held| cropped(held, top, bottom))
            .collect()
    }
}

/// The brightest luma of each row of a picture.
fn row_maxima(picture: &sf_render::video::YuvFrame) -> Vec<u8> {
    let width = picture.width.max(1) as usize;
    picture
        .y
        .chunks(width)
        .map(|row| row.iter().copied().max().unwrap_or(0))
        .collect()
}

/// The rows of baked black at the top and bottom: the picture rows run from the first row that
/// reaches [`PICTURE_ROW_LUMA`] to the last one. A frame with no such row, or one whose bars would
/// eat half of it, is left whole.
fn measure_bars(row_max: &[u8]) -> (usize, usize) {
    let top = row_max.iter().position(|&m| m >= PICTURE_ROW_LUMA);
    let bottom = row_max.iter().rev().position(|&m| m >= PICTURE_ROW_LUMA);
    match (top, bottom) {
        (Some(top), Some(bottom)) if top + bottom < row_max.len() / 2 => (top, bottom),
        _ => (0, 0),
    }
}

/// The picture as RGBA with `top` and `bottom` rows cut off.
fn cropped(frame: VideoFrame, top: usize, bottom: usize) -> Picture {
    let rgba = frame.picture.to_rgba();
    if top == 0 && bottom == 0 {
        return Picture {
            index: frame.index,
            frame: rgba,
        };
    }
    let row_len = rgba.width as usize * 4;
    let keep = (rgba.height as usize).saturating_sub(top + bottom);
    let rgba8 = rgba
        .rgba8
        .get(top * row_len..(top + keep) * row_len)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    Picture {
        index: frame.index,
        frame: Frame {
            width: rgba.width,
            height: keep as u32,
            rgba8,
        },
    }
}

/// What the player says about the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntroStatus {
    /// Still playing (or still preparing the first frame).
    Playing,
    /// The stream ended, or the worker stopped.
    Done,
}

/// How the audio side stands, as the picture side sees it.
const AUDIO_PENDING: u8 = 0;
const AUDIO_RUNNING: u8 = 1;
/// The device played everything it was given; the clock holds the end position.
const AUDIO_ENDED: u8 = 2;
/// There is no audio clock (no device, a failure): the pictures keep the wall clock.
const AUDIO_NONE: u8 = 3;

/// How long the first picture waits for the sound before the movie starts without it: an ordinary
/// slow start loses nothing of the sound.
const START_WAIT: Duration = Duration::from_secs(3);

/// The longest a picture of the **running** movie stands still for a sound that comes later than
/// [`START_WAIT`] (PERF-01-R27-perf207-4): only a sound this close to the picture on screen
/// becomes its clock.
const RUNNING_WAIT: Duration = Duration::from_millis(250);

/// The audio position, published by the audio thread for the window thread to follow.
///
/// The device consumes samples on its own clock; the position is "frames handed over minus frames
/// still queued", so the picture is chosen for what is being heard, not for a second clock that
/// slowly drifts away from the device's.
#[derive(Default)]
struct AudioClock {
    state: AtomicU8,
    micros: AtomicU64,
    /// The movie's own time while the pictures run without the sound, from the window thread:
    /// movie time `.1` at instant `.0`. A late sound starts there.
    film: Mutex<Option<(Instant, Duration)>>,
}

impl AudioClock {
    fn set_position(&self, micros: u64) {
        self.micros.store(micros, Ordering::Release);
    }

    fn set_state(&self, state: u8) {
        self.state.store(state, Ordering::Release);
    }

    fn state(&self) -> u8 {
        self.state.load(Ordering::Acquire)
    }

    fn position(&self) -> Duration {
        Duration::from_micros(self.micros.load(Ordering::Acquire))
    }

    fn set_film(&self, film: Option<(Instant, Duration)>) {
        *self.film.lock().unwrap_or_else(|e| e.into_inner()) = film;
    }

    /// Where the pictures are at `now`: the beginning as long as the first one waits.
    fn film_at(&self, now: Instant) -> Duration {
        let film = *self.film.lock().unwrap_or_else(|e| e.into_inner());
        film.map_or(Duration::ZERO, |(since, base)| {
            base + now.saturating_duration_since(since)
        })
    }
}

/// Which moment of the movie it is now: the sound's position while the sound plays, else the wall
/// clock (PERF-01-R27-perf207-4, VIDEO-01).
///
/// The wall clock only stands in: a sound that comes up after [`START_WAIT`] has been moved
/// forward to the pictures' place ([`SoundFeed`]) and takes the clock over there, so the picture
/// neither stands still nor jumps. A sound that ends or fails hands over at the picture on
/// screen, so nothing is shown twice and nothing is held.
#[derive(Default)]
struct MediaClock {
    /// The wall clock in use: movie time `.1` at instant `.0`.
    wall: Option<(Instant, Duration)>,
    /// The latest movie time a picture was chosen for.
    shown: Duration,
    /// How long the first picture waited for the sound, once the movie runs.
    waited: Option<Duration>,
}

impl MediaClock {
    /// Movie time at `now`, for a movie whose first picture was ready at `started` and whose
    /// sound stands at `state` and `position`.
    fn at(&mut self, now: Instant, started: Instant, state: u8, position: Duration) -> Duration {
        let waiting = state == AUDIO_PENDING
            && self.wall.is_none()
            && now.saturating_duration_since(started) < START_WAIT;
        if !waiting && self.waited.is_none() {
            let waited = now.saturating_duration_since(started);
            self.waited = Some(waited);
            eprintln!(
                "spellforce: intro: the first picture waited {:.0} ms for the sound ({})",
                waited.as_secs_f64() * 1000.0,
                match state {
                    AUDIO_RUNNING => "it plays",
                    AUDIO_PENDING => "not up yet, the movie starts without it",
                    _ => "there is none",
                }
            );
        }
        let time = match state {
            AUDIO_RUNNING => {
                if self.wall.take().is_some() {
                    eprintln!(
                        "spellforce: intro: the sound came up {:.2} s after the first picture and \
                         starts at {:.2} s of the movie; the picture waits {:.0} ms for it",
                        now.saturating_duration_since(started).as_secs_f64(),
                        position.as_secs_f64(),
                        self.shown.saturating_sub(position).as_secs_f64() * 1000.0
                    );
                }
                position
            }
            // Not up yet: the first picture waits for it, for a while.
            _ if waiting => Duration::ZERO,
            _ => {
                // The last pictures of a sound that is over run on from where it ended.
                let from = if state == AUDIO_ENDED {
                    position.max(self.shown)
                } else {
                    self.shown
                };
                let (since, base) = *self.wall.get_or_insert((now, from));
                base + now.saturating_duration_since(since)
            }
        };
        self.shown = self.shown.max(time);
        time
    }
}

/// What the presented frames did, for the log: the stutter report is a number.
#[derive(Default)]
struct Pacing {
    last_present: Option<Instant>,
    presents: u64,
    max_gap: Duration,
    over_60ms: u64,
    /// Polls that found a picture due but none decoded yet.
    starved: u64,
    last_change: Option<Instant>,
    /// The longest a picture stayed on screen.
    max_hold: Duration,
    /// Pictures that were due together with a later one and never shown.
    dropped: u64,
    /// Pictures held on screen for more than one and a half frame periods.
    repeated: u64,
    /// Offset of the picture on screen from the audio position in milliseconds (picture time
    /// minus audio time: about minus one frame period up to 0 when in step), whole intro.
    offset_sum: f64,
    offset_abs_sum: f64,
    offset_max_abs: f64,
    /// Where the largest offset was measured.
    worst: Worst,
    offset_min: f64,
    offset_max: f64,
    offset_samples: u64,
    /// The same for the current second only.
    second: SecondStats,
    last_second_log: Option<Instant>,
}

/// The moment of the largest offset between picture and sound (PERF-01-R27-perf207-5).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Worst {
    /// Picture minus sound, ms: positive when the picture is ahead.
    ms: f64,
    /// The sound's position, s.
    audio: f64,
    /// The picture on screen.
    picture: u64,
    /// Polls without a decoded picture up to then: a decoder that fell behind shows here, a clock
    /// that ran away does not.
    starved: u64,
}

#[derive(Default)]
struct SecondStats {
    sum: f64,
    max_abs: f64,
    samples: u64,
    dropped: u64,
    repeated: u64,
}

impl Pacing {
    fn present(&mut self, now: Instant) {
        if let Some(last) = self.last_present {
            let gap = now.saturating_duration_since(last);
            self.max_gap = self.max_gap.max(gap);
            if gap > Duration::from_millis(60) {
                self.over_60ms += 1;
            }
        }
        self.last_present = Some(now);
        self.presents += 1;
    }

    fn picture_changed(&mut self, now: Instant, period: Duration) {
        if let Some(last) = self.last_change {
            let hold = now.saturating_duration_since(last);
            self.max_hold = self.max_hold.max(hold);
            if hold > period.mul_f64(1.5) {
                self.repeated += 1;
                self.second.repeated += 1;
            }
        }
        self.last_change = Some(now);
    }

    fn dropped(&mut self, count: u64) {
        self.dropped += count;
        self.second.dropped += count;
    }

    /// One window frame: the picture on screen (its index and its moment) against the audio
    /// position, in seconds.
    fn offset(&mut self, now: Instant, index: u64, picture: f64, audio: f64) {
        let ms = (picture - audio) * 1000.0;
        if self.offset_samples == 0 || ms.abs() > self.offset_max_abs {
            self.worst = Worst {
                ms,
                audio,
                picture: index,
                starved: self.starved,
            };
        }
        self.offset_sum += ms;
        self.offset_abs_sum += ms.abs();
        self.offset_max_abs = self.offset_max_abs.max(ms.abs());
        if self.offset_samples == 0 {
            self.offset_min = ms;
            self.offset_max = ms;
        } else {
            self.offset_min = self.offset_min.min(ms);
            self.offset_max = self.offset_max.max(ms);
        }
        self.offset_samples += 1;
        self.second.sum += ms;
        self.second.max_abs = self.second.max_abs.max(ms.abs());
        self.second.samples += 1;
        let due = self
            .last_second_log
            .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(1));
        if due {
            eprintln!(
                "spellforce: intro A/V at {:.0} s: picture - audio mean {:+.1} ms, max |{:.1}| ms, \
                 {} dropped, {} repeated this second",
                audio,
                self.second.sum / self.second.samples.max(1) as f64,
                self.second.max_abs,
                self.second.dropped,
                self.second.repeated
            );
            self.second = SecondStats::default();
            self.last_second_log = Some(now);
        }
    }

    fn summary(&self) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let n = self.offset_samples.max(1) as f64;
        format!(
            "{} presented frame(s), max interval {:.1} ms, {} over 60 ms; longest picture hold \
             {:.1} ms, {} starved poll(s), {} dropped and {} repeated picture(s); A/V offset \
             (picture - audio) mean {:+.1} ms, mean |.| {:.1} ms, max |.| {:.1} ms, range \
             [{:+.1}, {:+.1}] ms over {} frame(s); the largest, {:+.1} ms, at {:.2} s of the sound \
             with picture {} on screen, {} starved poll(s) up to then",
            self.presents,
            ms(self.max_gap),
            self.over_60ms,
            ms(self.max_hold),
            self.starved,
            self.dropped,
            self.repeated,
            self.offset_sum / n,
            self.offset_abs_sum / n,
            self.offset_max_abs,
            self.offset_min,
            self.offset_max,
            self.offset_samples,
            self.worst.ms,
            self.worst.audio,
            self.worst.picture,
            self.worst.starved
        )
    }
}

/// A running intro.
pub struct Intro {
    frames: Receiver<Picture>,
    stop: Arc<AtomicBool>,
    fps: f64,
    /// The next picture, taken from the channel but not yet due.
    pending: Option<Picture>,
    /// The picture on screen.
    current: Option<Picture>,
    /// The current picture on its black canvas, with the key it was built for.
    fitted: Option<((u64, u32, u32), Frame)>,
    started: Option<Instant>,
    gate: Option<SyncSender<()>>,
    audio: Arc<AudioClock>,
    /// Whether an audio thread is meant to run at all.
    with_audio: bool,
    /// Which moment of the movie it is.
    clock: MediaClock,
    /// Pictures shown so far (for the log).
    shown: u64,
    pacing: Pacing,
    /// When the movie was asked for: every start-time line counts from here.
    asked: Instant,
    /// The movie's stem, for the start-time lines.
    stem: String,
}

/// One line of the start-time report: how long after the trigger `what` happened.
fn start_stage(asked: Instant, stem: &str, what: &str) {
    eprintln!(
        "spellforce: video {stem} start: +{:.0} ms {what}",
        asked.elapsed().as_secs_f64() * 1000.0
    );
}

/// The speech language's own copy of the movie `name` (`languages\<tag>\videos\<name>`), when
/// the speech language is not the install's and the folder has it. A language without the file
/// plays the install's movie; that is logged once per language and movie.
fn language_movie(install: &Path, name: &str) -> Option<PathBuf> {
    use sf_data::language as lang;
    let audio = lang::audio_language();
    if audio == lang::install_language() {
        return None;
    }
    let tag = lang::language(audio)?.tag;
    let path = install
        .join("languages")
        .join(tag)
        .join("videos")
        .join(name);
    if path.is_file() {
        eprintln!(
            "spellforce: language: movie {name} plays from {}",
            path.display()
        );
        Some(path)
    } else {
        eprintln!("spellforce: note: language {tag} has no movie {name}; the install's plays");
        None
    }
}

impl Intro {
    /// Start preparing `install/videos/<video>.bik` (`video` is the stem: `intro`, `intro2`,
    /// `intro3`, `credits`, `extro`…); streams are cached in `cache_dir` under the same stem.
    ///
    /// `mixer` is the game's mixer handle the sound is fed into when the run has sound
    /// (SOUND-01-46); `None` plays the movie silently (headless, `--no-audio`).
    ///
    /// A converted pair (the setup's `videos/`, loose or in `videos.ofpak`) plays as it is, with
    /// no Bink file and no ffmpeg: its `<stem>.meta` records the frame rate and length the Bink
    /// header declared. Only without a pair does the Bink file matter, and then a missing file or
    /// ffmpeg fails the start (so the shell can skip the movie). The Bink step itself runs on the
    /// worker, so this returns at once.
    pub fn start(
        install: &Path,
        cache_dir: &Path,
        video: &str,
        with_audio: bool,
        mixer: Option<sf_sound::MixerHandle>,
    ) -> R<Self> {
        let asked = Instant::now();
        let source = Source::resolve(install, cache_dir, video)?;
        start_stage(asked, video, "source resolved");
        let Source {
            name,
            input,
            cache,
            transcoder,
            streams,
            fps_numerator,
            fps_denominator,
            duration,
            audio_present,
            pre_cropped,
        } = source;
        // A movie without an audio track (the credits) has no sound to wait for: the picture
        // clock runs on the wall clock from the first picture instead of waiting out
        // `START_WAIT` (3 s of a frozen first frame before video21). A run with no
        // mixer (headless, `--no-audio`) has no sound either.
        let with_audio = with_audio && audio_present && mixer.is_some();
        let fps = f64::from(fps_numerator) / f64::from(fps_denominator.max(1));
        if !fps.is_finite() || fps <= 0.0 {
            return Err(err(
                ErrorKind::Schema,
                format!("{name} states no usable frame rate"),
            ));
        }
        let (frame_tx, frames) = mpsc::sync_channel(LOOKAHEAD);
        let (gate_tx, gate_rx) = mpsc::sync_channel::<()>(1);
        let stop = Arc::new(AtomicBool::new(false));
        let audio = Arc::new(AudioClock::default());
        let worker_stop = Arc::clone(&stop);
        let worker_audio = Arc::clone(&audio);
        let stem = video.to_string();
        let stem_text = stem.clone();
        std::thread::Builder::new()
            .name("intro-decode".to_string())
            .spawn(move || {
                if let Err(e) = work(
                    transcoder.as_ref(),
                    input.as_deref(),
                    &cache,
                    streams,
                    &stem,
                    duration,
                    audio_present,
                    with_audio,
                    pre_cropped,
                    frame_tx,
                    gate_rx,
                    &worker_stop,
                    &worker_audio,
                    asked,
                    mixer,
                ) {
                    eprintln!("spellforce: video {stem} stopped: {e}");
                }
            })
            .map_err(|e| {
                err(
                    ErrorKind::Io,
                    format!("cannot start the video decoder: {e}"),
                )
            })?;
        Ok(Self {
            frames,
            stop,
            fps,
            pending: None,
            current: None,
            fitted: None,
            started: None,
            gate: Some(gate_tx),
            audio,
            with_audio,
            clock: MediaClock::default(),
            shown: 0,
            pacing: Pacing::default(),
            asked,
            stem: stem_text,
        })
    }
}

/// Where a movie's pictures and sound come from.
#[derive(Clone, Debug)]
enum Streams {
    /// A converted pair on disk (`<gamedata>/videos/<stem>.av1` + `.opus`), the setup's output
    /// before it packs the folder.
    Loose {
        video: PathBuf,
        audio: Option<PathBuf>,
    },
    /// A converted pair inside `videos.ofpak`: its entries are stored, so the worker reads a
    /// stream straight out of the archive, no temporary file and no inflate.
    Packed {
        pack: PathBuf,
        video: String,
        audio: Option<String>,
    },
    /// No pair yet: the worker converts the Bink file into the cache folder first.
    Convert,
}

/// Where a movie's pictures come from: the install's Bink file (for a conversion), the folder
/// that holds (or will hold) its converted streams, and the streams themselves.
struct Source {
    name: String,
    /// The Bink container, when there is one (a packed install keeps none after the conversion).
    input: Option<PathBuf>,
    /// Where a conversion writes its pair.
    cache: PathBuf,
    transcoder: Option<Transcoder>,
    streams: Streams,
    fps_numerator: u32,
    fps_denominator: u32,
    duration: f64,
    audio_present: bool,
    /// The pair was converted with the setup's ffmpeg crop: its baked bars are already gone, so
    /// the player must not hold the first pictures to measure them.
    pre_cropped: bool,
}

impl Source {
    fn resolve(install: &Path, cache_dir: &Path, video: &str) -> R<Self> {
        let name = format!("{video}.bik");
        // The movie's audio is baked into the Bink file, so a speech language other than the
        // install's plays the language folder's own copy of the movie when it has one
        // (`languages\<tag>\videos\<name>`, ours, LANG-01); otherwise the install's, said once.
        let (input, language_movie) = match language_movie(install, &name) {
            Some(path) => (path, true),
            None => (install.join("videos").join(&name), false),
        };
        let input = input.is_file().then_some(input);
        let cache_dir = &if language_movie {
            let tag = sf_data::language::language(sf_data::language::audio_language())
                .map_or("lang", |l| l.tag);
            let dir = cache_dir.join(tag);
            let _ = std::fs::create_dir_all(&dir);
            dir
        } else {
            cache_dir.to_path_buf()
        };
        // A pair the setup programme converted once (`<gamedata>/videos`, loose or packed into
        // `videos.ofpak`) plays as it is: the player needs no ffmpeg and no Bink file at all. The
        // pair is this round's AV1 + Opus; an install converted by an older setup still has the
        // H.264 + AAC pair, which this player reads too.
        let gamedata = sf_assets::GamedataDir::resolve().filter(|_| !language_movie);
        let videos_dir = gamedata.as_ref().map(|dir| dir.root().join("videos"));
        let pack = gamedata
            .as_ref()
            .map(|dir| sf_assets::gamedata::videos_pack_path(dir.root()))
            .filter(|path| path.is_file());
        // The frame rate and length: the converter's meta sidecar (which a packed install keeps
        // because the Bink file is gone), else the container's own header.
        let meta = videos_dir
            .as_ref()
            .and_then(|dir| std::fs::read(dir.join(format!("{video}.{META_EXTENSION}"))).ok())
            .and_then(|bytes| VideoMeta::parse(&bytes))
            .or_else(|| {
                pack.as_ref()
                    .and_then(|path| {
                        read_pack_entry(path, &format!("videos/{video}.{META_EXTENSION}"))
                    })
                    .and_then(|b| VideoMeta::parse(&b))
            });
        // The pair's completeness marker: the setup writes the sidecar after the pair verified
        // (a killed run's half-written leftover has none and is not played).
        let mut streams = None;
        if let Some(dir) = videos_dir.as_ref() {
            let av1 = dir.join(format!("{video}.av1")).is_file()
                && dir.join(format!("{video}.{CROP_EXTENSION}")).is_file();
            let h264 = dir.join(format!("{video}.h264")).is_file();
            if av1 || h264 {
                let video_file = if av1 {
                    dir.join(format!("{video}.av1"))
                } else {
                    dir.join(format!("{video}.h264"))
                };
                // The audio's form is its own (Opus this round or round 50, an older AAC).
                let audio = ["opus", "aac"]
                    .iter()
                    .map(|ext| dir.join(format!("{video}.{ext}")))
                    .find(|path| path.is_file());
                streams = Some(Streams::Loose {
                    video: video_file,
                    audio,
                });
            }
        }
        if !language_movie && streams.is_none() {
            if let Some(pack) = pack.as_ref() {
                let av1 = pack_entry_exists(pack, &format!("videos/{video}.av1"));
                let h264 = pack_entry_exists(pack, &format!("videos/{video}.h264"));
                if av1 || h264 {
                    let video_ext = if av1 { "av1" } else { "h264" };
                    // The audio's form is its own: Opus (round 50 and later) or an older AAC.
                    let audio = ["opus", "aac"]
                        .iter()
                        .map(|ext| format!("videos/{video}.{ext}"))
                        .find(|name| pack_entry_exists(pack, name));
                    streams = Some(Streams::Packed {
                        pack: pack.clone(),
                        video: format!("videos/{video}.{video_ext}"),
                        audio,
                    });
                }
            }
        }
        // The rate and the length the pacing needs: the meta sidecar, else the Bink header.
        let summary = match input.as_ref() {
            Some(input) => Some(
                Bik::summarize_file(input)
                    .map_err(|e| err(ErrorKind::Parse, format!("{name}: {e}")))?,
            ),
            None => None,
        };
        let (fps_numerator, fps_denominator, duration, audio_present) = match (&meta, &summary) {
            (Some(meta), _) => (
                meta.fps_numerator,
                meta.fps_denominator.max(1),
                meta.duration_seconds,
                meta.audio,
            ),
            (None, Some(summary)) => (
                summary.fps_numerator,
                summary.fps_denominator.max(1),
                summary.duration_seconds,
                summary.audio,
            ),
            (None, None) => {
                return Err(err(
                    ErrorKind::Io,
                    format!(
                        "no videos/{name} and no videos/{video}.{META_EXTENSION} in the install \
                         or game folder: the cutscene cannot be paced"
                    ),
                ));
            }
        };
        // The setup's ffmpeg pass crops the bars and records the crop in `<stem>.crop`; a pair
        // that carries that record has no baked rows left, and the player must not hold the
        // first pictures to look for them (the hold cost the campaign intro 1.4 s of black
        // before its first picture, video21). A pair without the record keeps its baked bars and
        // the player measures them as before.
        let pre_cropped = videos_dir
            .as_ref()
            .and_then(|dir| {
                std::fs::read_to_string(dir.join(format!("{video}.{CROP_EXTENSION}"))).ok()
            })
            .or_else(|| {
                pack.as_ref()
                    .and_then(|path| {
                        read_pack_entry(path, &format!("videos/{video}.{CROP_EXTENSION}"))
                    })
                    .and_then(|bytes| String::from_utf8(bytes).ok())
            })
            .and_then(|text| {
                sf_io::bik_transcode::parse_crop_sidecar(&text)
                    .ok()
                    .flatten()
            })
            .is_some();
        // The read audit (OPENFORCE_READ_AUDIT): the movie's streams, and the layer they came from.
        match &streams {
            Some(Streams::Loose { video: path, .. }) => sf_io::audit::hit(
                "video",
                &format!("videos/{video}"),
                &path.display().to_string(),
            ),
            Some(Streams::Packed {
                pack, video: entry, ..
            }) => sf_io::audit::hit(
                "video",
                &format!("videos/{video}"),
                &format!(
                    "{}:{entry}",
                    pack.file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                ),
            ),
            Some(Streams::Convert) | None => {
                sf_io::audit::miss("video", &format!("videos/{video}.av1|.h264"));
            }
        }
        if let Some(streams) = streams {
            return Ok(Self {
                name,
                input,
                cache: cache_dir.to_path_buf(),
                transcoder: None,
                streams,
                fps_numerator,
                fps_denominator,
                duration,
                audio_present,
                pre_cropped,
            });
        }
        // No pair: the Bink file and ffmpeg are needed to make one.
        let Some(input) = input else {
            return Err(err(
                ErrorKind::Io,
                format!("no videos/{name} in the install and no converted videos/{video}"),
            ));
        };
        let transcoder = Some(Transcoder::locate().map_err(|e| {
            err(
                ErrorKind::Unsupported,
                format!("the Bink video needs ffmpeg (SPELLFORCE_FFMPEG or PATH): {e}"),
            )
        })?);
        Ok(Self {
            name,
            streams: Streams::Convert,
            input: Some(input),
            cache: cache_dir.to_path_buf(),
            transcoder,
            fps_numerator,
            fps_denominator,
            duration,
            audio_present,
            pre_cropped,
        })
    }
}

/// Whether the archive at `pack` holds the entry `name`.
fn pack_entry_exists(pack: &Path, name: &str) -> bool {
    sf_pack::Archive::open(pack).is_ok_and(|archive| archive.contains(name))
}

/// One entry's bytes from the archive at `pack`.
fn read_pack_entry(pack: &Path, name: &str) -> Option<Vec<u8>> {
    let archive = sf_pack::Archive::open(pack).ok()?;
    let bytes = archive.read(name).ok()?;
    Some(bytes)
}

/// A conversion started ahead of the movie's trigger (the campaign's extro: the Bink file is
/// converted into the stream cache while the player plays, so the movie opens at once).
/// Dropping it cancels a conversion still running, waits for its ffmpeg to be killed, and
/// removes its partial files: a detached worker would leave ffmpeg behind on process exit, and
/// the inherited stderr pipe would keep a test runner reading it from ever finishing.
pub struct Prefetch {
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Prefetch {
    /// Begin converting `video` in the background when it has no converted pair yet; `None` when
    /// it already has one (setup's or an earlier run's), or cannot be converted (no file, no
    /// ffmpeg - the trigger then reports that, as before).
    pub fn start(install: &Path, cache_dir: &Path, video: &str) -> Option<Self> {
        let source = Source::resolve(install, cache_dir, video).ok()?;
        // Low priority and two threads: nobody is waiting for this one, the game is running. (A
        // trigger that arrives meanwhile waits for it at this priority; raising a running
        // child's class needs a raw handle call, which this tree does not make.)
        let transcoder = source.transcoder?.in_background();
        let input = source.input.clone()?;
        if streams_ready(&source.cache, video) {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let stem = video.to_string();
        let worker = std::thread::Builder::new()
            .name("video-prefetch".to_string())
            .spawn(move || {
                let began = Instant::now();
                match ensure_streams(&transcoder, &input, &source.cache, &stem, &worker_stop) {
                    Ok(()) => eprintln!(
                        "spellforce: video {stem} prepared ahead in {:.1} s",
                        began.elapsed().as_secs_f64()
                    ),
                    Err(e) => eprintln!("spellforce: video {stem} not prepared ahead: {e}"),
                }
            })
            .ok()?;
        Some(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for Prefetch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            // The worker checks the stop flag every poll (25 ms) and kills ffmpeg before it
            // returns; waiting here keeps the child from outliving this process.
            let _ = worker.join();
        }
    }
}

/// The converted pair for `stem` in `dir`, read by file presence: the video stream (AV1 or
/// H.264; both are read) and the audio stream (Opus, else the older AAC), when one was written.
///
/// The video's presence is what says the pair is complete: the stage moves the audio in first.
fn pair_files(dir: &Path, stem: &str) -> Option<(PathBuf, Option<PathBuf>)> {
    let video = ["av1", "h264"]
        .into_iter()
        .map(|extension| dir.join(format!("{stem}.{extension}")))
        .find(|path| path.is_file())?;
    let audio = ["opus", "aac"]
        .into_iter()
        .map(|extension| dir.join(format!("{stem}.{extension}")))
        .find(|path| path.is_file());
    Some((video, audio))
}

/// Whether `<stem>`'s converted video is in `dir` (the audio is moved in before it, so the video
/// stream's presence means the pair is complete).
fn streams_ready(dir: &Path, stem: &str) -> bool {
    pair_files(dir, stem).is_some()
}

/// Conversions in flight, by the converted video's path: a second request for the same movie
/// (the trigger arriving while the prefetch still runs) waits for the first instead of running
/// a second ffmpeg over the same files.
fn in_flight() -> &'static Mutex<HashMap<PathBuf, Arc<AtomicBool>>> {
    static MAP: OnceLock<Mutex<HashMap<PathBuf, Arc<AtomicBool>>>> = OnceLock::new();
    MAP.get_or_init(Mutex::default)
}

/// Make `<stem>.av1`/`.opus` exist in `cache`, converting `input` unless they do. The conversion
/// runs in a scratch folder and the finished streams are moved in (video last), so a run that
/// dies half-way never leaves a truncated stream that a later run takes for a finished one.
fn ensure_streams(
    transcoder: &Transcoder,
    input: &Path,
    cache: &Path,
    stem: &str,
    stop: &AtomicBool,
) -> R<()> {
    if streams_ready(cache, stem) {
        return Ok(());
    }
    let key = cache.join(format!("{stem}.av1"));
    let (done, mine) = {
        let mut map = in_flight().lock().unwrap_or_else(|p| p.into_inner());
        match map.get(&key) {
            Some(done) => (Arc::clone(done), false),
            None => {
                let done = Arc::new(AtomicBool::new(false));
                map.insert(key.clone(), Arc::clone(&done));
                (done, true)
            }
        }
    };
    if !mine {
        // Another request converts this movie; wait for it (a skip ends the wait).
        while !done.load(Ordering::SeqCst) {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        return Ok(());
    }
    let result = convert_into(transcoder, input, cache, stem, stop);
    done.store(true, Ordering::SeqCst);
    in_flight()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&key);
    result
}

fn convert_into(
    transcoder: &Transcoder,
    input: &Path,
    cache: &Path,
    stem: &str,
    stop: &AtomicBool,
) -> R<()> {
    let scratch = cache.join(format!(".{stem}.converting"));
    let _ = std::fs::remove_dir_all(&scratch);
    let report = match transcoder.transcode_streams_cancellable(input, &scratch, stop) {
        Ok(report) => report,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&scratch);
            return if sf_io::bik_transcode::is_stopped(&e) {
                Ok(())
            } else {
                Err(e)
            };
        }
    };
    std::fs::create_dir_all(cache).map_err(|e| sf_render::path_err(ErrorKind::Io, cache, e))?;
    // The video goes last: its presence is what says the pair is complete.
    let mut names: Vec<_> = std::fs::read_dir(&scratch)
        .map_err(|e| sf_render::path_err(ErrorKind::Io, &scratch, e))?
        .filter_map(|e| e.ok().map(|e| e.file_name()))
        .collect();
    names.sort_by_key(|n| {
        let name = n.to_string_lossy();
        name.ends_with(".h264") || name.ends_with(".av1")
    });
    for name in names {
        let to = cache.join(&name);
        let _ = std::fs::remove_file(&to);
        std::fs::rename(scratch.join(&name), &to)
            .map_err(|e| sf_render::path_err(ErrorKind::Io, &to, e))?;
    }
    let _ = std::fs::remove_dir_all(&scratch);
    eprintln!(
        "spellforce: {stem} streams ready ({:.1} s of ffmpeg, {} frames)",
        report.wall_seconds, report.access_units
    );
    Ok(())
}

impl Intro {
    /// Media time now ([`MediaClock`]).
    fn media_time(&mut self, now: Instant, started: Instant) -> Duration {
        let state = if self.with_audio {
            self.audio.state()
        } else {
            AUDIO_NONE
        };
        let media = self.clock.at(now, started, state, self.audio.position());
        if state == AUDIO_PENDING {
            self.audio.set_film(self.clock.wall);
        }
        media
    }

    /// Advance to now: show the newest picture whose slot has come. Older ones due at the same
    /// time are dropped, never shown late.
    pub fn poll(&mut self) -> IntroStatus {
        self.poll_at(Instant::now())
    }

    fn poll_at(&mut self, now: Instant) -> IntroStatus {
        let period = Duration::from_secs_f64(1.0 / self.fps);
        loop {
            if self.pending.is_none() {
                match self.frames.try_recv() {
                    Ok(frame) => self.pending = Some(frame),
                    Err(TryRecvError::Empty) => {
                        // A picture was due and the worker had none ready.
                        if let Some(started) = self.started {
                            let media = self.media_time(now, started);
                            let next = self.current.as_ref().map_or(0, |c| c.index + 1);
                            if media.as_secs_f64() >= next as f64 / self.fps {
                                self.pacing.starved += 1;
                            }
                        }
                        break;
                    }
                    Err(TryRecvError::Disconnected) => return IntroStatus::Done,
                }
            }
            let Some(next_index) = self.pending.as_ref().map(|p| p.index) else {
                break;
            };
            // The clock starts when the first picture is in hand.
            let started = *self.started.get_or_insert_with(|| {
                if let Some(gate) = self.gate.take() {
                    let _ = gate.try_send(());
                }
                now
            });
            let media = self.media_time(now, started);
            let due = Duration::from_secs_f64(next_index as f64 / self.fps);
            if media < due {
                break;
            }
            // Pictures between the one on screen and this one were due and are skipped.
            if let Some(shown) = self.current.as_ref() {
                self.pacing
                    .dropped(next_index.saturating_sub(shown.index).saturating_sub(1));
            }
            self.current = self.pending.take();
            self.shown += 1;
            if self.shown == 1 {
                start_stage(self.asked, &self.stem, "first picture on screen");
            }
            if self.shown == 2 {
                start_stage(self.asked, &self.stem, "pictures moving");
            }
            self.pacing.picture_changed(now, period);
        }
        self.log_offset(now);
        IntroStatus::Playing
    }

    /// Record how far the picture on screen is from the audio position.
    fn log_offset(&mut self, now: Instant) {
        if !self.with_audio || self.audio.state() != AUDIO_RUNNING {
            return;
        }
        let Some(current) = self.current.as_ref() else {
            return;
        };
        self.pacing.offset(
            now,
            current.index,
            current.index as f64 / self.fps,
            self.audio.position().as_secs_f64(),
        );
    }

    /// The picture to show for a window of `viewport` pixels: the video's picture (its baked black
    /// rows cropped, UI-01-41) at its own pixels and aspect ratio, filling the window's width on a
    /// window up to 2:1 (black bars top and bottom) and its height on a wider one (bars at the
    /// sides). The presenter stretches this image over the whole surface, so the bars are
    /// part of the image; it is rebuilt only when the picture or the window's shape changes. A
    /// 1x1 black image before the first picture. Counts as one presented frame.
    pub fn image(&mut self, viewport: (u32, u32)) -> Frame {
        self.pacing.present(Instant::now());
        let Some(current) = self.current.as_ref() else {
            return Frame {
                width: 1,
                height: 1,
                rgba8: vec![0, 0, 0, 255],
            };
        };
        let (cw, ch) = fitted_size(current.frame.width, current.frame.height, viewport);
        let key = (current.index, cw, ch);
        if self.fitted.as_ref().is_none_or(|(k, _)| *k != key) {
            let fitted = bars(&current.frame, cw, ch);
            // OPENFORCE_INTRO_DUMP=file.png: keep picture 300 as the framing evidence, and the
            // first picture beside it as `<file>_first.png`.
            if current.index == 0 || current.index == 300 {
                if let Some(path) = std::env::var_os("OPENFORCE_INTRO_DUMP") {
                    let path = Path::new(&path);
                    let target = if current.index == 0 {
                        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                        path.with_file_name(format!("{stem}_first.png"))
                    } else {
                        path.to_path_buf()
                    };
                    let _ = sf_render::write_png(&target, &fitted);
                }
            }
            self.fitted = Some((key, fitted));
        }
        match self.fitted.as_ref() {
            Some((_, frame)) => frame.clone(),
            None => current.frame.clone(),
        }
    }

    /// Pictures put on screen so far.
    pub fn shown(&self) -> u64 {
        self.shown
    }

    /// The picture-to-audio offset the pacing measured so far, in milliseconds: the mean, the
    /// mean absolute, the max absolute and the sample count (the drift probe; positive means
    /// the picture is ahead of the sound).
    pub fn av_offset_ms(&self) -> (f64, f64, f64, u64) {
        let n = self.pacing.offset_samples.max(1) as f64;
        (
            self.pacing.offset_sum / n,
            self.pacing.offset_abs_sum / n,
            self.pacing.offset_max_abs,
            self.pacing.offset_samples,
        )
    }

    /// The audio clock as the pictures see it: its state (0 pending, 1 running, 2 ended, 3
    /// none) and its position in milliseconds (the probe).
    pub fn audio_probe(&self) -> (u8, u64) {
        (
            self.audio.state(),
            u64::try_from(self.audio.position().as_millis()).unwrap_or(u64::MAX),
        )
    }
}

/// The canvas around a `width` x `height` picture that has the window's aspect ratio: as tall as
/// the picture (or, on a window narrower than the picture, as wide). The picture is never
/// stretched, only padded with black.
fn fitted_size(width: u32, height: u32, viewport: (u32, u32)) -> (u32, u32) {
    let (vw, vh) = (u64::from(viewport.0.max(1)), u64::from(viewport.1.max(1)));
    let (w, h) = (u64::from(width.max(1)), u64::from(height.max(1)));
    if vw * h >= vh * w {
        // A window wider than the picture: bars left and right.
        let canvas = (h * vw).div_ceil(vh).max(w);
        (u32::try_from(canvas).unwrap_or(width), height)
    } else {
        let canvas = (w * vh).div_ceil(vw).max(h);
        (width, u32::try_from(canvas).unwrap_or(height))
    }
}

/// `picture` centred on a black `cw` x `ch` canvas.
fn bars(picture: &Frame, cw: u32, ch: u32) -> Frame {
    let (pw, ph) = (picture.width as usize, picture.height as usize);
    let (cwu, chu) = (cw as usize, ch as usize);
    let mut rgba8 = vec![0u8; cwu * chu * 4];
    for pixel in rgba8.as_chunks_mut::<4>().0.iter_mut() {
        if let Some(alpha) = pixel.get_mut(3) {
            *alpha = 255;
        }
    }
    let (ox, oy) = (cwu.saturating_sub(pw) / 2, chu.saturating_sub(ph) / 2);
    let row_len = pw.min(cwu) * 4;
    for row in 0..ph.min(chu) {
        let src = row * pw * 4;
        let dst = ((row + oy) * cwu + ox) * 4;
        if let (Some(from), Some(to)) = (
            picture.rgba8.get(src..src + row_len),
            rgba8.get_mut(dst..dst + row_len),
        ) {
            to.copy_from_slice(from);
        }
    }
    Frame {
        width: cw,
        height: ch,
        rgba8,
    }
}

impl Drop for Intro {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Also reached when the window closes mid-intro, which is how a measuring run ends.
        eprintln!("spellforce: intro pacing: {}", self.pacing.summary());
    }
}

/// The worker: extract the streams (once), start the sound behind the gate, decode and send.
#[allow(clippy::too_many_arguments)]
fn work(
    transcoder: Option<&Transcoder>,
    input: Option<&Path>,
    cache: &Path,
    streams: Streams,
    stem: &str,
    duration: f64,
    audio_present: bool,
    with_audio: bool,
    pre_cropped: bool,
    frames: SyncSender<Picture>,
    gate: Receiver<()>,
    stop: &Arc<AtomicBool>,
    clock: &Arc<AudioClock>,
    asked: Instant,
    mixer: Option<sf_sound::MixerHandle>,
) -> R<()> {
    let (video, audio, pre_cropped) = match streams {
        Streams::Packed { pack, video, audio } => {
            let archive = sf_pack::Archive::open(&pack)
                .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", pack.display())))?;
            // The sound's entry is small: the sound thread takes it over the game's mixer
            // while the video stream is read and decoded.
            let audio_bytes = match (with_audio && audio_present, audio) {
                (true, Some(name)) => Some(read_stored(&archive, &name)?),
                _ => None,
            };
            spawn_audio(audio_bytes, duration, gate, stop, clock, asked, stem, mixer)?;
            let video_bytes = read_stored(&archive, &video)?;
            start_stage(
                asked,
                stem,
                &format!("streams read ({:.1} MB)", video_bytes.len() as f64 / 1e6),
            );
            let mut letterbox = box_for(pre_cropped);
            return decode_and_send(&video_bytes, &mut letterbox, &frames, stop, asked, stem);
        }
        Streams::Loose { video, audio } => (video, audio, pre_cropped),
        Streams::Convert => {
            // The transcoder names its streams after the input's stem, so each video keeps its
            // own pair in the shared cache folder. This round's pair is AV1 + Opus; a cache
            // written by an older build holds H.264 + AAC, and both play.
            let (Some(transcoder), Some(input)) = (transcoder, input) else {
                return Err(err(
                    ErrorKind::Unsupported,
                    format!("{stem}: no converted pair and no ffmpeg to make one"),
                ));
            };
            // A skip while the movie is being converted kills ffmpeg rather than leaving it to
            // grind for minutes behind the loading map; the stage removes its partial files. A
            // conversion already running for this movie (the prefetch) is waited for, not
            // repeated.
            ensure_streams(transcoder, input, cache, stem, stop)?;
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            // The pair the conversion wrote: AV1 + Opus, else an older cache's H.264 + AAC.
            let av1 = cache.join(format!("{stem}.{STREAM_VIDEO_EXTENSION}"));
            let (video, audio) = if av1.is_file() {
                (
                    av1,
                    Some(cache.join(format!("{stem}.{STREAM_AUDIO_EXTENSION}"))),
                )
            } else {
                (
                    cache.join(format!("{stem}.h264")),
                    Some(cache.join(format!("{stem}.aac"))),
                )
            };
            if !video.is_file() {
                return Err(err(
                    ErrorKind::Io,
                    format!("{stem}: the conversion wrote no {}", video.display()),
                ));
            }
            // The conversion applied the stage's ffmpeg crop and wrote its record beside the pair:
            // a recorded crop means no baked bars are left, so the first picture shows at once
            // instead of after the measurement. `none` (or no record) keeps the measurement.
            let converted_cropped =
                std::fs::read_to_string(cache.join(format!("{stem}.{CROP_EXTENSION}")))
                    .ok()
                    .and_then(|text| {
                        sf_io::bik_transcode::parse_crop_sidecar(&text)
                            .ok()
                            .flatten()
                    })
                    .is_some();
            (video, audio.filter(|p| p.is_file()), converted_cropped)
        }
    };
    if stop.load(Ordering::SeqCst) {
        return Ok(());
    }
    if with_audio && audio_present {
        let bytes = match audio {
            Some(path) if path.is_file() => Some(
                std::fs::read(&path).map_err(|e| sf_render::path_err(ErrorKind::Io, &path, e))?,
            ),
            _ => None,
        };
        spawn_audio(bytes, duration, gate, stop, clock, asked, stem, mixer)?;
    }
    let bytes = std::fs::read(&video).map_err(|e| sf_render::path_err(ErrorKind::Io, &video, e))?;
    let mut letterbox = box_for(pre_cropped);
    decode_and_send(&bytes, &mut letterbox, &frames, stop, asked, stem)
}

/// The bar measurement for a stream: none at all when the setup's conversion already cropped the
/// picture (its `crop` sidecar records it), the measuring one otherwise.
fn box_for(pre_cropped: bool) -> Letterbox {
    if pre_cropped {
        Letterbox {
            crop: Some((0, 0)),
            ..Letterbox::default()
        }
    } else {
        Letterbox::default()
    }
}

/// Start the cutscene's audio on its own thread, behind the first picture's gate: it decodes
/// the stream in chunks and feeds the game's mixer (video21), so the movie shares the game's
/// clock, volume chain and device-loss path.
#[allow(clippy::too_many_arguments)]
fn spawn_audio(
    bytes: Option<Vec<u8>>,
    duration: f64,
    gate: Receiver<()>,
    stop: &Arc<AtomicBool>,
    clock: &Arc<AudioClock>,
    asked: Instant,
    stem: &str,
    mixer: Option<sf_sound::MixerHandle>,
) -> R<()> {
    let (Some(bytes), Some(mixer)) = (bytes, mixer) else {
        return Ok(());
    };
    let stop = Arc::clone(stop);
    let clock = Arc::clone(clock);
    let stem = stem.to_string();
    std::thread::Builder::new()
        .name("intro-audio".to_string())
        .spawn(move || {
            if let Err(e) = play_audio(&bytes, duration, &gate, &stop, &clock, asked, &stem, &mixer)
            {
                eprintln!("spellforce: intro audio: {e}");
                clock.set_state(AUDIO_NONE);
            }
        })
        .map_err(|e| err(ErrorKind::Io, format!("cannot start the intro audio: {e}")))?;
    Ok(())
}

/// Decode the stream, crop its baked bars once measured, and send the pictures.
fn decode_and_send(
    bytes: &[u8],
    letterbox: &mut Letterbox,
    frames: &SyncSender<Picture>,
    stop: &Arc<AtomicBool>,
    asked: Instant,
    stem: &str,
) -> R<()> {
    let mut sent = false;
    let outcome = decode_stream(bytes, |frame| {
        if stop.load(Ordering::SeqCst) {
            return Err(err(ErrorKind::Internal, "stopped"));
        }
        let decoded = frame.index + 1;
        for picture in letterbox.accept(frame) {
            if !sent {
                sent = true;
                start_stage(
                    asked,
                    stem,
                    &format!("first picture after {decoded} decode(s)"),
                );
            }
            frames
                .send(picture)
                .map_err(|_| err(ErrorKind::Internal, "stopped"))?;
        }
        Ok(())
    });
    match outcome {
        Ok(_) => Ok(()),
        // A skip makes the callback refuse; that is the normal way out.
        Err(_) if stop.load(Ordering::SeqCst) => Ok(()),
        Err(e) => Err(e),
    }
}

/// One **stored** entry from the videos pack, through a seekable reader: nothing is extracted
/// and the payload is never inflated. The decoder takes the whole stream (the largest cutscene is
/// 26 MB), so the entry is read once; a reader that decodes incrementally seeks between reads.
fn read_stored(archive: &sf_pack::Archive, name: &str) -> R<Vec<u8>> {
    let mut entry = archive
        .open_stored(name)
        .map_err(|e| err(ErrorKind::Io, format!("{name}: {e}")))?;
    entry
        .read_all()
        .map_err(|e| err(ErrorKind::Io, format!("{name}: {e}")))
}

/// Wait for the first picture, then play the cutscene audio through the game's mixer until it
/// ends or the intro is stopped, publishing the playback position on `clock` as it goes.
///
/// The form is read from the stream: this round's Ogg Opus, or an older install's ADTS AAC.
///
/// The sound starts from its **first chunk** ([`SoundFeed`]): the track is decoded as it is fed,
/// half a second at a time, so the picture clock (the stream's played position while the sound plays) starts a few
/// milliseconds after the first picture instead of after the whole track has been decoded. The
/// whole-track decode cost the campaign intro 1.4 s and the campaign-2 extro 3.2 s before the
/// first picture could move (video21's measurement).
#[allow(clippy::too_many_arguments)]
fn play_audio(
    bytes: &[u8],
    duration: f64,
    gate: &Receiver<()>,
    stop: &AtomicBool,
    clock: &AudioClock,
    asked: Instant,
    stem: &str,
    mixer: &sf_sound::MixerHandle,
) -> R<()> {
    let audio = CutsceneAudio::open(bytes, duration)?;
    let source = sf_audio::playback::OutputFormat::new(audio.sample_rate(), audio.channels())?;
    let id = mixer.open_stream(source.sample_rate, source.channels)?;
    start_stage(
        asked,
        stem,
        &format!(
            "audio stream open ({} Hz, {} ch, mixer {} Hz)",
            source.sample_rate,
            source.channels,
            mixer.rate()
        ),
    );
    // The gate opens with the first picture; a dropped sender (the worker gave up) ends the wait.
    while gate.recv_timeout(Duration::from_millis(100)) == Err(mpsc::RecvTimeoutError::Timeout) {
        if stop.load(Ordering::SeqCst) {
            mixer.close(id);
            return Ok(());
        }
    }
    if stop.load(Ordering::SeqCst) {
        mixer.close(id);
        return Ok(());
    }
    let mut feed = SoundFeed::new(audio, mixer, id, source, duration);
    let outcome = loop {
        if stop.load(Ordering::SeqCst) {
            break Ok(());
        }
        let was_running = feed.running;
        let step = feed.step(Instant::now(), clock);
        if feed.running && !was_running {
            start_stage(asked, stem, "sound running");
        }
        match step {
            Ok(FeedStep::Busy) => {}
            // The ring is full or plays out: the device has to pull first.
            Ok(FeedStep::Wait) => std::thread::sleep(Duration::from_millis(2)),
            Ok(FeedStep::Done) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    if !stop.load(Ordering::SeqCst) {
        feed.log_end(stem);
    }
    mixer.close(id);
    outcome
}

/// What [`SoundFeed::step`] leaves to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedStep {
    /// More can be done at once.
    Busy,
    /// Nothing until the device has pulled some of the sound.
    Wait,
    /// The sound is over; its last state is on the clock.
    Done,
}

/// The movie's sound on its way into the mixer, one step at a time.
///
/// Until the device plays it, the sound is kept at the pictures' own place
/// ([`AudioClock::film_at`]): what lies before that is decoded and thrown away, or dropped from
/// the mixer's ring when it was queued already. So however late the decoder or the device comes
/// up, the first thing heard belongs to the picture on screen, and only then does the sound become
/// the pictures' clock.
struct SoundFeed<'a> {
    audio: CutsceneAudio<'a>,
    mixer: &'a sf_sound::MixerHandle,
    id: sf_sound::FedStreamId,
    source: sf_audio::playback::OutputFormat,
    /// The container's length, in seconds.
    duration: f64,
    /// The same in source frames: the audio stream can run past the last picture (music after the
    /// final frame), and pushing it would let the sound outrun the pictures.
    target: u64,
    /// Source frames pushed or thrown away.
    fed: u64,
    /// Seconds of the sound thrown away before they reached the mixer.
    dropped: f64,
    /// The decoded chunk and how much of it has been used.
    buffer: Vec<f32>,
    at: usize,
    /// The decoder has nothing more.
    decoded: bool,
    /// The device plays and the pictures follow.
    running: bool,
    /// The last position and when it moved: a playing stream that stands for five seconds is not
    /// playing any more (a dead device).
    moved: Option<(u64, Instant)>,
    /// The sound's position at the last step, in seconds.
    position: f64,
}

impl<'a> SoundFeed<'a> {
    fn new(
        audio: CutsceneAudio<'a>,
        mixer: &'a sf_sound::MixerHandle,
        id: sf_sound::FedStreamId,
        source: sf_audio::playback::OutputFormat,
        duration: f64,
    ) -> Self {
        Self {
            audio,
            mixer,
            id,
            source,
            duration,
            target: (duration * f64::from(source.sample_rate)).round().max(1.0) as u64,
            fed: 0,
            dropped: 0.0,
            buffer: Vec::new(),
            at: 0,
            decoded: false,
            running: false,
            moved: None,
            position: 0.0,
        }
    }

    fn step(&mut self, now: Instant, clock: &AudioClock) -> R<FeedStep> {
        let rate = f64::from(self.mixer.rate().max(1));
        let Some(mut played) = self.mixer.position_frames(self.id) else {
            // The mixer let go of the stream.
            clock.set_state(if self.running {
                AUDIO_ENDED
            } else {
                AUDIO_NONE
            });
            return Ok(FeedStep::Done);
        };
        if !self.running {
            let film = clock.film_at(now).as_secs_f64();
            let heard = self.mixer.heard_frames(self.id).unwrap_or(0) > 0;
            let behind = film - (self.dropped + played as f64 / rate);
            if heard && behind <= RUNNING_WAIT.as_secs_f64() {
                self.running = true;
            } else if behind > 0.0 {
                // Queued already: drop it from the ring. Decoded only: throw it away here, which
                // is right only while nothing older waits in the ring.
                let wanted = ((film - self.dropped) * rate).max(0.0) as u64;
                played = self.mixer.skip_to(self.id, wanted).unwrap_or(played);
                if self.mixer.pushed_frames(self.id) == Some(played) {
                    self.throw_away(film - (self.dropped + played as f64 / rate));
                }
            }
        }
        self.position = self.dropped + played as f64 / rate;
        clock.set_position((self.position.max(0.0) * 1e6) as u64);
        if self.running {
            clock.set_state(AUDIO_RUNNING);
            match self.moved {
                Some((at, since)) if at == played => {
                    if now.saturating_duration_since(since) > Duration::from_secs(5) {
                        clock.set_state(AUDIO_ENDED);
                        return Ok(FeedStep::Done);
                    }
                }
                _ => self.moved = Some((played, now)),
            }
        }
        if self.at < self.buffer.len() && self.fed < self.target {
            return Ok(self.push());
        }
        if !self.decoded && self.fed < self.target {
            self.decode()?;
            return Ok(FeedStep::Busy);
        }
        // Everything is queued: play out what is in the ring before the pictures go on alone.
        if self.mixer.pushed_frames(self.id).unwrap_or(0) > played {
            return Ok(FeedStep::Wait);
        }
        clock.set_state(if self.running {
            AUDIO_ENDED
        } else {
            AUDIO_NONE
        });
        Ok(FeedStep::Done)
    }

    /// Decode the next half second, in the source's own shape: the mixer resamples the fed stream
    /// to its rate, so the render here only maps channels (never a second resampler with its own
    /// boundary restarts).
    fn decode(&mut self) -> R<()> {
        let chunk = usize::try_from(self.source.sample_rate / 2)
            .unwrap_or(24_000)
            .max(1);
        self.buffer.clear();
        self.at = 0;
        let Some(part) = self.audio.read(chunk)? else {
            self.decoded = true;
            return Ok(());
        };
        let rendered = sf_audio::playback::render(
            &part,
            &sf_audio::playback::RenderOptions::plain(self.source),
        )?;
        self.buffer
            .extend(rendered.samples.iter().map(|s| f32::from(*s) / 32_768.0));
        Ok(())
    }

    /// Throw away up to `seconds` of the decoded chunk.
    fn throw_away(&mut self, seconds: f64) {
        let channels = usize::from(self.source.channels.max(1));
        let rate = f64::from(self.source.sample_rate.max(1));
        let left = (self.buffer.len().saturating_sub(self.at) / channels) as u64;
        let frames = ((seconds.max(0.0) * rate) as u64)
            .min(left)
            .min(self.target.saturating_sub(self.fed));
        self.at += usize::try_from(frames).unwrap_or(0) * channels;
        self.fed += frames;
        self.dropped += frames as f64 / rate;
    }

    /// Hand the mixer what it takes of the decoded chunk.
    fn push(&mut self) -> FeedStep {
        let channels = usize::from(self.source.channels.max(1));
        let room = usize::try_from(self.target.saturating_sub(self.fed)).unwrap_or(usize::MAX);
        let end = self
            .buffer
            .len()
            .min(self.at.saturating_add(room.saturating_mul(channels)));
        let taken = self
            .mixer
            .push(self.id, self.buffer.get(self.at..end).unwrap_or(&[]));
        self.at += taken * channels;
        self.fed = self.fed.saturating_add(taken as u64);
        if taken == 0 {
            FeedStep::Wait
        } else {
            FeedStep::Busy
        }
    }

    /// The last word on a sound that was not stopped.
    fn log_end(&self, stem: &str) {
        if !self.running {
            eprintln!(
                "spellforce: intro audio: {stem}: the sound cannot be moved forward to the picture: \
                 nothing of it is left at {:.2} s; the pictures stay on the wall clock",
                self.position
            );
        } else if self.position + 0.05 < self.duration {
            eprintln!(
                "spellforce: intro audio: {stem}: the stream ends {:.2} s before the container's \
                 length; the pictures run on the wall clock from there",
                self.duration - self.position
            );
        }
    }
}

/// The cutscene's audio, decoded as it is played.
enum CutsceneAudio<'a> {
    /// This round's Ogg Opus, in chunks ([`sf_audio::opus::Stream`]).
    Opus(sf_audio::opus::Stream<'a>),
    /// The whole cue decoded once: an older install's ADTS AAC (its decoder has no chunked
    /// reader here), or Opus for a device whose rate differs from the stream's.
    Whole(Option<sf_audio::decode::DecodedAudio>),
}

impl<'a> CutsceneAudio<'a> {
    /// Open the cue: Ogg Opus in chunks, an older install's ADTS AAC whole.
    fn open(bytes: &'a [u8], duration: f64) -> R<Self> {
        if sf_audio::opus::is_ogg_opus(bytes) {
            Ok(CutsceneAudio::Opus(sf_audio::opus::Stream::open(bytes)?))
        } else {
            Ok(CutsceneAudio::Whole(Some(
                sf_audio::adts::fit_to_duration(&sf_audio::decode::decode_adts(bytes)?, duration)?
                    .audio,
            )))
        }
    }

    /// The stream's own rate, before the device's render.
    fn sample_rate(&self) -> u32 {
        match self {
            CutsceneAudio::Opus(stream) => stream.sample_rate(),
            CutsceneAudio::Whole(audio) => audio.as_ref().map_or(48_000, |a| a.sample_rate),
        }
    }

    /// The stream's channel count.
    fn channels(&self) -> u16 {
        match self {
            CutsceneAudio::Opus(stream) => stream.channels(),
            CutsceneAudio::Whole(audio) => audio.as_ref().map_or(2, |a| a.channels),
        }
    }

    /// The next chunk of decoded samples, at most `frames` sample frames.
    fn read(&mut self, frames: usize) -> R<Option<sf_audio::decode::DecodedAudio>> {
        match self {
            CutsceneAudio::Opus(stream) => stream.read(frames),
            CutsceneAudio::Whole(audio) => Ok(audio.take()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A converted pair the setup already cropped shows its first picture at once: no bar
    /// measurement holds it, not even for a dark opening frame (the intro fades from black for
    /// 4.9 s, which the old hold turned into a 1.4 s frozen black window — video21). A stream
    /// without the setup's record is still measured before its first picture.
    #[test]
    #[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    fn a_cropped_pair_does_not_hold_its_first_picture() {
        let frame = |index: u64| VideoFrame {
            index,
            picture: sf_render::video::YuvFrame {
                width: 4,
                height: 4,
                y: vec![0; 16],
                u: vec![128; 4],
                v: vec![128; 4],
            },
        };
        let mut cropped = box_for(true);
        assert_eq!(cropped.accept(frame(0)).len(), 1);
        let mut measured = box_for(false);
        assert!(measured.accept(frame(0)).is_empty());
        assert_eq!(measured.held.len(), 1);
    }

    /// VID-2 measurement (video21): the stages between the trigger and the first moving
    /// picture, for converted movies (the owner's layout: `videos.ofpak` and no Bink file).
    /// `OPENFORCE_GAMEDATA` names the folder holding the pack; `OF_VIDEO_AUDIO=0` runs without
    /// sound. The log lines `video <stem> start: +N ms ...` are the stages.
    #[test]
    #[allow(clippy::unwrap_used, clippy::expect_used)]
    #[ignore = "heavy: plays the head of each converted movie, about 1 minute; needs OPENFORCE_GAMEDATA (and an audio device)"]
    fn start_times_of_the_converted_movies() {
        if std::env::var_os("OPENFORCE_GAMEDATA").is_none() {
            eprintln!("SKIP: OPENFORCE_GAMEDATA unset");
            return;
        }
        let with_audio = std::env::var("OF_VIDEO_AUDIO").map_or(true, |v| v != "0");
        let empty = std::env::temp_dir().join(format!("of-vid2-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        // The movie's sound goes through the game's mixer now: this test owns an offline one and
        // pulls it, as the device would, so the audio clock really advances.
        let mixer = Arc::new(Mutex::new(
            sf_sound::Mixer::new(sf_sound::MixerConfig::default()).unwrap(),
        ));
        let handle = sf_sound::MixerHandle::new(Arc::clone(&mixer));
        for stem in [
            "intro", "intro2", "intro3", "extro", "extro2", "extro3", "credits",
        ] {
            let t = Instant::now();
            let mut intro =
                Intro::start(&empty, &empty, stem, with_audio, Some(handle.clone())).unwrap();
            let mut moving = None;
            let mut sound = None;
            while t.elapsed() < Duration::from_secs(60) {
                let _ = intro.poll();
                let mut out = [0.0f32; 2 * 2048];
                mixer.lock().unwrap().render(&mut out);
                if moving.is_none() && intro.shown() >= 2 {
                    moving = Some(t.elapsed());
                }
                if sound.is_none() && intro.audio.state() == AUDIO_RUNNING {
                    sound = Some(t.elapsed());
                }
                if moving.is_some() && (sound.is_some() || !with_audio || stem == "credits") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            eprintln!("VID-2 {stem}: pictures moving {moving:?}, sound {sound:?}");
        }
        let _ = std::fs::remove_dir_all(&empty);
    }

    /// VID-1 measurement: the trigger-to-first-picture time of the campaign-1 extro with no
    /// converted pair (the trigger converts it) and with the background prefetch finished before
    /// the trigger. Prints both with the UI-thread part of `Intro::start` separately.
    #[test]
    #[allow(clippy::unwrap_used, clippy::expect_used)]
    #[ignore = "heavy: converts videos/extro.bik with ffmpeg twice, about 2 minutes; needs SPELLFORCE_INSTALL and ffmpeg"]
    fn extro_first_picture_after_the_trigger() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            eprintln!("SKIP: SPELLFORCE_INSTALL unset");
            return;
        };
        let root = std::env::temp_dir().join(format!("of-vid1-{}", std::process::id()));
        let first_picture = |cache: &Path| {
            let t = Instant::now();
            let mut intro = Intro::start(&install, cache, "extro", false, None).unwrap();
            let started = t.elapsed();
            while intro.shown() == 0 {
                assert!(t.elapsed() < Duration::from_secs(1800), "no first picture");
                let _ = intro.poll();
                std::thread::sleep(Duration::from_millis(5));
            }
            (started, t.elapsed())
        };
        let cold = root.join("cold");
        let (start, first) = first_picture(&cold);
        eprintln!("VID-1 no prefetch: Intro::start {start:?}, first picture {first:?}");

        let warm = root.join("warm");
        let prefetch = Prefetch::start(&install, &warm, "extro").expect("a prefetch starts");
        while !streams_ready(&warm, "extro") {
            std::thread::sleep(Duration::from_millis(200));
        }
        drop(prefetch);
        let (start, first) = first_picture(&warm);
        eprintln!("VID-1 prefetched: Intro::start {start:?}, first picture {first:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A trigger that arrives while the prefetch still converts waits for it: one conversion,
    /// and the scratch folder is gone afterwards.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_request_for_a_movie_in_flight_waits_instead_of_converting_again() {
        let dir = std::env::temp_dir().join(format!("of-vid1-wait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("m.av1");
        let done = Arc::new(AtomicBool::new(false));
        in_flight()
            .lock()
            .unwrap()
            .insert(key.clone(), Arc::clone(&done));
        let finisher = {
            let (done, dir) = (Arc::clone(&done), dir.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                std::fs::write(dir.join("m.av1"), b"x").unwrap();
                done.store(true, Ordering::SeqCst);
            })
        };
        let t = Instant::now();
        // No transcoder can be located here, and none is needed: the request only waits.
        let program = std::path::Path::new("ffmpeg-that-does-not-exist");
        let transcoder = Transcoder::with_program(program);
        ensure_streams(
            &transcoder,
            &dir.join("m.bik"),
            &dir,
            "m",
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(t.elapsed() >= Duration::from_millis(150), "it did not wait");
        assert!(streams_ready(&dir, "m"));
        finisher.join().unwrap();
        in_flight().lock().unwrap().remove(&key);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A movie of `pictures` small pictures at 10 a second, all decoded, and its picture channel.
    #[allow(clippy::unwrap_used)]
    fn movie(pictures: u64, with_audio: bool) -> (Intro, SyncSender<Picture>) {
        let (tx, frames) = mpsc::sync_channel(usize::try_from(pictures).unwrap());
        for index in 0..pictures {
            tx.try_send(Picture {
                index,
                frame: Frame {
                    width: 1,
                    height: 1,
                    rgba8: vec![0, 0, 0, 255],
                },
            })
            .unwrap();
        }
        let intro = Intro {
            frames,
            stop: Arc::new(AtomicBool::new(false)),
            fps: 10.0,
            pending: None,
            current: None,
            fitted: None,
            started: None,
            gate: None,
            audio: Arc::new(AudioClock::default()),
            with_audio,
            clock: MediaClock::default(),
            shown: 0,
            pacing: Pacing::default(),
            asked: Instant::now(),
            stem: "test".to_string(),
        };
        (intro, tx)
    }

    /// Play the movie to `until` milliseconds in 20 ms frames; the last picture's index.
    fn play(intro: &mut Intro, until: u64) -> Option<u64> {
        let zero = Instant::now();
        for ms in (0..=until).step_by(20) {
            let _ = intro.poll_at(zero + Duration::from_millis(ms));
        }
        intro.current.as_ref().map(|p| p.index)
    }

    /// A mixer nobody pulls but the test, and its handle.
    #[allow(clippy::unwrap_used)]
    fn offline() -> (Arc<Mutex<sf_sound::Mixer>>, sf_sound::MixerHandle) {
        let config = sf_sound::MixerConfig {
            sample_rate: 8_000,
            ..sf_sound::MixerConfig::default()
        };
        let mixer = Arc::new(Mutex::new(sf_sound::Mixer::new(config).unwrap()));
        let handle = sf_sound::MixerHandle::new(Arc::clone(&mixer));
        (mixer, handle)
    }

    const RAMP_SECONDS: u32 = 60;

    /// A mono sound of [`RAMP_SECONDS`] whose samples say where they are: they rise evenly from 0
    /// to the loudest over its whole length.
    fn ramp() -> sf_audio::decode::DecodedAudio {
        let frames = 8_000 * RAMP_SECONDS;
        sf_audio::decode::DecodedAudio {
            format: sf_audio::decode::AudioFormat::Opus,
            sample_rate: 8_000,
            channels: 1,
            frames: u64::from(frames),
            skipped_bytes: 0,
            raw: (0..frames)
                .flat_map(|i| ((u64::from(i) * 32_767 / u64::from(frames)) as i16).to_le_bytes())
                .collect(),
        }
    }

    /// When the sound's two halves work, in milliseconds since the first picture.
    #[derive(Clone, Copy, Debug)]
    struct Late {
        /// The movie's sound thread comes up.
        feed: u64,
        /// The device starts to pull the mixer.
        device: u64,
        /// The device pulls nothing in this span (a pause).
        pause: (u64, u64),
    }

    /// One 10 ms step of a played movie.
    #[derive(Clone, Copy, Debug)]
    struct Seen {
        ms: u64,
        picture: u64,
        /// The movie time of the first sample heard in this step (by the ramp), if any was.
        heard: Option<f64>,
        state: u8,
    }

    /// Play a movie of 100 s with the ramp as its sound, on a clock of the test's own.
    #[allow(clippy::unwrap_used)]
    fn play_with_sound(late: Late, until: u64) -> (Intro, Vec<Seen>) {
        let (mut intro, _tx) = movie(1_000, true);
        let (mixer, handle) = offline();
        let id = handle.open_stream(8_000, 1).unwrap();
        let mut feed = SoundFeed::new(
            CutsceneAudio::Whole(Some(ramp())),
            &handle,
            id,
            sf_audio::playback::OutputFormat::new(8_000, 1).unwrap(),
            100.0,
        );
        let gain = f64::from(mixer.lock().unwrap().movie_gain());
        assert!(gain > 0.0);
        let zero = Instant::now();
        let mut done = false;
        let mut seen = Vec::new();
        for ms in (0..=until).step_by(10) {
            let now = zero + Duration::from_millis(ms);
            let _ = intro.poll_at(now);
            let mut heard = None;
            if ms >= late.device && !(late.pause.0..late.pause.1).contains(&ms) {
                let before = handle.heard_frames(id);
                let mut out = [0.0f32; 2 * 80];
                mixer.lock().unwrap().render(&mut out);
                if handle.heard_frames(id) > before {
                    let value = f64::from(out.first().copied().unwrap_or(0.0)) / gain;
                    heard = Some(value * 32_768.0 / 32_767.0 * f64::from(RAMP_SECONDS));
                }
            }
            let mut steps = 0;
            while !done && ms >= late.feed {
                match feed.step(now, &intro.audio).unwrap() {
                    FeedStep::Busy => {}
                    FeedStep::Wait => break,
                    FeedStep::Done => done = true,
                }
                steps += 1;
                assert!(steps < 10_000, "the feed spins at {ms} ms");
            }
            seen.push(Seen {
                ms,
                picture: intro.current.as_ref().map_or(0, |p| p.index),
                heard,
                state: intro.audio.state(),
            });
        }
        (intro, seen)
    }

    /// The longest time one picture of the running movie stood, in milliseconds (the first
    /// picture's wait is [`start_of`]); and no picture was taken back or left out.
    #[allow(clippy::unwrap_used)]
    fn longest_hold(seen: &[Seen]) -> u64 {
        let mut running = seen.iter().skip_while(|s| s.picture == 0);
        let first = running.next().unwrap();
        assert_eq!(first.picture, 1);
        let (mut since, mut last, mut longest) = (first.ms, 1, 0);
        for s in running {
            assert!(
                s.picture == last || s.picture == last + 1,
                "{s:?} after {last}"
            );
            longest = longest.max(s.ms - since);
            if s.picture != last {
                (since, last) = (s.ms, s.picture);
            }
        }
        longest
    }

    /// When the movie began to move, in milliseconds: its second picture less the 100 ms the
    /// first one lasts.
    #[allow(clippy::unwrap_used)]
    fn start_of(seen: &[Seen]) -> u64 {
        seen.iter().find(|s| s.picture == 1).unwrap().ms - 100
    }

    /// Play with a sound that is `late`, by its decoder, by the device and by both, and check what
    /// holds however late it is: what is heard belongs to the picture on screen and runs on
    /// without a gap, no picture is left out, and at the end the movie is behind by its start
    /// only. Each run goes to `check` with the movie time of the first sample heard.
    #[allow(clippy::unwrap_used)]
    fn with_late_sound(late: u64, check: impl Fn(Late, &Intro, &[Seen], f64)) {
        for (feed, device) in [(late, 0), (0, late), (late, late)] {
            let at = Late {
                feed,
                device,
                pause: (0, 0),
            };
            let (intro, seen) = play_with_sound(at, late + 10_000);
            assert_eq!(intro.pacing.dropped, 0, "{at:?}");
            let first = seen.iter().find(|s| s.heard.is_some()).unwrap();
            assert!(first.ms <= late + 30, "{at:?}: heard only at {first:?}");
            let mut before: Option<f64> = None;
            for s in seen.iter().filter(|s| s.ms >= first.ms) {
                let sound = s.heard.unwrap();
                let picture = s.picture as f64 / 10.0;
                assert!(
                    (picture - 0.03..picture + 0.15).contains(&sound),
                    "{at:?}: {s:?}"
                );
                if let Some(before) = before {
                    assert!(
                        (sound - before - 0.01).abs() < 0.004,
                        "{at:?}: a gap at {s:?}"
                    );
                }
                before = Some(sound);
            }
            let last = seen.last().unwrap();
            assert_eq!(last.state, AUDIO_RUNNING, "{at:?}");
            let expected = (last.ms - start_of(&seen)) / 100;
            assert!(last.picture.abs_diff(expected) <= 1, "{at:?}: {last:?}");
            check(at, &intro, &seen, first.heard.unwrap());
        }
    }

    /// An ordinary slow start: the first picture waits for the sound, and the sound is heard from
    /// its very first sample (PERF-01-R27-perf207-4).
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_sound_within_the_start_wait_loses_nothing() {
        for late in [0u64, 2_900] {
            with_late_sound(late, |at, intro, seen, first| {
                assert!(first < 0.002, "{at:?}: the sound begins at {first} s");
                let start = start_of(seen);
                assert!((late..=late + 40).contains(&start), "{at:?}: {start}");
                let waited = u64::try_from(intro.clock.waited.unwrap().as_millis()).unwrap();
                assert!((late..=late + 40).contains(&waited), "{at:?}: {waited}");
                assert!(longest_hold(seen) <= 120, "{at:?}");
            });
        }
    }

    /// A sound later than the start's wait catches up: it is first heard at the place of the
    /// picture on screen, and the running movie never stands still for it longer than
    /// [`RUNNING_WAIT`] (the long game's movie ran 3.4 s ahead of its sound to its end).
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_later_sound_starts_at_the_pictures_place() {
        for late in [4_000u64, 30_000] {
            with_late_sound(late, |at, intro, seen, first| {
                let film = (late - 3_000) as f64 / 1_000.0;
                assert!((first - film).abs() < 0.04, "{at:?}: heard from {first} s");
                assert!((3_000..=3_040).contains(&start_of(seen)), "{at:?}");
                assert_eq!(intro.clock.waited, Some(START_WAIT), "{at:?}");
                // A picture lasts 100 ms; the wait would come on top of it.
                let hold = longest_hold(seen);
                assert!(hold <= 100 + 250, "{at:?}: a picture stood {hold} ms");
            });
        }
    }

    /// The same through the decoder that reads in chunks: thirty seconds of Ogg Opus are decoded
    /// and thrown away, and the stream goes on at the pictures' place.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_late_opus_stream_is_decoded_up_to_the_picture() {
        let pcm: Vec<i16> = (0..8_000 * 40)
            .map(|i| if i % 40 < 20 { 6_000 } else { -6_000 })
            .collect();
        let bytes =
            sf_audio::opus::encode_opus(&pcm, 1, 8_000, 16_000, sf_audio::opus::Content::Speech, 0)
                .unwrap();
        let (mixer, handle) = offline();
        let audio = CutsceneAudio::open(&bytes, 40.0).unwrap();
        let source =
            sf_audio::playback::OutputFormat::new(audio.sample_rate(), audio.channels()).unwrap();
        let id = handle
            .open_stream(source.sample_rate, source.channels)
            .unwrap();
        let mut feed = SoundFeed::new(audio, &handle, id, source, 40.0);
        let clock = AudioClock::default();
        let zero = Instant::now();
        clock.set_film(Some((zero, Duration::ZERO)));
        let now = zero + Duration::from_secs(30);
        while feed.step(now, &clock).unwrap() == FeedStep::Busy {}
        assert_eq!(clock.state(), AUDIO_PENDING, "nothing is heard yet");
        mixer.lock().unwrap().render(&mut [0.0; 2 * 80]);
        while feed.step(now, &clock).unwrap() == FeedStep::Busy {}
        assert_eq!(clock.state(), AUDIO_RUNNING);
        let position = clock.position().as_secs_f64();
        assert!((position - 30.01).abs() < 0.005, "{position}");
        assert_eq!(handle.heard_frames(id), Some(80));
    }

    /// A pause (the device stands still and comes back) holds the picture where it is and goes on
    /// from there: before the sound was up the pictures run on, and it joins them.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_paused_sound_holds_the_picture_and_goes_on_from_there() {
        let at = Late {
            feed: 4_000,
            device: 0,
            pause: (10_000, 13_000),
        };
        let (intro, seen) = play_with_sound(at, 20_000);
        assert!(longest_hold(&seen) >= 2_900, "the picture waits");
        assert_eq!(intro.pacing.dropped, 0);
        let picture = |ms: u64| seen.iter().find(|s| s.ms == ms).unwrap().picture;
        assert!(picture(12_990) <= picture(10_000) + 1);
        assert!((19..=21).contains(&(picture(15_000) - picture(13_000))));
        // A device that pauses before it was ever heard: the pictures do not wait for it.
        let at = Late {
            feed: 0,
            device: 0,
            pause: (0, 5_000),
        };
        let (_, seen) = play_with_sound(at, 8_000);
        assert!(longest_hold(&seen) <= 350);
        assert_eq!(seen.last().unwrap().state, AUDIO_RUNNING);
    }

    /// A sound that is over before it could start cannot be moved forward: the pictures stay on
    /// the wall clock, without a hold.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_sound_with_nothing_left_leaves_the_wall_clock() {
        // The first picture waits for the sound first, so the movie is that much behind the clock.
        let waited = u64::try_from(START_WAIT.as_millis()).unwrap();
        let late = u64::from(RAMP_SECONDS) * 1_000 + waited + 2_000;
        for (feed, device) in [(late, 0), (0, late)] {
            let at = Late {
                feed,
                device,
                pause: (0, 0),
            };
            let (_, seen) = play_with_sound(at, late + 5_000);
            assert!(seen.iter().all(|s| s.heard.is_none()), "{at:?}");
            assert!(longest_hold(&seen) <= 350, "{at:?}");
            assert_eq!(seen.last().unwrap().state, AUDIO_NONE, "{at:?}");
        }
    }

    /// Skipping the movie while its late sound is still being caught up, or waits for a device
    /// that never pulls, ends the sound's thread and closes its stream.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_skip_ends_a_sound_that_has_not_started() {
        let bytes = sf_audio::opus::encode_opus(
            &vec![1_000; 8_000 * 20],
            1,
            8_000,
            16_000,
            sf_audio::opus::Content::Speech,
            0,
        )
        .unwrap();
        let (mixer, handle) = offline();
        let (intro, _tx) = movie(10, true);
        let (gate_tx, gate) = mpsc::sync_channel::<()>(1);
        gate_tx.send(()).unwrap();
        intro
            .audio
            .set_film(Some((Instant::now(), Duration::from_secs(5))));
        spawn_audio(
            Some(bytes),
            20.0,
            gate,
            &intro.stop,
            &intro.audio,
            Instant::now(),
            "test",
            Some(handle),
        )
        .unwrap();
        let open = |wanted: usize| {
            let t = Instant::now();
            while mixer.lock().unwrap().fed_stream_count() != wanted {
                assert!(t.elapsed() < Duration::from_secs(10), "still not {wanted}");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        open(1);
        drop(intro);
        open(0);
    }

    /// The movie's last log line says when the picture was farthest from the sound, which way, and
    /// whether pictures were missing until then.
    #[test]
    fn the_summary_names_the_moment_of_the_largest_offset() {
        let mut pacing = Pacing::default();
        let now = Instant::now();
        pacing.offset(now, 10, 1.0, 1.02);
        pacing.starved = 3;
        pacing.offset(now, 12, 1.2, 1.7);
        pacing.starved = 9;
        pacing.offset(now, 20, 2.0, 1.9);
        assert_eq!(
            (pacing.worst.picture, pacing.worst.starved),
            (12, 3),
            "{:?}",
            pacing.worst
        );
        assert!((pacing.worst.ms + 500.0).abs() < 1e-6 && (pacing.worst.audio - 1.7).abs() < 1e-9);
        let text = pacing.summary();
        assert!(
            text.ends_with(
                "the largest, -500.0 ms, at 1.70 s of the sound with picture 12 on screen, \
                 3 starved poll(s) up to then"
            ),
            "{text}"
        );
    }

    /// Without a sound (none in the movie, no device, or one that never comes up) the wall clock
    /// runs: at once when there is none to wait for, after the patience when there might be.
    #[test]
    fn a_movie_whose_sound_never_starts_keeps_the_wall_clock() {
        let last = |mut intro: Intro| play(&mut intro, 20_000);
        let (silent, _a) = movie(1_000, false);
        assert_eq!(last(silent), Some(200));
        let (no_device, _b) = movie(1_000, true);
        no_device.audio.set_state(AUDIO_NONE);
        assert_eq!(last(no_device), Some(200));
        let (never, _c) = movie(1_000, true);
        assert_eq!(last(never), Some(170));
    }

    /// A sound that ends, or dies before the movie does, hands the clock over at the picture on
    /// screen: the pictures go on from there without a jump or a hold.
    #[test]
    fn the_pictures_run_on_from_where_the_sound_stopped() {
        for (state, position_ms) in [(AUDIO_ENDED, 5_000u64), (AUDIO_NONE, 5_000)] {
            let zero = Instant::now();
            let mut clock = MediaClock::default();
            let at = |ms: u64| zero + Duration::from_millis(ms);
            let position = Duration::from_millis(position_ms);
            assert_eq!(clock.at(at(5_000), zero, AUDIO_RUNNING, position), position);
            assert_eq!(clock.at(at(5_020), zero, state, position), position);
            assert_eq!(
                clock.at(at(6_020), zero, state, position),
                Duration::from_millis(6_000)
            );
        }
        // Dead from its first moment on, five seconds after the pictures were on the wall clock.
        let zero = Instant::now();
        let mut clock = MediaClock::default();
        let at = |ms: u64| zero + Duration::from_millis(ms);
        clock.at(at(3_000), zero, AUDIO_PENDING, Duration::ZERO);
        clock.at(at(4_000), zero, AUDIO_PENDING, Duration::ZERO);
        clock.at(at(4_100), zero, AUDIO_RUNNING, Duration::ZERO);
        let on = clock.at(at(9_200), zero, AUDIO_ENDED, Duration::ZERO);
        assert_eq!(on, Duration::from_secs(1), "the picture on screen");
    }

    #[test]
    fn a_wide_window_gets_side_bars_and_the_picture_keeps_its_height() {
        // 720x576 on 1920x1080: canvas 1024x576 (16:9), bars of 152 px each side.
        assert_eq!(fitted_size(720, 576, (1920, 1080)), (1024, 576));
        // 3440x1440 is 2.389:1: 1376 wide.
        assert_eq!(fitted_size(720, 576, (3440, 1440)), (1376, 576));
    }

    #[test]
    fn the_cropped_2_to_1_picture_fills_a_16_9_window_width_with_thin_bars() {
        // 720x360 picture on 1920x1080: canvas 720x405 (16:9), bars of 22.5 px top and bottom.
        assert_eq!(fitted_size(720, 360, (1920, 1080)), (720, 405));
    }

    #[test]
    fn the_bars_are_measured_from_the_picture_rows() {
        // 108 black rows, 360 picture rows, 108 black rows; the last bar row carries a little ringing.
        let mut row_max = vec![3u8; 576];
        for row in row_max.iter_mut().skip(108).take(360) {
            *row = 200;
        }
        if let Some(ringing) = row_max.get_mut(468) {
            *ringing = 49;
        }
        assert_eq!(measure_bars(&row_max), (108, 108));
        // A frame without picture rows is left whole.
        assert_eq!(measure_bars(&[0u8; 576]), (0, 0));
    }

    #[test]
    fn a_window_of_the_pictures_own_shape_adds_nothing() {
        assert_eq!(fitted_size(720, 576, (1280, 1024)), (720, 576));
    }

    #[test]
    fn a_tall_window_gets_bars_above_and_below() {
        assert_eq!(fitted_size(720, 576, (720, 1000)), (720, 1000));
    }

    /// A 16x64 picture whose luma depends on the row.
    fn picture_frame(index: u64, luma_of_row: impl Fn(usize) -> u8) -> VideoFrame {
        let (width, height) = (16u32, 64u32);
        let y = (0..height as usize)
            .flat_map(|row| std::iter::repeat_n(luma_of_row(row), width as usize))
            .collect();
        VideoFrame {
            index,
            picture: sf_render::video::YuvFrame {
                width,
                height,
                y,
                u: vec![128; 8 * 32],
                v: vec![128; 8 * 32],
            },
        }
    }

    /// Baked black bars of 8 rows top and bottom around a 48-row picture.
    fn barred(row: usize) -> u8 {
        if (8..56).contains(&row) {
            200
        } else {
            3
        }
    }

    #[test]
    fn the_first_presented_picture_already_has_the_final_crop() {
        let mut letterbox = Letterbox::default();
        // Black lead-in and a dim fade (no lit picture, no bars measured yet): nothing goes out.
        let mut shown = letterbox.accept(picture_frame(0, |_| 16));
        shown.extend(letterbox.accept(picture_frame(1, |_| 40)));
        assert!(shown.is_empty());
        // The lit pictures give the crop; everything held leaves cropped, from picture 0.
        for index in 2..2 + CROP_SAMPLES as u64 {
            shown.extend(letterbox.accept(picture_frame(index, barred)));
        }
        let first = shown.first();
        assert_eq!(
            first.map(|p| (p.index, p.frame.width, p.frame.height)),
            Some((0, 16, 48))
        );
        assert_eq!(first.map(|p| p.frame.rgba8.len()), Some(16 * 48 * 4));
        assert!(shown.iter().all(|p| p.frame.height == 48));
        // Pictures after the crop is fixed are cropped as they come.
        let later = letterbox.accept(picture_frame(9, barred));
        assert_eq!(later.len(), 1);
        assert_eq!(later.first().map(|p| p.frame.height), Some(48));
    }

    #[test]
    fn a_video_without_lit_pictures_is_released_whole_at_the_cap() {
        let mut letterbox = Letterbox::default();
        let mut shown = Vec::new();
        for index in 0..MAX_HELD as u64 {
            shown.extend(letterbox.accept(picture_frame(index, |_| 16)));
        }
        assert_eq!(shown.len(), MAX_HELD);
        assert!(shown.iter().all(|p| p.frame.height == 64));
    }

    #[test]
    fn the_picture_sits_centred_on_black() {
        let picture = Frame {
            width: 2,
            height: 1,
            rgba8: vec![9, 9, 9, 255, 8, 8, 8, 255],
        };
        let out = bars(&picture, 4, 1);
        assert_eq!(
            out.rgba8,
            vec![0, 0, 0, 255, 9, 9, 9, 255, 8, 8, 8, 255, 0, 0, 0, 255]
        );
    }
}

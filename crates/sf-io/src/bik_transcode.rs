// SPDX-License-Identifier: GPL-3.0-or-later
//! Wave AI - the Bink transcode driver: `.bik` in, an H.264 video stream + Opus out, and the two
//! instruments compared.
//!
//! `docs/DECISIONS.md` D7 (and the owner's D21a ruling: *"It does not matter as long as the
//! files play correctly"*) sanctions **transcoding** the seven cutscenes instead of decoding
//! Bink in-tree. This module is that conversion step and nothing more: it reads the container
//! with [`crate::bik`], hands the file to an external `ffmpeg`, and then proves that what came
//! out agrees with what the container said.
//!
//! # The codec (owner ruling 2026-11-24)
//!
//! **H.264 (Annex-B) + Opus** is what the stage writes: x264, through the libx264 encoder of
//! ffmpeg's GPL builds, reaches the AV1 stream the round-50 stage wrote at the same measured
//! quality (mean VMAF within 0.03 over the seven movies) in about a twentieth of the encoding
//! time, for **1.66x** its video bytes - +53 MB on the whole set, which the owner judged worth
//! the hour (`docs/spec/VIDEO-01.md`, VIDEO-01-06). AV1 is no longer encoded, but it is still
//! **decoded** ([`crate::av1`], rav1d), so an install converted before the ruling keeps playing
//! and a re-run does not re-encode it.
//!
//! # The boundary this module does not cross
//!
//! This makes the files **play correctly in any player**. The engine's own playback reads the
//! **separate stream pair** [`Transcoder::transcode_streams`] writes (an Annex-B H.264 or
//! low-overhead-OBU AV1 stream + an Ogg Opus stream): that pair is decoded by [`crate::h264`]
//! (openh264) or [`crate::av1`] (rav1d) and by `sf-audio`'s `opus` module, and paced/played by
//! `sfkit`'s `video.decode` / `video.play`. **This module is still not a player**, and the MP4 it
//! writes is still the artefact for external players.
//!
//! # The black bars (video-r50)
//!
//! [`Transcoder::transcode`] and [`Transcoder::transcode_streams`] both **auto-crop** the bars
//! baked into the frame (88..108 rows on the letterboxed 720x576 movies) with ffmpeg's
//! `cropdetect` over the **whole** movie, taking the intersection of every frame's reading so the
//! crop **never cuts picture**, and applying it only to a **balanced letterbox** (both bars at
//! least 32 rows and within 8 of each other). A credits card, whose "content box" is its moving
//! text, and a movie with no bars stay whole, as the brief requires. The crop is recorded in the
//! report and in a `<stem>.crop` sidecar next to the engine pair, so the player letterboxes the
//! (already-cropped) picture correctly and the crop is auditable.
//!
//! # The instruments
//!
//! Two independent readings are compared, and a disagreement is a **named refusal**
//! ([`verify_produced`]), not a warning:
//!
//! 1. the **container** ([`Summary`] from [`crate::bik`]): frames, picture size, frame rate,
//!    audio track count, and `frames / fps` as the clip length;
//! 2. the **produced file** ([`Mp4Info`], parsed here): the movie duration, the video track's
//!    presentation duration and picture size (post-crop), and its audio track count.
//!
//! The produced file is read by our own box walker rather than by `ffprobe`, so the acceptance
//! does not depend on a second external tool agreeing with the first.
//!
//! # ffmpeg is not a build dependency
//!
//! Nothing here links a codec. [`Transcoder::locate`] looks for the program at run time -
//! `SPELLFORCE_FFMPEG` first, then `PATH` - and **refuses by name** when it is absent, so the
//! workspace builds and its tests pass on a machine with no ffmpeg at all. The process is
//! bounded three ways: [`Transcoder::timeout`] (30 minutes by default), the caller's stop flag,
//! and [`NO_PROGRESS_LIMIT`] - a child that shows no sign of progress for five minutes is killed
//! **by its own handle** and refused with its pid.
//!
//! Its output is never piped: stderr and the `-progress` stream go to files in a scratch
//! directory, and the tail of stderr is kept for the error. A pipe would be a trap - `cropdetect`
//! writes about 1.4 MB of readings for `extro2` (twenty pipe buffers), so an undrained pipe leaves
//! ffmpeg blocked in `write` at 0 % CPU with no timeout of its own, which is the stall a setup hit
//! in the crop pass (lane cropstall20).
//!
//! # Where it writes
//!
//! **Only** into the output directory the caller supplies (`docs/ARCHITECTURE.md` section 5: the run
//! directory rule) and one scratch directory per child under the system temporary directory
//! (`openforce-ffmpeg-<pid>-<n>`, removed before the call returns). The input is opened read-only,
//! the installation is never written, and the driver creates no other file: one `<stem>.mp4` (or
//! one `<stem>.h264` + `<stem>.opus` + `<stem>.crop`) per call.

use crate::bik::{Bik, Summary};
use sf_core::error::{Error, ErrorKind, R};
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Environment variable that names the ffmpeg program; it wins over the `PATH` search.
pub const FFMPEG_ENV: &str = "SPELLFORCE_FFMPEG";

/// How long one file may take. The longest movie (`extro2`, 9,901 frames) measured 1,635 s with
/// the round-50 libaom build, so one hour is still a hard bound on a stuck process. H.264
/// finishes far inside it (the whole set is about five minutes with the crop passes).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(3_600);

/// The accepted gap between the container's `frames / fps` and the produced video track's
/// duration, in seconds. One frame at 25 fps is 0.040 s, so this allows more than one frame and
/// still catches a dropped or duplicated frame batch.
pub const DURATION_TOLERANCE_SECONDS: f64 = 0.05;

/// Extension and container of the produced file.
pub const OUTPUT_EXTENSION: &str = "mp4";

/// Extension of the engine-side video stream: Annex-B H.264, read without a demuxer by
/// `openh264` through [`crate::h264`]. AV1 remains readable (`.av1`, rav1d) for installs
/// converted before the owner's 2026-11-24 ruling, but the stage no longer writes it.
pub const STREAM_VIDEO_EXTENSION: &str = "h264";

/// Extension of the engine-side audio stream. It is read without a demuxer: `sf-audio`'s opus
/// module takes the Ogg pages.
pub const STREAM_AUDIO_EXTENSION: &str = "opus";

/// The sidecar that records the crop the stage applied, next to the engine pair.
pub const CROP_EXTENSION: &str = "crop";

/// The sidecar that records the container's frame rate, length and audio presence, next to the
/// engine pair. A packed install has no `.bik` (the original's cutscene is not copied): the player
/// paces the decoded stream from this record instead of reading the Bink header.
pub const META_EXTENSION: &str = "meta";
/// The meta sidecar's first line (a reader refuses another format).
pub const META_MAGIC: &str = "openforce.video.meta.v1";

/// What a converted cutscene needs to play without its Bink container: the source's frame rate,
/// length and audio presence, as the container's header declared them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoMeta {
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    pub duration_seconds: f64,
    pub audio: bool,
}

impl VideoMeta {
    /// The sidecar's text: the magic, then one `key=value` per field.
    pub fn to_text(self) -> String {
        format!(
            "{META_MAGIC}\nfps_numerator={}\nfps_denominator={}\nduration_milliseconds={}\naudio={}\n",
            self.fps_numerator,
            self.fps_denominator.max(1),
            (self.duration_seconds.max(0.0) * 1000.0).round() as u64,
            u8::from(self.audio)
        )
    }

    /// Parse the sidecar; `None` for another magic, a missing field or a frame rate of zero.
    pub fn parse(bytes: &[u8]) -> Option<VideoMeta> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut lines = text.lines();
        if lines.next()?.trim() != META_MAGIC {
            return None;
        }
        let mut meta = VideoMeta {
            fps_numerator: 0,
            fps_denominator: 0,
            duration_seconds: 0.0,
            audio: false,
        };
        let mut seen = [false; 4];
        for line in lines {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "fps_numerator" => {
                    meta.fps_numerator = value.trim().parse().ok()?;
                    seen[0] = true;
                }
                "fps_denominator" => {
                    meta.fps_denominator = value.trim().parse().ok()?;
                    seen[1] = true;
                }
                "duration_milliseconds" => {
                    let ms: u64 = value.trim().parse().ok()?;
                    meta.duration_seconds = ms as f64 / 1000.0;
                    seen[2] = true;
                }
                "audio" => {
                    meta.audio = value.trim() != "0";
                    seen[3] = true;
                }
                _ => {}
            }
        }
        if !seen.iter().all(|s| *s) || meta.fps_numerator == 0 || meta.fps_denominator == 0 {
            return None;
        }
        Some(meta)
    }
}

/// One line naming the engine-side streams, for a report a human reads.
pub const STREAM_FORMAT: &str = "H.264 (Annex-B) + Ogg Opus (no demuxer; openh264 + sf-audio)";

/// One line naming the produced MP4, for a report a human reads.
pub const OUTPUT_FORMAT: &str = "mp4 (H.264 High + Opus, +faststart)";

/// The H.264 encoder: x264 through ffmpeg's GPL build, the one H.264 encoder every desktop
/// build of ffmpeg ships (Windows, Linux and macOS alike). A build without it refuses by name
/// rather than silently writing a different quality.
const H264_ENCODERS: [&str; 1] = ["libx264"];

/// x264's constant-quality factor, matched to the AV1 stream the round-50 stage wrote
/// (`docs/spec/VIDEO-01.md`, VIDEO-01-06: VMAF against the decoded Bink source; the mean over the
/// seven movies is 0.03 below the AV1 set's).
const H264_CRF: &str = "23";

/// x264's preset. `slow` matches the AV1 set's quality in 232 s for the seven movies; `veryslow`
/// saves about 7 % of the bytes for several times that.
const H264_PRESET: &str = "slow";

/// The Opus bitrate tier: the music tier (the highest the stage offers), per the owner's 11-08
/// "highest bitrate tier" ruling.
const OPUS_BITRATE: &str = "320k";

/// libopus complexity (0..10): always 10, the owner's fixed highest-quality setting.
const OPUS_COMPLEXITY: &str = "10";

/// The tail of a child's stderr the driver keeps: quoted in an error message, and the window the
/// crop is measured over ([`Transcoder::measure_crop`] states why the window is the tail).
const MAX_STDERR_BYTES: usize = 8_192;

/// How long a child may show **no sign of progress** before the driver kills it.
///
/// The whole set converts in 232 s and the slowest single pass measured on this machine (the crop
/// pass over `extro2`, 9,901 frames) takes 5 s, so five minutes of complete silence is not a slow
/// machine - it is a child that will never finish (a device that stopped answering, a file locked
/// by another programme). The setup then fails the stage by name instead of waiting out the
/// hour-long [`DEFAULT_TIMEOUT`]: a stall with no CPU is not a long conversion.
pub const NO_PROGRESS_LIMIT: Duration = Duration::from_secs(300);

/// Poll interval while waiting for the child.
const WAIT_POLL: Duration = Duration::from_millis(25);

/// The black threshold `cropdetect` uses. The baked bars sit at studio black (luma 16); the
/// threshold 18 counts only that and a level above it, so dark picture rows (17 and up) stay
/// with the picture - a credits card, whose text is the only content, is not mistaken for bars.
const CROP_LIMIT: u32 = 18;

/// A bar thinner than this many rows/columns is a text card's margin, not a letterbox. The
/// shipped cutscenes' bars are 88..108 rows.
const MIN_BAR: u32 = 32;

/// How far the two bars of a letterbox may differ (cropdetect's even-rounding jitter plus a dark
/// picture edge). A card whose content box changes shape between frames is not a letterbox.
const BAR_BALANCE: u32 = 8;

// --- stopping ----------------------------------------------------------------------------------

/// What a run watches for "the caller wants this to stop": nothing, or the caller's flag.
///
/// The setup's Stop button sets that flag; the driver then kills its ffmpeg and every later call
/// sees the flag, so a stopped job ends within one poll interval instead of finishing the movie.
#[derive(Clone, Copy)]
enum Stop<'a> {
    /// Nobody can stop this run.
    Never,
    /// The caller's flag: stop when it is set.
    Flag(&'a AtomicBool),
}

impl Stop<'_> {
    fn cancelled(self) -> bool {
        match self {
            Stop::Never => false,
            Stop::Flag(flag) => flag.load(Ordering::Relaxed),
        }
    }
}

/// The refusal a stopped run returns. The caller recognises it by [`is_stopped`].
fn stopped() -> Error {
    Error::new(ErrorKind::Io)
        .context("the conversion was stopped on request")
        .context(STOPPED_MARKER)
}

/// The marker [`stopped`] puts in the error trail, so a caller can tell a stop from a failure.
const STOPPED_MARKER: &str = "openforce:stopped";

/// True when `error` is the refusal [`stopped`] produces (the run was cancelled, not broken).
pub fn is_stopped(error: &Error) -> bool {
    error.to_string().contains(STOPPED_MARKER)
}

/// The marker a watchdog kill puts in the error trail (see [`NO_PROGRESS_LIMIT`]).
const STALLED_MARKER: &str = "openforce:no-progress";

/// True when `error` is the refusal a **silent child** produces: the driver killed it after
/// [`NO_PROGRESS_LIMIT`] without progress and named its pid.
///
/// A stage that sees this stops asking: a device or a file that stopped answering will not answer
/// for the next movie either, and every later pass would wait out the limit again.
pub fn is_stalled(error: &Error) -> bool {
    error.to_string().contains(STALLED_MARKER)
}

// --- the crop --------------------------------------------------------------------------------

/// The crop `cropdetect` measured, or "none" (a full frame). `x`/`y` are the top-left corner of
/// the kept picture; `width`/`height` its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Crop {
    /// The `crop=W:H:X:Y` form the filter and the sidecar use.
    pub fn to_filter(&self) -> String {
        format!("crop={}:{}:{}:{}", self.width, self.height, self.x, self.y)
    }

    /// The picture size the crop keeps, as a `(width, height)` pair.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

/// Parse one `crop=W:H:X:Y` token out of a `cropdetect` log line, when there is one.
///
/// The token is the last field of a line such as
/// `[Parsed_cropdetect_0 @ …] x1:0 x2:719 y1:100 y2:469 w:720 h:370 x:0 y:100 … crop=720:370:0:100`.
fn parse_crop_line(line: &str) -> Option<(u32, u32, u32, u32)> {
    let after = line.rsplit_once("crop=")?.1;
    let token = after.split_whitespace().next()?;
    let mut parts = token.split(':');
    let w = parts.next()?.parse().ok()?;
    let h = parts.next()?.parse().ok()?;
    let x = parts.next()?.parse().ok()?;
    let y = parts.next()?.parse().ok()?;
    Some((w, h, x, y))
}

/// Parse a `<stem>.crop` sidecar: [`Crop::to_filter`]'s form, or the word `none`.
pub fn parse_crop_sidecar(text: &str) -> R<Option<Crop>> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let malformed = || {
        Error::new(ErrorKind::Parse)
            .context("the crop sidecar is neither 'none' nor crop=W:H:X:Y")
            .context(text.to_string())
    };
    let rest = text.strip_prefix("crop=").ok_or_else(malformed)?;
    let mut parts = rest.split(':');
    let mut next = || -> R<u32> {
        parts
            .next()
            .and_then(|p| p.parse::<u32>().ok())
            .ok_or_else(malformed)
    };
    let width = next()?;
    let height = next()?;
    let x = next()?;
    let y = next()?;
    if parts.next().is_some() || width == 0 || height == 0 {
        return Err(malformed());
    }
    Ok(Some(Crop {
        x,
        y,
        width,
        height,
    }))
}

/// Read the crop sidecar beside a stream (`<stem>.crop`), or `None` when there is none.
///
/// The sidecar is what the conversion recorded; an older pair converted before this round has
/// none, and its picture keeps the container's frame size.
pub fn read_crop_sidecar(video: &Path) -> R<Option<Crop>> {
    let path = video.with_extension(CROP_EXTENSION);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse_crop_sidecar(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::new(ErrorKind::Io)
            .context(format!("read the crop sidecar {}", path.display()))
            .context(e.to_string())),
    }
}

/// The intersection of every frame's detected crop, so the crop **never cuts picture**: the top
/// bar is the smallest top bar any frame reported, and so on for the other three sides. Returns
/// `None` when the movie has no bars worth cutting.
///
/// A crop is applied only to a **balanced letterbox**: both bars of an axis must reach
/// [`MIN_BAR`] and differ by at most [`BAR_BALANCE`], and the pair is then reduced to its smaller
/// bar so nothing a frame called picture is lost. A credits card has no bars - its content box
/// is the text, which moves and changes width from frame to frame - so it stays whole, as the
/// brief requires.
fn intersect_crops(readings: &[(u32, u32, u32, u32)], full_w: u32, full_h: u32) -> Option<Crop> {
    if readings.is_empty() || full_w == 0 || full_h == 0 {
        return None;
    }
    let top = readings.iter().map(|&(_, _, _, y)| y).min()?;
    let left = readings.iter().map(|&(_, _, x, _)| x).min()?;
    let bottom = readings
        .iter()
        .map(|&(_, h, _, y)| full_h.saturating_sub(y).saturating_sub(h))
        .min()?;
    let right = readings
        .iter()
        .map(|&(w, _, x, _)| full_w.saturating_sub(x).saturating_sub(w))
        .min()?;
    let vertical = balanced_bar(top, bottom);
    let horizontal = balanced_bar(left, right);
    let (top, bottom) = vertical.unwrap_or((0, 0));
    let (left, right) = horizontal.unwrap_or((0, 0));
    if top == 0 && bottom == 0 && left == 0 && right == 0 {
        return None;
    }
    // A crop that would remove half the frame is not bars; the movie stays whole.
    if top.saturating_add(bottom) >= full_h / 2 || left.saturating_add(right) >= full_w / 2 {
        return None;
    }
    let width = full_w.saturating_sub(left).saturating_sub(right);
    let height = full_h.saturating_sub(top).saturating_sub(bottom);
    if width == 0 || height == 0 {
        return None;
    }
    Some(Crop {
        x: left,
        y: top,
        width,
        height,
    })
}

/// The bar a pair of opposite sides shares, when they form a letterbox: each at least
/// [`MIN_BAR`], within [`BAR_BALANCE`] of each other, and even (4:2:0 chroma alignment).
fn balanced_bar(a: u32, b: u32) -> Option<(u32, u32)> {
    let bar = a.min(b) & !1;
    if bar < MIN_BAR || a.max(b).saturating_sub(a.min(b)) > BAR_BALANCE {
        return None;
    }
    Some((bar, bar))
}

// --- the program ----------------------------------------------------------------------------

/// The ffmpeg invocation: which program, how long it may run, and how long it may stay silent.
#[derive(Clone, Debug)]
pub struct Transcoder {
    program: PathBuf,
    timeout: Duration,
    /// A child that shows no progress for this long is killed (see [`NO_PROGRESS_LIMIT`]).
    no_progress: Duration,
    /// Run ffmpeg below normal priority on at most two threads (a conversion behind a game).
    background: bool,
}

impl Transcoder {
    /// This driver's ffmpeg runs in the background: below normal priority (Windows) and on two
    /// threads, so a conversion nobody is waiting for costs a running game no frame rate.
    #[must_use]
    pub fn in_background(mut self) -> Self {
        self.background = true;
        self
    }

    /// Find ffmpeg at run time: `SPELLFORCE_FFMPEG` when it names an existing file, else the
    /// first `ffmpeg`/`ffmpeg.exe` on `PATH`.
    ///
    /// **Refuses by name** when it is absent - this module is a conversion step, not a build
    /// dependency, and a machine without ffmpeg must still build and test the workspace.
    pub fn locate() -> R<Self> {
        Ok(Self {
            program: locate_ffmpeg()?,
            timeout: DEFAULT_TIMEOUT,
            no_progress: NO_PROGRESS_LIMIT,
            background: false,
        })
    }

    /// A driver for a program the caller names (a test, or a user with an unusual install).
    pub fn with_program(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            timeout: DEFAULT_TIMEOUT,
            no_progress: NO_PROGRESS_LIMIT,
            background: false,
        }
    }

    /// Bound the run. Zero is refused rather than treated as "no bound".
    pub fn with_timeout(mut self, timeout: Duration) -> R<Self> {
        if timeout.is_zero() {
            return Err(Error::new(ErrorKind::Schema)
                .context("a transcode timeout of zero is not a bound")
                .context("name a whole number of seconds"));
        }
        self.timeout = timeout;
        Ok(self)
    }

    /// Bound how long a child may show no progress before it is killed
    /// ([`NO_PROGRESS_LIMIT`]). Zero is refused, like [`Transcoder::with_timeout`].
    pub fn with_no_progress_limit(mut self, limit: Duration) -> R<Self> {
        if limit.is_zero() {
            return Err(Error::new(ErrorKind::Schema)
                .context("a no-progress limit of zero is not a bound")
                .context("name a whole number of seconds"));
        }
        self.no_progress = limit;
        Ok(self)
    }

    /// The program this driver runs.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The bound on one run.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// The silence this driver allows before it kills a child.
    pub fn no_progress_limit(&self) -> Duration {
        self.no_progress
    }

    /// Transcode `input` into `out_dir/<stem>.mp4` and verify the result against the container.
    ///
    /// The only path written is the output file; `out_dir` is created when missing. A failure
    /// leaves no report: the caller gets either a complete, verified file plus its
    /// [`TranscodeReport`], or an error naming the step that refused.
    pub fn transcode(&self, input: &Path, out_dir: &Path) -> R<TranscodeReport> {
        self.transcode_with(input, out_dir, Stop::Never)
    }

    /// [`Transcoder::transcode`], stopping when `cancel` is set.
    ///
    /// The running ffmpeg is killed within one poll interval and the partial MP4 is removed; the
    /// error answers true to [`is_stopped`]. This is the setup's Stop button.
    pub fn transcode_cancellable(
        &self,
        input: &Path,
        out_dir: &Path,
        cancel: &AtomicBool,
    ) -> R<TranscodeReport> {
        self.transcode_with(input, out_dir, Stop::Flag(cancel))
    }

    fn transcode_with(&self, input: &Path, out_dir: &Path, stop: Stop<'_>) -> R<TranscodeReport> {
        if stop.cancelled() {
            return Err(stopped());
        }
        let bytes = std::fs::read(input).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read the Bink file {}", input.display()))
                .context(e.to_string())
        })?;
        let container = Bik::parse(&bytes)?.summary();

        std::fs::create_dir_all(out_dir).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("create the output directory {}", out_dir.display()))
                .context(e.to_string())
        })?;
        let output = out_dir.join(output_name(input)?);
        if output == input {
            return Err(Error::new(ErrorKind::Schema)
                .context("the output path is the input path; refusing to overwrite the source"));
        }

        let encoder = detect_h264_encoder(&self.program)?;
        let crop = self.detect_crop(input, container.width, container.height, stop, None)?;

        let started = Instant::now();
        if let Err(e) = self.run_ffmpeg(input, &output, encoder, crop, stop) {
            let _ = std::fs::remove_file(&output);
            return Err(e);
        }
        let wall_seconds = started.elapsed().as_secs_f64();

        let produced_bytes = std::fs::read(&output).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read the produced file {}", output.display()))
                .context("ffmpeg reported success but the file cannot be read")
                .context(e.to_string())
        })?;
        if produced_bytes.is_empty() {
            return Err(Error::new(ErrorKind::Io)
                .context("ffmpeg exited successfully but produced an empty file")
                .context(format!("{}", output.display())));
        }
        let produced = probe_mp4(&produced_bytes)?;
        verify_produced(&container, &produced, crop, DURATION_TOLERANCE_SECONDS).map_err(|e| {
            e.context(format!("transcode of {}", input.display()))
                .context(format!("produced {}", output.display()))
        })?;

        Ok(TranscodeReport {
            input: input.to_path_buf(),
            output,
            bytes: u64::try_from(produced_bytes.len()).unwrap_or(u64::MAX),
            container,
            produced,
            crop,
            wall_seconds,
        })
    }

    /// Measure the crop of `input` on its own: the pass both conversions run first, exposed so a
    /// caller (a test, `sfkit video.crop`) can read a movie's crop without encoding it.
    ///
    /// The container supplies the frame size the intersection is taken against; the reading itself
    /// is [`Transcoder::detect_crop`]'s (the tail of ffmpeg's `cropdetect` log).
    pub fn measure_crop(&self, input: &Path) -> R<Option<Crop>> {
        let bytes = std::fs::read(input).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read the Bink file {}", input.display()))
                .context(e.to_string())
        })?;
        let container = Bik::parse(&bytes)?.summary();
        self.detect_crop(input, container.width, container.height, Stop::Never, None)
    }

    /// Write the **engine-side** stream pair for `input` into `out_dir`: `<stem>.h264`
    /// (Annex-B) and, when the container carries audio, `<stem>.opus` (Ogg), plus a
    /// `<stem>.crop` sidecar recording the crop the stage applied.
    ///
    /// `openh264` takes the Annex-B stream and `sf-audio` takes the Ogg pages directly, so neither
    /// needs a demuxer and the dependency budget stays bounded. The MP4 [`Transcoder::transcode`]
    /// writes stays the artefact for external players (D21a).
    ///
    /// The produced video's frame count (the access-unit count) must equal the container's frame
    /// count, checked before this returns - the cheap half of the verification (a decode of every
    /// picture follows in `video.decode`). A failure removes every partial file.
    pub fn transcode_streams(&self, input: &Path, out_dir: &Path) -> R<StreamReport> {
        self.transcode_streams_with(input, out_dir, Stop::Never, None)
    }

    /// [`Transcoder::transcode_streams`], stopping when `cancel` is set.
    ///
    /// The running ffmpeg is killed within one poll interval and every partial file is removed;
    /// the error answers true to [`is_stopped`].
    pub fn transcode_streams_cancellable(
        &self,
        input: &Path,
        out_dir: &Path,
        cancel: &AtomicBool,
    ) -> R<StreamReport> {
        self.transcode_streams_with(input, out_dir, Stop::Flag(cancel), None)
    }

    /// [`Transcoder::transcode_streams_cancellable`] that also reports how far the clip is.
    ///
    /// `progress` is called on the calling thread with a fraction of the whole clip (0..=1, never
    /// going back) as ffmpeg's own `-progress` stream advances: the crop pass takes the first
    /// [`CROP_PASS_SHARE`] of it, the encode the rest. A clip of 25 minutes moves the caller's bar
    /// instead of standing still.
    pub fn transcode_streams_progress(
        &self,
        input: &Path,
        out_dir: &Path,
        cancel: &AtomicBool,
        progress: &dyn Fn(f64),
    ) -> R<StreamReport> {
        self.transcode_streams_with(input, out_dir, Stop::Flag(cancel), Some(progress))
    }

    fn transcode_streams_with(
        &self,
        input: &Path,
        out_dir: &Path,
        stop: Stop<'_>,
        progress: Option<&dyn Fn(f64)>,
    ) -> R<StreamReport> {
        if stop.cancelled() {
            return Err(stopped());
        }
        let bytes = std::fs::read(input).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read the Bink file {}", input.display()))
                .context(e.to_string())
        })?;
        let container = Bik::parse(&bytes)?.summary();

        std::fs::create_dir_all(out_dir).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("create the output directory {}", out_dir.display()))
                .context(e.to_string())
        })?;
        let stem = output_stem(input)?;
        let video = out_dir.join(format!("{stem}.{STREAM_VIDEO_EXTENSION}"));
        let audio = container
            .audio
            .then(|| out_dir.join(format!("{stem}.{STREAM_AUDIO_EXTENSION}")));
        let sidecar = out_dir.join(format!("{stem}.{CROP_EXTENSION}"));
        if video == input || audio.as_deref() == Some(input) {
            return Err(Error::new(ErrorKind::Schema)
                .context("an output path is the input path; refusing to overwrite the source"));
        }

        let encoder = detect_h264_encoder(&self.program)?;
        // The two passes share one 0..1 bar: the crop pass first, then the encode.
        let crop_part = |f: f64| {
            if let Some(report) = progress {
                report(f * CROP_PASS_SHARE);
            }
        };
        let encode_part = |f: f64| {
            if let Some(report) = progress {
                report(CROP_PASS_SHARE + f * (1.0 - CROP_PASS_SHARE));
            }
        };
        let total = container.duration_seconds;
        let crop = self.detect_crop(
            input,
            container.width,
            container.height,
            stop,
            progress.map(|_| (&crop_part as &dyn Fn(f64), total)),
        )?;

        let started = Instant::now();
        if let Err(e) = self.run_streams(
            input,
            (&video, audio.as_deref()),
            encoder,
            crop,
            (
                stop,
                progress.map(|_| (&encode_part as &dyn Fn(f64), total)),
            ),
        ) {
            let _ = std::fs::remove_file(&video);
            if let Some(path) = &audio {
                let _ = std::fs::remove_file(path);
            }
            let _ = std::fs::remove_file(&sidecar);
            return Err(e);
        }
        let wall_seconds = started.elapsed().as_secs_f64();

        let video_bytes = produced_size(&video, "video")?;
        let audio_bytes = match &audio {
            Some(path) => produced_size(path, "audio")?,
            None => 0,
        };
        let video_data = std::fs::read(&video).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read the produced video {}", video.display()))
                .context(e.to_string())
        })?;
        let frames = crate::h264::count_access_units(&video_data)?;
        let expected = u64::try_from(container.frames).unwrap_or(u64::MAX);
        let got = u64::try_from(frames).unwrap_or(u64::MAX);
        if got != expected {
            return Err(Error::new(ErrorKind::Schema)
                .context("the produced H.264 stream does not agree with the container")
                .context(format!(
                    "frames: container states {expected} frames, the stream holds {got} access \
                     units"
                ))
                .context(format!("produced {}", video.display())));
        }
        if let Some(path) = &audio {
            check_ogg_opus_head(path)?;
        }
        write_crop_sidecar(&sidecar, crop)?;

        Ok(StreamReport {
            input: input.to_path_buf(),
            video,
            audio,
            video_bytes,
            audio_bytes,
            access_units: frames,
            container,
            crop,
            wall_seconds,
        })
    }

    /// Measure the crop for `input` over the whole movie, or `None` when the movie has no bars.
    ///
    /// The readings are taken from the **tail** of `cropdetect`'s log (the last
    /// [`MAX_STDERR_BYTES`], about 55 frames), not from every line. Every shipped cutscene opens
    /// on a black or fading frame whose reading names no box at all (`intro` gives 109 such
    /// readings), and a dark scene in the middle reports a smaller box than the letterbox: the
    /// intersection over *all* frames would cut `intro3` down to 118x13 pixels and `extro` to
    /// 200x222, which is the picture gone, not the bars. The end of a movie is where its letterbox
    /// is established, and the documented crops (`docs/spec/VIDEO-01.md`, VIDEO-01-03) are what
    /// that window measures.
    fn detect_crop(
        &self,
        input: &Path,
        width: u32,
        height: u32,
        stop: Stop<'_>,
        watch: Watch<'_>,
    ) -> R<Option<Crop>> {
        let command = ffmpeg_command(&self.program, self.background);
        let mut args = vec![
            OsString::from("-nostdin"),
            OsString::from("-hide_banner"),
            OsString::from("-loglevel"),
            OsString::from("info"),
            OsString::from("-i"),
            input.as_os_str().to_os_string(),
            OsString::from("-map"),
            OsString::from("0:v:0"),
            OsString::from("-vf"),
            OsString::from(format!("cropdetect={CROP_LIMIT}:2:0:0")),
            OsString::from("-f"),
            OsString::from("null"),
            OsString::from("-"),
        ];
        if self.background {
            cap_threads(&mut args);
        }
        let outcome = self.run_args(command, &args, input, "measuring the crop", stop, watch)?;
        if !outcome.status.success() {
            return Err(Error::new(ErrorKind::Io)
                .context(format!(
                    "ffmpeg crop detection exited with status {} for {}",
                    status_word(&outcome.status),
                    input.display()
                ))
                .context(outcome.tail.trim().to_string()));
        }
        let readings: Vec<(u32, u32, u32, u32)> =
            outcome.tail.lines().filter_map(parse_crop_line).collect();
        Ok(intersect_crops(&readings, width, height))
    }

    /// Run ffmpeg for the stream pair: one process, two outputs (the audio output only when the
    /// container declares an audio track, because ffmpeg refuses an output with no streams).
    fn run_streams(
        &self,
        input: &Path,
        outputs: (&Path, Option<&Path>),
        encoder: &str,
        crop: Option<Crop>,
        (stop, watch): (Stop<'_>, Watch<'_>),
    ) -> R<()> {
        let (video, audio) = outputs;
        self.run(
            &stream_args(input, video, audio, encoder, crop),
            input,
            "stream pair",
            stop,
            watch,
        )
    }

    /// Run ffmpeg with the documented argument set; capture stderr; bound the wait.
    fn run_ffmpeg(
        &self,
        input: &Path,
        output: &Path,
        encoder: &str,
        crop: Option<Crop>,
        stop: Stop<'_>,
    ) -> R<()> {
        self.run(
            &ffmpeg_args(input, output, encoder, crop),
            input,
            "mp4",
            stop,
            None,
        )
    }

    /// Run one bounded ffmpeg invocation and refuse a non-zero exit by name.
    fn run(
        &self,
        args: &[OsString],
        input: &Path,
        what: &str,
        stop: Stop<'_>,
        watch: Watch<'_>,
    ) -> R<()> {
        if !self.program.is_file() {
            return Err(Error::new(ErrorKind::Unsupported)
                .context(format!(
                    "ffmpeg was not found at {}",
                    self.program.display()
                ))
                .context(format!(
                    "set {FFMPEG_ENV} to an existing ffmpeg, or put one on PATH"
                )));
        }
        let command = ffmpeg_command(&self.program, self.background);
        let mut args = args.to_vec();
        if self.background {
            cap_threads(&mut args);
        }
        let outcome = self.run_args(command, &args, input, what, stop, watch)?;
        if outcome.status.success() {
            return Ok(());
        }
        let mut error = Error::new(ErrorKind::Io)
            .context(format!(
                "ffmpeg exited with status {} producing the {what} for {}",
                status_word(&outcome.status),
                input.display()
            ))
            .context(format!("stderr tail: {}", outcome.tail.trim()));
        error = error.context(format!(
            "args: {}",
            args.iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        ));
        Err(error)
    }

    /// Start one child with its streams parked in files, wait for it under the three bounds, and
    /// hand back its exit status, the tail of its stderr and the last movie time it reported.
    ///
    /// # Why files and not pipes
    ///
    /// A child must never be able to block on its own output. `cropdetect` logs one reading per
    /// frame - 1.4 MB over `extro2`, twenty times the pipe buffer - so a stderr pipe nobody drains
    /// fills and ffmpeg then sits in `write` at 0 % CPU with no timeout of its own: that is the
    /// stall that held a setup for 40+ minutes in the crop pass. Both streams go to files in a
    /// [`Scratch`] directory instead: a file never fills, and no drain thread has to be kept
    /// alive (a reader thread that ends early - an error, or a write handle another child
    /// inherited - blocks the child just the same). The files are also the progress signal the
    /// watchdog reads.
    ///
    /// # The three bounds
    ///
    /// * the caller's Stop flag ([`Stop`]) is checked every [`WAIT_POLL`];
    /// * [`Transcoder::timeout`] bounds the whole run;
    /// * [`Transcoder::no_progress_limit`] bounds silence: any growth of either file, or a later
    ///   movie time, is progress. A child that stops showing both is killed **by its own handle**
    ///   (never by image name - several setups and lanes run ffmpeg at once) and refused with its
    ///   pid, so the stage fails with a line instead of hanging.
    fn run_args(
        &self,
        mut command: Command,
        args: &[OsString],
        input: &Path,
        what: &str,
        stop: Stop<'_>,
        watch: Watch<'_>,
    ) -> R<ChildOutcome> {
        let scratch = Scratch::new()?;
        let stderr_path = scratch.stderr();
        let progress_path = scratch.progress();
        let mut args = args.to_vec();
        add_progress_args(&mut args, &progress_path);
        command
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(create_log(&stderr_path)?));
        let mut child = command.spawn().map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("start {} to run {what}", self.program.display()))
                .context(e.to_string())
        })?;
        let pid = child.id();

        let started = Instant::now();
        let deadline = started.checked_add(self.timeout);
        let mut seconds = 0.0f64;
        let mut last_sign = started;
        let (mut stderr_len, mut progress_len) = (0u64, 0u64);
        let mut progress = watch.map(|(report, total)| Progress {
            total,
            last: 0.0,
            report,
        });
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let tail = read_tail(&stderr_path, MAX_STDERR_BYTES);
                    return Ok(ChildOutcome { status, tail });
                }
                Ok(None) => {}
                Err(e) => {
                    kill_and_reap(&mut child);
                    return Err(Error::new(ErrorKind::Io)
                        .context(format!("wait for {} (pid {pid})", self.program.display()))
                        .context(e.to_string()));
                }
            }
            let progress_len_now = file_len(&progress_path);
            let stderr_len_now = file_len(&stderr_path);
            let mut moved = progress_len_now != progress_len || stderr_len_now != stderr_len;
            if progress_len_now != progress_len {
                if let Some(movie) = last_progress_seconds(&progress_path) {
                    if movie > seconds {
                        seconds = movie;
                        moved = true;
                    }
                }
            }
            progress_len = progress_len_now;
            stderr_len = stderr_len_now;
            if let Some(p) = progress.as_mut() {
                p.poll(seconds);
            }
            if moved {
                last_sign = Instant::now();
            }
            if stop.cancelled() {
                kill_and_reap(&mut child);
                return Err(stopped());
            }
            let now = Instant::now();
            if deadline.is_some_and(|deadline| now >= deadline) {
                kill_and_reap(&mut child);
                return Err(Error::new(ErrorKind::Io)
                    .context(format!(
                        "ffmpeg exceeded the {} s bound and was killed (pid {pid}) while {what} \
                         for {}",
                        self.timeout.as_secs(),
                        input.display()
                    ))
                    .context("raise timeout_seconds only if the machine is this slow"));
            }
            if now.duration_since(last_sign) >= self.no_progress {
                kill_and_reap(&mut child);
                let tail = read_tail(&stderr_path, MAX_STDERR_BYTES);
                let mut error = Error::new(ErrorKind::Io)
                    .context(STALLED_MARKER)
                    .context(format!(
                        "ffmpeg showed no progress for {} s while {what} for {}: killed it \
                         (pid {pid})",
                        self.no_progress.as_secs(),
                        input.display()
                    ))
                    .context(format!(
                        "the last movie time it reported was {seconds:.1} s; the stage failed \
                         instead of waiting out the {} s bound",
                        self.timeout.as_secs()
                    ));
                if !tail.trim().is_empty() {
                    error = error.context(format!("stderr tail: {}", tail.trim()));
                }
                return Err(error);
            }
            std::thread::sleep(WAIT_POLL);
        }
    }
}

/// What one child reported: how it ended and the tail of its stderr.
#[derive(Debug)]
struct ChildOutcome {
    status: std::process::ExitStatus,
    tail: String,
}

/// Kill a child through its own handle and reap it, so the process table keeps no zombie and no
/// other ffmpeg (another stage's, another lane's) is touched.
fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// The status in words: the code, or "terminated by a signal".
fn status_word(status: &std::process::ExitStatus) -> String {
    status
        .code()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "a signal".to_string())
}

/// A command for `program` that never opens a console window.
///
/// A GUI programme (the setup, the game) must not flash a console for its ffmpeg (the owner's rule
/// of 11-08): `CREATE_NO_WINDOW`. Every ffmpeg child this module starts goes through here.
///
/// `background` starts it below normal priority on Windows, so a conversion running behind a
/// game being played does not take frame time from it (other platforms: no change).
fn ffmpeg_command(program: &Path, background: bool) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        let mut command = Command::new(program);
        let priority = if background {
            BELOW_NORMAL_PRIORITY_CLASS
        } else {
            0
        };
        command.creation_flags(CREATE_NO_WINDOW | priority);
        command
    }
    #[cfg(not(windows))]
    {
        let _ = background;
        Command::new(program)
    }
}

/// Threads a background conversion may use: two, so the game keeps the other cores.
const BACKGROUND_THREADS: &str = "2";

/// Cap the codec threads of a background run: `-threads` before the first `-map` is an option of
/// the first output (the video).
fn cap_threads(args: &mut Vec<OsString>) {
    let at = args.iter().position(|a| a == "-map").unwrap_or(args.len());
    args.splice(
        at..at,
        [
            OsString::from("-threads"),
            OsString::from(BACKGROUND_THREADS),
        ],
    );
}

/// Find the program: the environment variable when it names a file, else `PATH`.
fn locate_ffmpeg() -> R<PathBuf> {
    if let Some(named) = std::env::var_os(FFMPEG_ENV).filter(|v| !v.is_empty()) {
        let path = PathBuf::from(named);
        if path.is_file() {
            return Ok(path);
        }
        return Err(Error::new(ErrorKind::Unsupported)
            .context(format!(
                "{FFMPEG_ENV} names {}, which is not a file",
                path.display()
            ))
            .context("unset it to search PATH, or point it at an ffmpeg executable"));
    }
    let exe = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(Error::new(ErrorKind::Unsupported)
        .context("ffmpeg was not found: it is not on PATH and SPELLFORCE_FFMPEG is unset")
        .context("video.transcode shells out to ffmpeg; it is not a build or run dependency")
        .context("install ffmpeg, or set SPELLFORCE_FFMPEG to its executable"))
}

/// The encoder probe's argument vector. `-nostdin` is there for the same reason as everywhere
/// else: a probe must never wait on the caller's terminal. Its two pipes are drained together by
/// [`std::process::Command::output`], so it cannot fill one either.
const ENCODER_PROBE_ARGS: [&str; 3] = ["-nostdin", "-hide_banner", "-encoders"];

/// Which H.264 encoder `program` offers: x264, the one every desktop build ships.
///
/// The probe reads `ffmpeg -encoders` once per call and refuses by name when the build offers
/// none - an ffmpeg without an H.264 encoder cannot write the format this stage produces.
fn detect_h264_encoder(program: &Path) -> R<&'static str> {
    // A missing program is refused by name before anything starts (the same refusal `run`
    // gives), not reported as a failed start.
    if !program.is_file() {
        return Err(Error::new(ErrorKind::Unsupported)
            .context(format!("ffmpeg was not found at {}", program.display()))
            .context(format!(
                "set {FFMPEG_ENV} to an existing ffmpeg, or put one on PATH"
            )));
    }
    let output = ffmpeg_command(program, false)
        .args(ENCODER_PROBE_ARGS)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("start {} to list encoders", program.display()))
                .context(e.to_string())
        })?;
    if !output.status.success() {
        return Err(Error::new(ErrorKind::Unsupported).context(format!(
            "{} could not list its encoders (status {})",
            program.display(),
            output
                .status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "a signal".to_string())
        )));
    }
    let listing = String::from_utf8_lossy(&output.stdout);
    for encoder in H264_ENCODERS {
        if listing.contains(encoder) {
            return Ok(encoder);
        }
    }
    Err(Error::new(ErrorKind::Unsupported)
        .context("ffmpeg offers no H.264 encoder")
        .context(format!("needed one of: {}", H264_ENCODERS.join(", ")))
        .context("use an ffmpeg built with x264 (a GPL build; every desktop build has it)"))
}

/// The H.264 video encoder argument set, including the 4:2:0 pixel format: a constant-quality
/// target (CRF) matched to the AV1 stream the round-50 stage wrote.
fn video_args(encoder: &str) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::with_capacity(8);
    for arg in [
        "-c:v",
        encoder,
        "-preset",
        H264_PRESET,
        "-crf",
        H264_CRF,
        "-pix_fmt",
        "yuv420p",
    ] {
        args.push(OsString::from(arg));
    }
    args
}

/// The `-vf` filter argument for a crop, or nothing when the movie stays whole.
fn crop_filter_args(crop: Option<Crop>) -> Vec<OsString> {
    match crop {
        Some(crop) => vec![OsString::from("-vf"), OsString::from(crop.to_filter())],
        None => Vec::new(),
    }
}

/// The argument vector for the MP4 artefact, in one place so a test can assert the documented
/// set.
///
/// `-nostdin` keeps ffmpeg from reading the caller's terminal; `-map 0:v:0 -map 0:a:0?` takes the
/// first video stream and the first audio stream **when there is one** (so `credits`, silent by
/// container, is not refused); `-loglevel error` keeps stderr small enough to quote in an error.
fn ffmpeg_args(input: &Path, output: &Path, encoder: &str, crop: Option<Crop>) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::with_capacity(40);
    for arg in ["-nostdin", "-hide_banner", "-loglevel", "error", "-y"] {
        args.push(OsString::from(arg));
    }
    args.push(OsString::from("-i"));
    args.push(input.as_os_str().to_os_string());
    args.extend(crop_filter_args(crop));
    for arg in ["-map", "0:v:0", "-map", "0:a:0?"] {
        args.push(OsString::from(arg));
    }
    args.extend(video_args(encoder));
    for arg in [
        "-c:a",
        "libopus",
        "-b:a",
        OPUS_BITRATE,
        "-compression_level",
        OPUS_COMPLEXITY,
        "-movflags",
        "+faststart",
    ] {
        args.push(OsString::from(arg));
    }
    args.push(output.as_os_str().to_os_string());
    args
}

/// The movie time (seconds) in one line of ffmpeg's `-progress` stream (`out_time_us=<micro>`;
/// `out_time_ms` carries the same microseconds despite its name). `N/A` and negative readings
/// (before the first frame) give `None`.
fn parse_progress_seconds(line: &str) -> Option<f64> {
    let value = line
        .strip_prefix("out_time_us=")
        .or_else(|| line.strip_prefix("out_time_ms="))?;
    let micros: i64 = value.trim().parse().ok()?;
    (micros >= 0).then_some(micros as f64 / 1_000_000.0)
}

/// The share of a clip's progress the crop pass takes (it only decodes; the encode is the rest).
const CROP_PASS_SHARE: f64 = 0.05;

/// What a caller who wants progress hands one ffmpeg run: where to report (fraction 0..=1) and
/// the movie's length in seconds.
type Watch<'a> = Option<(&'a dyn Fn(f64), f64)>;

/// Ask ffmpeg to write machine-readable progress **to a file** (global options, so they go first).
///
/// A file rather than `pipe:1`: the stream is the watchdog's sign of life, and a pipe would put
/// the child back behind an undrained buffer. ffmpeg flushes each block it writes here.
fn add_progress_args(args: &mut Vec<OsString>, progress: &Path) {
    let mut target = OsString::from("file:");
    target.push(progress.as_os_str());
    args.splice(
        0..0,
        [
            OsString::from("-progress"),
            target,
            OsString::from("-nostats"),
        ],
    );
}

/// Where a running ffmpeg is, as a fraction of a movie of `total` seconds, reported to `report`
/// whenever it moved. The setup's cutscene bar uses it so a 25-minute clip does not stand still.
struct Progress<'a> {
    total: f64,
    last: f64,
    report: &'a dyn Fn(f64),
}

impl Progress<'_> {
    fn poll(&mut self, seconds: f64) {
        if self.total <= 0.0 {
            return;
        }
        let fraction = (seconds / self.total).clamp(0.0, 1.0);
        // Half a percent steps: a clip reports at most ~200 times, not on every ffmpeg tick.
        if fraction > self.last + 0.005 || (fraction >= 1.0 && self.last < 1.0) {
            self.last = fraction;
            (self.report)(fraction);
        }
    }
}

/// A scratch directory holding one child's stderr log and progress file, removed when it goes out
/// of scope - including on every error path.
///
/// The two streams are **files**, never pipes: the child cannot block on a file, so no volume of
/// `cropdetect` output can stall it, and there is no reader thread whose ending would stall it
/// instead (see [`Transcoder::run_args`]).
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new() -> R<Scratch> {
        let base = std::env::temp_dir();
        for _ in 0..64 {
            let n = SCRATCH_COUNT.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("openforce-ffmpeg-{}-{n}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Ok(Scratch { dir }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(Error::new(ErrorKind::Io)
                        .context(format!(
                            "create the ffmpeg scratch directory {}",
                            dir.display()
                        ))
                        .context(e.to_string()))
                }
            }
        }
        Err(Error::new(ErrorKind::Io)
            .context("create the ffmpeg scratch directory")
            .context(format!(
                "none of 64 names under {} was free",
                base.display()
            )))
    }

    fn stderr(&self) -> PathBuf {
        self.dir.join("stderr.log")
    }

    fn progress(&self) -> PathBuf {
        self.dir.join("progress.log")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Distinguishes the scratch directories of the children one process runs (lanes and setups run
/// several at once).
static SCRATCH_COUNT: AtomicU64 = AtomicU64::new(0);

/// Create one scratch log, refusing by name when the directory is unwritable.
fn create_log(path: &Path) -> R<std::fs::File> {
    std::fs::File::create(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("create the ffmpeg log {}", path.display()))
            .context(e.to_string())
    })
}

/// The size of a log a child is writing, 0 when it is not there yet.
fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

/// The last movie time in a child's `-progress` file, in seconds.
fn last_progress_seconds(path: &Path) -> Option<f64> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().filter_map(parse_progress_seconds).next_back()
}

/// The last `max` bytes of a log, as text (a child has finished writing it).
fn read_tail(path: &Path, max: usize) -> String {
    let Ok(file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let mut file = file;
    if file
        .seek(SeekFrom::Start(len.saturating_sub(max as u64)))
        .is_err()
    {
        return String::new();
    }
    let mut bytes = Vec::new();
    if file
        .by_ref()
        .take(max as u64)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return String::new();
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The argument vector for the engine-side pair: one process, the first output the Annex-B
/// H.264 stream, the second (only when the container has audio) the Ogg Opus stream.
///
/// The codec settings are the MP4 artefact's own (x264's CRF, `libopus complexity 10`), so the
/// two outputs show the same pictures and the same sound; only the framing differs, which is the
/// whole point of this form.
fn stream_args(
    input: &Path,
    video: &Path,
    audio: Option<&Path>,
    encoder: &str,
    crop: Option<Crop>,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::with_capacity(40);
    for arg in ["-nostdin", "-hide_banner", "-loglevel", "error", "-y"] {
        args.push(OsString::from(arg));
    }
    args.push(OsString::from("-i"));
    args.push(input.as_os_str().to_os_string());
    args.extend(crop_filter_args(crop));
    args.push(OsString::from("-map"));
    args.push(OsString::from("0:v:0"));
    args.extend(video_args(encoder));
    args.push(OsString::from("-f"));
    args.push(OsString::from("h264"));
    args.push(video.as_os_str().to_os_string());
    if let Some(audio) = audio {
        for arg in [
            "-map",
            "0:a:0",
            "-c:a",
            "libopus",
            "-b:a",
            OPUS_BITRATE,
            "-compression_level",
            OPUS_COMPLEXITY,
            "-f",
            "ogg",
        ] {
            args.push(OsString::from(arg));
        }
        args.push(audio.as_os_str().to_os_string());
    }
    args
}

/// The size of a produced file, refusing an absent or empty one by name.
fn produced_size(path: &Path, what: &str) -> R<u64> {
    let meta = std::fs::metadata(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!(
                "ffmpeg reported success but the {what} {} cannot be read",
                path.display()
            ))
            .context(e.to_string())
    })?;
    if !meta.is_file() {
        return Err(Error::new(ErrorKind::Io).context(format!(
            "the produced {what} {} is not a file",
            path.display()
        )));
    }
    if meta.len() == 0 {
        return Err(Error::new(ErrorKind::Io)
            .context(format!("ffmpeg produced an empty {what} file"))
            .context(path.display().to_string()));
    }
    Ok(meta.len())
}

/// Check a produced audio file is an Ogg Opus stream (an `OggS` capture pattern and an `OpusHead`
/// page), so an empty or mislabelled output is caught before a decoder sees it.
fn check_ogg_opus_head(path: &Path) -> R<()> {
    let bytes = std::fs::read(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("open the produced audio {}", path.display()))
            .context(e.to_string())
    })?;
    if bytes.get(..4) != Some(b"OggS".as_slice()) {
        return Err(Error::new(ErrorKind::Parse)
            .context("the produced audio is not an Ogg stream")
            .context(format!("produced {}", path.display())));
    }
    let head = bytes.get(..bytes.len().min(400)).unwrap_or(&bytes);
    if !head.windows(8).any(|w| w == b"OpusHead") {
        return Err(Error::new(ErrorKind::Parse)
            .context("the produced Ogg stream has no OpusHead page")
            .context(format!("produced {}", path.display())));
    }
    Ok(())
}

/// Write the `<stem>.crop` sidecar: the filter form of the crop, or the word `none`.
fn write_crop_sidecar(path: &Path, crop: Option<Crop>) -> R<()> {
    let text = match crop {
        Some(crop) => crop.to_filter(),
        None => "none".to_string(),
    };
    std::fs::write(path, text.as_bytes()).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("write the crop sidecar {}", path.display()))
            .context(e.to_string())
    })
}

/// `<stem>.mp4`, with the stem reduced to a name that cannot carry a path.
fn output_name(input: &Path) -> R<String> {
    Ok(format!("{}.{OUTPUT_EXTENSION}", output_stem(input)?))
}

/// A file stem reduced to a name that cannot carry a path.
fn output_stem(input: &Path) -> R<String> {
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| {
            s.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '-'
                    }
                })
                .collect::<String>()
        })
        .filter(|s: &String| !s.is_empty())
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context(format!(
                    "{} has no usable file stem for an output name",
                    input.display()
                ))
                .context("name the input file")
        })?;
    Ok(stem)
}

// --- the produced file ----------------------------------------------------------------------

/// One video track of the produced file.
#[derive(Clone, Debug, PartialEq)]
pub struct Mp4Video {
    /// Picture width in pixels, from the track's own `tkhd` (16.16 fixed, so integral).
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// Presentation duration in seconds (`tkhd` duration over the movie timescale).
    pub duration_seconds: f64,
    /// Media duration in seconds (`mdhd` duration over the media timescale). Equal to
    /// [`duration_seconds`](Self::duration_seconds) unless an edit list shifts the track.
    pub media_duration_seconds: f64,
}

/// One audio track of the produced file.
#[derive(Clone, Debug, PartialEq)]
pub struct Mp4Audio {
    /// Presentation duration in seconds.
    pub duration_seconds: f64,
    /// The media timescale, which ffmpeg writes as the sample rate (48 kHz for the Opus).
    /// **Status: reported** - the assertion uses the track count, not this value.
    pub sample_rate_hz: Option<u32>,
}

/// What the produced MP4 states about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Mp4Info {
    /// Movie duration in seconds (`mvhd` over the movie timescale): the longest track.
    pub duration_seconds: f64,
    /// The first video track, when there is one.
    pub video: Option<Mp4Video>,
    /// Every audio track, in file order.
    pub audio: Vec<Mp4Audio>,
}

/// The container's numbers and the produced file's, side by side.
#[derive(Clone, Debug, PartialEq)]
pub struct TranscodeReport {
    /// The `.bik` that was read.
    pub input: PathBuf,
    /// The `.mp4` that was written.
    pub output: PathBuf,
    /// Size of the produced file in bytes.
    pub bytes: u64,
    /// What the Bink container states.
    pub container: Summary,
    /// What the produced file states.
    pub produced: Mp4Info,
    /// The crop the stage applied, or `None` when the movie has no bars.
    pub crop: Option<Crop>,
    /// Wall-clock seconds the encoding took. **Measured**, and never used in a decision.
    pub wall_seconds: f64,
}

impl TranscodeReport {
    /// The tolerance the checks used.
    pub fn tolerance_seconds(&self) -> f64 {
        DURATION_TOLERANCE_SECONDS
    }

    /// Every disagreement, named; empty when the file agrees with the container.
    pub fn problems(&self) -> Vec<String> {
        problems(
            &self.container,
            &self.produced,
            self.crop,
            DURATION_TOLERANCE_SECONDS,
        )
    }

    /// The three checks of the acceptance, as flags: duration, dimensions, audio presence.
    pub fn agreement(&self) -> Agreement {
        Agreement {
            duration: duration_agrees(&self.container, &self.produced, DURATION_TOLERANCE_SECONDS),
            dimensions: dimensions_agree(&self.produced, self.crop, &self.container),
            audio: audio_agrees(&self.container, &self.produced),
        }
    }
}

/// What [`Transcoder::transcode_streams`] produced: the engine-side pair and the checks that
/// ran on write.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamReport {
    /// The `.bik` that was read.
    pub input: PathBuf,
    /// The H.264 Annex-B stream that was written.
    pub video: PathBuf,
    /// The Ogg Opus file, when the container declares audio.
    pub audio: Option<PathBuf>,
    /// Size of the video file in bytes.
    pub video_bytes: u64,
    /// Size of the audio file in bytes (`0` when there is none).
    pub audio_bytes: u64,
    /// Access units (frames) the H.264 stream holds: must equal the container's frame count.
    pub access_units: usize,
    /// What the Bink container states.
    pub container: Summary,
    /// The crop the stage applied, or `None` when the movie has no bars.
    pub crop: Option<Crop>,
    /// Wall-clock seconds the encoding took. **Measured**, never used in a decision.
    pub wall_seconds: f64,
}

/// Which of the three acceptance checks hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agreement {
    /// `frames / fps` equals the produced video track's duration within tolerance.
    pub duration: bool,
    /// The produced picture size equals the container's (post-crop).
    pub dimensions: bool,
    /// One audio track exactly where the container declares one, and none where it does not.
    pub audio: bool,
}

impl Agreement {
    /// All three hold.
    pub fn all(&self) -> bool {
        self.duration && self.dimensions && self.audio
    }
}

/// The picture size the produced file should state: the container's, cropped when a crop applies.
fn expected_size(container: &Summary, crop: Option<Crop>) -> (u32, u32) {
    crop.map(|c| c.size())
        .unwrap_or((container.width, container.height))
}

fn duration_agrees(container: &Summary, produced: &Mp4Info, tolerance: f64) -> bool {
    let Some(video) = &produced.video else {
        return false;
    };
    let want = container.duration_seconds;
    let got = video.duration_seconds;
    got.is_finite() && want.is_finite() && (got - want).abs() <= tolerance
}

fn dimensions_agree(produced: &Mp4Info, crop: Option<Crop>, container: &Summary) -> bool {
    let (want_w, want_h) = expected_size(container, crop);
    match &produced.video {
        Some(video) => video.width == want_w && video.height == want_h,
        None => false,
    }
}

fn audio_agrees(container: &Summary, produced: &Mp4Info) -> bool {
    let want = if container.audio { 1 } else { 0 };
    produced.audio.len() == want
}

/// Name every disagreement between the container and the produced file.
///
/// The list is empty only when duration, dimensions (post-crop) and audio presence all agree;
/// each entry says which check failed, with both numbers.
pub fn problems(
    container: &Summary,
    produced: &Mp4Info,
    crop: Option<Crop>,
    tolerance: f64,
) -> Vec<String> {
    let mut out = Vec::new();
    match &produced.video {
        Some(video) => {
            if !duration_agrees(container, produced, tolerance) {
                out.push(format!(
                    "duration: container {} frames / {} fps = {:.3} s, produced video track {:.3} s, \
                     difference {:.3} s exceeds the {tolerance:.3} s tolerance",
                    container.frames,
                    container.fps_numerator,
                    container.duration_seconds,
                    video.duration_seconds,
                    (video.duration_seconds - container.duration_seconds).abs()
                ));
            }
            if !dimensions_agree(produced, crop, container) {
                let (want_w, want_h) = expected_size(container, crop);
                out.push(format!(
                    "dimensions: container {}x{} (post-crop {}x{}), produced {}x{}",
                    container.width, container.height, want_w, want_h, video.width, video.height
                ));
            }
        }
        None => out.push(
            "video: the produced file has no video track; the container is a video container"
                .to_string(),
        ),
    }
    if !audio_agrees(container, produced) {
        out.push(format!(
            "audio: container declares {}, produced has {} audio track(s)",
            if container.audio {
                "an audio track"
            } else {
                "no audio track"
            },
            produced.audio.len()
        ));
    }
    out
}

/// Turn [`problems`] into a named refusal.
pub fn verify_produced(
    container: &Summary,
    produced: &Mp4Info,
    crop: Option<Crop>,
    tolerance: f64,
) -> R<()> {
    let found = problems(container, produced, crop, tolerance);
    if found.is_empty() {
        return Ok(());
    }
    Err(Error::new(ErrorKind::Schema)
        .context(format!(
            "the produced file does not agree with the container ({} disagreement(s))",
            found.len()
        ))
        .context(found.join("; ")))
}

// --- the MP4 box reader ---------------------------------------------------------------------

/// A four-byte box type.
type Kind = [u8; 4];

fn malformed(what: &str) -> Error {
    Error::new(ErrorKind::Parse)
        .context("the produced file is not a readable MP4")
        .context(what.to_string())
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    let mut arr = [0u8; 4];
    for (dst, src) in arr.iter_mut().zip(four.iter()) {
        *dst = *src;
    }
    Some(u32::from_be_bytes(arr))
}

fn be64(bytes: &[u8], at: usize) -> Option<u64> {
    let eight = bytes.get(at..at.checked_add(8)?)?;
    let mut arr = [0u8; 8];
    for (dst, src) in arr.iter_mut().zip(eight.iter()) {
        *dst = *src;
    }
    Some(u64::from_be_bytes(arr))
}

fn kind_at(bytes: &[u8], at: usize) -> Option<Kind> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    let mut kind = [0u8; 4];
    for (dst, src) in kind.iter_mut().zip(four.iter()) {
        *dst = *src;
    }
    Some(kind)
}

/// One box: its type, where its payload starts, and where it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mp4Box {
    kind: Kind,
    payload: usize,
    end: usize,
}

/// Read the box at `at`, which must lie inside `limit`.
fn box_at(bytes: &[u8], at: usize, limit: usize) -> R<Mp4Box> {
    let size = be32(bytes, at).ok_or_else(|| malformed("a box header is truncated"))?;
    let kind =
        kind_at(bytes, at.saturating_add(4)).ok_or_else(|| malformed("a box type is truncated"))?;
    let (header, size) = match size {
        // 0 means "to the end of the enclosing box".
        0 => (8usize, limit.saturating_sub(at)),
        1 => {
            let large = be64(bytes, at.saturating_add(8))
                .ok_or_else(|| malformed("a 64-bit size is truncated"))?;
            (16usize, usize::try_from(large).unwrap_or(usize::MAX))
        }
        n => (8usize, usize::try_from(n).unwrap_or(usize::MAX)),
    };
    if size < header {
        return Err(malformed("a box is shorter than its own header"));
    }
    let end = at
        .checked_add(size)
        .ok_or_else(|| malformed("a box length overflows the file"))?;
    if end > limit || end > bytes.len() {
        return Err(malformed("a box runs past the end of its enclosing box"));
    }
    Ok(Mp4Box {
        kind,
        payload: at.saturating_add(header),
        end,
    })
}

/// Every box inside `parent`, in file order.
fn children(bytes: &[u8], parent: &Mp4Box) -> R<Vec<Mp4Box>> {
    let mut out = Vec::new();
    let mut at = parent.payload;
    while at < parent.end {
        let child = box_at(bytes, at, parent.end)?;
        // A box must advance: a zero-length child would loop forever.
        if child.end <= at {
            return Err(malformed("a box does not advance"));
        }
        at = child.end;
        out.push(child);
    }
    Ok(out)
}

fn find_child(bytes: &[u8], parent: &Mp4Box, kind: &Kind) -> R<Option<Mp4Box>> {
    Ok(children(bytes, parent)?
        .into_iter()
        .find(|b| &b.kind == kind))
}

/// A `full box`: version byte and three flag bytes, then the version-dependent fields.
fn full_box_version(bytes: &[u8], b: &Mp4Box) -> R<u8> {
    bytes
        .get(b.payload)
        .copied()
        .ok_or_else(|| malformed("a full box has no version byte"))
}

/// Read an MP4 produced by ffmpeg: movie duration, the video track, the audio tracks.
pub fn probe_mp4(bytes: &[u8]) -> R<Mp4Info> {
    let root = Mp4Box {
        kind: *b"root",
        payload: 0,
        end: bytes.len(),
    };
    let moov = find_child(bytes, &root, b"moov")?
        .ok_or_else(|| malformed("there is no 'moov' box (is this an MP4?)"))?;
    let mvhd = find_child(bytes, &moov, b"mvhd")?
        .ok_or_else(|| malformed("the 'moov' box has no 'mvhd'"))?;
    let movie_timescale = match full_box_version(bytes, &mvhd)? {
        0 => be32(bytes, mvhd.payload.saturating_add(12)),
        1 => be32(bytes, mvhd.payload.saturating_add(20)),
        _ => None,
    }
    .ok_or_else(|| malformed("the 'mvhd' has no readable timescale"))?;
    if movie_timescale == 0 {
        return Err(malformed("the 'mvhd' declares a timescale of 0"));
    }
    let movie_duration = match full_box_version(bytes, &mvhd)? {
        0 => be32(bytes, mvhd.payload.saturating_add(16)).map(u64::from),
        1 => be64(bytes, mvhd.payload.saturating_add(24)),
        _ => None,
    }
    .ok_or_else(|| malformed("the 'mvhd' has no readable duration"))?;

    let mut video: Option<Mp4Video> = None;
    let mut audio: Vec<Mp4Audio> = Vec::new();
    for trak in children(bytes, &moov)?
        .into_iter()
        .filter(|b| &b.kind == b"trak")
    {
        let Some(track) = read_track(bytes, &trak)? else {
            continue;
        };
        let duration_seconds = if track.presentation_duration > 0 {
            track.presentation_duration as f64 / f64::from(movie_timescale)
        } else if track.timescale > 0 {
            track.media_duration as f64 / f64::from(track.timescale)
        } else {
            0.0
        };
        let media_duration_seconds = if track.timescale > 0 {
            track.media_duration as f64 / f64::from(track.timescale)
        } else {
            0.0
        };
        if track.handler == *b"vide" {
            if video.is_none() {
                video = Some(Mp4Video {
                    width: track.width,
                    height: track.height,
                    duration_seconds,
                    media_duration_seconds,
                });
            }
        } else if track.handler == *b"soun" {
            audio.push(Mp4Audio {
                duration_seconds: media_duration_seconds,
                sample_rate_hz: (8_000..=192_000)
                    .contains(&track.timescale)
                    .then_some(track.timescale),
            });
        }
    }

    Ok(Mp4Info {
        duration_seconds: movie_duration as f64 / f64::from(movie_timescale),
        video,
        audio,
    })
}

/// One track's fields, read from its `tkhd`, `hdlr` and `mdhd`.
struct Track {
    handler: Kind,
    timescale: u32,
    media_duration: u64,
    width: u32,
    height: u32,
    presentation_duration: u64,
}

/// Read a `trak`'s handler type and durations. `None` when it carries no `hdlr` (an untyped
/// track is not one of ours).
fn read_track(bytes: &[u8], trak: &Mp4Box) -> R<Option<Track>> {
    let Some(tkhd) = find_child(bytes, trak, b"tkhd")? else {
        return Ok(None);
    };
    let presentation_duration = match full_box_version(bytes, &tkhd)? {
        0 => be32(bytes, tkhd.payload.saturating_add(20)).map(u64::from),
        1 => be64(bytes, tkhd.payload.saturating_add(28)),
        _ => None,
    }
    .unwrap_or(0);
    // `tkhd` ends with width and height as 16.16 fixed point, in both versions.
    let width = be32(bytes, tkhd.end.saturating_sub(8)).unwrap_or(0) >> 16;
    let height = be32(bytes, tkhd.end.saturating_sub(4)).unwrap_or(0) >> 16;

    let Some(mdia) = find_child(bytes, trak, b"mdia")? else {
        return Ok(None);
    };
    let handler = match find_child(bytes, &mdia, b"hdlr")? {
        Some(hdlr) => kind_at(bytes, hdlr.payload.saturating_add(8)),
        None => None,
    };
    let Some(handler) = handler else {
        return Ok(None);
    };
    let mdhd = find_child(bytes, &mdia, b"mdhd")?
        .ok_or_else(|| malformed("a 'mdia' box has no 'mdhd'"))?;
    let (timescale, media_duration) = match full_box_version(bytes, &mdhd)? {
        0 => (
            be32(bytes, mdhd.payload.saturating_add(12)),
            be32(bytes, mdhd.payload.saturating_add(16)).map(u64::from),
        ),
        1 => (
            be32(bytes, mdhd.payload.saturating_add(20)),
            be64(bytes, mdhd.payload.saturating_add(24)),
        ),
        _ => (None, None),
    };
    let timescale = timescale.ok_or_else(|| malformed("an 'mdhd' has no readable timescale"))?;
    let media_duration =
        media_duration.ok_or_else(|| malformed("an 'mdhd' has no readable duration"))?;

    Ok(Some(Track {
        handler,
        timescale,
        media_duration,
        width,
        height,
        presentation_duration,
    }))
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

    #[test]
    fn ffmpeg_progress_lines_give_movie_seconds() {
        assert_eq!(parse_progress_seconds("out_time_us=1500000"), Some(1.5));
        assert_eq!(parse_progress_seconds("out_time_ms=2000000"), Some(2.0));
        assert_eq!(parse_progress_seconds("out_time_us=N/A"), None);
        assert_eq!(
            parse_progress_seconds("out_time_us=-9223372036854775807"),
            None
        );
        assert_eq!(parse_progress_seconds("frame=12"), None);
    }

    #[test]
    fn progress_moves_inside_one_clip_and_never_goes_back() {
        use std::cell::RefCell;
        let got = RefCell::new(Vec::<f64>::new());
        let report = |f: f64| got.borrow_mut().push(f);
        let mut progress = Progress {
            total: 100.0,
            last: 0.0,
            report: &report,
        };
        progress.poll(0.0); // nothing yet: no report
        progress.poll(25.0);
        progress.poll(25.0); // unchanged: no second report
        progress.poll(500.0); // past the end: clamped
        assert_eq!(*got.borrow(), vec![0.25, 1.0]);
    }

    #[test]
    fn progress_arguments_are_global_options_before_the_input() {
        let mut args = vec![OsString::from("-nostdin"), OsString::from("-i")];
        add_progress_args(&mut args, Path::new("progress.log"));
        let text: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            text,
            [
                "-progress",
                "file:progress.log",
                "-nostats",
                "-nostdin",
                "-i"
            ]
        );
    }

    /// A shell command that a test can run as if it were ffmpeg: the extra arguments
    /// [`Transcoder::run_args`] appends (`-progress file:… -nostats`) land after `rem`, which
    /// swallows them on Windows, and become unused positional parameters under `sh`.
    #[cfg(windows)]
    fn shell(script: &str) -> Command {
        let mut command = Command::new("cmd");
        command.args(["/C", &format!("{script} & rem")]);
        command
    }
    #[cfg(not(windows))]
    fn shell(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", &format!("{script}; :")]);
        command
    }

    /// A realistic `cropdetect` line, the shape ffmpeg writes at `-loglevel info`.
    fn crop_line(y: u32) -> String {
        let bottom = 576 - y - 360;
        format!(
            "[Parsed_cropdetect_0 @ 0x1] x1:0 x2:719 y1:{y} y2:{} w:720 h:360 x:0 y:{y} \
             pts:120 t:4.8 limit=18:2:0:0:crop=720:360:0:{y}\n",
            575 - bottom
        )
    }

    /// A directory a test child reads its payloads from, removed at the end.
    fn payload_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openforce-ffmpeg-test-{}-{}",
            std::process::id(),
            SCRATCH_COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The stall this lane fixes: `cropdetect` writes about 1.4 MB of readings for `extro2` - the
    /// same as credits' 854 KB, twenty times a pipe buffer - so a runner that pipes stderr without
    /// draining it leaves ffmpeg blocked in `write` at 0 % CPU forever. The runner must follow
    /// that volume to the end and still read the letterbox out of the log's tail.
    #[test]
    fn a_child_that_floods_stderr_is_followed_to_its_end() {
        let dir = payload_dir();
        let mut log = String::new();
        // Degenerate readings, as every shipped movie's first frames produce them: they name no
        // box and must not reach the crop.
        let degenerate = "[Parsed_cropdetect_0 @ 0x1] x1:719 x2:0 y1:575 y2:0 w:-718 h:-574 \
                           x:720 y:576 pts:0 t:0.0 limit=18:2:0:0:crop=720:576:0:0\n";
        while log.len() < 1_048_576 {
            log.push_str(degenerate);
        }
        // The established letterbox at the end of the movie: the tail the crop is measured over.
        for _ in 0..100 {
            log.push_str(&crop_line(108));
        }
        std::fs::write(dir.join("stderr.txt"), &log).unwrap();
        std::fs::write(dir.join("progress.txt"), "out_time_us=6000000\n").unwrap();

        #[cfg(windows)]
        let mut command = shell("type stderr.txt 1>&2 & type progress.txt");
        // `sh`'s `type` names a command; it does not print a file.
        #[cfg(not(windows))]
        let mut command = shell("cat stderr.txt 1>&2; cat progress.txt");
        command.current_dir(&dir);
        let driver = Transcoder::with_program("fake-ffmpeg")
            .with_timeout(Duration::from_secs(120))
            .unwrap();
        let started = Instant::now();
        let outcome = driver
            .run_args(
                command,
                &[],
                Path::new("credits.bik"),
                "measuring the crop",
                Stop::Never,
                None,
            )
            .unwrap();
        let elapsed = started.elapsed();
        std::fs::remove_dir_all(&dir).ok();

        assert!(outcome.status.success(), "the child ran to its end");
        assert!(
            elapsed < Duration::from_secs(60),
            "1 MB of stderr took {elapsed:?}: the child was blocked on its own output"
        );
        assert!(
            outcome.tail.len() <= MAX_STDERR_BYTES,
            "the tail is bounded: {} bytes",
            outcome.tail.len()
        );
        let readings: Vec<(u32, u32, u32, u32)> =
            outcome.tail.lines().filter_map(parse_crop_line).collect();
        assert!(!readings.is_empty(), "the tail still holds readings");
        assert_eq!(
            intersect_crops(&readings, 720, 576),
            Some(Crop {
                x: 0,
                y: 108,
                width: 720,
                height: 360
            }),
            "the letterbox is read out of a 1 MB log"
        );
    }

    /// A child that goes silent is killed by its own handle and refused by name: the stage fails
    /// with a line instead of hanging for the hour-long bound.
    #[test]
    fn a_child_that_stops_writing_is_killed_and_named() {
        #[cfg(windows)]
        let mut command = shell("ping -n 30 127.0.0.1 >nul");
        #[cfg(not(windows))]
        let mut command = shell("sleep 30");
        let dir = payload_dir();
        command.current_dir(&dir);
        let driver = Transcoder::with_program("fake-ffmpeg")
            .with_timeout(Duration::from_secs(600))
            .unwrap()
            .with_no_progress_limit(Duration::from_millis(400))
            .unwrap();
        let started = Instant::now();
        let error = driver
            .run_args(
                command,
                &[],
                Path::new("credits.bik"),
                "measuring the crop",
                Stop::Never,
                None,
            )
            .expect_err("a silent child is refused");
        let elapsed = started.elapsed();
        std::fs::remove_dir_all(&dir).ok();
        let text = error.to_string();
        assert!(
            elapsed < Duration::from_secs(20),
            "the watchdog fired after {elapsed:?}"
        );
        assert!(text.contains("no progress"), "{text}");
        assert!(text.contains("pid"), "the refusal names the child: {text}");
        assert!(text.contains("credits.bik"), "{text}");
    }

    /// The scratch logs live in their own directory and leave nothing behind, on success or not.
    #[test]
    fn the_scratch_log_directory_goes_away_with_the_run() {
        let scratch = Scratch::new().unwrap();
        let (stderr, progress, dir) = (scratch.stderr(), scratch.progress(), scratch.dir.clone());
        std::fs::write(&stderr, b"reading\n").unwrap();
        std::fs::write(&progress, b"out_time_us=1000000\n").unwrap();
        assert!(stderr.is_file() && progress.is_file());
        assert_eq!(last_progress_seconds(&progress), Some(1.0));
        drop(scratch);
        assert!(!dir.exists(), "the scratch directory is removed");
    }

    /// A child's log is read from its tail: the driver keeps the last
    /// [`MAX_STDERR_BYTES`] bytes, however large the log grew.
    #[test]
    fn the_stderr_tail_is_the_last_kilobytes() {
        let dir = payload_dir();
        let path = dir.join("stderr.log");
        let mut text = "x".repeat(MAX_STDERR_BYTES * 2);
        text.push_str("the end\n");
        std::fs::write(&path, &text).unwrap();
        let tail = read_tail(&path, MAX_STDERR_BYTES);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(tail.len(), MAX_STDERR_BYTES);
        assert!(tail.ends_with("the end\n"), "{tail:?}");
        assert_eq!(read_tail(Path::new("no such log"), 64), "");
    }

    /// The encoder probe is asked the same way as every other child: never a terminal.
    #[test]
    fn the_encoder_probe_never_reads_a_terminal() {
        assert_eq!(
            ENCODER_PROBE_ARGS,
            ["-nostdin", "-hide_banner", "-encoders"]
        );
    }

    #[test]
    fn a_background_run_caps_the_codec_threads_before_the_first_map() {
        let mut args: Vec<OsString> = ["-i", "in.bik", "-map", "0:v:0", "out.obu"]
            .iter()
            .map(OsString::from)
            .collect();
        cap_threads(&mut args);
        let text: Vec<_> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            text,
            ["-i", "in.bik", "-threads", "2", "-map", "0:v:0", "out.obu"]
        );
    }

    /// Build a minimal, well-formed MP4 shape by hand: the one the walker must read.
    fn map4(video: Option<(u32, u32, u64)>, audio: Option<u32>, movie_seconds: f64) -> Vec<u8> {
        let movie_timescale = 1_000u32;
        let movie_duration = (movie_seconds * f64::from(movie_timescale)).round() as u64;

        fn boxx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let size = u32::try_from(payload.len() + 8).unwrap();
            let mut out = size.to_be_bytes().to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(payload);
            out
        }
        fn full(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut payload = vec![0u8, 0, 0, 0];
            payload.extend_from_slice(body);
            boxx(kind, &payload)
        }
        let mvhd = full(
            b"mvhd",
            &[
                &[0u8; 8][..],
                &movie_timescale.to_be_bytes(),
                &u32::try_from(movie_duration).unwrap().to_be_bytes(),
            ]
            .concat(),
        );

        let mut traks: Vec<u8> = Vec::new();
        if let Some((w, h, track_duration)) = video {
            let mut tkhd_body = vec![0u8; 16];
            tkhd_body.extend_from_slice(&u32::try_from(track_duration).unwrap().to_be_bytes());
            tkhd_body.extend_from_slice(&[0u8; 64]);
            tkhd_body.extend_from_slice(&(w << 16).to_be_bytes());
            tkhd_body.extend_from_slice(&(h << 16).to_be_bytes());
            let tkhd = full(b"tkhd", &tkhd_body);
            let mut hdlr_body = vec![0u8; 4];
            hdlr_body.extend_from_slice(b"vide");
            let hdlr = full(b"hdlr", &hdlr_body);
            let mdhd = full(
                b"mdhd",
                &[
                    &[0u8; 8][..],
                    &1_000u32.to_be_bytes(),
                    &u32::try_from(track_duration).unwrap().to_be_bytes(),
                ]
                .concat(),
            );
            let mdia = boxx(b"mdia", &[hdlr, mdhd].concat());
            traks.extend_from_slice(&boxx(b"trak", &[tkhd, mdia].concat()));
        }
        if let Some(rate) = audio {
            let mut tkhd_body = vec![0u8; 16];
            tkhd_body.extend_from_slice(&u32::try_from(movie_duration).unwrap().to_be_bytes());
            tkhd_body.extend_from_slice(&[0u8; 64]);
            tkhd_body.extend_from_slice(&0u32.to_be_bytes());
            tkhd_body.extend_from_slice(&0u32.to_be_bytes());
            let tkhd = full(b"tkhd", &tkhd_body);
            let mut hdlr_body = vec![0u8; 4];
            hdlr_body.extend_from_slice(b"soun");
            let hdlr = full(b"hdlr", &hdlr_body);
            let mdhd = full(
                b"mdhd",
                &[
                    &[0u8; 8][..],
                    &rate.to_be_bytes(),
                    &u32::try_from(movie_duration).unwrap().to_be_bytes(),
                ]
                .concat(),
            );
            let mdia = boxx(b"mdia", &[hdlr, mdhd].concat());
            traks.extend_from_slice(&boxx(b"trak", &[tkhd, mdia].concat()));
        }

        let moov = boxx(b"moov", &[mvhd, traks].concat());
        let ftyp = boxx(b"ftyp", b"isomisom");
        [ftyp, moov].concat()
    }

    fn summary(frames: usize, width: u32, height: u32, audio: bool) -> Summary {
        Summary {
            frames,
            width,
            height,
            fps_numerator: 25,
            fps_denominator: 1,
            audio,
            audio_sample_rate_hz: Some(44_100),
            duration_seconds: frames as f64 / 25.0,
        }
    }

    #[test]
    fn the_box_walker_reads_a_well_formed_file() {
        // 250 frames at 25 fps = 10 s.
        let bytes = map4(Some((720, 576, 10_000)), Some(44_100), 10.0);
        let info = probe_mp4(&bytes).unwrap();
        assert_eq!(info.duration_seconds, 10.0);
        let video = info.video.as_ref().unwrap();
        assert_eq!((video.width, video.height), (720, 576));
        assert_eq!(video.duration_seconds, 10.0);
        assert_eq!(info.audio.len(), 1);
        assert_eq!(info.audio.first().unwrap().sample_rate_hz, Some(44_100));
    }

    #[test]
    fn a_missing_moov_is_a_named_refusal() {
        let bytes = b"not an mp4 at all".to_vec();
        let err = probe_mp4(&bytes).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Parse);
        assert!(err.to_string().contains("MP4"), "{err}");
    }

    #[test]
    fn a_box_that_runs_past_its_parent_is_refused() {
        let mut bytes = 64u32.to_be_bytes().to_vec();
        bytes.extend_from_slice(b"moov");
        bytes.extend_from_slice(&[0u8; 16]);
        let err = probe_mp4(&bytes).unwrap_err();
        assert!(err.to_string().contains("past the end"), "{err}");
    }

    #[test]
    fn the_three_checks_pass_on_an_agreeing_file() {
        let container = summary(250, 720, 576, true);
        let produced = probe_mp4(&map4(Some((720, 576, 10_000)), Some(44_100), 10.0)).unwrap();
        assert!(verify_produced(&container, &produced, None, DURATION_TOLERANCE_SECONDS).is_ok());
        assert!(problems(&container, &produced, None, DURATION_TOLERANCE_SECONDS).is_empty());
    }

    #[test]
    fn the_dimension_check_compares_the_post_crop_size() {
        // 250 frames cropped to 720x360 (the letterboxed intro shape).
        let container = summary(250, 720, 576, true);
        let crop = Crop {
            x: 0,
            y: 108,
            width: 720,
            height: 360,
        };
        let produced = probe_mp4(&map4(Some((720, 360, 10_000)), Some(44_100), 10.0)).unwrap();
        assert!(verify_produced(
            &container,
            &produced,
            Some(crop),
            DURATION_TOLERANCE_SECONDS
        )
        .is_ok());
        // Without the crop, the full-size container disagrees with the cropped file.
        assert!(verify_produced(&container, &produced, None, DURATION_TOLERANCE_SECONDS).is_err());
    }

    #[test]
    fn a_wrong_duration_is_refused_by_name() {
        let container = summary(250, 720, 576, true);
        let produced = probe_mp4(&map4(Some((720, 576, 9_000)), Some(44_100), 9.0)).unwrap();
        let named = problems(&container, &produced, None, DURATION_TOLERANCE_SECONDS);
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(named.first().unwrap().starts_with("duration:"), "{named:?}");
        assert_eq!(
            verify_produced(&container, &produced, None, DURATION_TOLERANCE_SECONDS)
                .unwrap_err()
                .kind(),
            ErrorKind::Schema
        );
    }

    #[test]
    fn a_wrong_picture_size_is_refused_by_name() {
        let container = summary(250, 720, 576, true);
        let produced = probe_mp4(&map4(Some((704, 576, 10_000)), Some(44_100), 10.0)).unwrap();
        let named = problems(&container, &produced, None, DURATION_TOLERANCE_SECONDS);
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(
            named.first().unwrap().starts_with("dimensions:"),
            "{named:?}"
        );
    }

    #[test]
    fn audio_presence_must_match_the_container_in_both_directions() {
        let with_audio = summary(250, 720, 576, true);
        let silent = probe_mp4(&map4(Some((720, 576, 10_000)), None, 10.0)).unwrap();
        let named = problems(&with_audio, &silent, None, DURATION_TOLERANCE_SECONDS);
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(named.first().unwrap().starts_with("audio:"), "{named:?}");

        let silent_container = summary(250, 720, 576, false);
        let noisy = probe_mp4(&map4(Some((720, 576, 10_000)), Some(44_100), 10.0)).unwrap();
        let named = problems(&silent_container, &noisy, None, DURATION_TOLERANCE_SECONDS);
        assert_eq!(named.len(), 1, "{named:?}");
        assert!(named.first().unwrap().starts_with("audio:"), "{named:?}");
    }

    #[test]
    fn a_file_without_a_video_track_is_refused() {
        let container = summary(250, 720, 576, false);
        let produced = probe_mp4(&map4(None, None, 10.0)).unwrap();
        let named = problems(&container, &produced, None, DURATION_TOLERANCE_SECONDS);
        assert!(named.iter().any(|p| p.starts_with("video:")), "{named:?}");
    }

    #[test]
    fn an_absent_ffmpeg_is_refused_by_name() {
        let missing = std::env::temp_dir().join("openforce-no-such-ffmpeg.exe");
        let driver = Transcoder::with_program(missing);
        let err = driver
            .transcode(Path::new("does-not-matter.bik"), &std::env::temp_dir())
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Io);
        let input = std::env::temp_dir().join("openforce-empty.bik");
        std::fs::write(&input, b"BIKi").unwrap();
        let err = driver.transcode(&input, &std::env::temp_dir()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Parse);
    }

    #[test]
    fn a_zero_timeout_is_not_a_bound() {
        let driver = Transcoder::with_program("ffmpeg");
        assert!(driver.with_timeout(Duration::ZERO).is_err());
    }

    fn has_pair(text: &[String], a: &str, b: &str) -> bool {
        text.windows(2).any(|w| {
            w.first().map(String::as_str) == Some(a) && w.get(1).map(String::as_str) == Some(b)
        })
    }

    #[test]
    fn the_argument_set_is_the_documented_one() {
        let args = ffmpeg_args(Path::new("in.bik"), Path::new("out.mp4"), "libx264", None);
        let text: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(has_pair(&text, "-c:v", "libx264"));
        assert!(has_pair(&text, "-crf", H264_CRF));
        assert!(has_pair(&text, "-preset", H264_PRESET));
        assert!(has_pair(&text, "-pix_fmt", "yuv420p"));
        assert!(has_pair(&text, "-c:a", "libopus"));
        assert!(has_pair(&text, "-b:a", "320k"));
        assert!(has_pair(&text, "-compression_level", "10"));
        assert!(has_pair(&text, "-movflags", "+faststart"));
        assert!(has_pair(&text, "-map", "0:a:0?"));
        assert!(has_pair(&text, "-i", "in.bik"));
        assert_eq!(text.first().map(String::as_str), Some("-nostdin"));
        assert_eq!(text.last().map(String::as_str), Some("out.mp4"));
        // No crop: no -vf filter.
        assert!(!text.iter().any(|a| a == "-vf"));
    }

    #[test]
    fn a_crop_adds_the_filter() {
        let crop = Crop {
            x: 0,
            y: 100,
            width: 720,
            height: 370,
        };
        let args = ffmpeg_args(
            Path::new("in.bik"),
            Path::new("out.mp4"),
            "libx264",
            Some(crop),
        );
        let text: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(has_pair(&text, "-vf", "crop=720:370:0:100"));
    }

    #[test]
    fn the_stream_pair_is_annex_b_h264_and_ogg_opus() {
        let args = stream_args(
            Path::new("in.bik"),
            Path::new("out.h264"),
            Some(Path::new("out.opus")),
            "libx264",
            None,
        );
        let text: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(has_pair(&text, "-f", "h264"));
        assert!(has_pair(&text, "-f", "ogg"));
        assert!(has_pair(&text, "-map", "0:v:0"));
        assert!(has_pair(&text, "-map", "0:a:0"));
        assert!(has_pair(&text, "-c:v", "libx264"));
        assert!(has_pair(&text, "-compression_level", "10"));
        assert_eq!(text.last().map(String::as_str), Some("out.opus"));

        let silent = stream_args(
            Path::new("in.bik"),
            Path::new("out.h264"),
            None,
            "libx264",
            None,
        );
        let silent: Vec<String> = silent
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!has_pair(&silent, "-f", "ogg"));
        assert_eq!(silent.last().map(String::as_str), Some("out.h264"));
    }

    #[test]
    fn an_output_name_cannot_carry_a_path() {
        assert_eq!(
            output_name(Path::new("videos/intro3.bik")).unwrap(),
            "intro3.mp4"
        );
        assert_eq!(
            output_name(Path::new("../x/intro.3.bik")).unwrap(),
            "intro-3.mp4"
        );
        assert!(output_name(Path::new(".")).is_err());
    }

    #[test]
    fn the_stream_pair_is_one_process_with_one_output_per_stream() {
        let args = stream_args(
            Path::new("in.bik"),
            Path::new("out.h264"),
            Some(Path::new("out.opus")),
            "libx264",
            None,
        );
        let text: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(has_pair(&text, "-f", "h264"));
        assert!(has_pair(&text, "-f", "ogg"));
        assert!(has_pair(&text, "-map", "0:v:0"));
        assert!(has_pair(&text, "-map", "0:a:0"));
        assert!(has_pair(&text, "-c:v", "libx264"));
        assert!(has_pair(&text, "-compression_level", "10"));
        assert_eq!(text.last().map(String::as_str), Some("out.opus"));
    }

    #[test]
    fn the_stream_stem_is_a_bare_name() {
        assert_eq!(
            output_stem(Path::new("videos/intro3.bik")).unwrap(),
            "intro3"
        );
        assert_eq!(
            output_stem(Path::new("../a b/intro.3.bik")).unwrap(),
            "intro-3"
        );
        assert!(output_stem(Path::new(".")).is_err());
    }

    #[test]
    fn a_crop_line_is_parsed_and_the_intersection_never_cuts() {
        let line = "[Parsed_cropdetect_0 @ 0x1] x1:0 x2:719 y1:100 y2:469 w:720 h:370 x:0 y:100 \
                    pts:1295 t:51.8 limit:24 crop=720:370:0:100";
        assert_eq!(parse_crop_line(line), Some((720, 370, 0, 100)));
        assert_eq!(parse_crop_line("no crop here"), None);

        // The intersection takes the smallest bar of every reading and evens the pair down: top
        // 98, bottom 106 -> 98 on both sides, so no picture row is lost.
        let readings = [(720, 370, 0, 100), (720, 372, 0, 98)];
        let crop = intersect_crops(&readings, 720, 576).unwrap();
        assert_eq!(
            crop,
            Crop {
                x: 0,
                y: 98,
                width: 720,
                height: 380
            }
        );

        // Full-frame readings mean no crop.
        assert_eq!(intersect_crops(&[(720, 576, 0, 0)], 720, 576), None);
        // Bars that would eat half the frame are not bars.
        assert_eq!(intersect_crops(&[(720, 100, 0, 300)], 720, 576), None);
        // No reading at all: no crop.
        assert_eq!(intersect_crops(&[], 720, 576), None);
    }

    #[test]
    fn a_text_card_is_not_a_letterbox_and_stays_whole() {
        // credits: the content box is the text, so the readings move and are thin - the movie
        // stays whole even though every frame trims something.
        let credits = [
            (642, 576, 30, 0),
            (720, 576, 0, 0),
            (566, 576, 84, 0),
            (720, 576, 0, 0),
        ];
        assert_eq!(intersect_crops(&credits, 720, 576), None);
        // extro2 at 640x480: the top bar (40) has no bottom bar to match; asymmetric is not a
        // letterbox, so the card stays whole.
        let credits_480 = [(640, 440, 0, 40), (640, 322, 0, 80)];
        assert_eq!(intersect_crops(&credits_480, 640, 480), None);
        // A thin pair is a margin, not a bar, even when balanced.
        assert_eq!(intersect_crops(&[(720, 556, 0, 10)], 720, 576), None);
        // One bar but no other is not a letterbox either.
        assert_eq!(intersect_crops(&[(720, 466, 0, 0)], 720, 576), None);
    }

    #[test]
    fn the_crop_sidecar_records_the_filter_or_none() {
        let crop = Crop {
            x: 0,
            y: 100,
            width: 720,
            height: 370,
        };
        assert_eq!(crop.to_filter(), "crop=720:370:0:100");
        assert_eq!(crop.size(), (720, 370));
        let dir = std::env::temp_dir().join(format!("openforce-crop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("intro3.crop");
        write_crop_sidecar(&path, Some(crop)).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "crop=720:370:0:100"
        );
        write_crop_sidecar(&path, None).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "none");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

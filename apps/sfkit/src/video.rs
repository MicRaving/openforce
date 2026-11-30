// SPDX-License-Identifier: GPL-3.0-or-later
//! `video.transcode` - the seven Bink cutscenes to MP4, and the two instruments compared - plus
//! the engine-side trio: `video.extract` (an H.264 Annex-B stream + Ogg Opus, with the bars
//! cropped and recorded), `video.decode` (both streams back, verified against the container) and
//! `video.play` (paced frames, audible audio, and the pictures drawn when asked). An install
//! converted before the owner's 2026-11-24 ruling holds AV1 pairs, which are still read; an
//! older build's H.264 + AAC pair is read too.
//!
//! `video.cue` is the cutscene **the way the game names it**: a campaign slot plus `intro` or
//! `outro`, or `credits`. The mapping is not guessed here - it is `sf_script::cutscene_cue`,
//! measured from the shipped binary (`evidence/wave-al-11-cue.md` §2) - and this module's job is
//! the one line that was missing: resolve the trigger, carry its identifier and the engine's own
//! path into a [`CutsceneCue`], and hand the result to the existing play path, so a run says
//! *which trigger* asked for the movie it played.
//!
//! `docs/DECISIONS.md` D7 sanctions transcoding and D21a fixes the acceptance: *"It does not
//! matter as long as the files play correctly"* - i.e. all seven cutscenes play, whatever the
//! mechanism. The mechanism is [`sf_io::bik_transcode`], which shells out to `ffmpeg` at run
//! time (no linked codec, no build dependency) and verifies its own output.
//!
//! This handler adds the three things the library cannot know on its own:
//!
//! 1. **Where the files are** - a cue is a cutscene name (`intro3`) or a `.bik` path, resolved
//!    against the installation, which is only ever read;
//! 2. **Where the output goes** - a directory the caller names, resolved under the run
//!    directory (`docs/ARCHITECTURE.md` section 5). The driver writes one `.mp4` there and nothing else;
//! 3. **The pin** - the container's numbers are checked against the documented row for that
//!    cutscene ([`sf_testkit::cutscenes`]), so a report cannot say "it worked" for a file whose
//!    frame count or picture size is not the one the installation actually ships.
//!
//! The report carries both readings - container and produced file - so a caller can see them
//! agree rather than take a verdict on trust.

use crate::commands::{default_path, env_path, run_dir_for, Context};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::av1;
use sf_io::bik::{Bik, Summary as ContainerSummary};
use sf_io::bik_transcode::{
    read_crop_sidecar, Crop, Transcoder, CROP_EXTENSION, DURATION_TOLERANCE_SECONDS, OUTPUT_FORMAT,
    STREAM_FORMAT,
};
use sf_io::h264::{self, ExpectedVideo, VideoReport};
use sf_render::cutscene::CutsceneCue;
use sf_script::cutscene_cue::{
    campaign_slot, triggers, CueRefusal, CutsceneFile, CutsceneTrigger, TriggerKind,
};
use sf_testkit::cutscenes;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Three decimals is finer than any duration question here (one frame is 0.040 s) and keeps a
/// report readable.
fn round3(value: f64) -> f64 {
    (value * 1_000.0).round() / 1_000.0
}

fn required(params: &Value, key: &str, what: &str) -> R<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context(format!("video.transcode needs params.{key} ({what})"))
        })
}

/// The installation root, the same default every other command uses.
fn install_root(params: &Value) -> PathBuf {
    default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    )
}

/// Resolve the cue to a `.bik` file.
///
/// 1. a path that exists as given (an absolute path, or a file in the session's directory);
/// 2. a path with a separator, under the installation;
/// 3. otherwise a **name**: `<install>/videos/<name>.bik`, then
///    `<install>/shard0/videos/<name>.bik` - the two places the installation carries the seven
///    (`docs/FORMATS.md` §11: 14 paths, 7 distinct files).
fn resolve_cue(params: &Value) -> R<PathBuf> {
    let cue = required(
        params,
        "cue",
        "a cutscene name such as 'intro3', or a .bik path",
    )?;
    let given = Path::new(&cue);
    if given.is_file() {
        return Ok(given.to_path_buf());
    }
    let install = install_root(params);
    if given.is_absolute() || cue.contains('/') || cue.contains('\\') {
        return Ok(install.join(given));
    }
    let stem = given
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(cue.as_str());
    let mut tried: Vec<PathBuf> = Vec::new();
    for dir in [
        install.join("videos"),
        install.join("shard0").join("videos"),
    ] {
        let candidate = dir.join(format!("{stem}.bik"));
        if candidate.is_file() {
            return Ok(candidate);
        }
        tried.push(candidate);
    }
    Err(Error::new(ErrorKind::Io)
        .context(format!(
            "the cue '{cue}' is not a .bik under the installation"
        ))
        .context(format!(
            "looked for: {}",
            tried
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))
        .context("pass cue as a path, or install=/SPELLFORCE_INSTALL pointing at the game"))
}

/// The ffmpeg driver a command names: `ffmpeg` (or `SPELLFORCE_FFMPEG`/`PATH`) and the bound.
fn driver_from(params: &Value) -> R<Transcoder> {
    let driver = match params
        .get("ffmpeg")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(program) => Transcoder::with_program(program),
        // Refuses by name when ffmpeg is absent; it is not a build dependency.
        None => Transcoder::locate()?,
    };
    match params.get("timeout_seconds").and_then(Value::as_u64) {
        Some(seconds) => driver.with_timeout(std::time::Duration::from_secs(seconds)),
        None => Ok(driver),
    }
}

/// `video.transcode`: transcode one cutscene and report both readings.
pub fn cmd_video_transcode(ctx: &Context, params: &Value) -> R<Value> {
    let run = run_dir_for(ctx, params, "video")?;
    let out_dir = run.resolve(&required(
        params,
        "out_dir",
        "a directory under the run directory",
    )?)?;
    // The installation is read-only (`cargo xtask rundirs`): a run directory that happens to
    // sit inside it - a CLI started in the game folder, say - is refused rather than trusted.
    let install = install_root(params);
    if !install.as_os_str().is_empty() && out_dir.starts_with(&install) {
        return Err(Error::new(ErrorKind::Schema)
            .context(format!(
                "out_dir {} is inside the installation {}",
                out_dir.display(),
                install.display()
            ))
            .context("the installation is read-only; choose a directory outside it"));
    }
    let input = resolve_cue(params)?;

    let driver = driver_from(params)?;

    let report = driver.transcode(&input, &out_dir)?;

    // The pin: a shipped cutscene must state the numbers the format documentation records for
    // it. The driver has already refused a produced file that disagrees with the container, so
    // a passing pin means all three instruments (record, container, output) agree.
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let pinned = cutscenes::by_name(stem);
    if let Some(expected) = pinned {
        cutscenes::require(
            expected,
            &cutscenes::Observed {
                frames: Some(report.container.frames),
                width: report.container.width,
                height: report.container.height,
                audio: report.container.audio,
                duration_seconds: report.container.duration_seconds,
            },
            DURATION_TOLERANCE_SECONDS,
        )?;
    }

    let agreement = report.agreement();
    let video = report.produced.video.as_ref();
    let audio = report.produced.audio.first();
    Ok(serde_json::json!({
        "status": "ok",
        "cue": stem,
        "input": report.input.to_string_lossy(),
        "output": report.output.to_string_lossy(),
        "bytes": report.bytes,
        "format": OUTPUT_FORMAT,
        "ffmpeg": driver.program().to_string_lossy(),
        "timeout_seconds": driver.timeout().as_secs(),
        "tolerance_seconds": DURATION_TOLERANCE_SECONDS,
        "container": {
            "frames": report.container.frames,
            "width": report.container.width,
            "height": report.container.height,
            "fps": format!("{}/{}", report.container.fps_numerator, report.container.fps_denominator),
            "duration_seconds": round3(report.container.duration_seconds),
            "audio": report.container.audio,
            "audio_sample_rate_hz": report.container.audio_sample_rate_hz,
        },
        "produced": {
            "duration_seconds": round3(report.produced.duration_seconds),
            "video_duration_seconds": video.map(|v| round3(v.duration_seconds)),
            "video_media_duration_seconds": video.map(|v| round3(v.media_duration_seconds)),
            "width": video.map(|v| v.width),
            "height": video.map(|v| v.height),
            "audio_tracks": report.produced.audio.len(),
            "audio_duration_seconds": audio.map(|a| round3(a.duration_seconds)),
            "audio_rate_hz": audio.and_then(|a| a.sample_rate_hz),
        },
        "agreement": {
            "duration": agreement.duration,
            "dimensions": agreement.dimensions,
            "audio": agreement.audio,
            "all": agreement.all(),
        },
        "pin": {
            "pinned_cutscene": pinned.map(|c| c.name),
            "matched": pinned.is_some(),
        },
        "wall_seconds": round3(report.wall_seconds),
    }))
}

// --- the engine-side pair: D22's Annex-B + ADTS, decoded and played in-tree ------------------

/// The largest stream file `video.decode` / `video.play` will read into memory (2 GiB). The
/// largest produced video is a few tens of megabytes; the bound stops a crafted path from
/// exhausting memory (`AGENTS.md`, rule "No panics on input").
const MAX_STREAM_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// The build identity a capture sidecar carries.
fn build_id() -> String {
    format!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
}

/// Read a file the caller named. Relative paths resolve under the session's working directory,
/// and the installation is never a destination here: nothing is written.
fn given_file(ctx: &Context, params: &Value, key: &str, what: &str) -> R<PathBuf> {
    let value = required(params, key, what)?;
    let path = Path::new(&value);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        ctx.cwd.join(path)
    };
    if !path.is_file() {
        return Err(Error::new(ErrorKind::Io)
            .context(format!(
                "params.{key} names {}, which is not a file",
                path.display()
            ))
            .context(format!("pass {key} as {what}")));
    }
    let meta = std::fs::metadata(&path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read the metadata of {}", path.display()))
            .context(e.to_string())
    })?;
    if meta.len() > MAX_STREAM_BYTES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "{} is {} bytes; the stream reader is bounded at {MAX_STREAM_BYTES}",
            path.display(),
            meta.len()
        )));
    }
    Ok(path)
}

/// Read a stream file whose size was already bounded by [`given_file`].
fn read_stream(path: &Path, what: &str) -> R<Vec<u8>> {
    std::fs::read(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read the {what} {}", path.display()))
            .context(e.to_string())
    })
}

/// Decode an ADTS cue and cut it to the container's own duration.
fn fit_audio(bytes: &[u8], container: &ContainerSummary) -> R<sf_audio::adts::FittedAudio> {
    let decoded = sf_audio::decode::decode_adts(bytes)?;
    if let Some(rate) = container.audio_sample_rate_hz {
        if decoded.sample_rate != rate {
            return Err(Error::new(ErrorKind::Schema)
                .context("the audio stream does not agree with the container")
                .context(format!(
                    "sample rate: container states {rate} Hz, the stream decoded at {} Hz",
                    decoded.sample_rate
                )));
        }
    }
    sf_audio::adts::fit_to_duration(&decoded, container.duration_seconds)
}

/// The pair's two halves, each read from its own stream's first bytes: the video form and the
/// audio form.
///
/// The converter writes **H.264 + Opus**; an install converted by the round-50 stage holds
/// **AV1 + Opus** and still plays (AV1 decode is kept), and one converted by the older H.264 +
/// AAC stage plays its AAC. A pair whose halves are a combination no stage ever wrote (AV1 video
/// with ADTS audio) is refused: playing it would mean guessing which half is wrong. The extension
/// is never consulted, so a renamed file cannot pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PairKind {
    video: VideoForm,
    audio: AudioForm,
}

/// Which video form the pair's first stream is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VideoForm {
    /// Low-overhead OBU AV1: the round-50 stage's form, decoded by rav1d.
    Av1,
    /// Annex-B H.264: the form the converter writes, decoded by openh264.
    H264,
}

/// Which audio form the pair's second stream is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AudioForm {
    /// Ogg Opus: what both of this project's converter stages write.
    Opus,
    /// ADTS AAC: the older H.264 stage's audio.
    Aac,
}

impl PairKind {
    /// The audio form's label, for a report a human reads.
    fn audio_label(self) -> &'static str {
        match self.audio {
            AudioForm::Opus => "ogg opus",
            AudioForm::Aac => "adts aac",
        }
    }
}

/// Read the pair form from the streams, refusing an unknown or unpaired form by name.
fn pair_kind(video: &[u8], audio: Option<&[u8]>) -> R<PairKind> {
    let video_kind = if av1::is_av1(video) {
        VideoForm::Av1
    } else if av1::is_h264(video) {
        VideoForm::H264
    } else {
        return Err(Error::new(ErrorKind::Parse)
            .context("the video stream is neither an AV1 OBU stream nor an H.264 Annex-B stream")
            .context("pass the stream video.extract wrote"));
    };
    let audio_kind = match audio {
        None => AudioForm::Opus,
        Some(bytes) if sf_audio::opus::is_ogg_opus(bytes) => AudioForm::Opus,
        Some(bytes) if sf_audio::adts::is_adts(bytes) => AudioForm::Aac,
        Some(_) => {
            return Err(Error::new(ErrorKind::Parse)
                .context("the audio stream is neither an Ogg Opus stream nor an ADTS stream")
                .context("pass the stream video.extract wrote"))
        }
    };
    // The pairs the stages wrote (and the one older installs hold). AV1 never travelled with
    // AAC, so that combination is a mixed pair rather than a form to accept.
    if video_kind == VideoForm::Av1 && audio_kind == AudioForm::Aac {
        return Err(Error::new(ErrorKind::Schema)
            .context("the video and audio streams are different pair forms")
            .context("the video is AV1, the audio is ADTS AAC")
            .context(
                "the converter writes H.264 with Opus; the round-50 stage wrote AV1 with Opus",
            ));
    }
    Ok(PairKind {
        video: video_kind,
        audio: audio_kind,
    })
}

/// Decode an Opus cue and cut it to the container's own duration.
///
/// Opus always runs at 48 kHz (its native rate) and the stream carries no delay to remove, so
/// the container's source rate is not compared: ffmpeg resamples on the way in.
fn fit_opus_audio(bytes: &[u8], container: &ContainerSummary) -> R<sf_audio::adts::FittedAudio> {
    let decoded = sf_audio::opus::decode_opus(bytes)?;
    sf_audio::adts::fit_opus_window(&decoded, container.duration_seconds)
}

/// Fit either audio form, by the pair kind read from the streams.
fn fit_audio_for(
    bytes: &[u8],
    container: &ContainerSummary,
    kind: PairKind,
) -> R<sf_audio::adts::FittedAudio> {
    match kind.audio {
        AudioForm::Opus => fit_opus_audio(bytes, container),
        AudioForm::Aac => fit_audio(bytes, container),
    }
}

/// The audio block a decode report prints.
fn fitted_json(fitted: &sf_audio::adts::FittedAudio, kind: PairKind) -> Value {
    json!({
        "format": kind.audio_label(),
        "sample_rate": fitted.audio.sample_rate,
        "channels": fitted.audio.channels,
        "decoded_frames": fitted.decoded_frames,
        "delivered_frames": fitted.target_frames,
        "trim_front": fitted.trim_front,
        "trim_back": fitted.trim_back,
        "duration_seconds": round3(
            fitted.target_frames as f64 / f64::from(fitted.audio.sample_rate.max(1))
        ),
        "matches_duration_times_rate": fitted.audio.frames == fitted.target_frames,
    })
}

/// One cutscene, decoded and checked against its `.bik` container. The bytes are kept so a
/// player can run a second, paced decode without reading the file again.
struct VerifiedCutscene {
    cue: String,
    container: ContainerSummary,
    pinned: Option<&'static str>,
    kind: PairKind,
    video_path: PathBuf,
    video_bytes: Vec<u8>,
    video: VideoReport,
    /// The picture size the container implies once the recorded crop is applied.
    picture: (u32, u32),
    crop: Option<Crop>,
    audio_path: Option<PathBuf>,
    audio: Option<sf_audio::adts::FittedAudio>,
    decode_seconds: f64,
}

/// The picture size a stream must decode to: the container's, reduced by the crop its sidecar
/// recorded (an older pair converted before the crop existed has no sidecar and stays whole).
fn expected_picture(container: &ContainerSummary, video: &Path) -> R<((u32, u32), Option<Crop>)> {
    let Some(crop) = read_crop_sidecar(video)? else {
        return Ok(((container.width, container.height), None));
    };
    let fits = crop.width <= container.width
        && crop.height <= container.height
        && crop.x.saturating_add(crop.width) <= container.width
        && crop.y.saturating_add(crop.height) <= container.height;
    if !fits {
        return Err(Error::new(ErrorKind::Schema)
            .context("the crop sidecar does not fit the container's picture")
            .context(format!(
                "container {}x{}, crop {}",
                container.width,
                container.height,
                crop.to_filter()
            )));
    }
    Ok(((crop.width, crop.height), Some(crop)))
}

/// Locate the `.bik`, the stream pair and decode both, refusing every disagreement by name.
fn load_and_verify(ctx: &Context, params: &Value) -> R<VerifiedCutscene> {
    let input = resolve_cue(params)?;
    let container_bytes = read_stream(&input, "Bink container")?;
    let container = Bik::parse(&container_bytes)?.summary();
    let cue = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();

    // The documented row, when this is one of the seven: a swapped `.bik` cannot pass by
    // agreeing with itself.
    let pinned = cutscenes::by_name(&cue);
    if let Some(expected) = pinned {
        cutscenes::require(
            expected,
            &cutscenes::Observed {
                frames: Some(container.frames),
                width: container.width,
                height: container.height,
                audio: container.audio,
                duration_seconds: container.duration_seconds,
            },
            DURATION_TOLERANCE_SECONDS,
        )?;
    }

    let video_path = given_file(ctx, params, "video", "the .av1 stream video.extract wrote")?;
    let video_bytes = read_stream(&video_path, "video stream")?;
    let audio_path = if container.audio {
        Some(given_file(
            ctx,
            params,
            "audio",
            "the .opus stream video.extract wrote",
        )?)
    } else {
        None
    };
    let audio_bytes = match &audio_path {
        Some(path) => Some(read_stream(path, "audio stream")?),
        None => None,
    };
    if !container.audio && params.get("audio").is_some() {
        return Err(Error::new(ErrorKind::Schema)
            .context("the container declares no audio track")
            .context("drop params.audio for a silent cutscene such as 'credits'"));
    }
    let kind = pair_kind(&video_bytes, audio_bytes.as_deref())?;
    let started = Instant::now();
    let video = match kind.video {
        VideoForm::Av1 => av1::decode_stream(&video_bytes, |_| Ok(()))?,
        VideoForm::H264 => h264::decode_stream(&video_bytes, |_| Ok(()))?,
    };
    let decode_seconds = started.elapsed().as_secs_f64();
    let (picture, crop) = expected_picture(&container, &video_path)?;
    av1::verify(
        &video,
        &ExpectedVideo {
            frames: u64::try_from(container.frames).unwrap_or(u64::MAX),
            width: picture.0,
            height: picture.1,
        },
    )?;

    let audio = match audio_bytes {
        Some(bytes) => {
            let fitted = fit_audio_for(&bytes, &container, kind)?;
            if fitted.audio.frames != fitted.target_frames {
                return Err(Error::new(ErrorKind::Internal)
                    .context("the fitted audio is not the requested window"));
            }
            Some(fitted)
        }
        None => None,
    };

    Ok(VerifiedCutscene {
        cue,
        container,
        pinned: pinned.map(|c| c.name),
        kind,
        video_path,
        video_bytes,
        video,
        picture,
        crop,
        audio_path,
        audio,
        decode_seconds,
    })
}

fn container_json(container: &ContainerSummary) -> Value {
    json!({
        "frames": container.frames,
        "width": container.width,
        "height": container.height,
        "fps": format!("{}/{}", container.fps_numerator, container.fps_denominator),
        "duration_seconds": round3(container.duration_seconds),
        "audio": container.audio,
        "audio_sample_rate_hz": container.audio_sample_rate_hz,
    })
}

fn video_json(video: &VideoReport) -> Value {
    json!({
        "frames": video.frames,
        "access_units": video.access_units,
        "width": video.width,
        "height": video.height,
        "first_hash": video.first_hash.map(|h| format!("{h:016x}")),
        "last_hash": video.last_hash.map(|h| format!("{h:016x}")),
        "hash_chain": format!("{:016x}", video.hash_chain),
        "first_differs_from_last": video.first_differs_from_last(),
    })
}

/// `video.extract`: write the engine-side pair and verify it against the container.
///
/// The video's **access-unit count** is checked by [`Transcoder::transcode_streams`] before this
/// handler sees it; here the audio is decoded and cut to the container's exact sample window, so
/// a pair can only be reported after both halves agree with the `.bik` they came from.
pub fn cmd_video_extract(ctx: &Context, params: &Value) -> R<Value> {
    let run = run_dir_for(ctx, params, "video")?;
    let out_dir = run.resolve(&required(
        params,
        "out_dir",
        "a directory under the run directory",
    )?)?;
    let install = install_root(params);
    if !install.as_os_str().is_empty() && out_dir.starts_with(&install) {
        return Err(Error::new(ErrorKind::Schema)
            .context(format!(
                "out_dir {} is inside the installation {}",
                out_dir.display(),
                install.display()
            ))
            .context("the installation is read-only; choose a directory outside it"));
    }
    let input = resolve_cue(params)?;
    let driver = driver_from(params)?;
    let report = driver.transcode_streams(&input, &out_dir)?;

    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let pinned = cutscenes::by_name(stem);
    if let Some(expected) = pinned {
        cutscenes::require(
            expected,
            &cutscenes::Observed {
                frames: Some(report.container.frames),
                width: report.container.width,
                height: report.container.height,
                audio: report.container.audio,
                duration_seconds: report.container.duration_seconds,
            },
            DURATION_TOLERANCE_SECONDS,
        )?;
    }

    let video_bytes = read_stream(&report.video, "produced video stream")?;
    let audio_bytes = match &report.audio {
        Some(path) => Some(read_stream(path, "produced audio stream")?),
        None => None,
    };
    let kind = pair_kind(&video_bytes, audio_bytes.as_deref())?;
    let audio = match audio_bytes {
        Some(bytes) => Some(fitted_json(
            &fit_audio_for(&bytes, &report.container, kind)?,
            kind,
        )),
        None => None,
    };

    Ok(json!({
        "status": "extracted",
        "cue": stem,
        "input": report.input.to_string_lossy(),
        "video": report.video.to_string_lossy(),
        "audio": report.audio.as_ref().map(|p| p.to_string_lossy()),
        "format": STREAM_FORMAT,
        "pair": kind.audio_label(),
        "bytes": {
            "video": report.video_bytes,
            "audio": report.audio_bytes,
        },
        "container": container_json(&report.container),
        "crop": report.crop.map(|c| json!({
            "filter": c.to_filter(),
            "x": c.x,
            "y": c.y,
            "width": c.width,
            "height": c.height,
            "sidecar": report.video.with_extension(CROP_EXTENSION).to_string_lossy(),
        })),
        "verification": {
            "frames": report.access_units,
            "container_frames": report.container.frames,
            "frames_agree": report.access_units == report.container.frames,
            "audio": audio,
        },
        "pin": {
            "pinned_cutscene": pinned.map(|c| c.name),
            "matched": pinned.is_some(),
        },
        "wall_seconds": round3(report.wall_seconds),
    }))
}

/// `video.decode`: decode the pair and report the pictures and the audio window, without a
/// device. This is the deterministic verification a reviewer reads.
pub fn cmd_video_decode(ctx: &Context, params: &Value) -> R<Value> {
    let verified = load_and_verify(ctx, params)?;
    let audio = verified
        .audio
        .as_ref()
        .map(|fitted| fitted_json(fitted, verified.kind));
    let numerator = f64::from(verified.container.fps_numerator.max(1));
    let denominator = f64::from(verified.container.fps_denominator.max(1));
    let decoded_seconds = verified.video.frames as f64 * denominator / numerator;
    let duration_agrees = (decoded_seconds - verified.container.duration_seconds).abs() <= 1e-6;
    Ok(json!({
        "status": "decoded",
        "cue": verified.cue,
        "container": container_json(&verified.container),
        "video": video_json(&verified.video),
        "audio": audio,
        "pair": verified.kind.audio_label(),
        "crop": verified.crop.map(|c| json!({
            "filter": c.to_filter(),
            "x": c.x,
            "y": c.y,
            "width": c.width,
            "height": c.height,
        })),
        "picture": {
            "width": verified.picture.0,
            "height": verified.picture.1,
        },
        "agreement": {
            "frames": verified.video.frames == u64::try_from(verified.container.frames).unwrap_or(u64::MAX),
            "duration": duration_agrees,
            "decoded_duration_seconds": round3(decoded_seconds),
            "picture": verified.video.width == verified.picture.0
                && verified.video.height == verified.picture.1,
            "audio_present": verified.audio.is_some() == verified.container.audio,
            "samples": verified
                .audio
                .as_ref()
                .map(|a| a.audio.frames == a.target_frames)
                .unwrap_or(true),
        },
        "pin": {
            "pinned_cutscene": verified.pinned,
            "matched": verified.pinned.is_some(),
        },
        "stream": {
            "video": verified.video_path.to_string_lossy(),
            "audio": verified.audio_path.as_ref().map(|p| p.to_string_lossy()),
        },
        "decode_seconds": round3(verified.decode_seconds),
    }))
}

/// Sleep until `index`'s place in the cadence, measured from `started`.
fn pace(index: u64, started: Instant, frame_seconds: f64) -> R<()> {
    let offset = frame_seconds * index as f64;
    if !offset.is_finite() || !(0.0..=86_400.0).contains(&offset) {
        return Err(Error::new(ErrorKind::Internal)
            .context(format!("frame {index} has no usable presentation deadline")));
    }
    let due = started + std::time::Duration::from_secs_f64(offset);
    if let Some(wait) = due.checked_duration_since(Instant::now()) {
        std::thread::sleep(wait);
    }
    Ok(())
}

/// Wait for the picture to open the gate, so the sound starts with the first frame.
///
/// The gate is opened by the presentation; if the presentation never opens it (it failed, or it
/// fell back), the sender is dropped and the wait ends. The timeout is a backstop, not the
/// mechanism.
fn wait_for_gate(gate: Option<std::sync::mpsc::Receiver<()>>) {
    let Some(gate) = gate else {
        return;
    };
    let _ = gate.recv_timeout(std::time::Duration::from_secs(900));
}

/// Play one decoded cue through the existing `sf-audio` path: the device, or a memory sink.
///
/// With a gate, the playback waits for it before the first sample is handed over, so the sound
/// and the picture start together instead of the sound starting while the window is still
/// opening.
fn play_audio_gated(
    audio: sf_audio::DecodedAudio,
    device: bool,
    gate: Option<std::sync::mpsc::Receiver<()>>,
    epoch: Instant,
) -> R<Value> {
    let format = sf_audio::playback::OutputFormat::of(&audio)?;
    let rule = sf_audio::playback::PositionalRule::default();
    if device {
        let probe = sf_audio::sink::probe_default_output(format);
        let Some(mut sink) = probe.sink else {
            return Ok(json!({
                "status": "skipped",
                "reason": probe.reason,
                "format": format.label(),
                "frames": audio.frames,
                "hint": "pass device=false to render without a device",
            }));
        };
        let sink_name = sink.name().to_string();
        let sample_format = sink.sample_format().to_string();
        wait_for_gate(gate);
        let started = Instant::now();
        let report = sf_audio::sink::play_into(sink.as_mut(), &audio, None, None, rule)?;
        Ok(json!({
            "status": "played",
            "sink": sink_name,
            "sample_format": sample_format,
            "format": report.format.label(),
            "frames": audio.frames,
            "accepted": report.accepted,
            "render_exact": report.render.is_exact(),
            "duration_us": audio.duration_us(),
            "position_seconds": round3(started.elapsed().as_secs_f64()),
            "started_at_seconds": round3(started.duration_since(epoch).as_secs_f64()),
        }))
    } else {
        wait_for_gate(gate);
        let started = Instant::now();
        let mut sink = sf_audio::sink::MemorySink::with_format(format);
        let report = sf_audio::sink::play_into(&mut sink, &audio, None, None, rule)?;
        Ok(json!({
            "status": "rendered",
            "sink": "memory",
            "sample_format": report.sample_format,
            "format": report.format.label(),
            "frames": audio.frames,
            "accepted": report.accepted,
            "render_exact": report.render.is_exact(),
            "duration_us": audio.duration_us(),
            "position_seconds": round3(started.elapsed().as_secs_f64()),
            "started_at_seconds": round3(started.duration_since(epoch).as_secs_f64()),
        }))
    }
}

/// Play one decoded cue through the existing `sf-audio` path: the device, or a memory sink.
fn play_audio(audio: sf_audio::DecodedAudio, device: bool) -> R<Value> {
    play_audio_gated(audio, device, None, Instant::now())
}

/// `video.play`: pace the decoded pictures at the stream's cadence and play the audio through
/// the same device layer `audio.play` uses.
///
/// **With `present: true` the pictures are drawn.** A window opens, every decoded frame is
/// uploaded as a texture and presented at the stream's cadence, and the audio waits for the
/// first picture so the sound and the picture start together. The report then carries what was
/// presented, how long it took, how far the run drifted from the cadence, and the capture that
/// proves a frame was drawn.
///
/// Without it the command keeps its published shape: the frames are decoded, hashed and paced,
/// the audio is audible, and `presentation.on_screen` is `false`.
pub fn cmd_video_play(ctx: &Context, params: &Value) -> R<Value> {
    play_cutscene(ctx, params, None)
}

/// The play path, with the cue that asked for the movie when the caller named one.
///
/// `cue` is `Some` only from `video.cue`, which resolved a game trigger through
/// `sf_script::cutscene_cue`. `video.play` passes `None`, so its report and its refusals are
/// unchanged: a presentation that was not asked *by a trigger* has no trigger to name.
fn play_cutscene(ctx: &Context, params: &Value, cue: Option<&CutsceneCue>) -> R<Value> {
    let device = params
        .get("device")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let realtime = params
        .get("realtime")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let present = params
        .get("present")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // The refusals come before the work: a presentation that cannot happen must not spend a
    // decode on finding that out.
    if present && !realtime {
        return Err(Error::new(ErrorKind::Schema)
            .context("params.realtime=false cannot present a cutscene")
            .context(
                "the window presents the frames at the stream's cadence; a presentation is a \
                 real-time run",
            ));
    }
    if present && !sf_render::video::on_main_thread() {
        return Err(Error::new(ErrorKind::Unsupported)
            .context("the windowed presentation needs the main thread")
            .context(
                "winit's event loop panics on a worker thread; run the command from the CLI, not \
                 from a control channel or an MCP session",
            ));
    }
    let mut verified = load_and_verify(ctx, params)?;
    let fps = f64::from(verified.container.fps_numerator)
        / f64::from(verified.container.fps_denominator.max(1));
    if !fps.is_finite() || fps <= 0.0 {
        return Err(
            Error::new(ErrorKind::Schema).context("the container states no usable frame rate")
        );
    }
    let frame_seconds = 1.0 / fps;
    let epoch = Instant::now();

    // The audio: the device, or a memory sink. With a presentation it waits for the first
    // picture, so the sound does not start while the window is still opening.
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let mut audio_report = Value::Null;
    let mut audio_handle = None;
    if let Some(fitted) = verified.audio.take() {
        if realtime {
            let gate = if present { Some(gate_rx) } else { None };
            audio_handle = Some(std::thread::spawn(move || {
                play_audio_gated(fitted.audio, device, gate, epoch)
            }));
        } else {
            audio_report = play_audio(fitted.audio, device)?;
        }
    } else {
        audio_report = json!({
            "status": "none",
            "reason": "the container declares no audio track",
        });
    }

    let mut second_chain = None;
    let mut paced_seconds = 0.0;
    let mut presentation = json!({
        "on_screen": false,
        "state": "not requested (params.present=false)",
        "needs": "pass present=true to draw the frames in a window",
    });
    let mut capture_json = Value::Null;

    if present {
        // The pictures are decoded on their own thread and presented on this one.
        let (sender, receiver) = std::sync::mpsc::sync_channel::<sf_render::VideoFrame>(8);
        let bytes = std::mem::take(&mut verified.video_bytes);
        let decoder = std::thread::spawn(move || {
            sf_render::video::decode_stream(&bytes, |frame| {
                sender.send(frame).map_err(|e| {
                    Error::new(ErrorKind::Internal)
                        .context("the presentation stopped reading the decoded pictures")
                        .context(e.to_string())
                })?;
                Ok(())
            })
        });
        // The capture: the middle of the stream, unless the caller names a frame.
        let frame_index = params
            .get("capture_frame")
            .and_then(Value::as_u64)
            .unwrap_or(verified.video.frames / 2);
        if frame_index >= verified.video.frames {
            return Err(Error::new(ErrorKind::Schema)
                .context(format!(
                    "params.capture_frame is {frame_index}, but the stream holds {} frames",
                    verified.video.frames
                ))
                .context("name a frame inside the stream"));
        }
        let run = run_dir_for(ctx, params, "video")?;
        let image_rel = format!("{}-frame-{frame_index}.png", verified.cue);
        let metadata_rel = format!("{}-frame-{frame_index}.json", verified.cue);
        let image_path = run.resolve(&image_rel)?;
        let metadata_path = run.resolve(&metadata_rel)?;
        let mut request =
            sf_render::video::VideoRunRequest::new(receiver, fps, verified.video.frames);
        if let Some(cue) = cue {
            request = request.with_cutscene(cue.clone());
        }
        request.window = sf_render::WindowOptions {
            title: format!("SpellForce - {}", verified.cue),
            width: verified.video.width,
            height: verified.video.height,
            fullscreen: false,
        };
        request.capture = Some(sf_render::VideoCaptureRequest {
            image_path: image_path.clone(),
            metadata_path: metadata_path.clone(),
            frame_index,
            build: build_id(),
        });
        request.start_gate = Some(gate_tx);
        request.epoch = epoch;
        let report = sf_render::video::run_video_windowed(request)?;

        // The decode thread's own account of the pass: the same chain the verification decode
        // produced, or the run is not deterministic and is refused.
        let decoded = match decoder.join() {
            Ok(result) => result?,
            Err(_) => {
                return Err(
                    Error::new(ErrorKind::Internal).context("the decode thread ended abnormally")
                )
            }
        };
        if decoded.frames != verified.video.frames
            || decoded.hash_chain != verified.video.hash_chain
        {
            return Err(Error::new(ErrorKind::Internal)
                .context("determinism: the presented decode differs from the verification decode")
                .context(format!(
                    "first pass {} frames / {:016x}, second {} frames / {:016x}",
                    verified.video.frames,
                    verified.video.hash_chain,
                    decoded.frames,
                    decoded.hash_chain
                )));
        }
        second_chain = Some(decoded.hash_chain);
        paced_seconds = report.wall_seconds;

        // The cutscene is the container's frame count: a run that showed fewer frames did not
        // show the cutscene. A window the user closed is the user's choice, and says so.
        if !report.closed_early && report.frames_presented != verified.video.frames {
            return Err(Error::new(ErrorKind::Internal)
                .context("the presentation did not show every frame of the cutscene")
                .context(format!(
                    "{} frames presented, the container holds {}",
                    report.frames_presented, verified.video.frames
                ))
                .context(
                    "the frames come from the same stream the container describes, so a short \
                     presentation is a broken one",
                ));
        }

        // The drift is a refusal, not a warning: a run that cannot hold the cadence did not
        // show the cutscene as the cutscene.
        let tolerance = sf_render::video::drift_tolerance_seconds(fps);
        if !report.drift_within(tolerance) {
            return Err(Error::new(ErrorKind::Internal)
                .context("the presentation drifted beyond its tolerance")
                .context(format!(
                    "{} frames presented in {:.3} s; the cadence puts the last frame at {:.3} s, so \
                     the drift is {:.3} s ({:.2} frames) and the tolerance is {tolerance:.3} s",
                    report.frames_presented,
                    report.wall_seconds,
                    report.stream_position_seconds,
                    report.drift_seconds,
                    report.drift_frames,
                ))
                .context(
                    "the machine could not keep up with the stream's cadence; the cutscene would \
                     not have been in sync with its sound",
                ));
        }
        if let Some(capture) = &report.capture {
            capture_json = json!({
                "frame_index": capture.metadata.frame_index,
                "image": capture.image_path.to_string_lossy(),
                "metadata": capture.metadata_path.to_string_lossy(),
                "source_hash": capture.metadata.source_hash,
                "captured_mean_luma": round3(capture.metadata.captured_mean_luma),
                "decoded_mean_luma": round3(capture.metadata.decoded_mean_luma),
                "resolution": capture.metadata.resolution,
            });
        }
        presentation = json!({
            "on_screen": report.frames_to_window > 0,
            "state": if report.frames_to_window > 0 {
                "presented"
            } else if report.skip_reason.is_some() {
                "skipped"
            } else {
                "drawn offscreen (no window)"
            },
            "frames_presented": report.frames_presented,
            "frames_to_window": report.frames_to_window,
            "expected_frames": verified.video.frames,
            "fps": fps,
            "expected_seconds": round3(verified.container.duration_seconds),
            "wall_seconds": round3(report.wall_seconds),
            "stream_position_seconds": round3(report.stream_position_seconds),
            "drift_seconds": round3(report.drift_seconds),
            "drift_frames": round3(report.drift_frames),
            "tolerance_seconds": round3(tolerance),
            "within_tolerance": report.drift_within(tolerance),
            "started_at_seconds": round3(report.started_at_seconds),
            "closed_early": report.closed_early,
            "adapter": report.adapter,
            "skip_reason": report.skip_reason,
            "fallback_reason": report.fallback_reason,
            "capture": capture_json,
        });
        // The run's own account of the cue it was asked to show: only a trigger-named
        // presentation carries one, so `video.play`'s report keeps its published shape.
        if let Some(shown) = report.cutscene.as_ref() {
            if let Some(map) = presentation.as_object_mut() {
                map.insert("cutscene".to_string(), json!(shown.line()));
            }
        }
    } else if realtime {
        let started = Instant::now();
        let second = h264::decode_stream(&verified.video_bytes, |frame| {
            pace(frame.index, started, frame_seconds)
        })?;
        paced_seconds = started.elapsed().as_secs_f64();
        if second.frames != verified.video.frames || second.hash_chain != verified.video.hash_chain
        {
            return Err(Error::new(ErrorKind::Internal)
                .context("determinism: the paced decode differs from the verification decode")
                .context(format!(
                    "first pass {} frames / {:016x}, second {} frames / {:016x}",
                    verified.video.frames,
                    verified.video.hash_chain,
                    second.frames,
                    second.hash_chain
                )));
        }
        second_chain = Some(second.hash_chain);
    }

    if let Some(handle) = audio_handle {
        audio_report = match handle.join() {
            Ok(result) => result?,
            Err(_) => {
                return Err(
                    Error::new(ErrorKind::Internal).context("the audio thread ended abnormally")
                )
            }
        };
    }

    // The sound and the picture start together: the offset is the gap between the audio's
    // first sample and the first presented frame, and the audio's position is where the sound
    // had reached when the picture stopped.
    if present {
        let audio_start = audio_report
            .get("started_at_seconds")
            .and_then(Value::as_f64);
        let video_start = presentation
            .get("started_at_seconds")
            .and_then(Value::as_f64);
        if let Some(map) = presentation.as_object_mut() {
            if let (Some(audio_start), Some(video_start)) = (audio_start, video_start) {
                map.insert(
                    "audio_start_offset_seconds".to_string(),
                    json!(round3(audio_start - video_start)),
                );
            }
            if let Some(position) = audio_report.get("position_seconds").and_then(Value::as_f64) {
                map.insert(
                    "audio_position_seconds".to_string(),
                    json!(round3(position)),
                );
            }
        }
    }

    let audio_state = audio_report
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let status = if audio_state == "played" || audio_state == "none" {
        "played"
    } else {
        "played_without_audio"
    };
    Ok(json!({
        "status": status,
        "cue": verified.cue,
        "container": container_json(&verified.container),
        "video": video_json(&verified.video),
        "audio": audio_report,
        "pacing": {
            "realtime": realtime,
            "fps": fps,
            "expected_seconds": round3(verified.container.duration_seconds),
            "paced_wall_seconds": round3(paced_seconds),
        },
        "determinism": {
            "verification_hash_chain": format!("{:016x}", verified.video.hash_chain),
            "paced_hash_chain": second_chain.map(|h| format!("{h:016x}")),
            "identical": second_chain.map(|h| h == verified.video.hash_chain),
        },
        "presentation": presentation,
        "pin": {
            "pinned_cutscene": verified.pinned,
            "matched": verified.pinned.is_some(),
        },
    }))
}

// --- the cutscene cue: the game's own trigger as the cutscene's name -------------------------

/// One trigger, resolved: the trigger, the file it names, and the presentation cue built from
/// both.
///
/// The mapping lives in `sf_script::cutscene_cue`; this is the command's own record of one
/// resolution, so the report, the play path and a test all read the same three things.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutsceneResolution {
    /// The trigger the caller named.
    pub trigger: CutsceneTrigger,
    /// The file that trigger names.
    pub file: CutsceneFile,
    /// The seam to the presentation: the trigger's identifier and the engine's own path.
    pub cue: CutsceneCue,
}

impl CutsceneResolution {
    /// The campaign slot, when the trigger is a slot rather than a plain file name.
    pub fn campaign_slot(&self) -> Option<u8> {
        match self.trigger {
            CutsceneTrigger::CampaignIntro { slot } | CutsceneTrigger::CampaignOutro { slot } => {
                Some(slot)
            }
            CutsceneTrigger::Credits | CutsceneTrigger::Prelude => None,
        }
    }

    /// Which of the slot's two movies: `intro` or `outro`. `None` for a plain file name.
    pub fn part(&self) -> Option<&'static str> {
        match self.trigger {
            CutsceneTrigger::CampaignIntro { .. } => Some("intro"),
            CutsceneTrigger::CampaignOutro { .. } => Some("outro"),
            CutsceneTrigger::Credits | CutsceneTrigger::Prelude => None,
        }
    }

    /// The campaign folder the **same slot index** selects (`Campaign`, `Campaign2`,
    /// `Campaign3`), or `None` for a plain file name.
    ///
    /// This is the corroboration that a resolved slot is the engine's own and not an offset of
    /// ours: one index picks the campaign's maps and the campaign's two movies
    /// (`evidence/wave-al-11-cue.md` §2.3). A report that names both makes the agreement visible.
    pub fn campaign_directory(&self) -> Option<&'static str> {
        match self.trigger {
            CutsceneTrigger::CampaignIntro { slot } | CutsceneTrigger::CampaignOutro { slot } => {
                campaign_slot(slot).map(|found| found.directory)
            }
            CutsceneTrigger::Credits | CutsceneTrigger::Prelude => None,
        }
    }

    /// The report block: which trigger asked, which file it named, and the engine's own path.
    pub fn report(&self) -> Value {
        json!({
            "trigger": self.trigger.identifier(),
            "kind": match self.trigger.kind() {
                TriggerKind::CampaignSlot => "campaign_slot",
                TriggerKind::FileName => "file_name",
            },
            "campaign_slot": self.campaign_slot(),
            "part": self.part(),
            "campaign_directory": self.campaign_directory(),
            "stem": self.file.stem,
            "relative_path": self.file.relative_path(),
            "file_name": self.file.file_name(),
            "line": self.cue.line(),
        })
    }
}

/// Every trigger the game has, as the name a caller passes.
///
/// The eight of `sf_script::cutscene_cue::triggers`, in the order the engine's own code reaches
/// them: three campaigns' opening movies, three closing movies, the credits, the prelude.
pub fn accepted_triggers() -> Vec<String> {
    triggers().iter().map(CutsceneTrigger::identifier).collect()
}

/// The trigger a name denotes, or a refusal that lists the accepted names.
///
/// The name is the trigger's own **identifier** (`campaign:1:intro`, `credits`, `prelude`) -
/// the string a report prints - so a caller that read a report can ask for the same cue again.
/// There is no fuzzy match and no default: the shipped engine's selector falls back to the
/// first campaign's movie for a slot it does not know, and that silent fallback is exactly what
/// this refuses (`evidence/wave-al-11-cue.md` §2.5).
pub fn parse_trigger(name: &str) -> R<CutsceneTrigger> {
    let name = name.trim();
    let unknown = || {
        Error::new(ErrorKind::Schema)
            .context(format!("unknown cutscene trigger '{name}'"))
            .context(format!(
                "accepted triggers: {}",
                accepted_triggers().join(", ")
            ))
    };
    match name {
        "credits" => return Ok(CutsceneTrigger::Credits),
        "prelude" => return Ok(CutsceneTrigger::Prelude),
        _ => {}
    }
    let mut parts = name.split(':');
    let (Some("campaign"), Some(slot), Some(part), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(unknown());
    };
    let slot = slot.parse::<u8>().map_err(|_| unknown())?;
    match part {
        "intro" => Ok(CutsceneTrigger::CampaignIntro { slot }),
        "outro" => Ok(CutsceneTrigger::CampaignOutro { slot }),
        _ => Err(unknown()),
    }
}

/// Resolve a trigger name to the file the engine opens, refusing by name when there is none.
///
/// `prelude` parses - the engine has the slot - and is refused here, because v1.66 ships no
/// `prelude.bik`; a slot outside `0..2` is refused rather than falling back to the first
/// campaign's movie.
pub fn resolve_trigger(name: &str) -> R<CutsceneResolution> {
    let trigger = parse_trigger(name)?;
    let file = trigger.resolve().map_err(|refusal: CueRefusal| {
        Error::new(ErrorKind::Schema)
            .context(format!(
                "trigger '{}' names no cutscene file",
                trigger.identifier()
            ))
            .context(refusal.message())
    })?;
    let cue = CutsceneCue::new(trigger.identifier(), file.relative_path())?;
    Ok(CutsceneResolution { trigger, file, cue })
}

/// `video.cue`: play the cutscene the game's own trigger names.
///
/// The command takes the **trigger** and not a `cue`: one name, so the two cannot disagree. It
/// resolves the trigger through `sf_script::cutscene_cue`, hands the resulting
/// [`CutsceneCue`] to the play path (`video.play`'s own report, its refusals and its
/// presentation), and reports which trigger produced which file - including the campaign folder
/// the same slot index selects, which is what makes the slot's meaning visible rather than
/// asserted.
///
/// Every entry of the mapping is exercised by the trigger table, so a wrong slot plays a
/// different file; and a trigger whose file the play path did not end up reading is a refusal,
/// not a report that claims it.
pub fn cmd_video_cue(ctx: &Context, params: &Value) -> R<Value> {
    let name = params
        .get("trigger")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Error::new(ErrorKind::Schema)
                .context("video.cue needs params.trigger")
                .context(format!(
                    "the game's own trigger, one of: {}",
                    accepted_triggers().join(", ")
                ))
        })?;
    let resolution = resolve_trigger(name)?;

    // The play path takes a cue; the trigger supplies it. Neither accepts the other's name, so
    // this is the only place the two vocabularies meet, and it meets in one direction.
    let mut forwarded = params.as_object().cloned().unwrap_or_default();
    forwarded.remove("trigger");
    forwarded.insert(
        "cue".to_string(),
        Value::String(resolution.file.file_name()),
    );
    let forwarded = Value::Object(forwarded);
    let spec = crate::commands::by_id("video.play").ok_or_else(|| {
        Error::new(ErrorKind::Internal).context("video.play is not in the registry")
    })?;
    crate::commands::validate_params(spec, &forwarded)?;

    let mut report = play_cutscene(ctx, &forwarded, Some(&resolution.cue))?;

    // The teeth: the run reports the file its own cue resolution produced. A trigger that named
    // one file and played another would be the silent fallback this refuses.
    let played = report
        .get("cue")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if played != resolution.file.stem {
        return Err(Error::new(ErrorKind::Internal)
            .context("the trigger and the play path named different cutscenes")
            .context(format!(
                "trigger '{}' names {}, the play path reported '{}'",
                resolution.trigger.identifier(),
                resolution.file.file_name(),
                played
            )));
    }
    if let Some(map) = report.as_object_mut() {
        map.insert("cutscene".to_string(), resolution.report());
    }
    Ok(report)
}

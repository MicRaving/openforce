// SPDX-License-Identifier: GPL-3.0-or-later
//! The two video headline numbers, **pinned** (`docs/PARITY.md` §4, the retired roadmap WP-12), in
//! the stage's form since the owner's 2026-11-24 ruling: **H.264 + Opus**, with the baked bars
//! cropped. (The round-50 AV1 form is still *decoded* by the player and its totals are kept in
//! `docs/spec/VIDEO-01.md`; it is no longer encoded.)
//!
//! | number | documented | before |
//! |---|---|---|
//! | the playback total | 7/7 files, 33,242 frames, 6/6 audio tracks, **52,354,560 samples = 1,090.72 s** | printed by the report, asserted by no test |
//! | the transcode bytes | **the H.264 MP4 total** (see `TRANSCODE_BYTES`), 1,329.68 s of video | `bytes > 0` was the only assertion |
//!
//! **Read semantics.** Both numbers are measured over the **same population**: the seven distinct
//! `.bik` cutscenes the installation ships (14 paths, 7 distinct files - ledger `WAE-06-I1`), each
//! transcoded by `video.transcode` (ffmpeg, the pinned encoder settings) and each extracted and
//! decoded by `video.extract` + `video.decode` (H.264 Annex-B + Ogg Opus, openh264 + sf-audio).
//! The frame counts are the **decoded** picture counts, the sample counts the **delivered** audio
//! windows, and the seconds are the containers' own durations.
//!
//! Opus always runs at 48 kHz, so the six audio tracks deliver `frames x 1920` samples each (every
//! cutscene is 25 fps), and the picture is the container's frame with the balanced letterbox bars
//! removed (never a credits card's margins).
//!
//! **A note on what a difference would mean.** The byte total is a property of
//! *corpus × encoder build × the pinned encoder settings*: a different ffmpeg build legitimately
//! produces a different file size. The test therefore names the encoder it used in the assertion
//! message, and a difference is **reported**, never absorbed (`AGENTS.md`, rule "Don't weaken a
//! passing test"; `AGENTS.md` section 3, "Every number comes from the game data or an engine
//! address").
//!
//! The corpus is read in place and the run directories are temporary; nothing is written to the
//! installation.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::json;
use std::path::PathBuf;
use std::time::Instant;

use sf_testkit::cutscenes;

/// The documented transcode byte total: 170,018,058 bytes over the seven produced MP4s.
///
/// Measured with libx264 (`-preset slow -crf 23`, yuv420p) and libopus (320 kbps, complexity 10)
/// on 2026-11-24 (lane vid19). The round-50 AV1 total was 116,259,759 bytes (kept in
/// `docs/spec/VIDEO-01.md`); a different ffmpeg build gives a different total, which the test
/// reports by name.
const TRANSCODE_BYTES: u64 = 170_018_058;

/// The documented video length: 1,329.68 s over the seven cutscenes.
const VIDEO_SECONDS: f64 = 1_329.68;

/// The documented decoded picture count: 33,242 frames over the seven cutscenes.
const DECODED_FRAMES: u64 = 33_242;

/// The documented delivered audio samples: 52,354,560 sample frames over the six cutscenes that
/// carry an audio track (all at Opus' 48 kHz; 1,090.72 s x 48,000).
const DELIVERED_SAMPLES: u64 = 52_354_560;

/// The documented audio length: 1,090.72 s - the six audio-bearing cutscenes' durations summed.
const AUDIO_SECONDS: f64 = 1_090.72;

/// The half-second the two duration sums are compared with (one frame is 0.040 s).
const SECONDS_TOLERANCE: f64 = 0.005;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-video-totals-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create scratch");
    root
}

/// The installation's `videos` directory, when the seven are all present.
fn videos_dir() -> Option<PathBuf> {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    [
        install.join("videos"),
        install.join("shard0").join("videos"),
    ]
    .into_iter()
    .find(|dir| {
        dir.is_dir()
            && cutscenes::CUTSCENES
                .iter()
                .all(|c| dir.join(format!("{}.bik", c.name)).is_file())
    })
}

/// The ffmpeg the driver will use, or the reason it will not be used.
fn ffmpeg_or_skip() -> Option<String> {
    match sf_io::bik_transcode::Transcoder::locate() {
        Ok(driver) => Some(driver.program().to_string_lossy().into_owned()),
        Err(e) => {
            eprintln!("SKIP: ffmpeg is absent: {e} (set SPELLFORCE_FFMPEG or put it on PATH)");
            None
        }
    }
}

/// One cutscene's transcode reading.
struct Transcoded {
    name: String,
    bytes: u64,
    seconds: f64,
    audio_tracks: usize,
}

/// One cutscene's decode reading.
struct Decoded {
    name: String,
    frames: u64,
    seconds: f64,
    delivered_samples: Option<u64>,
    sample_rate: Option<u64>,
}

/// The seven cutscenes, transcoded, with the total **asserted**.
///
/// The population is the seven distinct `.bik` files; the denominator is the seven files, and the
/// number is the sum of the produced MP4 sizes.
#[test]
#[ignore = "heavy: AV1-transcodes all seven cutscenes, 25-60 min"]
fn the_seven_cutscenes_transcode_to_the_documented_byte_total() {
    let Some(dir) = videos_dir() else {
        eprintln!(
            "SKIP the_seven_cutscenes_transcode_to_the_documented_byte_total: \
             SPELLFORCE_INSTALL names no installation with the seven cutscenes"
        );
        return;
    };
    let Some(ffmpeg) = ffmpeg_or_skip() else {
        eprintln!(
            "SKIP the_seven_cutscenes_transcode_to_the_documented_byte_total: ffmpeg is absent"
        );
        return;
    };

    let root = scratch("transcode");
    let mut rows: Vec<Transcoded> = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut total_seconds: f64 = 0.0;
    let mut total_tracks: usize = 0;
    // The seven conversions run in parallel: each one is its own ffmpeg process over its own
    // file, and they write distinct stems into their own run directory.
    let produced: Vec<(String, u64, f64, usize, f64)> = std::thread::scope(|scope| {
        let handles: Vec<_> = cutscenes::CUTSCENES
            .iter()
            .map(|expected| {
                let dir = dir.clone();
                let root = root.clone();
                scope.spawn(move || {
                    let started = Instant::now();
                    let report = sfkit::commands::dispatch(
                        &sfkit::commands::Context::new_cli(root),
                        "video.transcode",
                        &json!({
                            "cue": dir.join(format!("{}.bik", expected.name)).to_string_lossy(),
                            "out_dir": "videos",
                        }),
                    )
                    .unwrap_or_else(|e| panic!("{} was refused: {e}", expected.name));
                    let bytes = report["bytes"].as_u64().unwrap_or_default();
                    let seconds = report["produced"]["video_duration_seconds"]
                        .as_f64()
                        .unwrap_or_default();
                    let tracks = report["produced"]["audio_tracks"]
                        .as_u64()
                        .unwrap_or_default();
                    (
                        expected.name.to_string(),
                        bytes,
                        seconds,
                        tracks as usize,
                        started.elapsed().as_secs_f64(),
                    )
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("a conversion thread ends"))
            .collect()
    });
    for (name, bytes, seconds, audio_tracks, wall) in produced {
        total_bytes = total_bytes.saturating_add(bytes);
        total_seconds += seconds;
        total_tracks += audio_tracks;
        eprintln!("{name}.mp4: {bytes} bytes, {seconds:.2} s, {audio_tracks} audio track(s), {wall:.2} s wall");
        rows.push(Transcoded {
            name,
            bytes,
            seconds,
            audio_tracks,
        });
    }

    assert_eq!(
        rows.len(),
        7,
        "the population is the seven distinct cutscenes the installation ships (14 paths, 7 \
         distinct files - ledger WAE-06-I1)"
    );
    assert_eq!(
        total_tracks, 6,
        "six of the seven carry an audio track (credits is silent by container and by stream)"
    );
    assert!(
        (total_seconds - VIDEO_SECONDS).abs() < SECONDS_TOLERANCE,
        "the seven produced files carry {total_seconds:.2} s of video; the documented total is \
         {VIDEO_SECONDS:.2} s (denominator: the seven cutscenes)"
    );
    assert_eq!(
        total_bytes,
        TRANSCODE_BYTES,
        "the seven produced MP4s are {total_bytes} bytes; the documented total is \
         {TRANSCODE_BYTES} bytes (denominator: the seven cutscenes; encoder: {ffmpeg}; the bytes \
         are a property of the corpus x the encoder build x the pinned encoder settings, so a \
         difference means the encoder changed - re-measure and amend the pin, do not absorb it). \
         Per file: {:?}",
        rows.iter()
            .map(|row| { (row.name.as_str(), row.bytes, row.seconds, row.audio_tracks) })
            .collect::<Vec<_>>()
    );

    let _ = std::fs::remove_dir_all(root);
}

/// The seven cutscenes, decoded, with the **playback total asserted**.
///
/// The population is the same seven files; the frame count is the **decoded** picture count, the
/// sample count the **delivered** audio window, and the seconds the containers' durations.
#[test]
#[ignore = "heavy: decodes all seven cutscenes, many minutes"]
fn the_seven_cutscenes_decode_to_the_documented_playback_total() {
    let Some(dir) = videos_dir() else {
        eprintln!(
            "SKIP the_seven_cutscenes_decode_to_the_documented_playback_total: \
             SPELLFORCE_INSTALL names no installation with the seven cutscenes"
        );
        return;
    };
    let Some(_ffmpeg) = ffmpeg_or_skip() else {
        eprintln!(
            "SKIP the_seven_cutscenes_decode_to_the_documented_playback_total: ffmpeg is absent"
        );
        return;
    };

    let root = scratch("decode");
    let mut rows: Vec<Decoded> = Vec::new();
    // The seven decodes run in parallel: each one is its own cutscene, its own run directory and
    // its own session, and none of them reads another's state.
    let decoded_all: Vec<Decoded> = std::thread::scope(|scope| {
        let handles: Vec<_> = cutscenes::CUTSCENES
            .iter()
            .map(|expected| {
                let dir = dir.clone();
                let root = root.clone();
                scope.spawn(move || {
                    let started = Instant::now();
                    let cue = dir
                        .join(format!("{}.bik", expected.name))
                        .to_string_lossy()
                        .into_owned();
                    // Each cutscene gets its own run directory: two sessions must never share one.
                    let home = root.join(expected.name);
                    std::fs::create_dir_all(&home).expect("create the run directory");
                    let ctx = sfkit::commands::Context::new_cli(home);

                    let extracted = sfkit::commands::dispatch(
                        &ctx,
                        "video.extract",
                        &json!({"cue": cue, "out_dir": "videos"}),
                    )
                    .unwrap_or_else(|e| panic!("{} was not extracted: {e}", expected.name));
                    assert_eq!(
                        extracted["verification"]["frames_agree"],
                        json!(true),
                        "{}: the access units must equal the container's frames",
                        expected.name
                    );
                    let video = extracted["video"]
                        .as_str()
                        .expect("a video path")
                        .to_string();
                    let audio = extracted["audio"].as_str().map(str::to_string);

                    let mut params = json!({"cue": cue, "video": video});
                    if let Some(audio) = &audio {
                        params["audio"] = json!(audio);
                    }
                    let decoded = sfkit::commands::dispatch(&ctx, "video.decode", &params)
                        .unwrap_or_else(|e| panic!("{} was not decoded: {e}", expected.name));
                    assert_eq!(
                        decoded["agreement"]["frames"],
                        json!(true),
                        "{}: the decoded picture count must equal the container's",
                        expected.name
                    );
                    assert_eq!(
                        decoded["agreement"]["duration"],
                        json!(true),
                        "{}: the decoded duration must equal the container's",
                        expected.name
                    );

                    let frames = decoded["video"]["frames"].as_u64().unwrap_or_default();
                    let seconds = decoded["container"]["duration_seconds"]
                        .as_f64()
                        .unwrap_or_default();
                    let delivered = decoded["audio"]["delivered_frames"].as_u64();
                    let rate = decoded["audio"]["sample_rate"].as_u64();
                    if delivered.is_some() {
                        assert_eq!(
                            decoded["audio"]["matches_duration_times_rate"],
                            json!(true),
                            "{}: the delivered window must be exactly duration x rate",
                            expected.name
                        );
                    }
                    eprintln!(
                        "{}.bik: {frames} frames, {seconds:.2} s, {} samples, {:.2} s wall",
                        expected.name,
                        delivered
                            .map(|d| d.to_string())
                            .unwrap_or_else(|| "none".into()),
                        started.elapsed().as_secs_f64()
                    );
                    Decoded {
                        name: expected.name.to_string(),
                        frames,
                        seconds,
                        delivered_samples: delivered,
                        sample_rate: rate,
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("a decode thread ends"))
            .collect()
    });
    rows.extend(decoded_all);

    let total_frames: u64 = rows.iter().map(|row| row.frames).sum();
    let with_audio: Vec<&Decoded> = rows
        .iter()
        .filter(|row| row.delivered_samples.is_some())
        .collect();
    let total_samples: u64 = with_audio
        .iter()
        .filter_map(|row| row.delivered_samples)
        .sum();
    let audio_seconds: f64 = with_audio.iter().map(|row| row.seconds).sum();

    assert_eq!(
        rows.len(),
        7,
        "the population is the seven distinct cutscenes the installation ships (14 paths, 7 \
         distinct files - ledger WAE-06-I1)"
    );
    assert_eq!(
        total_frames, DECODED_FRAMES,
        "the seven cutscenes decode to {total_frames} pictures; the documented total is \
         {DECODED_FRAMES} (denominator: the container's frame index, 7 files)"
    );
    assert_eq!(
        with_audio.len(),
        6,
        "six of the seven carry an audio track (credits is silent by container and by stream)"
    );
    assert_eq!(
        total_samples, DELIVERED_SAMPLES,
        "the six audio-bearing cutscenes deliver {total_samples} sample frames; the documented \
         total is {DELIVERED_SAMPLES} (denominator: the six audio tracks, each cut to its \
         container's duration x rate)"
    );
    assert!(
        (audio_seconds - AUDIO_SECONDS).abs() < SECONDS_TOLERANCE,
        "the six audio-bearing cutscenes run {audio_seconds:.2} s; the documented total is \
         {AUDIO_SECONDS:.2} s (denominator: the six audio tracks). Per file: {:?}",
        with_audio
            .iter()
            .map(|row| (
                row.name.as_str(),
                row.seconds,
                row.sample_rate.unwrap_or_default(),
                row.delivered_samples.unwrap_or_default()
            ))
            .collect::<Vec<_>>()
    );

    let _ = std::fs::remove_dir_all(root);
}

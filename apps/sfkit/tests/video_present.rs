// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutscene presentation on the real stream (`apps/sfkit/src/video.rs`, `present: true`).
//!
//! The windowed path itself is driven from the binary's main thread (`winit` panics when an
//! event loop is created off it) and is recorded in `evidence/wave-ak-11-present.md`; what this
//! suite asserts is the **headless** path, which shares the presenter, the capture writer and
//! the pacer with the windowed one, and the command's own refusals.
//!
//! The proofs:
//!
//! * a **mid-stream frame of the real cutscene** is drawn and is **not black**, and the drawn
//!   pixels are the decoded picture, pixel by pixel;
//! * the **black frame** (the stream's first frame) is drawn and **is** black - the control
//!   that lets the test tell the two apart;
//! * the **pacing report** agrees with the frame count, and the drift is inside the tolerance;
//! * a machine with **no GPU adapter** skips by name and fabricates nothing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::{json, Value};
use sf_render::gpu::GpuContext;
use sf_render::video::{
    captured_mean_luma, decode_stream, drift_tolerance_seconds, run_video_bounded, VideoFrame,
    VideoPresenter, VideoRunRequest, YuvFrame,
};
use std::path::{Path, PathBuf};

/// The mid-stream frame the evidence is filed under: the middle of `intro3` (1,298 frames).
///
/// The stream's **first** and **last** frames are both the black frame, so a first/last pair
/// cannot tell a still from a cutscene; the middle frame is the one that carries the picture.
const MID_FRAME: u64 = 649;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-vpresent-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create scratch");
    root
}

fn ctx(root: &Path) -> sfkit::commands::Context {
    sfkit::commands::Context::new_cli(root.to_path_buf())
}

fn videos_dir() -> Option<PathBuf> {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    [
        install.join("videos"),
        install.join("shard0").join("videos"),
    ]
    .into_iter()
    .find(|dir| dir.join("intro3.bik").is_file())
}

/// The drawn value of a source pixel, computed on the host: the same BT.601 conversion the
/// shader performs.
fn expected_rgb(picture: &YuvFrame, x: usize, y: usize) -> [u8; 3] {
    let width = picture.width as usize;
    let chroma_width = picture.chroma_width() as usize;
    let luma = picture.y[y * width + x];
    let cb = picture.u[(y / 2) * chroma_width + (x / 2)];
    let cr = picture.v[(y / 2) * chroma_width + (x / 2)];
    sf_render::bt601_limited_rgb(luma, cb, cr).map(|c| (c * 255.0).round() as u8)
}

/// The largest per-channel difference between a drawn frame and the decoded picture.
fn worst_channel_difference(drawn: &sf_render::GpuFrame, picture: &YuvFrame) -> i32 {
    let width = picture.width as usize;
    let mut worst = 0i32;
    for (index, pixel) in drawn.rgba8.as_chunks::<4>().0.iter().enumerate() {
        let x = index % width;
        let y = index / width;
        let want = expected_rgb(picture, x, y);
        for channel in 0..3 {
            let got = i32::from(pixel[channel]);
            worst = worst.max((got - i32::from(want[channel])).abs());
        }
    }
    worst
}

/// The mean RGB of a drawn frame and of the decoded picture, for the diagnosis.
fn mean_rgb(drawn: &sf_render::GpuFrame, picture: &YuvFrame) -> ([f64; 3], [f64; 3]) {
    let width = picture.width as usize;
    let mut drawn_sum = [0.0f64; 3];
    let mut expected_sum = [0.0f64; 3];
    let mut count = 0.0f64;
    for (index, pixel) in drawn.rgba8.as_chunks::<4>().0.iter().enumerate() {
        let x = index % width;
        let y = index / width;
        let want = expected_rgb(picture, x, y);
        for channel in 0..3 {
            drawn_sum[channel] += f64::from(pixel[channel]);
            expected_sum[channel] += f64::from(want[channel]);
        }
        count += 1.0;
    }
    (
        drawn_sum.map(|v| v / count),
        expected_sum.map(|v| v / count),
    )
}

/// Decode the real stream, keeping only the frames the proofs need.
fn decode_keeping(bytes: &[u8], wanted: &[u64]) -> (u64, Vec<VideoFrame>) {
    let mut kept: Vec<VideoFrame> = Vec::new();
    let mut count = 0u64;
    let report = decode_stream(bytes, |frame| {
        count = count.saturating_add(1);
        if wanted.contains(&frame.index) {
            kept.push(frame);
        }
        Ok(())
    })
    .expect("the stream decodes");
    assert_eq!(report.frames, count);
    (report.frames, kept)
}

/// **The teeth.** On the real cutscene: the mid-stream frame is drawn and is not black, the
/// black frame is drawn and is black, and the drawn pixels are the decoded picture.
#[test]
#[ignore = "heavy: decodes and draws a real cutscene frame, minutes"]
fn the_real_mid_stream_frame_is_drawn_and_is_not_black() {
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP the_real_mid_stream_frame: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    if sf_io::bik_transcode::Transcoder::locate().is_err() {
        eprintln!("SKIP the_real_mid_stream_frame: ffmpeg is absent");
        return;
    }
    let root = scratch("real");
    let cue = dir.join("intro3.bik").to_string_lossy().into_owned();
    let extracted = sfkit::commands::dispatch(
        &ctx(&root),
        "video.extract",
        &json!({"cue": cue, "out_dir": "videos"}),
    )
    .expect("the pair is extracted");
    let video = extracted["video"]
        .as_str()
        .expect("a video path")
        .to_string();
    let bytes = std::fs::read(&video).expect("read the stream");

    let (frames, kept) = decode_keeping(&bytes, &[0, MID_FRAME]);
    assert_eq!(frames, 1_298, "the container's frame count");
    assert_eq!(kept.len(), 2);

    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("SKIP the_real_mid_stream_frame: no wgpu adapter on this machine");
        let _ = std::fs::remove_dir_all(&root);
        return;
    };
    let mut presenter = VideoPresenter::for_capture(&context).unwrap();

    let black_picture = &kept[0].picture;
    let mid_picture = &kept[1].picture;
    assert!(
        black_picture.mean_luma() < 0.1,
        "the stream's first frame is the black frame, it scores {}",
        black_picture.mean_luma()
    );

    let black = presenter.capture(black_picture).unwrap();
    let mid = presenter.capture(mid_picture).unwrap();
    let black_luma = captured_mean_luma(&black);
    let mid_luma = captured_mean_luma(&mid);
    println!(
        "intro3 frame 0: drawn luma {black_luma:.4} (decoded {}); frame {MID_FRAME}: drawn luma \
         {mid_luma:.4} (decoded {})",
        black_picture.mean_luma(),
        mid_picture.mean_luma()
    );
    assert!(
        black_luma < 0.02,
        "the black frame must draw black, it drew {black_luma}"
    );
    assert!(
        mid_luma > 0.05,
        "the mid-stream frame must not be black, it drew {mid_luma}"
    );
    assert!(
        mid_luma - black_luma > 0.05,
        "the control cannot tell the two apart: {black_luma} vs {mid_luma}"
    );

    // The drawn pixels are the decoded picture, not merely "something bright".
    let worst = worst_channel_difference(&mid, mid_picture);
    let (mean_drawn, mean_expected) = mean_rgb(&mid, mid_picture);
    let mut differences: Vec<i32> = Vec::new();
    {
        let width = mid_picture.width as usize;
        for (index, pixel) in mid.rgba8.as_chunks::<4>().0.iter().enumerate() {
            let x = index % width;
            let y = index / width;
            let want = expected_rgb(mid_picture, x, y);
            for channel in 0..3 {
                differences.push((i32::from(pixel[channel]) - i32::from(want[channel])).abs());
            }
        }
    }
    differences.sort_unstable();
    let median = differences.get(differences.len() / 2).copied().unwrap_or(0);
    let p95 = differences
        .get(differences.len() * 95 / 100)
        .copied()
        .unwrap_or(0);
    let mut y_min = 255u8;
    let mut y_max = 0u8;
    for &byte in mid_picture.y.iter() {
        y_min = y_min.min(byte);
        y_max = y_max.max(byte);
    }
    println!(
        "frame {MID_FRAME}: the luma plane spans {y_min}..{y_max}; drawn mean rgb {mean_drawn:?}, \
         expected mean rgb {mean_expected:?}; the channel difference is median {median}, p95 {p95}, \
         worst {worst}"
    );
    assert!(
        worst <= 3,
        "the drawn frame differs from the decoded picture by {worst}/255"
    );
    let worst_black = worst_channel_difference(&black, black_picture);
    assert!(
        worst_black <= 3,
        "the drawn black frame differs from the decoded picture by {worst_black}/255"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// The pacing report agrees with the frame count, and the drift is inside the tolerance.
#[test]
#[ignore = "heavy: presents a real cutscene, minutes"]
fn the_pacing_report_agrees_with_the_frame_count() {
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP the_pacing_report: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    if sf_io::bik_transcode::Transcoder::locate().is_err() {
        eprintln!("SKIP the_pacing_report: ffmpeg is absent");
        return;
    }
    let root = scratch("pacing");
    let cue = dir.join("intro3.bik").to_string_lossy().into_owned();
    let extracted = sfkit::commands::dispatch(
        &ctx(&root),
        "video.extract",
        &json!({"cue": cue, "out_dir": "videos"}),
    )
    .expect("the pair is extracted");
    let video = extracted["video"]
        .as_str()
        .expect("a video path")
        .to_string();
    // `video.decode` checks the audio against the container too, so it takes the `.opus` the
    // extract wrote (`credits` is the silent case and is covered in `video_play.rs`).
    let audio = extracted["audio"].as_str().map(str::to_string);
    let bytes = std::fs::read(&video).expect("read the stream");
    let container_frames = extracted["verification"]["container_frames"]
        .as_u64()
        .expect("the container's frame count");

    // A bounded run: the first 30 frames of the real stream, at the stream's cadence.
    let (sender, receiver) = std::sync::mpsc::channel::<VideoFrame>();
    let producer = std::thread::spawn(move || {
        decode_stream(&bytes, |frame| {
            sender.send(frame).ok();
            Ok(())
        })
        .expect("the stream decodes");
    });
    let mut request = VideoRunRequest::new(receiver, 25.0, container_frames);
    request.limit = Some(30);
    let report = run_video_bounded(request).unwrap();
    producer.join().unwrap();
    if let Some(reason) = &report.skip_reason {
        println!("skip: {reason}");
        assert!(
            reason.contains("adapter"),
            "a skip must name the adapter: {reason}"
        );
        let _ = std::fs::remove_dir_all(&root);
        return;
    }
    println!(
        "bounded presentation: {} frames in {:.3} s, position {:.3} s, drift {:.4} s \
         ({:.3} frames), tolerance {:.3} s",
        report.frames_presented,
        report.wall_seconds,
        report.stream_position_seconds,
        report.drift_seconds,
        report.drift_frames,
        drift_tolerance_seconds(25.0)
    );
    assert_eq!(
        report.frames_presented, 30,
        "every requested frame must be drawn"
    );
    assert!(
        report.drift_within(drift_tolerance_seconds(25.0)),
        "the run drifted {} s",
        report.drift_seconds
    );
    // The frame count the presentation paces is the container's frame count.
    assert_eq!(container_frames, 1_298);
    let decoded = sfkit::commands::dispatch(
        &ctx(&root),
        "video.decode",
        &json!({"cue": cue, "video": video, "audio": audio}),
    )
    .expect("the stream decodes");
    assert_eq!(decoded["video"]["frames"], json!(1_298));
    assert_eq!(decoded["agreement"]["frames"], json!(true));
    assert_eq!(decoded["container"]["frames"], json!(container_frames));
    let _ = std::fs::remove_dir_all(&root);
}

/// The command's refusals: a presentation is a real-time run, and it needs the main thread.
#[test]
fn the_presentation_is_refused_by_name_when_it_cannot_happen() {
    let root = scratch("refuse");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.play",
        &json!({
            "cue": "intro3",
            "video": "videos/intro3.av1",
            "present": true,
            "realtime": false,
        }),
    )
    .expect_err("a presentation without real time is refused");
    assert!(err.to_string().contains("realtime=false"), "{err}");

    // A test body is not the main thread, and `winit` panics there: the command must refuse
    // before it opens anything.
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.play",
        &json!({
            "cue": "intro3",
            "video": "videos/intro3.av1",
            "present": true,
        }),
    )
    .expect_err("a presentation off the main thread is refused");
    assert!(err.to_string().contains("main thread"), "{err}");

    let _ = std::fs::remove_dir_all(&root);
}

/// The command's own report keeps its published shape when no presentation is asked for: the
/// frames are decoded, hashed and paced, and `presentation.on_screen` is still `false`.
#[test]
#[ignore = "heavy: decodes a real cutscene, about 4 min"]
fn without_a_presentation_the_published_report_is_unchanged() {
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP without_a_presentation: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    if sf_io::bik_transcode::Transcoder::locate().is_err() {
        eprintln!("SKIP without_a_presentation: ffmpeg is absent");
        return;
    }
    let root = scratch("shape");
    let cue = dir.join("intro3.bik").to_string_lossy().into_owned();
    let extracted = sfkit::commands::dispatch(
        &ctx(&root),
        "video.extract",
        &json!({"cue": cue, "out_dir": "videos"}),
    )
    .expect("the pair is extracted");
    let video = extracted["video"]
        .as_str()
        .expect("a video path")
        .to_string();
    let audio = extracted["audio"]
        .as_str()
        .expect("an audio path")
        .to_string();
    let played = sfkit::commands::dispatch(
        &ctx(&root),
        "video.play",
        &json!({
            "cue": cue,
            "video": video,
            "audio": audio,
            "device": false,
            "realtime": false,
        }),
    )
    .expect("the play path runs");
    assert_eq!(played["presentation"]["on_screen"], Value::Bool(false));
    assert_eq!(played["video"]["frames"], json!(1_298));
    let _ = std::fs::remove_dir_all(&root);
}

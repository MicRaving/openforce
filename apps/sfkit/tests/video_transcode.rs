// SPDX-License-Identifier: GPL-3.0-or-later
//! `video.transcode` on the front, and the seven-file pin (`docs/DECISIONS.md` D7/D21a).
//!
//! Three things are proved here, in increasing cost:
//!
//! 1. the command is **in the one registry** with the documented schema, so the CLI, the
//!    control channel and the MCP server all reach it (`docs/ARCHITECTURE.md` section 5);
//! 2. it **refuses by name** - a missing cue, an output directory outside the run directory,
//!    and an absent ffmpeg are all named refusals, not silent defaults;
//! 3. for the real corpus, the driver **reports the container's numbers for each of the seven**
//!    and they equal the pinned row; and, when asked
//!    (`SPELLFORCE_TRANSCODE_ALL=1`), it transcodes all seven and every produced file agrees
//!    with its container.
//!
//! The corpus tests skip when `SPELLFORCE_INSTALL` does not name an installation with the
//! seven; the transcode test also skips when ffmpeg is absent. The all-seven run writes into a
//! per-process temporary directory that the test deletes.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::{json, Value};
use sf_io::bik::Bik;
use sf_testkit::cutscenes;
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-video-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create scratch");
    root
}

fn ctx(root: &Path) -> sfkit::commands::Context {
    sfkit::commands::Context::new_cli(root.to_path_buf())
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

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("read a .bik")
}

#[test]
fn the_command_is_in_the_registry_with_its_documented_schema() {
    let spec = sfkit::commands::by_id("video.transcode").expect("video.transcode is registered");
    let schema: Value = serde_json::from_str(spec.params).expect("its schema is JSON");
    let required: Vec<&str> = schema["required"]
        .as_array()
        .expect("required")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(required.contains(&"cue"), "{required:?}");
    assert!(required.contains(&"out_dir"), "{required:?}");
    for key in [
        "cue",
        "out_dir",
        "run_dir",
        "install",
        "ffmpeg",
        "timeout_seconds",
    ] {
        assert!(schema["properties"].get(key).is_some(), "no property {key}");
    }
    assert_eq!(schema["additionalProperties"], json!(false));

    // The schema gate is live on this command too: an unknown key is refused, not ignored.
    let root = scratch("schema");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.transcode",
        &json!({"cue": "intro3", "out_dir": "videos", "bogus": true}),
    )
    .expect_err("an unknown parameter is refused");
    assert!(err.to_string().contains("unknown parameter"), "{err}");
}

#[test]
fn a_missing_cue_is_refused_by_name() {
    let root = scratch("no-cue");
    let err = sfkit::commands::dispatch(&ctx(&root), "video.transcode", &json!({"out_dir": "v"}))
        .expect_err("cue is required");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Schema);
    assert!(err.to_string().contains("cue"), "{err}");
}

#[test]
fn an_output_directory_outside_the_run_directory_is_refused() {
    let root = scratch("abs-out");
    let absolute = std::env::temp_dir().join("openforce-elsewhere");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.transcode",
        &json!({"cue": "intro3", "out_dir": absolute.to_string_lossy()}),
    )
    .expect_err("an absolute out_dir leaves the run directory");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Schema);
    assert!(err.to_string().contains("run directory"), "{err}");
}

#[test]
fn an_output_directory_inside_the_installation_is_refused() {
    // The installation is read-only: a run directory that sits inside it must not be used.
    let root = scratch("inside-install");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.transcode",
        &json!({
            "cue": "intro3",
            "out_dir": "videos",
            "install": root.to_string_lossy(),
        }),
    )
    .expect_err("out_dir is inside the installation");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Schema);
    assert!(err.to_string().contains("read-only"), "{err}");
}

#[test]
fn an_unknown_cutscene_name_is_refused_with_the_paths_it_tried() {
    let root = scratch("no-such-cue");
    let env = root.join("env");
    std::fs::create_dir_all(&env).expect("env");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.transcode",
        &json!({"cue": "intro9", "out_dir": "v", "install": env.to_string_lossy()}),
    )
    .expect_err("no such cutscene");
    assert!(err.to_string().contains("intro9"), "{err}");
    assert!(err.to_string().contains("looked for"), "{err}");
}

#[test]
fn an_absent_ffmpeg_is_refused_by_name_before_any_encoding() {
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP an_absent_ffmpeg: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    let root = scratch("no-ffmpeg");
    let missing = root.join("no-such-ffmpeg.exe");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.transcode",
        &json!({
            "cue": dir.join("intro3.bik").to_string_lossy(),
            "out_dir": "videos",
            "ffmpeg": missing.to_string_lossy(),
        }),
    )
    .expect_err("there is no ffmpeg at that path");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Unsupported);
    assert!(err.to_string().contains("ffmpeg was not found at"), "{err}");
    // Nothing was written: the refusal happened before the driver started a process.
    assert!(!root.join("videos").join("intro3.mp4").exists());
}

#[test]
fn the_driver_reports_the_pinned_container_numbers_for_each_cutscene() {
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP the_driver_reports_the_container_numbers: corpus absent");
        return;
    };
    for expected in &cutscenes::CUTSCENES {
        let bytes = read(&dir.join(format!("{}.bik", expected.name)));
        let summary = Bik::parse(&bytes).expect("the container parses").summary();
        let observed = cutscenes::Observed {
            frames: Some(summary.frames),
            width: summary.width,
            height: summary.height,
            audio: summary.audio,
            duration_seconds: summary.duration_seconds,
        };
        cutscenes::require(expected, &observed, 0.05)
            .unwrap_or_else(|e| panic!("{} disagrees with its pin: {e}", expected.name));
        eprintln!("container row: {}", expected.line());
    }
}

/// The full acceptance run: all seven through the command, each checked against its container
/// **and** its pin, with the wall time printed so the cost of a conversion is on the record.
///
/// Opt-in (`SPELLFORCE_TRANSCODE_ALL=1`): the property it proves is the same one the single
/// file test proves, and 1,330 s of video is not something every `cargo test` should encode.
#[test]
fn all_seven_transcode_and_agree_with_their_containers() {
    if std::env::var_os("SPELLFORCE_TRANSCODE_ALL").is_none() {
        eprintln!("SKIP all_seven: set SPELLFORCE_TRANSCODE_ALL=1 to run the full conversion");
        return;
    }
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP all_seven: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    if sf_io::bik_transcode::Transcoder::locate().is_err() {
        eprintln!("SKIP all_seven: ffmpeg is absent");
        return;
    }
    let root = scratch("all-seven");
    eprintln!("file, container frames/duration/dims/audio, output duration/dims/audio, wall s");
    let mut total_wall = 0.0f64;
    for expected in &cutscenes::CUTSCENES {
        let report = sfkit::commands::dispatch(
            &ctx(&root),
            "video.transcode",
            &json!({
                "cue": dir.join(format!("{}.bik", expected.name)).to_string_lossy(),
                "out_dir": "videos",
            }),
        )
        .unwrap_or_else(|e| panic!("{} was refused: {e}", expected.name));
        let container = &report["container"];
        let produced = &report["produced"];
        let agreement = &report["agreement"];
        assert_eq!(
            container["frames"],
            json!(expected.frames),
            "{}",
            expected.name
        );
        assert_eq!(container["width"], json!(expected.width));
        assert_eq!(container["height"], json!(expected.height));
        assert_eq!(container["audio"], json!(expected.audio));
        assert_eq!(agreement["duration"], json!(true), "{}", expected.name);
        assert_eq!(agreement["dimensions"], json!(true), "{}", expected.name);
        assert_eq!(agreement["audio"], json!(true), "{}", expected.name);
        assert_eq!(produced["width"], json!(expected.width));
        assert_eq!(produced["height"], json!(expected.height));
        assert_eq!(
            produced["audio_tracks"],
            json!(if expected.audio { 1 } else { 0 }),
            "{}",
            expected.name
        );
        let wall = report["wall_seconds"].as_f64().unwrap_or_default();
        total_wall += wall;
        eprintln!(
            "{}.mp4, {}/{} frames/{:.2} s/{}x{}/audio {}, {:.3} s/{}x{}/{} track(s), {:.2}",
            expected.name,
            container["frames"].as_u64().unwrap_or_default(),
            expected.frames,
            container["duration_seconds"].as_f64().unwrap_or_default(),
            container["width"].as_u64().unwrap_or_default(),
            container["height"].as_u64().unwrap_or_default(),
            if expected.audio { "yes" } else { "no" },
            produced["video_duration_seconds"]
                .as_f64()
                .unwrap_or_default(),
            produced["width"].as_u64().unwrap_or_default(),
            produced["height"].as_u64().unwrap_or_default(),
            produced["audio_tracks"].as_u64().unwrap_or_default(),
            wall
        );
    }
    eprintln!("total wall time: {total_wall:.2} s for 1,329.68 s of video");
    let cleanup = std::fs::remove_dir_all(root.join("videos"));
    assert!(cleanup.is_ok(), "the test removes its own output files");
}

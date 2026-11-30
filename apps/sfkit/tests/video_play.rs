// SPDX-License-Identifier: GPL-3.0-or-later
//! `video.extract` / `video.decode` / `video.play` on the front (D22).
//!
//! The registry and schema tests need nothing. The corpus tests prove the end-to-end contract:
//! the pair is produced from the real `.bik`, decoded to the container's frame count and sample
//! window, a truncated stream is refused **by the frame count**, a corrupted one by name, and the
//! play path hands the audio to the same renderer `audio.play` uses (memory sink here, so no
//! device is needed in CI).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-vplay-{}-{name}", std::process::id()));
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

#[test]
fn the_three_commands_are_registered_with_their_documented_schemas() {
    for (id, required, properties) in [
        (
            "video.extract",
            vec!["cue", "out_dir"],
            vec![
                "cue",
                "out_dir",
                "run_dir",
                "install",
                "ffmpeg",
                "timeout_seconds",
            ],
        ),
        (
            "video.decode",
            vec!["cue", "video"],
            vec!["cue", "video", "audio", "install"],
        ),
        (
            "video.play",
            vec!["cue", "video"],
            vec!["cue", "video", "audio", "install", "device", "realtime"],
        ),
    ] {
        let spec = sfkit::commands::by_id(id).unwrap_or_else(|| panic!("{id} is registered"));
        let schema: Value = serde_json::from_str(spec.params).expect("its schema is JSON");
        let named: Vec<&str> = schema["required"]
            .as_array()
            .expect("required")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(named, required, "{id}");
        for key in properties {
            assert!(
                schema["properties"].get(key).is_some(),
                "{id} has no property {key}"
            );
        }
        assert_eq!(schema["additionalProperties"], json!(false), "{id}");
    }

    let root = scratch("schema");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.decode",
        &json!({"cue": "intro3", "video": "x.av1", "bogus": true}),
    )
    .expect_err("an unknown parameter is refused");
    assert!(err.to_string().contains("unknown parameter"), "{err}");
}

#[test]
fn a_missing_cue_and_an_absent_stream_are_refused_by_name() {
    let root = scratch("missing");
    let err = sfkit::commands::dispatch(&ctx(&root), "video.decode", &json!({"video": "x.av1"}))
        .expect_err("cue is required");
    assert!(err.to_string().contains("cue"), "{err}");

    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.extract",
        &json!({"cue": "intro3", "out_dir": "../escape"}),
    )
    .expect_err("out_dir may not leave the run directory");
    assert!(
        err.to_string().contains("leaves the run directory"),
        "{err}"
    );
}

#[test]
#[ignore = "heavy: decodes a real cutscene, about 3.5 min"]
fn the_real_pair_decodes_to_the_containers_numbers_and_plays_through_the_audio_path() {
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP the_real_pair: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    if sf_io::bik_transcode::Transcoder::locate().is_err() {
        eprintln!("SKIP the_real_pair: ffmpeg is absent");
        return;
    }
    let root = scratch("real");
    let cue = dir.join("intro3.bik").to_string_lossy().into_owned();

    let extracted = sfkit::commands::dispatch(
        &ctx(&root),
        "video.extract",
        &json!({"cue": cue, "out_dir": "videos"}),
    )
    .expect("the pair is extracted and checked");
    assert_eq!(extracted["status"], json!("extracted"));
    assert_eq!(extracted["verification"]["frames_agree"], json!(true));
    assert_eq!(extracted["verification"]["frames"], json!(1_298));
    // intro3 is letterboxed: the stage crops the baked bars and records the crop.
    assert_eq!(extracted["crop"]["filter"], json!("crop=720:388:0:94"));
    let video = extracted["video"]
        .as_str()
        .expect("a video path")
        .to_string();
    let audio = extracted["audio"]
        .as_str()
        .expect("an audio path")
        .to_string();
    assert!(Path::new(&video).is_file());
    assert!(Path::new(&audio).is_file());
    assert!(video.ends_with(".h264"), "{video}");
    assert!(audio.ends_with(".opus"), "{audio}");
    let audio_verification = &extracted["verification"]["audio"];
    assert_eq!(audio_verification["format"], json!("ogg opus"));
    assert_eq!(audio_verification["sample_rate"], json!(48_000));
    assert_eq!(audio_verification["delivered_frames"], json!(2_492_160));
    assert_eq!(
        audio_verification["matches_duration_times_rate"],
        json!(true)
    );

    let decoded = sfkit::commands::dispatch(
        &ctx(&root),
        "video.decode",
        &json!({"cue": cue, "video": video, "audio": audio}),
    )
    .expect("the pair decodes and agrees");
    assert_eq!(decoded["status"], json!("decoded"));
    assert_eq!(decoded["video"]["frames"], json!(1_298));
    assert_eq!(decoded["video"]["width"], json!(720));
    assert_eq!(decoded["video"]["height"], json!(388));
    assert_eq!(decoded["picture"], json!({"width": 720, "height": 388}));
    assert_eq!(decoded["audio"]["delivered_frames"], json!(2_492_160));
    assert_eq!(decoded["agreement"]["frames"], json!(true));
    assert_eq!(decoded["agreement"]["duration"], json!(true));
    assert_eq!(decoded["agreement"]["picture"], json!(true));
    assert_eq!(decoded["agreement"]["samples"], json!(true));

    // The truncated-stream control at the command boundary: the last access unit (the last
    // frame) removed, the frame count check refuses by the field's name.
    let bytes = std::fs::read(&video).expect("read the stream");
    let units = sf_io::h264::split_access_units(&bytes).expect("split");
    let keep = units.last().expect("an access unit").start;
    let truncated = root.join("truncated.h264");
    std::fs::write(&truncated, &bytes[..keep]).expect("write the truncated stream");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.decode",
        &json!({
            "cue": cue,
            "video": truncated.to_string_lossy(),
            "audio": audio,
        }),
    )
    .expect_err("one frame short is a refusal");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Schema);
    assert!(
        err.to_string().contains("frames: container states 1298"),
        "{err}"
    );

    // A corrupted stream is refused by the decoder, not silently skipped.
    let mut corrupt = bytes.clone();
    corrupt[2] = 0x02;
    let corrupt_path = root.join("corrupt.h264");
    std::fs::write(&corrupt_path, &corrupt).expect("write the corrupt stream");
    let err = sfkit::commands::dispatch(
        &ctx(&root),
        "video.decode",
        &json!({
            "cue": cue,
            "video": corrupt_path.to_string_lossy(),
            "audio": audio,
        }),
    )
    .expect_err("a corrupted stream is refused");
    assert!(err.to_string().contains("H.264"), "{err}");

    // Play: the audio goes through `sf_audio`'s own render/sink path; `device:false` keeps CI
    // soundless, `realtime:false` keeps it quick (the paced pass is measured by `video.play` on
    // a device, and by the sf-io determinism test).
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
    assert_eq!(played["audio"]["status"], json!("rendered"));
    assert_eq!(played["audio"]["frames"], json!(2_492_160));
    assert_eq!(played["audio"]["render_exact"], json!(true));
    assert_eq!(played["presentation"]["on_screen"], json!(false));
    assert_eq!(played["determinism"]["identical"], Value::Null);

    let _ = std::fs::remove_dir_all(root);
}

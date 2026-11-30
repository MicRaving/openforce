// SPDX-License-Identifier: GPL-3.0-or-later
//! `audio.play` / `audio.capture` through the registry: the capture round-trip, the refusals,
//! the positional path and the measurement (WP-12, D19).
//!
//! These drive the real command handlers (`sfkit::commands::dispatch`), so what they assert is
//! what the CLI, the control channel and the MCP server do. The corpus tests **skip** when
//! `%SPELLFORCE_CORPUS%` (or the tree's `game_data\unpacked`) is absent (`AGENTS.md`, rule "Never commit game data");
//! no test needs a sound card.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::{json, Value};
use sfkit::commands::{dispatch, Context};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// `%SPELLFORCE_CORPUS%` when it is a directory, else the tree this repository carries.
fn corpus_root() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\unpacked");
    known.is_dir().then(|| known.to_path_buf())
}

/// The first `.wav`/`.mp3` under `<corpus>/sound`, as a path relative to the corpus root.
fn first_cue(root: &Path, extension: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut stack = vec![root.join("sound")];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(extension))
            {
                found.push(path);
            }
        }
    }
    found.sort();
    let first = found.into_iter().next()?;
    first.strip_prefix(root).ok().map(Path::to_path_buf)
}

/// A fresh run directory.
fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-audio-cmd-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create scratch");
    root
}

/// The `params` a corpus capture uses.
fn capture_params(root: &Path, cue: &Path) -> Value {
    json!({
        "cue": cue.to_string_lossy(),
        "corpus": root.to_string_lossy(),
    })
}

/// The decoder's own bytes for the same cue, read directly — the oracle the capture is compared
/// against.
fn decoded_oracle(root: &Path, cue: &Path) -> sf_audio::DecodedAudio {
    let bytes = std::fs::read(root.join(cue)).expect("read the cue");
    sf_audio::decode(&bytes).expect("the cue decodes")
}

/// Assert a captured WAV is the decoder's PCM, byte for byte, and that its sidecar carries the
/// contract's fields.
fn assert_capture_matches(out: &Value, oracle: &sf_audio::DecodedAudio) {
    assert_eq!(out["status"], "captured");
    let wav_path = PathBuf::from(out["wav_path"].as_str().expect("wav_path"));
    let meta_path = PathBuf::from(out["metadata_path"].as_str().expect("metadata_path"));
    assert!(wav_path.is_file(), "the WAV exists: {}", wav_path.display());
    assert!(meta_path.is_file(), "the sidecar exists");

    let wav = std::fs::read(&wav_path).expect("read the capture");
    let info = sf_audio::riff::parse(&wav).expect("the capture is RIFF/WAVE");
    assert_eq!(info.sample_rate, oracle.sample_rate);
    assert_eq!(info.channels, oracle.channels);
    assert_eq!(
        sf_audio::riff::expected_frames(&info),
        oracle.frames,
        "the WAV's frames are the decoder's frames"
    );
    assert_eq!(out["frames"].as_u64(), Some(oracle.frames));
    let start = info.data_offset as usize;
    let end = start + info.data_present as usize;
    assert_eq!(
        &wav[start..end],
        oracle.raw.as_slice(),
        "the captured PCM is the decoder's PCM"
    );

    let meta: Value = serde_json::from_slice(&std::fs::read(&meta_path).expect("read the sidecar"))
        .expect("json");
    for key in ["cue", "build", "decode", "wav", "render", "read_semantics"] {
        assert!(meta.get(key).is_some(), "the sidecar carries '{key}'");
    }
    assert_eq!(meta["decode"]["status"], "ok");
    assert_eq!(meta["wav"]["frames"].as_u64(), Some(oracle.frames));
    assert_eq!(
        meta["wav"]["sample_rate"].as_u64(),
        Some(u64::from(oracle.sample_rate))
    );
    assert_eq!(
        meta["wav"]["channels"].as_u64(),
        Some(u64::from(oracle.channels))
    );
    assert!(meta["decode"]["duration_us"].as_u64().is_some());
    assert!(meta["build"].as_str().is_some_and(|b| !b.is_empty()));
}

#[test]
fn a_real_wav_captures_to_a_wav_with_the_decoders_frames() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let Some(cue) = first_cue(&root, "wav") else {
        println!("skip: no .wav cue");
        return;
    };
    let run = scratch("wav");
    let ctx = Context::new(&run);
    let out = dispatch(&ctx, "audio.capture", &capture_params(&root, &cue)).expect("capture");
    let oracle = decoded_oracle(&root, &cue);
    assert_capture_matches(&out, &oracle);
    assert_eq!(out["render"]["exact"], true);
    println!(
        "captured {} -> {} frames at {}",
        cue.display(),
        out["frames"],
        out["wav_path"]
    );
    let _ = std::fs::remove_dir_all(&run);
}

#[test]
fn a_real_mp3_captures_to_a_wav_with_the_decoders_frames() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let Some(cue) = first_cue(&root, "mp3") else {
        println!("skip: no .mp3 cue");
        return;
    };
    let run = scratch("mp3");
    let ctx = Context::new(&run);
    let out = dispatch(&ctx, "audio.capture", &capture_params(&root, &cue)).expect("capture");
    let oracle = decoded_oracle(&root, &cue);
    assert_capture_matches(&out, &oracle);
    println!(
        "captured {} -> {} frames at {}",
        cue.display(),
        out["frames"],
        out["wav_path"]
    );
    let _ = std::fs::remove_dir_all(&run);
}

#[test]
fn a_missing_cue_is_refused_with_its_name() {
    let run = scratch("missing");
    let ctx = Context::new(&run);
    let err = dispatch(
        &ctx,
        "audio.capture",
        &json!({"cue": "no_such_cue_zq7.wav", "corpus": run.to_string_lossy()}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("no_such_cue_zq7.wav"), "{err}");
    let _ = std::fs::remove_dir_all(&run);
}

/// The negative control: a cue with no audio cannot produce a capture, and nothing is written.
#[test]
fn an_empty_cue_cannot_produce_a_capture() {
    let run = scratch("empty");
    let cues = scratch("empty-cue");
    let empty = cues.join("empty.wav");
    std::fs::write(&empty, b"").expect("write the empty cue");
    let ctx = Context::new(&run);
    let err = dispatch(
        &ctx,
        "audio.capture",
        &json!({"cue": empty.to_string_lossy()}),
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("empty.wav"),
        "the refusal names the file: {err}"
    );
    assert!(
        !err.contains("frames"),
        "a refused capture never claims frames: {err}"
    );
    let written: Vec<PathBuf> = std::fs::read_dir(&run)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")))
                .collect()
        })
        .unwrap_or_default();
    assert!(written.is_empty(), "no WAV was written: {written:?}");
    let _ = std::fs::remove_dir_all(&run);
    let _ = std::fs::remove_dir_all(&cues);
}

/// `audio.play` with `device: false` is the headless path: it renders and reports the frames it
/// handed the sink. With the device on, it either plays or **skips loudly** — never silently.
#[test]
fn audio_play_renders_headlessly_and_never_skips_silently() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let Some(cue) = first_cue(&root, "wav") else {
        println!("skip: no .wav cue");
        return;
    };
    let run = scratch("play");
    let ctx = Context::new(&run);
    let mut params = capture_params(&root, &cue);
    params["device"] = json!(false);
    let out = dispatch(&ctx, "audio.play", &params).expect("headless play");
    assert_eq!(out["status"], "rendered");
    assert_eq!(out["sink"], "memory");
    assert!(out["frames"].as_u64().unwrap_or(0) > 0);
    assert_eq!(out["render"]["exact"], true);

    // The device path: either a real play, or a skip that names its reason.
    params["device"] = json!(true);
    let out = dispatch(&ctx, "audio.play", &params).expect("device play");
    match out["status"].as_str() {
        Some("played") => {
            assert!(out["sink"].as_str().is_some_and(|s| !s.is_empty()));
            assert!(out["accepted"].as_u64().unwrap_or(0) > 0);
            println!("device played on: {}", out["sink"]);
        }
        Some("skipped") => {
            let reason = out["reason"].as_str().unwrap_or("");
            assert!(!reason.is_empty(), "a skip must name its reason: {out}");
            println!("device skipped: {reason}");
        }
        other => panic!("unexpected play status: {other:?} ({out})"),
    }
    let _ = std::fs::remove_dir_all(&run);
}

/// A positional capture: the source comes from a real entity's cell, the listener is the default
/// (named in the report), and the render says it is no longer exact.
#[test]
fn a_capture_can_be_positioned_from_an_entity() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let Some(cue) = first_cue(&root, "wav") else {
        println!("skip: no .wav cue");
        return;
    };
    let run = scratch("positioned");
    let ctx = Context::new(&run);
    dispatch(
        &ctx,
        "game.world.create",
        &json!({"size": 32, "install": ""}),
    )
    .expect("world");
    dispatch(
        &ctx,
        "game.figure.spawn",
        &json!({"index": 1, "cell": {"x": 12, "y": 5}}),
    )
    .expect("spawn");
    let mut params = capture_params(&root, &cue);
    params["entity"] = json!(1);
    let out = dispatch(&ctx, "audio.capture", &params).expect("positioned capture");
    assert_eq!(out["render"]["positioned"], true);
    assert_eq!(out["render"]["exact"], false);
    assert_eq!(out["source"]["source"], "entity");
    assert_eq!(out["source"]["listener"], "default");
    assert!(out["render"]["pan"].as_f64().is_some());
    println!(
        "positioned capture: gain {}, pan {}",
        out["render"]["gain"], out["render"]["pan"]
    );
    let _ = std::fs::remove_dir_all(&run);
}

/// An explicit output rate is a **stated** conversion: the WAV carries it and the render says it
/// resampled.
#[test]
fn an_explicit_rate_is_a_stated_resample() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let Some(cue) = first_cue(&root, "wav") else {
        println!("skip: no .wav cue");
        return;
    };
    let run = scratch("resample");
    let ctx = Context::new(&run);
    let oracle = decoded_oracle(&root, &cue);
    // A rate the cue is not already at, so the conversion is a real one whatever the corpus
    // sample happens to be.
    let wanted = if oracle.sample_rate == 22_050 {
        44_100
    } else {
        22_050
    };
    let mut params = capture_params(&root, &cue);
    params["sample_rate"] = json!(wanted);
    let out = dispatch(&ctx, "audio.capture", &params).expect("capture");
    assert_eq!(out["render"]["resampled"], true);
    assert_eq!(out["sample_rate"], wanted);
    assert_eq!(out["render"]["exact"], false);
    let wav = std::fs::read(PathBuf::from(out["wav_path"].as_str().expect("path"))).expect("read");
    let info = sf_audio::riff::parse(&wav).expect("RIFF");
    assert_eq!(info.sample_rate, wanted);
    let _ = std::fs::remove_dir_all(&run);
}

/// The "skip loudly" contract, demonstrated rather than asserted: in a build with **no device
/// layer** `audio.play` must report `status: "skipped"` with a non-empty reason, and
/// `audio.capture` must still produce a WAV. Run with
/// `cargo test -p sfkit --no-default-features --test audio`; in a default build this test does
/// not exist.
#[cfg(not(feature = "device"))]
#[test]
fn a_build_without_the_device_layer_skips_loudly_and_still_captures() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let Some(cue) = first_cue(&root, "wav") else {
        println!("skip: no .wav cue");
        return;
    };
    let run = scratch("nodevice");
    let ctx = Context::new(&run);
    let out = dispatch(&ctx, "audio.play", &capture_params(&root, &cue)).expect("play");
    assert_eq!(out["status"], "skipped");
    let reason = out["reason"].as_str().unwrap_or("");
    assert!(!reason.is_empty(), "a skip must name its reason: {out}");
    println!("skipped loudly: {reason}");

    let captured = dispatch(&ctx, "audio.capture", &capture_params(&root, &cue)).expect("capture");
    assert_eq!(captured["status"], "captured");
    assert!(captured["frames"].as_u64().unwrap_or(0) > 0);
    let _ = std::fs::remove_dir_all(&run);
}

/// The measurement (`AGENTS.md` section 3, "Every number comes from the game data or an engine address"): the whole command path — resolve, decode, render,
/// encode, write, sidecar — timed end to end. Machine-specific; no budget claimed.
#[test]
fn the_capture_command_throughput_is_measured() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let Some(cue) = first_cue(&root, "wav") else {
        println!("skip: no .wav cue");
        return;
    };
    let run = scratch("throughput");
    let ctx = Context::new(&run);
    const RUNS: u32 = 5;
    let params = capture_params(&root, &cue);
    let started = Instant::now();
    let mut frames = 0u64;
    for index in 0..RUNS {
        let mut one = params.clone();
        one["out"] = json!(format!("audio/run-{index}.wav"));
        let out = dispatch(&ctx, "audio.capture", &one).expect("capture");
        frames = frames.saturating_add(out["frames"].as_u64().unwrap_or(0));
    }
    let seconds = started.elapsed().as_secs_f64();
    let per_second = if seconds > 0.0 {
        frames as f64 / seconds
    } else {
        0.0
    };
    println!(
        "MEASUREMENT audio.capture end-to-end: {RUNS} runs, {frames} frames in {seconds:.3} s => \
         {per_second:.0} frames/s (machine-specific, no budget claimed)"
    );
    assert!(frames > 0);
    let _ = std::fs::remove_dir_all(&run);
}

/// The measurement (`AGENTS.md` section 3, "Every number comes from the game data or an engine address"): the **play path's startup latency** — opening the
/// default device and building its stream — and the time to hand a short clip over and hear it
/// drain. Machine-specific; no budget claimed. Skips the play half when no device exists, and
/// still reports the probe's own cost.
#[test]
fn the_device_play_path_startup_latency_is_measured() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let Some(cue) = first_cue(&root, "mp3") else {
        println!("skip: no .mp3 cue");
        return;
    };
    let audio = decoded_oracle(&root, &cue);
    let format = sf_audio::OutputFormat::of(&audio).expect("shape");
    const N: u32 = 5;
    let mut probe_us: Vec<u128> = Vec::new();
    for _ in 0..N {
        let started = Instant::now();
        let _ = sf_audio::probe_default_output(format);
        probe_us.push(started.elapsed().as_micros());
    }
    println!(
        "MEASUREMENT device probe (open + stream build), {N} runs: {probe_us:?} us \
         (machine-specific, no budget claimed)"
    );

    // A short clip so the drain is bounded: the first 2048 frames of the cue.
    let channels = usize::from(audio.channels).max(1);
    let clip_samples = 2048usize * channels;
    let clip_bytes = clip_samples * 2;
    let raw = audio.raw.get(..clip_bytes).unwrap_or(&audio.raw).to_vec();
    let clip = sf_audio::DecodedAudio {
        raw,
        frames: 2048,
        ..audio.clone()
    };

    let probe = sf_audio::probe_default_output(format);
    match probe.sink {
        None => println!(
            "MEASUREMENT play path: skipped, no device ({})",
            probe.reason
        ),
        Some(mut sink) => {
            let started = Instant::now();
            let report = sf_audio::play_into(
                sink.as_mut(),
                &clip,
                None,
                None,
                sf_audio::PositionalRule::default(),
            )
            .expect("play the clip");
            println!(
                "MEASUREMENT play path: probe+handoff+drain of {} frames on '{}' took {} us \
                 (accepted {})",
                clip.frames,
                report.sink,
                started.elapsed().as_micros(),
                report.accepted
            );
        }
    }
}

/// A capture writes into its **own** run directory, never into the working directory it was
/// started in — the rule the scenario runner learned first (ledger WP17-2) and the perf
/// harness after it. Without this, `audio.capture` scattered `audio/*.wav` into the repo.
#[test]
fn a_capture_writes_into_its_own_run_directory() {
    let Some(corpus) = corpus_root() else {
        println!("skip: the corpus is absent");
        return;
    };
    let Some(cue) = first_cue(&corpus, "wav") else {
        println!("skip: no loose .wav under the corpus");
        return;
    };
    let dir = scratch("audio-run-dir");
    let ctx = Context::new(dir.clone());
    // Name the corpus explicitly (and no `run_dir`: the default is the thing under test). The
    // command trusts `%SPELLFORCE_CORPUS%` when it is set, so a test that let the env decide
    // failed whenever the variable pointed at a directory that does not exist - a false
    // negative found by two wave agents, not a defect in the command.
    let report =
        dispatch(&ctx, "audio.capture", &capture_params(&corpus, &cue)).expect("the capture runs");
    let wav = report["wav_path"]
        .as_str()
        .expect("the report names its WAV");
    assert!(
        wav.contains(".openforce-runs"),
        "the default run directory is its own, not the working directory: {wav}"
    );
    assert!(
        Path::new(wav).is_file(),
        "the WAV it names must exist: {wav}"
    );
    let entries: Vec<String> = std::fs::read_dir(&dir)
        .expect("read the working directory")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        entries,
        vec![".openforce-runs".to_string()],
        "the working directory gains nothing but the run directory"
    );

    // A run directory that escapes the session is refused. Name the corpus here too: with no
    // corpus the cue fails first and masks the refusal this asserts.
    let mut escaping_params = capture_params(&corpus, &cue);
    escaping_params["run_dir"] = json!("../evil");
    let escaping = dispatch(&ctx, "audio.capture", &escaping_params)
        .expect_err("an escaping run_dir is refused");
    let text = escaping.to_string();
    assert!(text.contains("leaves the run directory"), "{text}");

    let _ = std::fs::remove_dir_all(&dir);
}

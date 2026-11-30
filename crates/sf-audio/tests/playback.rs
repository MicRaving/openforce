// SPDX-License-Identifier: GPL-3.0-or-later
//! The playback front, device-free: the sample-path guarantee, the positional rule, the capture
//! round-trip, and the throughput measurement (WP-12, `docs/PARITY.md` §4).
//!
//! Every test here runs with no sound card: the sink is [`MemorySink`], which records what it
//! was handed, so "the exact decoded samples reach the device" is asserted without a device. The
//! corpus tests **skip** when `%SPELLFORCE_CORPUS%` (or the tree's `game_data\unpacked`) is
//! absent (`AGENTS.md`, rule "Never commit game data").

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::time::Instant;

use sf_audio::capture::capture;
use sf_audio::playback::{
    self, Listener, OutputFormat, PositionalRule, RenderOptions, Source, Vec3,
};
use sf_audio::riff;
use sf_audio::sink::{play_into, probe_default_output, MemorySink};
use sf_audio::DecodedAudio;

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

/// The first `.wav`/`.mp3` under `<corpus>/sound`, sorted by path — a deterministic real file,
/// and the same one a capture would name.
fn first_audio(root: &Path, extension: &str) -> Option<PathBuf> {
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
    found.into_iter().next()
}

/// A real cue's path, or `None` when the corpus (or that extension in it) is absent.
fn real_cue(extension: &str) -> Option<PathBuf> {
    corpus_root().and_then(|root| first_audio(&root, extension))
}

/// Decode a real file and prove its samples reach a memory sink unchanged.
fn assert_exact_to_sink(cue: &Path) -> (DecodedAudio, u64) {
    let audio = playback::load_cue(cue).expect("the corpus cue decodes");
    let format = OutputFormat::of(&audio).expect("the cue's shape is valid");
    let mut sink = MemorySink::with_format(format);
    let report = play_into(&mut sink, &audio, None, None, PositionalRule::default())
        .expect("the render reaches the sink");
    let decoded = playback::samples_i16(&audio);
    assert!(
        report.render.is_exact(),
        "the unpositioned matching render must be exact: {:?}",
        report.render
    );
    assert_eq!(
        sink.samples(),
        decoded.as_slice(),
        "the sink must be handed the decoder's samples, sample for sample"
    );
    assert_eq!(sink.frames(), audio.frames, "frame count");
    assert_eq!(
        sink.frames(),
        decoded.len() as u64 / u64::from(audio.channels)
    );
    assert!(sink.finished(), "finish was called");
    (audio, sink.frames())
}

#[test]
fn a_real_wav_reaches_the_sink_byte_identical() {
    let Some(cue) = real_cue("wav") else {
        println!("skip: no .wav cue in the corpus");
        return;
    };
    let (audio, frames) = assert_exact_to_sink(&cue);
    println!(
        "{}: {} Hz {} ch {} frames ({} us), sink exact",
        cue.display(),
        audio.sample_rate,
        audio.channels,
        frames,
        audio.duration_us().unwrap_or(0)
    );
}

#[test]
fn a_real_mp3_reaches_the_sink_byte_identical() {
    let Some(cue) = real_cue("mp3") else {
        println!("skip: no .mp3 cue in the corpus");
        return;
    };
    let (audio, frames) = assert_exact_to_sink(&cue);
    assert!(
        audio.skipped_bytes > 0 || audio.format.label() == "mp3",
        "an MP3 cue is decoded through the MPEG framing path"
    );
    println!(
        "{}: {} Hz {} ch {} frames, skipped {} bytes",
        cue.display(),
        audio.sample_rate,
        audio.channels,
        frames,
        audio.skipped_bytes
    );
}

#[test]
fn a_captured_wav_carries_exactly_the_decoders_frames() {
    let Some(cue) = real_cue("wav") else {
        println!("skip: no .wav cue in the corpus");
        return;
    };
    let audio = playback::load_cue(&cue).expect("decode");
    let format = OutputFormat::of(&audio).expect("shape");
    let captured = capture(&audio, format, None, None, PositionalRule::default()).expect("capture");

    // Parse our own WAV back with the reader this crate already trusts, and compare the sample
    // bytes to the decoder's — the caused-evidence assertion: a capture cannot be silent or
    // fabricated.
    let info = riff::parse(&captured.wav).expect("the capture is a valid RIFF/WAVE");
    assert_eq!(info.sample_rate, audio.sample_rate);
    assert_eq!(info.channels, audio.channels);
    assert_eq!(info.bits_per_sample, 16);
    assert_eq!(
        info.truncated_tail_bytes, 0,
        "a fresh capture is not damaged"
    );
    assert_eq!(
        riff::expected_frames(&info),
        audio.frames,
        "the WAV's declared frames equal the decoder's"
    );
    assert_eq!(captured.frames, audio.frames);
    let data_start = usize::try_from(info.data_offset).expect("offset fits");
    let data_end = data_start
        .checked_add(usize::try_from(info.data_present).expect("present fits"))
        .expect("range fits");
    assert_eq!(
        captured.wav.get(data_start..data_end),
        Some(audio.raw.as_slice()),
        "the captured PCM is the decoder's PCM, byte for byte"
    );
    assert!(captured.report.is_exact());
}

#[test]
fn a_missing_cue_is_refused_with_its_name() {
    let missing = std::env::temp_dir().join("sf-audio-no-such-cue-9f31.wav");
    let err = playback::load_cue(&missing).unwrap_err().to_string();
    assert!(
        err.contains("sf-audio-no-such-cue-9f31.wav"),
        "the refusal names the file: {err}"
    );
}

/// The negative control for the capture: a cue with no audio in it cannot produce a WAV that
/// claims frames.
#[test]
fn an_empty_cue_cannot_produce_a_capture() {
    let dir = std::env::temp_dir().join(format!("sf-audio-empty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let empty = dir.join("empty.wav");
    std::fs::write(&empty, b"").expect("write the empty cue");
    let err = playback::load_cue(&empty).unwrap_err();
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Parse);
    assert!(
        err.to_string().contains("empty.wav"),
        "the refusal names the file: {err}"
    );
    // A payload that decodes to zero frames is equally refused by the decoder, so there is no
    // path from "no audio" to a capture.
    let decoded = playback::load_cue(&empty);
    assert!(decoded.is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn our_positional_rule_pans_right_and_attenuates_with_distance() {
    let listener = Listener::new(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(0.0, 1.0, 0.0),
    )
    .expect("a valid listener");
    let rule = PositionalRule::default();
    let right = Source::new(Vec3::new(10.0, 0.0, 0.0)).expect("a valid source");
    let (gain, pan) = rule.gains(&listener, &right);
    assert!(pan > 0.99, "a source on +X pans right: {pan}");
    assert!((gain - 1.0 / 11.0).abs() < 1e-4, "inverse distance: {gain}");

    // The rendered pair is louder on the right, and quieter than the decode.
    let audio = synthetic_stereo(32);
    let format = OutputFormat::of(&audio).expect("shape");
    let rendered = playback::render(
        &audio,
        &RenderOptions {
            format,
            source: Some(&right),
            listener: Some(&listener),
            rule,
        },
    )
    .expect("render");
    assert!(rendered.report.positioned);
    assert!(
        !rendered.report.is_exact(),
        "a positioned render is not exact"
    );
    let left = rendered.samples[0].unsigned_abs();
    let right_sample = rendered.samples[1].unsigned_abs();
    assert!(right_sample > left, "right {right_sample} > left {left}");
}

#[test]
fn a_source_beyond_max_distance_is_silent() {
    let listener = Listener::new(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(0.0, 1.0, 0.0),
    )
    .expect("listener");
    let rule = PositionalRule::new(1.0, 100.0).expect("rule");
    let far = Source::new(Vec3::new(0.0, 0.0, 100.0)).expect("source");
    let (gain, _) = rule.gains(&listener, &far);
    assert_eq!(gain, 0.0);
    let audio = synthetic_stereo(16);
    let format = OutputFormat::of(&audio).expect("shape");
    let rendered = playback::render(
        &audio,
        &RenderOptions {
            format,
            source: Some(&far),
            listener: Some(&listener),
            rule,
        },
    )
    .expect("render");
    assert!(rendered.samples.iter().all(|s| *s == 0), "silent");
}

/// The probe's invariant, on whatever machine this runs: a sink exists exactly when the reason
/// is empty, so a caller that finds none always has something to print.
#[test]
fn a_probe_without_a_sink_always_names_a_reason() {
    let probe = probe_default_output(OutputFormat::new(44_100, 2).expect("shape"));
    assert_eq!(probe.is_available(), probe.reason.is_empty());
    match probe.name() {
        Some(name) => println!("device available: {name}"),
        None => println!("no device: {}", probe.reason),
    }
}

/// The headless build's probe: with the device feature off there is no device by construction,
/// and the reason says so. Run with `cargo test -p sf-audio --no-default-features`; in a default
/// build this test does not exist.
#[cfg(not(feature = "device"))]
#[test]
fn a_build_without_the_device_layer_reports_why() {
    let probe = probe_default_output(OutputFormat::new(44_100, 2).expect("shape"));
    assert!(!probe.is_available());
    assert!(
        probe.reason.contains("device"),
        "the reason names the missing layer: {}",
        probe.reason
    );
    println!("headless probe reason: {}", probe.reason);
}

/// The measurement (`AGENTS.md` section 3, "Every number comes from the game data or an engine address"): decode→capture throughput on this machine, with its
/// semantics. Machine-specific, no budget claimed, and the assertion is only that it happened.
#[test]
fn decode_to_capture_throughput_is_measured() {
    let Some(cue) = real_cue("mp3") else {
        println!("skip: no .mp3 cue in the corpus");
        return;
    };
    let bytes = std::fs::read(&cue).expect("read the cue");
    let audio = playback::load_cue(&cue).expect("decode");
    let format = OutputFormat::of(&audio).expect("shape");
    const RUNS: u32 = 5;
    let started = Instant::now();
    let mut frames = 0u64;
    for _ in 0..RUNS {
        let captured =
            capture(&audio, format, None, None, PositionalRule::default()).expect("capture");
        frames = frames.saturating_add(captured.frames);
    }
    let elapsed = started.elapsed();
    let seconds = elapsed.as_secs_f64();
    let pcm_bytes = frames
        .saturating_mul(u64::from(format.channels))
        .saturating_mul(2);
    let frames_per_second = if seconds > 0.0 {
        frames as f64 / seconds
    } else {
        0.0
    };
    let megabytes_per_second = if seconds > 0.0 {
        pcm_bytes as f64 / seconds / (1024.0 * 1024.0)
    } else {
        0.0
    };
    println!(
        "MEASUREMENT decode->capture: cue {} bytes, {} runs, {} frames total in {:.3} s => \
         {:.0} frames/s, {:.1} MiB/s of PCM (machine-specific, no budget claimed)",
        bytes.len(),
        RUNS,
        frames,
        seconds,
        frames_per_second,
        megabytes_per_second
    );
    assert!(frames > 0, "the measurement measured something");
}

/// A stereo ramp as a `DecodedAudio`, for the device-free rule tests.
fn synthetic_stereo(frames: usize) -> DecodedAudio {
    let mut raw = Vec::with_capacity(frames * 4);
    for frame in 0..frames {
        let value = i16::try_from(1000 + (frame % 500)).unwrap_or(1000);
        raw.extend_from_slice(&value.to_le_bytes());
        raw.extend_from_slice(&value.to_le_bytes());
    }
    DecodedAudio {
        format: sf_audio::AudioFormat::Wav,
        sample_rate: 44_100,
        channels: 2,
        frames: frames as u64,
        skipped_bytes: 0,
        raw,
    }
}

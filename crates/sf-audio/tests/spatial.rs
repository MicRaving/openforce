// SPDX-License-Identifier: GPL-3.0-or-later
//! The positioning/attenuation rule, device-free: the endpoints are the engine's own cue data
//! ([`CueSpatial`]), the shape is ours ([`Rolloff`]) and must be monotone and bounded.
//!
//! The byte-exactness guarantee (`render.exact`) is re-asserted here for a non-positional cue, so
//! a change to the rule cannot quietly cost the decode its exactness.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::time::Instant;

use sf_audio::capture::{capture, hash_samples};
use sf_audio::playback::{
    render, Listener, OutputFormat, PositionalRule, RenderOptions, Source, Vec3,
};
use sf_audio::spatial::{CueSpatial, STANDARD_CAMERA_FALLOFF};
use sf_audio::{AudioFormat, DecodedAudio, Rolloff};

/// A listener at the origin facing `+Z` with up `+Y`, so right is `+X`.
fn listener() -> Listener {
    Listener::new(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(0.0, 1.0, 0.0),
    )
    .expect("a valid listener")
}

/// A mono ramp at 44.1 kHz, as the decoder returns it.
fn ramp(frames: usize) -> DecodedAudio {
    let mut raw = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let value = i16::try_from((frame % 2000) as i32 - 1000).unwrap_or(0);
        raw.extend_from_slice(&value.to_le_bytes());
    }
    DecodedAudio {
        format: AudioFormat::Wav,
        sample_rate: 44_100,
        channels: 1,
        frames: frames as u64,
        skipped_bytes: 0,
        raw,
    }
}

/// Walk the gain from `0` to just past `max_distance` and assert it is monotone non-increasing,
/// bounded by `[0, volume]`, and exactly zero at the far end.
fn assert_monotone_bounded(rule: &PositionalRule, volume: f32) {
    let listener = listener();
    let mut previous = f32::INFINITY;
    let mut steps = 0;
    let mut distance = 0.0f32;
    let end = rule.max_distance * 1.25;
    while distance <= end {
        let source = Source::new(Vec3::new(distance, 0.0, 0.0)).expect("source");
        let (gain, pan) = rule.gains(&listener, &source);
        assert!(gain.is_finite(), "gain finite at d={distance}: {gain}");
        assert!(gain >= 0.0, "gain non-negative at d={distance}: {gain}");
        assert!(
            gain <= volume + 1e-4,
            "gain bounded by the volume at d={distance}: {gain} <= {volume}"
        );
        assert!(
            gain <= previous + 1e-6,
            "gain monotone non-increasing at d={distance}: {gain} <= {previous}"
        );
        assert!(pan.is_finite() && (-1.0..=1.0).contains(&pan));
        previous = gain;
        steps += 1;
        distance += (rule.max_distance / 64.0).max(0.001);
    }
    assert!(steps > 10, "the sweep actually swept");
    let far = Source::new(Vec3::new(rule.max_distance, 0.0, 0.0)).expect("source");
    assert_eq!(rule.gains(&listener, &far).0, 0.0, "silent at max");
}

#[test]
fn the_default_rule_is_monotone_and_bounded() {
    assert_monotone_bounded(&PositionalRule::default(), 1.0);
}

#[test]
fn both_shapes_are_monotone_and_bounded() {
    for shape in [Rolloff::InverseDistance, Rolloff::LinearFade] {
        let rule = PositionalRule::shaped(2.0, 25.0, 0.6, shape).expect("rule");
        assert_monotone_bounded(&rule, 0.6);
    }
}

#[test]
fn a_cue_rule_takes_its_endpoints_from_the_shipped_data() {
    // The shipped `water` cue: Volume 0.6, FallOffMin 2, FallOffMax 25.
    let cue = CueSpatial::new(0.6, 2.0, 25.0).expect("cue");
    let rule = cue.rule().expect("rule");
    assert_eq!(
        (rule.ref_distance, rule.max_distance, rule.volume),
        (2.0, 25.0, 0.6)
    );
    assert_monotone_bounded(&rule, 0.6);
    // The standard-camera override is a named pair, not a magic number.
    let std = CueSpatial::standard_camera(1.0).expect("standard");
    assert_eq!((std.falloff_min, std.falloff_max), STANDARD_CAMERA_FALLOFF);
}

#[test]
fn the_cue_volume_scales_the_gain() {
    let listener = listener();
    let at_zero = Source::new(Vec3::new(0.0, 0.0, 0.0)).expect("source");
    let loud = PositionalRule::shaped(2.0, 25.0, 1.0, Rolloff::InverseDistance).expect("rule");
    let quiet = PositionalRule::shaped(2.0, 25.0, 0.5, Rolloff::InverseDistance).expect("rule");
    let (a, _) = loud.gains(&listener, &at_zero);
    let (b, _) = quiet.gains(&listener, &at_zero);
    assert!((a - 1.0).abs() < 1e-6, "full at zero distance: {a}");
    assert!((b - 0.5).abs() < 1e-6, "half volume: {b}");
}

/// The guarantee the positional work must not cost: a non-positional render is still the decode,
/// byte for byte, even when a cue-derived rule is available.
#[test]
fn an_unpositioned_cue_render_is_still_exact() {
    let audio = ramp(64);
    let format = OutputFormat::of(&audio).expect("shape");
    let cue = CueSpatial::new(0.6, 2.0, 25.0).expect("cue");
    let rule = cue.rule().expect("rule");
    let rendered = render(&audio, &RenderOptions::plain(format)).expect("render");
    assert!(rendered.report.is_exact(), "plain render is exact");
    assert_eq!(rendered.report.gain, 1.0);
    // A source with no listener is not positioned either, so it stays exact.
    let source = Source::new(Vec3::new(10.0, 0.0, 0.0)).expect("source");
    let half = render(
        &audio,
        &RenderOptions {
            format,
            source: Some(&source),
            listener: None,
            rule,
        },
    )
    .expect("render");
    assert!(half.report.is_exact(), "no listener means no positioning");
}

/// Determinism: the same cue and listener render the same PCM hash, run to run.
#[test]
fn the_same_cue_and_listener_render_the_same_pcm_hash() {
    let audio = ramp(4096);
    let format = OutputFormat::of(&audio).expect("shape");
    let cue = CueSpatial::new(0.6, 2.0, 25.0).expect("cue");
    let rule = cue.rule().expect("rule");
    let listener = listener();
    let source = Source::new(Vec3::new(7.0, 0.0, 0.0)).expect("source");

    let first = capture(&audio, format, Some(&source), Some(&listener), rule).expect("capture");
    let second = capture(&audio, format, Some(&source), Some(&listener), rule).expect("capture");
    assert_eq!(first.pcm_hash, second.pcm_hash, "same bytes twice");
    assert_eq!(
        first.pcm_hash,
        hash_samples(&first_would_be(&audio, format, &source, &listener, rule))
    );
    assert!(!first.report.is_exact(), "a positioned render is not exact");
}

/// The render, hashed the same way `capture` does — a second path to the same hash, so the
/// determinism assertion is not merely `f(x) == f(x)` inside one function.
fn first_would_be(
    audio: &DecodedAudio,
    format: OutputFormat,
    source: &Source,
    listener: &Listener,
    rule: PositionalRule,
) -> Vec<i16> {
    render(
        audio,
        &RenderOptions {
            format,
            source: Some(source),
            listener: Some(listener),
            rule,
        },
    )
    .expect("render")
    .samples
}

/// The measurement (`AGENTS.md` section 3, "Every number comes from the game data or an engine address"): what a positioned render costs on this machine, with
/// its semantics. Machine-specific, debug profile, no budget claimed.
#[test]
fn the_render_cost_of_a_positional_cue_is_measured() {
    const FRAMES: usize = 1_000_000;
    const RUNS: u32 = 5;
    let audio = ramp(FRAMES);
    let format = OutputFormat::new(44_100, 2).expect("shape");
    let listener = listener();
    let source = Source::new(Vec3::new(7.0, 0.0, 0.0)).expect("source");
    let rule = CueSpatial::new(0.6, 2.0, 25.0)
        .expect("cue")
        .rule()
        .expect("rule");

    let started = Instant::now();
    for _ in 0..RUNS {
        let rendered = render(
            &audio,
            &RenderOptions {
                format,
                source: Some(&source),
                listener: Some(&listener),
                rule,
            },
        )
        .expect("render");
        assert!(rendered.report.positioned);
    }
    let elapsed = started.elapsed().as_secs_f64();
    let frames = (FRAMES as f64) * f64::from(RUNS);
    let per_second = if elapsed > 0.0 { frames / elapsed } else { 0.0 };
    println!(
        "MEASUREMENT positioned render: {RUNS} runs x {FRAMES} frames (mono->stereo + position) \
         in {elapsed:.3} s => {per_second:.0} frames/s (machine-specific, debug profile, \
         no budget claimed)"
    );
    assert!(per_second > 0.0, "the measurement measured something");
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The analyser on synthetic speech (formant-synthesised vowels, noise, silences) and on real
//! voice lines of the install (skipped without `SPELLFORCE_CORPUS`). Version 3: eighteen classes,
//! per-segment stress, three prosody channels, and the shapes the driver makes of them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::dsp::Mono;
use sf_face::lipsync::{analyse, ANALYZER_VERSION};
use sf_face::synth::{Curves, PoseLibrary};
use sf_face::track::{fnv1a64, Channel, LipTrack, Viseme, LOUDNESS_ID};
use std::path::PathBuf;

const RATE: u32 = 22_050;

/// A two-pole resonator at `f` Hz with bandwidth `bw`.
fn resonate(x: &[f32], f: f32, bw: f32) -> Vec<f32> {
    let r = (-std::f32::consts::PI * bw / RATE as f32).exp();
    let a1 = 2.0 * r * (2.0 * std::f32::consts::PI * f / RATE as f32).cos();
    let a2 = -r * r;
    let g = 1.0 - r;
    let (mut y1, mut y2) = (0.0f32, 0.0f32);
    x.iter()
        .map(|&s| {
            let y = g * s + a1 * y1 + a2 * y2;
            y2 = y1;
            y1 = y;
            y
        })
        .collect()
}

fn vowel(seconds: f32, f1: f32, f2: f32) -> Vec<f32> {
    let n = (seconds * RATE as f32) as usize;
    let period = (RATE / 120) as usize;
    let src: Vec<f32> = (0..n)
        .map(|i| if i % period == 0 { 1.0 } else { 0.0 })
        .collect();
    let y = resonate(
        &resonate(&resonate(&src, f1, 80.0), f2, 100.0),
        2500.0,
        150.0,
    );
    let peak = y.iter().fold(0.0f32, |m, v| m.max(v.abs())).max(1e-9);
    y.iter().map(|v| 0.5 * v / peak).collect()
}

fn hiss(seconds: f32) -> Vec<f32> {
    // A deterministic noise, high-passed by differencing twice: an S.
    let n = (seconds * RATE as f32) as usize;
    let mut state = 0x1234_5678u32;
    let white: Vec<f32> = (0..n)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as f32 / u32::MAX as f32) - 0.5
        })
        .collect();
    let d: Vec<f32> = white.windows(3).map(|w| w[2] - 2.0 * w[1] + w[0]).collect();
    let peak = d.iter().fold(0.0f32, |m, v| m.max(v.abs())).max(1e-9);
    d.iter().map(|v| 0.25 * v / peak).collect()
}

fn silence(seconds: f32) -> Vec<f32> {
    vec![0.0; (seconds * RATE as f32) as usize]
}

fn dominant(track: &LipTrack, from: f32, to: f32) -> Viseme {
    let mut counts = std::collections::BTreeMap::new();
    let mut t = from;
    while t < to {
        *counts.entry(track.viseme_at(t)).or_insert(0) += 1;
        t += 0.01;
    }
    counts.into_iter().max_by_key(|(_, n)| *n).unwrap().0
}

fn library() -> PoseLibrary {
    PoseLibrary::builtin().unwrap()
}

#[test]
fn synthetic_vowels_noise_and_silence_get_their_mouth_shapes() {
    let mut s = silence(0.3);
    s.extend(vowel(0.4, 760.0, 1250.0)); // AA, 0.3 .. 0.7
    s.extend(silence(0.3));
    s.extend(vowel(0.4, 300.0, 2300.0)); // IY, 1.0 .. 1.4
    s.extend(silence(0.3));
    s.extend(vowel(0.4, 320.0, 850.0)); // UW, 1.7 .. 2.1
    s.extend(silence(0.3));
    s.extend(hiss(0.3)); // S, 2.4 .. 2.7
    s.extend(silence(0.3));
    let mono = Mono {
        rate: RATE,
        samples: s,
    };
    let a = analyse(&mono, 7);
    let t = &a.track;
    assert_eq!(t.source_hash, 7);
    assert_eq!(t.analyzer_version, ANALYZER_VERSION);
    assert_eq!(ANALYZER_VERSION, 3);
    // A v3 track is prosody only: jaw, emphasis and loudness.
    assert_eq!(t.channel_ids, vec![0, 5, LOUDNESS_ID]);
    assert!(t.is_v3());
    assert!((t.seconds() - mono.seconds()).abs() < 0.03);
    assert_eq!(dominant(t, 0.0, 0.25), Viseme::Rest);
    assert_eq!(dominant(t, 0.38, 0.62), Viseme::Aa);
    assert_eq!(dominant(t, 1.08, 1.32), Viseme::Iy);
    assert_eq!(dominant(t, 1.78, 2.02), Viseme::Uw);
    assert_eq!(dominant(t, 2.45, 2.65), Viseme::Sz);
    // The fine classes are the coarse ones where no text says more, one per frame.
    assert_eq!(a.classes.len(), a.visemes.len());
    assert!(a
        .classes
        .iter()
        .zip(&a.visemes)
        .all(|(c, v)| c.coarse() == *v));
    // The jaw follows: open on AA, near closed on IY, and still in silence.
    let at = |c: Channel, t0: f32| t.sample(c, t0);
    assert!(at(Channel::JawOpen, 0.5) > at(Channel::JawOpen, 1.2) + 0.1);
    assert!(at(Channel::JawOpen, 0.1) < 0.02);
    assert!(t.loudness(0.5) > 0.5);
    // Stress is a value the driver can read, and lies in 0..2.
    assert!(t.segments.iter().all(|s| s.stress <= 2));
    assert!(t.segments.iter().any(|s| s.stress > 0));
    // The shape driver turns those classes into the template's shapes.
    let lib = library();
    let curves = Curves::build(&lib, t);
    let w = |t0: f32| curves.at(t0);
    assert!(
        w(0.5).get("jawOpen") > w(1.2).get("jawOpen") + 0.1,
        "jaw {} vs {}",
        w(0.5).get("jawOpen"),
        w(1.2).get("jawOpen")
    );
    assert!(
        w(1.9).get("mouthPucker") > 0.4,
        "{}",
        w(1.9).get("mouthPucker")
    );
    assert!(
        w(1.2).get("mouthStretch_L") > 0.3,
        "{}",
        w(1.2).get("mouthStretch_L")
    );
    assert!(w(0.1).get("mouthClose") < 0.2);
    // Every value is in range and the track encodes.
    assert!(LipTrack::decode(&t.encode()).is_ok());
}

#[test]
fn analysis_is_deterministic() {
    let mut s = silence(0.1);
    s.extend(vowel(0.3, 700.0, 1200.0));
    let mono = Mono {
        rate: RATE,
        samples: s,
    };
    assert_eq!(
        analyse(&mono, 1).track.encode(),
        analyse(&mono, 1).track.encode()
    );
}

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from)
}

/// Real lines: the track covers the clip, the speech is not silent, the line's labials show up
/// as closures that really close, and the silences between phrases are rest and still.
#[test]
fn real_voice_lines_give_tracks_with_closures_and_pauses() {
    let Some(root) = corpus() else {
        eprintln!("SPELLFORCE_CORPUS not set; skipped");
        return;
    };
    let speech = root.join("sound").join("speech");
    // (clip, at least this many closures, a time inside a pause)
    let lines: [(&str, usize, f32); 3] = [
        // "What brings you to me, servant of the Rune?"
        ("darius001.mp3", 1, -1.0),
        // "You're polluting this place, Rune servant! If only Elune had never brought you here!
        //  We won't tolerate any foreigners on the glacier!" (pauses at 2.1..2.55 s and 4.65..5.1 s)
        ("aedale105_001.mp3", 2, 2.3),
        // The player's reply in the male voice bank.
        ("male/darius001pc.mp3", 1, -1.0),
    ];
    let lib = library();
    for (clip, closures, pause) in lines {
        let path = speech.join(clip);
        let Ok(bytes) = std::fs::read(&path) else {
            eprintln!("{} missing; skipped", path.display());
            continue;
        };
        let decoded = sf_audio::decode::decode(&bytes).unwrap();
        let mono = Mono::from_decoded(&decoded);
        let a = analyse(&mono, fnv1a64(&bytes));
        let t = &a.track;
        assert!((t.seconds() - mono.seconds()).abs() < 0.03, "{clip}");
        let mbp: Vec<_> = t
            .segments
            .iter()
            .filter(|s| s.viseme == Viseme::Mbp)
            .collect();
        assert!(mbp.len() >= closures, "{clip}: {} closures", mbp.len());
        let open: f32 = (0..t.frame_count())
            .map(|f| t.value(Channel::JawOpen, f))
            .sum::<f32>()
            / t.frame_count() as f32;
        assert!(open > 0.1, "{clip}: mean jaw {open}");
        // Every closure the analyser reports reaches a real lip closure in the shapes.
        let curves = Curves::build(&lib, t);
        for s in &mbp {
            let mid = (s.start as f32 + 0.5 * s.frames as f32) / f32::from(t.frame_rate);
            let w = curves.at(mid);
            assert!(
                w.get("mouthClose") >= 0.9 && w.get("mouthPress_L") >= 0.9,
                "{clip}: closure at {mid:.2}s is {}",
                w.get("mouthClose")
            );
        }
        if pause > 0.0 {
            assert_eq!(t.viseme_at(pause), Viseme::Rest, "{clip}");
            assert!(t.sample(Channel::JawOpen, pause) < 0.05, "{clip}");
            // Nothing mouth-shaped moves in the pause.
            let w = curves.at(pause);
            for name in ["jawOpen", "mouthClose", "mouthPucker", "mouthFunnel"] {
                assert!(w.get(name) < 0.1, "{clip}: {name} = {}", w.get(name));
            }
        }
    }
}

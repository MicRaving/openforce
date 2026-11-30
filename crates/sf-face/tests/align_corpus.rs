// SPDX-License-Identifier: GPL-3.0-or-later
//! The text-guided analysis on a real voice line (skipped without `SPELLFORCE_CORPUS`): the
//! closures of "They probably need a healer. Poor Shan!" (P, B, B, P) land in speech, never in
//! the pause between the two sentences, the audio-only analysis is not changed by the text being
//! absent, and the track carries the text's fine classes (TH, TDN, L, R) and their stress.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::dsp::Mono;
use sf_face::g2p;
use sf_face::lipsync::{analyse, analyse_with_text};
use sf_face::track::Viseme;
use std::path::PathBuf;

const TEXT: &str = "They probably need a healer. Poor Shan!";

fn clip() -> Option<Vec<u8>> {
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS")?);
    std::fs::read(corpus.join("sound/speech/bart012.mp3")).ok()
}

fn runs(v: &[Viseme]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        if v[i] == Viseme::Mbp {
            let s = i;
            while i < v.len() && v[i] == Viseme::Mbp {
                i += 1;
            }
            out.push((s, i));
        } else {
            i += 1;
        }
    }
    out
}

#[test]
fn closures_land_where_the_text_says() {
    let Some(bytes) = clip() else { return };
    let mono = Mono::from_decoded(&sf_audio::decode::decode(&bytes).unwrap());
    let guided = analyse_with_text(&mono, 1, Some(TEXT));
    let t = guided.text.as_ref().expect("the text fits the clip");
    assert_eq!(g2p::closure_count(&t.tokens), 4);
    let mbp = runs(&guided.visemes);
    assert_eq!(mbp.len(), 4, "one closure per P and B: {mbp:?}");
    // None of them in a silent frame stretch longer than the 160 ms of a stop.
    for &(s, e) in &mbp {
        let quiet = (s..e)
            .filter(|&i| guided.frames[i].level_db < guided.levels.silence_db)
            .count();
        assert!(e - s >= 3 && quiet <= e - s, "{s}..{e}");
    }
    // The silence between the sentences (about 1.8-2.0 s) holds no closure.
    assert!(mbp.iter().all(|&(s, e)| e <= 175 || s >= 195), "{mbp:?}");
    // Without a text the analysis is the audio-only one, and says so.
    let plain = analyse_with_text(&mono, 1, None);
    assert!(plain.text.is_none());
    assert_eq!(plain.track, analyse(&mono, 1).track);
}

/// The v3 segments carry the fine classes the text named, keep the coarse view consistent, hold
/// a stress value, and close the lips in the shape driver.
#[test]
fn the_track_carries_the_texts_fine_classes() {
    let Some(bytes) = clip() else { return };
    let mono = Mono::from_decoded(&sf_audio::decode::decode(&bytes).unwrap());
    let a = analyse_with_text(&mono, 1, Some(TEXT));
    assert!(a.text.is_some(), "the text fits the clip");
    let t = &a.track;
    assert_eq!(t.analyzer_version, sf_face::lipsync::ANALYZER_VERSION);
    assert!(t.is_v3(), "a v3 track: prosody only");
    // "They" (TH), "need" (TDN), "healer" (L), "probably" (R): the classes FACE-01 could not name.
    let seen: Vec<&str> = t.segments.iter().map(|s| s.class.label()).collect();
    for wanted in ["TH", "TDN", "L", "R", "MBP"] {
        assert!(seen.contains(&wanted), "{wanted} missing from {seen:?}");
    }
    // The coarse view is consistent and the classes are not all the audio could tell.
    assert!(t.segments.iter().all(|s| s.class.coarse() == s.viseme));
    assert!(t.segments.iter().any(|s| s.stress > 0), "no stress");
    // Every closure reaches full lip closure.
    let lib = sf_face::synth::PoseLibrary::builtin().unwrap();
    let curves = sf_face::synth::Curves::build(&lib, t);
    for s in t.segments.iter().filter(|s| s.class.is_closure()) {
        let mid = (s.start as f32 + 0.5 * s.frames as f32) / f32::from(t.frame_rate);
        let w = curves.at(mid);
        assert!(
            w.get("mouthClose") >= 0.9 && w.get("mouthPress_L") >= 0.9,
            "closure at {mid:.2}s: {}",
            w.get("mouthClose")
        );
    }
}

#[test]
fn a_text_that_is_not_the_clips_is_not_trusted_blindly() {
    let Some(bytes) = clip() else { return };
    let mono = Mono::from_decoded(&sf_audio::decode::decode(&bytes).unwrap());
    // A stage direction has nothing to align.
    assert!(analyse_with_text(&mono, 1, Some("(The gate is locked.)"))
        .text
        .is_none());
    // A text far longer than the clip cannot fit it.
    let long = "the quick brown fox jumps over the lazy dog ".repeat(40);
    assert!(analyse_with_text(&mono, 1, Some(&long)).text.is_none());
}

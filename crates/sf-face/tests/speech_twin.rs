// SPDX-License-Identifier: GPL-3.0-or-later
//! The lip track of a speech clip, read from the converted folder, must be the same whether the
//! install still serves the clip's MP3 (`base.ofpak`) or only its converted `.opus` twin
//! (`audio.ofpak`, `docs/spec/ASSETS-04-PACK.md` ASSETS-04-PACK-9: the base pack leaves a speech
//! MP3 out when a twin exists, and `Game::face_speak` asks for the twin second).
//!
//! The track is keyed by the clip's bank and tag (`faces/lipsync/<bank>/<tag>.lip`), and its own
//! `source_hash` names the MP3 it was analysed from - never the twin's bytes, which are a lossy
//! re-encode. These tests pin both halves of that rule: the twin finds the same track, and an MP3
//! whose bytes changed is still analysed anew.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::library::{FaceLibrary, TrackSource};
use sf_face::track::{fnv1a64, LipTrack};
use sf_pack::{EntryInput, PackWriter};

/// Three MPEG-1 Layer III frames of silence (the synthetic stream the audio tests use): decodable,
/// so a miss can fall back to analysing the clip.
fn mp3() -> Vec<u8> {
    frames(0xC0)
}

/// `count` MPEG-1 Layer III frames of silence; `fourth` picks the channel mode (`0xC0` mono,
/// `0x00` stereo).
fn frames(fourth: u8) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..3 {
        let mut frame = vec![0xFF, 0xFB, 0x90, fourth];
        frame.resize(417, 0x00);
        out.extend_from_slice(&frame);
    }
    out
}

fn track_of(clip: &[u8]) -> LipTrack {
    LipTrack {
        frame_rate: 50,
        analyzer_version: sf_face::lipsync::ANALYZER_VERSION,
        source_hash: fnv1a64(clip),
        channel_ids: vec![0],
        values: vec![0; 10],
        segments: Vec::new(),
    }
}

/// A game folder whose `faces.ofpak` holds the converted track of `clip` under `npc/hello001`.
fn folder(tag: &str, clip: &[u8]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("of-speech-twin-{tag}-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&root));
    std::fs::create_dir_all(&root).unwrap();
    let mut writer = PackWriter::new();
    writer.add(EntryInput::new(
        "faces/lipsync/npc/hello001.lip",
        track_of(clip).encode(),
    ));
    std::fs::write(root.join("faces.ofpak"), writer.finish().unwrap()).unwrap();
    root
}

#[test]
fn the_twin_of_a_clip_gives_the_same_lip_track_as_the_mp3() {
    let clip = mp3();
    let root = folder("same", &clip);
    // What the audio converter wrote for the same clip: an Opus re-encode, other bytes.
    let silence = vec![0i16; 3 * 1152];
    let twin =
        sf_audio::encode_opus(&silence, 1, 44_100, 32_000, sf_audio::Content::Speech, 10).unwrap();
    assert_ne!(fnv1a64(&twin), fnv1a64(&clip), "the twin is other bytes");

    let mut library = FaceLibrary::open(Some(root.clone()));
    let (from_mp3, source) = library
        .track("sound/speech/hello001.mp3", &clip)
        .expect("the MP3 finds its track");
    assert_eq!(source, TrackSource::Converted);
    let (from_twin, source) = library
        .track("sound/speech/hello001.opus", &twin)
        .expect("the twin finds its track");
    assert_eq!(
        source,
        TrackSource::Converted,
        "the twin must not be analysed: its track is the converted one"
    );
    assert_eq!(
        from_twin.encode(),
        from_mp3.encode(),
        "the lip track is identical whether the MP3 or the twin is present"
    );
    assert_eq!(library.misses().tracks_analysed, 0);
    drop(std::fs::remove_dir_all(&root));
}

#[test]
fn a_changed_mp3_is_analysed_again_and_a_twin_with_no_track_is_analysed() {
    let clip = mp3();
    let root = folder("changed", &clip);
    let mut library = FaceLibrary::open(Some(root.clone()));
    // Another clip of the same name: the track's hash no longer describes it.
    let changed = frames(0x00);
    assert_ne!(fnv1a64(&changed), fnv1a64(&clip));
    let (_, source) = library
        .track("sound/speech/hello001.mp3", &changed)
        .expect("a track from the clip itself");
    assert_eq!(source, TrackSource::Analysed);
    // A tag the folder has no track for: also from the clip (the MP3 here is decodable).
    let (_, source) = library
        .track("sound/speech/unknown001.opus", &clip)
        .expect("a track from the clip itself");
    assert_eq!(source, TrackSource::Analysed);
    assert_eq!(library.misses().tracks_analysed, 2);
    drop(std::fs::remove_dir_all(&root));
}

#[test]
fn the_banks_name_a_clip_whether_it_is_the_mp3_or_its_twin() {
    for (path, want) in [
        ("sound/speech/a_01.mp3", Some(("npc", "a_01"))),
        ("sound/speech/a_01.opus", Some(("npc", "a_01"))),
        ("sound/speech/male/a_01.opus", Some(("male", "a_01"))),
        ("sound/speech/female/a_01.mp3", Some(("female", "a_01"))),
        ("sound/speech/deep/a_01.mp3", None),
        ("sound/music/town.opus", None),
    ] {
        let got = sf_face::convert::speech_bank(path);
        assert_eq!(
            got.as_ref().map(|(bank, tag)| (*bank, tag.as_str())),
            want,
            "{path}"
        );
    }
}

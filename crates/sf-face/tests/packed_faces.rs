// SPDX-License-Identifier: GPL-3.0-or-later
//! The face data of an install whose setup packed `faces/` into `faces.ofpak` (the owner's
//! 2026-11-24 report "facial animations are gone completely"): the library reads its rigs and
//! lipsync tracks from the pack when no loose file is there.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::library::{FaceLibrary, TrackSource};
use sf_face::rig::{FaceFrame, FaceRig, Landmark, Landmarks, Tuning, RIG_VERSION};
use sf_face::track::{fnv1a64, LipTrack};
use sf_pack::{EntryInput, PackWriter};

fn lm(p: [f32; 3]) -> Landmark {
    Landmark {
        pos: p,
        uv: None,
        confidence: 1.0,
    }
}

fn rig() -> FaceRig {
    FaceRig {
        version: RIG_VERSION,
        mesh: "packed_head".into(),
        source_hash: 1,
        face_submesh: 0,
        face_texture: None,
        frame: FaceFrame {
            right: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            forward: [0.0, -1.0, 0.0],
        },
        head_width: 0.16,
        landmarks: Landmarks {
            nose_tip: lm([0.0, -0.10, 0.02]),
            chin: lm([0.0, -0.08, -0.07]),
            mouth_centre: lm([0.0, -0.085, -0.02]),
            mouth_left: lm([0.025, -0.08, -0.02]),
            mouth_right: lm([-0.025, -0.08, -0.02]),
            upper_lip: lm([0.0, -0.088, -0.014]),
            lower_lip: lm([0.0, -0.088, -0.026]),
            eye_left: lm([0.03, -0.07, 0.06]),
            eye_right: lm([-0.03, -0.07, 0.06]),
            jaw_pivot: lm([0.0, -0.01, 0.03]),
        },
        overlays: None,
        tuning: Tuning::default(),
        finder_version: 1,
    }
}

#[test]
fn a_packed_faces_folder_serves_its_rigs_and_tracks() {
    let root = std::env::temp_dir().join(format!("of-packed-faces-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&root));
    std::fs::create_dir_all(&root).unwrap();

    let clip = b"not really audio, the track is read before the clip is decoded".to_vec();
    let track = LipTrack {
        frame_rate: 50,
        analyzer_version: sf_face::lipsync::ANALYZER_VERSION,
        source_hash: fnv1a64(&clip),
        channel_ids: vec![0],
        values: vec![0; 10],
        segments: Vec::new(),
    };
    let mut writer = PackWriter::new();
    writer.add(EntryInput::new(
        "faces/rigs/packed_head.facerig",
        rig().to_json().unwrap().into_bytes(),
    ));
    writer.add(EntryInput::new(
        "faces/lipsync/npc/hello001.lip",
        track.encode(),
    ));
    std::fs::write(root.join("faces.ofpak"), writer.finish().unwrap()).unwrap();
    // The installer removed the loose folder once the pack verified: there is none.
    assert!(!root.join("faces").exists());

    let mut library = FaceLibrary::open(Some(root.clone()));
    let found = library.rig("packed_head").expect("the packed rig is found");
    assert_eq!(found.mesh, "packed_head");
    assert!(library.rig("not_there").is_none());
    assert_eq!(library.misses().rigs_missing, 1);

    let (got, source) = library
        .track("sound/speech/hello001.mp3", &clip)
        .expect("a track");
    assert_eq!(
        source,
        TrackSource::Converted,
        "read from the pack, not analysed"
    );
    assert_eq!(got.source_hash, track.source_hash);
    assert_eq!(library.misses().tracks_analysed, 0);

    drop(std::fs::remove_dir_all(&root));
}

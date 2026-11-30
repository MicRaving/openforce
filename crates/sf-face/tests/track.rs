// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.lip` file format: version 3 (eighteen classes, distance and stress) round-trips, a
//! version 1 or 2 file (FACE-01) reads onto it, and damaged files are refused rather than
//! panicked on.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::track::{Channel, Class, LipTrack, Segment, Viseme, LOUDNESS_ID, MAGIC, VERSION};

/// A version 3 track: three prosody channels and an unknown channel id carried along.
fn sample() -> LipTrack {
    LipTrack {
        frame_rate: 50,
        analyzer_version: 3,
        source_hash: 0x1234_5678_9abc_def0,
        channel_ids: vec![0, 5, 6, 200],
        values: (0..4 * 10).map(|i| (i * 3) as u8).collect(),
        segments: vec![
            Segment::new(1, 3, Class::Aa, 2),
            Segment::new(5, 2, Class::Mbp, 0),
        ],
    }
}

/// The bytes of a version 2 file (FACE-01's format: a coarse viseme per segment, no stress).
fn version2() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&50u16.to_le_bytes());
    out.extend_from_slice(&10u32.to_le_bytes());
    out.push(6);
    out.extend_from_slice(&[0, 1, 2, 3, 4, 5]);
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&0xfeed_u64.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    for (start, frames, viseme) in [(1u32, 3u32, 5u8), (5, 2, 1)] {
        out.extend_from_slice(&start.to_le_bytes());
        out.extend_from_slice(&frames.to_le_bytes());
        out.push(viseme);
    }
    out.extend(std::iter::repeat_n(9u8, 10 * 6));
    out
}

#[test]
fn a_v3_track_round_trips_byte_for_byte_with_an_unknown_channel_kept() {
    let t = sample();
    let bytes = t.encode();
    assert_eq!(&bytes[..8], MAGIC);
    assert_eq!(VERSION, 3);
    assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 3);
    let back = LipTrack::decode(&bytes).unwrap();
    assert_eq!(back, t);
    assert_eq!(back.encode(), bytes);
    assert_eq!(back.frame_count(), 10);
    assert!(back.is_v3());
}

#[test]
fn a_version_2_file_reads_as_classes() {
    let t = LipTrack::decode(&version2()).unwrap();
    assert_eq!(t.frame_rate, 50);
    assert_eq!(t.analyzer_version, 2);
    assert_eq!(t.source_hash, 0xfeed);
    assert_eq!(t.frame_count(), 10);
    assert!(!t.is_v3());
    // The viseme ids 5 and 1 are AA and MBP; their fine classes and no stress.
    assert_eq!(t.segments[0].class, Class::Aa);
    assert_eq!(t.segments[0].viseme, Viseme::Aa);
    assert_eq!(t.segments[0].stress, 0);
    assert_eq!(t.segments[1].class, Class::Mbp);
    // Writing it back writes the current format, and says the same thing.
    let encoded = t.encode();
    assert_eq!(u16::from_le_bytes([encoded[8], encoded[9]]), VERSION);
    let again = LipTrack::decode(&encoded).unwrap();
    assert_eq!(again.segments, t.segments);
    assert_eq!(again.values, t.values);
    // It still carries FACE-01's articulation channels, so it is not a v3 prosody-only track.
    assert!(!again.is_v3());
}

#[test]
fn sampling_interpolates_between_frames_and_is_zero_outside() {
    let t = sample();
    let a = t.value(Channel::JawOpen, 2);
    let b = t.value(Channel::JawOpen, 3);
    let mid = t.sample(Channel::JawOpen, 2.5 / 50.0);
    assert!((mid - 0.5 * (a + b)).abs() < 1e-4);
    assert_eq!(t.sample(Channel::JawOpen, -1.0), 0.0);
    assert_eq!(t.sample(Channel::JawOpen, 10.0), 0.0);
    // The prosody channel is a raw id, and absent from a version 2 track.
    assert!(t.loudness(0.0) > 0.0);
    assert_eq!(LipTrack::decode(&version2()).unwrap().loudness(0.0), 0.0);
    // The channel ids of a v3 track are jaw, emphasis and loudness, in that order.
    assert_eq!(t.channel_ids, vec![0, 5, LOUDNESS_ID, 200]);
    assert_eq!(t.class_at(1.5 / 50.0), Class::Aa);
    assert_eq!(t.viseme_at(1.5 / 50.0), Viseme::Aa);
    assert_eq!(t.class_at(4.0 / 50.0), Class::Rest);
}

#[test]
fn damaged_files_are_refused_not_panicked_on() {
    let bytes = sample().encode();
    for cut in 0..bytes.len() {
        assert!(LipTrack::decode(&bytes[..cut]).is_err(), "cut at {cut}");
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(LipTrack::decode(&trailing).is_err());
    let mut huge = bytes.clone();
    huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(LipTrack::decode(&huge).is_err());
    let mut many = bytes.clone();
    many[31..35].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(LipTrack::decode(&many).is_err());
    // Segment 0: 8 + 2 + 2 + 4 + 1 + 4 channels + 2 + 8 + 4 = 35, class byte at +8.
    let seg0 = 35;
    let mut bad_class = bytes.clone();
    bad_class[seg0 + 8] = 99;
    assert!(LipTrack::decode(&bad_class).is_err());
    // A segment running past the track's last frame is refused as well.
    let mut outside = bytes;
    outside[seg0..seg0 + 4].copy_from_slice(&9u32.to_le_bytes());
    outside[seg0 + 4..seg0 + 8].copy_from_slice(&9u32.to_le_bytes());
    assert!(LipTrack::decode(&outside).is_err());
    // A version from the future.
    let mut future = version2();
    future[8] = 9;
    assert!(LipTrack::decode(&future).is_err());
}

#[test]
fn the_eighteen_classes_and_their_coarse_view() {
    assert_eq!(Class::ALL.len(), 18);
    for c in Class::ALL {
        assert_eq!(Class::from_id(c as u8), Some(c));
        assert_eq!(Class::from_label(c.label()), Some(c));
    }
    assert_eq!(Class::Th.coarse(), Viseme::Fv);
    assert_eq!(Class::Tdn.coarse(), Viseme::Dn);
    assert_eq!(Class::Er.coarse(), Viseme::Eh);
    assert_eq!(Class::W.coarse(), Viseme::Uw);
    assert_eq!(Class::from(Viseme::Dn), Class::Tdn);
    // Stress is held to 0..2 whatever a file says.
    assert_eq!(Segment::new(0, 1, Class::Aa, 9).stress, 2);
}

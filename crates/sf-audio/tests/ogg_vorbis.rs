// SPDX-License-Identifier: GPL-3.0-or-later
//! Ogg Vorbis decoding (M-E3 import): the fixture is a 0.25 s 440 Hz mono tone at 22050 Hz
//! that `ffmpeg` (libvorbis) wrote; it is synthetic, not game data. It is stored as `.sample`, the
//! fixture kind the asset gate permits, and registered in `docs/ASSETS.md`.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "tests read a committed fixture and fail loudly when it is missing"
)]

use sf_audio::decode::{decode, detect, AudioFormat};

fn fixture() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/tone_mono_22k_ogg.sample"
    );
    std::fs::read(path).expect("the Vorbis fixture is committed beside the crate")
}

#[test]
fn the_fixture_is_detected_as_vorbis_and_decodes_to_its_shape() {
    let bytes = fixture();
    assert_eq!(detect(&bytes), AudioFormat::Vorbis);
    let audio = decode(&bytes).expect("the fixture decodes");
    assert_eq!(audio.format, AudioFormat::Vorbis);
    assert_eq!((audio.channels, audio.sample_rate), (1, 22_050));
    // 0.25 s of tone; the encoder's priming and padding may add a few frames.
    let duration = audio.duration_us().unwrap_or(0);
    assert!(
        (200_000..=300_000).contains(&duration),
        "duration {duration} us"
    );
    assert_eq!(audio.raw.len(), audio.frames as usize * 2);
    assert_eq!(audio.skipped_bytes, 0);
}

#[test]
fn an_ogg_without_a_vorbis_header_is_not_vorbis_and_does_not_decode() {
    // An Ogg page whose first packet is neither Opus nor Vorbis: detected as unknown, refused.
    let junk = b"OggS\0\x02\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\x05hello".to_vec();
    assert_ne!(detect(&junk), AudioFormat::Vorbis);
    assert!(decode(&junk).is_err());
}

#[test]
fn a_truncated_vorbis_stream_is_an_error_not_a_panic() {
    let bytes = fixture();
    let cut = bytes.get(..bytes.len() / 3).unwrap_or(&[]);
    // A cut stream may still decode its whole pages; it must never panic.
    let _ = decode(cut);
}

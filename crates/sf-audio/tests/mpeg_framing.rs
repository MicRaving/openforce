// SPDX-License-Identifier: GPL-3.0-or-later
//! Unit tests for the MPEG framing layer — `docs/FORMATS.md` §11.
//!
//! The [RW] finding under test: **the PAK MP3 payloads are not raw frames**. These tests build
//! the payload shapes by hand (no corpus, no committed file) so the framing rules are proven
//! without the corpus present. The corpus-wide corroboration lives in `tests/census_pak.rs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_audio::mpeg::{frame_length, frame_parameters, framing, Framing};
use sf_audio::{decode, detect, AudioFormat};

/// Encode a length as the four 7-bit syncsafe bytes an ID3v2 size field holds.
fn syncsafe_bytes(len: usize) -> [u8; 4] {
    let len = len as u32;
    [
        ((len >> 21) & 0x7F) as u8,
        ((len >> 14) & 0x7F) as u8,
        ((len >> 7) & 0x7F) as u8,
        (len & 0x7F) as u8,
    ]
}

/// One MPEG-1 Layer III frame at 128 kbit/s, 44.1 kHz, stereo. Header `FF FB 90 00` gives a
/// 417-byte frame; the body is zeroed, which decodes as silence and is what lets a synthetic
/// stream be *decoded* rather than merely framed.
fn mpeg_frame() -> Vec<u8> {
    let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
    frame.resize(417, 0x00);
    frame
}

/// `count` MPEG frames back to back.
fn mpeg_frames(count: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(count * 417);
    for _ in 0..count {
        out.extend_from_slice(&mpeg_frame());
    }
    out
}

/// An ID3v2.3 tag with the given body.
fn id3_tag(body: &[u8]) -> Vec<u8> {
    let mut tag = vec![b'I', b'D', b'3', 0x03, 0x00, 0x00];
    tag.extend_from_slice(&syncsafe_bytes(body.len()));
    tag.extend_from_slice(body);
    tag
}

#[test]
fn syncsafe_reads_the_28_bit_size() {
    assert!(sf_audio::mpeg::syncsafe(&[0x00, 0x00, 0x00, 0x00]) == Some(0));
    assert!(sf_audio::mpeg::syncsafe(&[0x00, 0x00, 0x00, 0x7F]) == Some(127));
    assert!(sf_audio::mpeg::syncsafe(&[0x00, 0x00, 0x01, 0x00]) == Some(128));
    assert!(sf_audio::mpeg::syncsafe(&[0x7F, 0x7F, 0x7F, 0x7F]) == Some(0x0FFF_FFFF));
    // A set high bit is not syncsafe; the tag must not be trusted.
    assert!(sf_audio::mpeg::syncsafe(&[0x80, 0x00, 0x00, 0x00]).is_none());
    assert!(sf_audio::mpeg::syncsafe(&[0xFF]).is_none());
}

#[test]
fn frame_length_matches_the_mpeg_tables() {
    let cases: &[([u8; 4], usize)] = &[
        ([0xFF, 0xFB, 0x90, 0x00], 417), // MPEG1 L3 128k 44.1k stereo
        ([0xFF, 0xFA, 0x90, 0x00], 417), // MPEG1 L3 128k 44.1k, protection bit clear
        ([0xFF, 0xFB, 0x8B, 0x00], 505), // MPEG1 L3 112k 32k stereo, padding set
        ([0xFF, 0xFB, 0x20, 0x00], 130), // MPEG1 L3 40k 44.1k stereo, no padding
        ([0xFF, 0xFB, 0x22, 0x00], 131), // the same frame with the padding bit set
    ];
    for (header, want) in cases {
        let params = frame_parameters(header, 0).unwrap_or_else(|| panic!("{header:02x?}"));
        assert_eq!(frame_length(&params), Some(*want), "header {header:02x?}");
    }
    // Reserved combinations are not frame headers at all.
    for header in [
        [0xFF, 0xF9, 0x00, 0x00], // reserved version bits (01)
        [0xFF, 0xFC, 0x00, 0x00], // reserved layer bits (00)
        [0xFF, 0xFB, 0x00, 0x00], // bitrate index 0 (free)
        [0xFF, 0xFB, 0xF0, 0x00], // bitrate index 15 (bad)
        [0xFF, 0xFB, 0x0C, 0x00], // sampling-rate index 3 (reserved)
    ] {
        assert!(frame_parameters(&header, 0).is_none(), "{header:02x?}");
    }
}

#[test]
fn id3_prefixed_stream_frames_past_the_tag() {
    let body = b"TPE1OpenForce\0TAL2census\0";
    let mut payload = id3_tag(body);
    payload.extend_from_slice(&mpeg_frames(4));

    let framing = framing(&payload);
    assert_eq!(framing.frame_offset, Some(10 + body.len()));
    assert_eq!(detect(&payload), AudioFormat::Mp3);

    // And it actually decodes — the whole point of skipping the tag rather than refusing it.
    let audio = decode(&payload).expect("a tagged stream must decode");
    assert_eq!(audio.format, AudioFormat::Mp3);
    assert_eq!(audio.sample_rate, 44_100);
    assert_eq!(audio.channels, 2);
    assert_eq!(audio.frames, 4 * 1152);
    assert_eq!(audio.skipped_bytes, (10 + body.len()) as u64);
    assert_eq!(audio.raw.len(), (4 * 1152 * 2 * 2) as usize);
}

#[test]
fn a_leading_tag_is_not_required_for_detection() {
    let payload = mpeg_frames(3);
    assert_eq!(detect(&payload), AudioFormat::Mp3);
    assert_eq!(framing(&payload).frame_offset, Some(0));
    assert_eq!(framing(&payload).tag_offset, None);
    let audio = decode(&payload).expect("raw frames must decode");
    assert_eq!(audio.skipped_bytes, 0);
    assert_eq!(audio.frames, 3 * 1152);
}

#[test]
fn a_prefix_in_front_of_the_tag_is_skipped() {
    // The corpus shape for 13,347 of the 13,348 tagged PAK payloads: a prefix, then the tag,
    // then the frames. A zero prefix carries no false sync, exactly as shipped payloads do.
    let body = b"TIT2arena\0";
    let mut payload = vec![0x00u8; 1024];
    payload.extend_from_slice(&id3_tag(body));
    payload.extend_from_slice(&mpeg_frames(3));

    let framing = framing(&payload);
    assert_eq!(framing.tag_offset, Some(1024));
    assert_eq!(framing.frame_offset, Some(1024 + 10 + body.len()));
    let audio = decode(&payload).expect("a prefixed stream must decode");
    assert_eq!(audio.frames, 3 * 1152);
}

#[test]
fn a_false_sync_inside_a_tag_body_is_not_the_frame() {
    // 0xFF0xFB0x900x00 is a legal header on its own. Buried in a tag body it must not be
    // mistaken for the audio, which is why a candidate is only believed when the frames after
    // it chain.
    let mut body = vec![0x00u8; 32];
    body.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00, 0x00, 0x00, 0x00, 0x00]);
    let mut payload = id3_tag(&body);
    payload.extend_from_slice(&mpeg_frames(3));
    assert_eq!(framing(&payload).frame_offset, Some(10 + body.len()));
}

#[test]
fn a_truncated_id3_size_field_is_not_trusted() {
    // A size field that runs past the end of the payload. A reader that trusts it skips the whole
    // file; this one falls back to just past the header and still finds the audio.
    let mut payload = vec![b'I', b'D', b'3', 0x03, 0x00, 0x00, 0x7F, 0x7F, 0x7F, 0x7F];
    payload.extend_from_slice(&mpeg_frames(3));
    assert_eq!(framing(&payload).frame_offset, Some(10));
    assert!(
        decode(&payload).is_ok(),
        "a lying size must not hide the audio"
    );
}

#[test]
fn a_non_syncsafe_id3_size_field_leaves_the_tag_unusable() {
    // The high bit set means the field is not syncsafe. The tag is refused outright and the scan
    // still lands on the frames that follow.
    let mut payload = vec![b'I', b'D', b'3', 0x03, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00];
    payload.extend_from_slice(&mpeg_frames(3));
    assert_eq!(framing(&payload).frame_offset, Some(10));
    assert_eq!(framing(&payload).tag_offset, None);
}

#[test]
fn a_lone_truncated_frame_is_not_a_frame_run() {
    // One header and no body: there is nothing for the confirmation to chain to.
    let mut payload = vec![0xFF, 0xFB, 0x90, 0x00];
    payload.resize(200, 0x00);
    assert_eq!(framing(&payload), Framing::default());
    assert!(
        decode(&payload).is_err(),
        "a single truncated frame must fail"
    );
}

#[test]
fn a_payload_with_no_frame_header_is_refused() {
    let mut payload = vec![0x00u8; 4096];
    payload.extend_from_slice(b"not audio at all");
    assert_eq!(detect(&payload), AudioFormat::Unknown);
    let err = decode(&payload).expect_err("no frame means no decode");
    let text = err.to_string();
    assert!(text.contains("neither RIFF/WAVE"), "{text}");
}

#[test]
fn framing_of_an_empty_payload_is_none() {
    assert_eq!(framing(&[]).frame_offset, None);
    assert_eq!(framing(&[]).tag_offset, None);
    assert_eq!(detect(&[]), AudioFormat::Unknown);
    assert!(decode(&[]).is_err());
}

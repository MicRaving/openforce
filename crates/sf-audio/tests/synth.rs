// SPDX-License-Identifier: GPL-3.0-or-later
//! Authored MPEG frames: which of them does the decoder actually decode?
//!
//! The brief asks for "author a small valid MPEG frame in test code and decode it". This is
//! that, with the answer written down rather than assumed: a synthetic frame whose body is all
//! zeroes decodes (symphonia reads the header and pads), a body of `0xFF` does not (it is not a
//! legal bitstream), and a lone frame without a following one is refused as incomplete. Pinning
//! all three is what makes the authored-file decode test trustworthy.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_audio::{decode, mpeg};

/// `count` frames of the header `[FF, b1, b2, b3]`, every byte after a header trio filled with
/// `body`.
fn build(b1: u8, b2: u8, b3: u8, frame_len: usize, count: usize, body: u8) -> Vec<u8> {
    let mut v: Vec<u8> = Vec::new();
    for _ in 0..count {
        let start = v.len();
        v.extend_from_slice(&[0xFF, b1, b2, b3]);
        let want = frame_len.saturating_sub(4);
        v.resize(start + 4 + want, body);
    }
    v.resize(frame_len.saturating_mul(count), body);
    v
}

#[test]
fn an_authored_id3_prefixed_frame_decodes() {
    // MPEG1 Layer III, 128 kbps, 44.1 kHz stereo: a 417-byte frame.
    let body = build(0xFB, 0x90, 0x00, 417, 2, 0);
    // A real ID3v2.3 tag of 1024 bytes in front of it, the way the corpus payloads look.
    let mut tagged = vec![b'I', b'D', b'3', 0x03, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00];
    tagged.resize(1024, 0);
    tagged.extend_from_slice(&body);

    // The reader skips the tag and finds the frame at 1024.
    let framing = mpeg::framing(&tagged);
    assert_eq!(
        framing.frame_offset,
        Some(1024),
        "the frame sits past the tag"
    );
    assert_eq!(mpeg::frame_offset(&tagged), Some(1024));

    // And the decoder decodes the authored stream.
    let audio = decode(&tagged).expect("the authored stream decodes");
    assert_eq!(audio.sample_rate, 44_100, "the header's rate");
    assert_eq!(audio.channels, 2, "the header's channel mode");
    assert!(audio.frames > 0, "frames came out");
}

#[test]
fn an_authored_frame_with_an_illegal_body_is_refused() {
    // The same header with a body of 0xFF is not a legal bitstream; the reader must say so
    // rather than invent samples.
    let body = build(0xFB, 0x90, 0x00, 417, 2, 0xFF);
    assert!(decode(&body).is_err(), "an illegal body is refused");
}

#[test]
fn a_lone_frame_without_a_follower_is_refused_as_incomplete() {
    let body = build(0xFB, 0x90, 0x00, 417, 1, 0);
    // The reader requires a *confirmed* frame chain, not a bare header: one frame with nothing
    // after it is not confirmed, so nothing is framed at all …
    assert_eq!(mpeg::frame_offset(&body), None);
    // … and the decoder refuses it rather than inventing samples.
    assert!(decode(&body).is_err(), "a lone frame is incomplete");
}

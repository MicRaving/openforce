// SPDX-License-Identifier: GPL-3.0-or-later
//! Byte-cursor and encoding golden tests.
//!
//! The positive controls (a read that must succeed with a known value) and the negative
//! controls (a read that must fail with `Parse` and a position in the message) are both
//! required by `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: a check that cannot fail proves nothing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_core::error::ErrorKind;
use sf_io::text::{cp1252_fixed_string, utf16le_decode, utf16le_encode, utf16le_units};
use sf_io::Cursor;
use std::path::Path;

fn fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name);
    std::fs::read(path).unwrap()
}

#[test]
fn little_endian_reads_match_the_fixture_bytes() {
    let data = fixture("cursor_minimal.chunk");
    assert_eq!(data, [1, 2, 3, 4, 5, 6, 7]);
    let mut c = Cursor::new(&data);
    assert_eq!(c.u16().unwrap(), 0x0201);
    assert_eq!(c.u32().unwrap(), 0x0605_0403);
    assert_eq!(c.u8().unwrap(), 7);
    assert!(c.at_end());
}

#[test]
fn float_read_round_trips_bits() {
    let bytes = [0, 0, 0x40, 0x40]; // 3.0f
    let mut c = Cursor::new(&bytes);
    assert_eq!(c.f32().unwrap(), 3.0);
}

#[test]
fn truncated_read_fails_with_parse_position() {
    let data = fixture("cursor_truncated.chunk");
    let mut c = Cursor::new(&data);
    let err = c.u32().unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    // The context must name the offset and the shortfall — the diagnostic that closes bugs.
    let msg = err.to_string();
    assert!(msg.contains("offset 0x0"), "message was: {msg}");
    assert!(msg.contains("2 remaining"), "message was: {msg}");
}

#[test]
fn seek_past_end_fails() {
    let data = fixture("cursor_minimal.chunk");
    let mut c = Cursor::new(&data);
    assert!(c.skip(6).is_ok());
    assert!(c.skip(2).is_err());
}

#[test]
fn saved_string_units_decode_and_round_trip() {
    // "hi" as UTF-16LE, no NUL — the savegame family.
    let bytes = [0x68, 0x00, 0x69, 0x00];
    let (text, units, unpaired) = utf16le_decode(&bytes).unwrap();
    assert_eq!(text, "hi");
    assert_eq!(units, [0x0068, 0x0069]);
    assert!(!unpaired);
    assert_eq!(utf16le_encode(&units), bytes);
    // Odd length is a Parse error, never a silent truncation.
    assert!(utf16le_units(&[0x00, 0x00, 0x41]).is_err());
    // Unpaired surrogate: the String gets U+FFFD but the units survive for round-trip.
    let lone = [0x00, 0xd8];
    let (text, units, unpaired) = utf16le_decode(&lone).unwrap();
    assert!(unpaired);
    assert_eq!(text, "\u{FFFD}");
    assert_eq!(units, [0xd800]);
    assert_eq!(utf16le_encode(&units), lone);
}

#[test]
fn fixed_string_decodes_windows_1252() {
    // "Café" then NUL — the CFF/material family.
    let raw = [b'C', b'a', b'f', 0xe9, 0x00, 0x41];
    let (text, mapped) = cp1252_fixed_string(&raw).unwrap();
    assert_eq!(text, "Café");
    assert!(mapped);
    // No terminator is a Parse error.
    assert!(cp1252_fixed_string(b"abc").is_err());
}

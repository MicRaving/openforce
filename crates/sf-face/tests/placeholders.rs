// SPDX-License-Identifier: GPL-3.0-or-later
//! The original's two speech dummies (`sound/speech/s0.mp3`, `s1.mp3`: 8,098 bytes, an 8-byte
//! MPEG-2.5 header and `0xFF` filler, opened by nothing) are a warning in the conversion report,
//! not a failure; any other clip that cannot be decoded still fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::convert::{convert_lipsync, Manifest};

fn dummy() -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xE3, 0x10, 0xC0, 0x00, 0x00, 0x00, 0x02];
    bytes.resize(8098, 0xFF);
    bytes
}

#[test]
fn the_originals_speech_dummies_warn_and_do_not_fail() {
    let dir = std::env::temp_dir().join(format!("sf-face-placeholders-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut manifest = Manifest::default();
    let jobs = vec![
        ("sound/speech/s0.mp3".to_string(), dummy()),
        ("sound/speech/s1.mp3".to_string(), dummy()),
        // Not a dummy of the original: a broken clip is still a failure.
        ("sound/speech/npc_hello.mp3".to_string(), dummy()),
    ];
    let report = convert_lipsync(jobs, &dir, &mut manifest, 1);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(report.written, 0);
    assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
    assert!(
        report.warnings[0].contains("s0.mp3"),
        "{:?}",
        report.warnings
    );
    assert!(
        report.warnings[1].contains("s1.mp3"),
        "{:?}",
        report.warnings
    );
    assert_eq!(report.failed.len(), 1, "{:?}", report.failed);
    assert!(report.failed[0].contains("npc_hello.mp3"));
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Wave AE — Bink 1 container tests.
//!
//! Positive control: an authored `.bik` (no game data — every byte is written here) parses,
//! verifies and summarises. Negative controls (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8): a wrong tag, an
//! unestablished audio-track count, non-zero video flags, and a *misread field width or
//! offset* must each be refused, and a truncated or mutated file must never abort (§4.4).
//! The corpus tests honor `SPELLFORCE_INSTALL` and skip when it is unset or not a directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_io::bik::{verify, Bik, Layout, AUDIO_TRACK_LEN, BIK1_MAGIC, BINK1_HEADER_LEN};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------------------------
// An authored Bink 1 container. Header, index-with-terminator, one preamble byte, then the
// frames — the shape measured on the shipped corpus, but with bytes we write ourselves.
// ---------------------------------------------------------------------------------------------

fn put_u32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

struct Authored {
    bytes: Vec<u8>,
    frames: usize,
    index_at: usize,
    largest: u32,
}

fn authored(frames: usize, width: u32, height: u32, audio: bool) -> Authored {
    let tracks = usize::from(audio);
    let index_at = BINK1_HEADER_LEN + AUDIO_TRACK_LEN * tracks;
    let index_len = 4 * (frames + 1);

    // Frame payloads of varied length, each preceded by its own length word.
    let mut body: Vec<u8> = Vec::new();
    let mut lens: Vec<usize> = Vec::new();
    for i in 0..frames {
        let payload = 40 + i * 7;
        lens.push(4 + payload);
        body.extend_from_slice(&(payload as u32).to_le_bytes());
        body.extend(std::iter::repeat_n(0xA5, payload));
    }
    let largest = lens.iter().copied().max().unwrap_or(0) as u32;

    // One byte between the index terminator and frame 0 (observed in all seven files).
    let preamble = 1usize;
    let mut offsets: Vec<u32> = Vec::new();
    let mut cursor = index_at + index_len + preamble;
    for len in &lens {
        offsets.push(cursor as u32);
        cursor += len;
    }
    let total = cursor;

    let mut out = vec![0u8; index_at];
    out[0..4].copy_from_slice(&BIK1_MAGIC);
    put_u32(&mut out, 0x04, (total as u32).wrapping_sub(8));
    put_u32(&mut out, 0x08, frames as u32);
    put_u32(&mut out, 0x0C, largest);
    put_u32(&mut out, 0x10, frames as u32);
    put_u32(&mut out, 0x14, width);
    put_u32(&mut out, 0x18, height);
    put_u32(&mut out, 0x1C, 25);
    put_u32(&mut out, 0x20, 1);
    put_u32(&mut out, 0x24, 0);
    put_u32(&mut out, 0x28, tracks as u32);
    if audio {
        put_u32(&mut out, 0x2C, 0x0002_1C00);
        put_u32(&mut out, 0x30, 0x7000_AC44);
        put_u32(&mut out, 0x34, 0);
    }
    for offset in &offsets {
        out.extend_from_slice(&offset.to_le_bytes());
    }
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.push(0x5A); // the one unestablished byte
    out.extend_from_slice(&body);
    assert_eq!(
        out.len(),
        total,
        "authored container closes on its own length"
    );

    Authored {
        bytes: out,
        frames,
        index_at,
        largest,
    }
}

fn write_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

// ---------------------------------------------------------------------------------------------
// The positive control.
// ---------------------------------------------------------------------------------------------

#[test]
fn authored_video_parses_and_summarises() {
    let file = authored(6, 720, 576, false);
    let bik = Bik::parse(&file.bytes).expect("authored container parses");

    assert_eq!(bik.frame_count(), 6);
    assert_eq!(bik.width(), 720);
    assert_eq!(bik.height(), 576);
    assert_eq!(bik.frames_per_second(), 25.0);
    assert!(!bik.has_audio());
    assert_eq!(bik.duration_seconds(), 6.0 / 25.0);
    assert_eq!(bik.index_offset(), BINK1_HEADER_LEN);
    assert_eq!(bik.preamble_len(), 1);
    assert_eq!(bik.terminator() as usize, file.bytes.len());
    assert_eq!(bik.largest_frame(), file.largest);

    // Ranges are contiguous, ordered, and end at end of file.
    let frames = bik.frames();
    assert_eq!(frames.len(), 6);
    assert_eq!(frames[0].offset, file.index_at + 4 * (6 + 1) + 1);
    for pair in frames.windows(2) {
        assert_eq!(pair[0].end(), pair[1].offset, "frames are contiguous");
    }
    assert_eq!(frames[5].end(), file.bytes.len(), "last frame ends at EOF");

    // Each frame's bytes are exactly its length, and the payload carries its length word.
    for (i, frame) in frames.iter().enumerate() {
        let bytes = bik.frame_bytes(i).expect("frame bytes inside the file");
        assert_eq!(bytes.len(), frame.len);
        let declared = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        assert_eq!(
            declared + 4,
            frame.len,
            "frame {i} length word matches its extent"
        );
    }

    let summary = bik.summary();
    assert_eq!(summary.frames, 6);
    assert!(!summary.audio);
    assert_eq!(summary.audio_sample_rate_hz, None);

    assert!(
        verify(&file.bytes, Layout::bink1()).all(),
        "every check passes"
    );
}

#[test]
fn authored_audio_declares_track_and_rate() {
    let file = authored(4, 640, 480, true);
    let bik = Bik::parse(&file.bytes).expect("authored audio container parses");

    assert!(bik.has_audio());
    assert_eq!(bik.audio_tracks().len(), 1);
    let track = bik.audio_tracks()[0];
    assert_eq!(track.at, BINK1_HEADER_LEN);
    assert_eq!(track.sample_rate_hz(), Some(44100));
    assert_eq!(track.word2, 0);
    assert_eq!(bik.summary().audio_sample_rate_hz, Some(44100));
    assert_eq!(bik.frame_data_offset(), BINK1_HEADER_LEN + 12 + 4 * 5 + 1);
}

// ---------------------------------------------------------------------------------------------
// Negative controls: what the container does not establish is refused by name.
// ---------------------------------------------------------------------------------------------

#[test]
fn refuses_a_different_bink_version_tag() {
    let mut bytes = authored(3, 720, 576, false).bytes;
    bytes[0..4].copy_from_slice(b"BIKk");
    let err = Bik::parse(&bytes).expect_err("Bink 1 tag required");
    let text = err.to_string();
    assert!(text.contains("BIKk"), "names the tag: {text}");
    assert!(text.contains("42 49 4B 6B"), "shows the bytes: {text}");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Unsupported);

    let mut other = authored(3, 720, 576, false).bytes;
    other[0..4].copy_from_slice(b"KB2i");
    let text = Bik::parse(&other)
        .expect_err("Bink 2 tag refused")
        .to_string();
    assert!(text.contains("KB2i"), "names the tag: {text}");
}

#[test]
fn refuses_unestablished_audio_track_count_and_flags() {
    let mut two_tracks = authored(3, 720, 576, true).bytes;
    write_u32(&mut two_tracks, 0x28, 2);
    let err = Bik::parse(&two_tracks).expect_err("two tracks not established");
    assert!(err.to_string().contains("audio track count 2"), "{err}");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Unsupported);

    let mut flagged = authored(3, 720, 576, false).bytes;
    write_u32(&mut flagged, 0x24, 0x0000_0001);
    let err = Bik::parse(&flagged).expect_err("video flags not established");
    assert!(err.to_string().contains("video flags 0x00000001"), "{err}");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Unsupported);
}

#[test]
fn refuses_sabotaged_fields_naming_the_check() {
    let base = authored(5, 720, 576, false);
    let len = base.bytes.len();

    // 0x04 is the length minus eight, not the length.
    let mut size = base.bytes.clone();
    write_u32(&mut size, 0x04, len as u32);
    let report = verify(&size, Layout::bink1());
    assert!(!report.declared_size, "the 0x04 bias is a check");
    let err = Bik::parse(&size).expect_err("size field mismatch refused");
    assert!(err.to_string().contains("0x04 size field"), "{err}");

    // The frame count appears twice; the pair is the check.
    let mut counts = base.bytes.clone();
    write_u32(&mut counts, 0x10, base.frames as u32 + 1);
    assert!(!verify(&counts, Layout::bink1()).frame_count_pair);
    assert!(Bik::parse(&counts).is_err());

    // The count read from 0x0C (largest frame) breaks the pair.
    let mut wrong_count = base.bytes.clone();
    let err = Bik::parse_with(
        &wrong_count,
        Layout {
            count_offset: 0x0C,
            ..Layout::bink1()
        },
    )
    .expect_err("count from 0x0C refused");
    assert!(err.to_string().contains("frame-count"), "{err}");
    let _ = &mut wrong_count;

    // A terminator that is not the file length means the last frame does not end at EOF.
    let mut terminator = base.bytes.clone();
    let term_at = base.index_at + 4 * base.frames;
    write_u32(&mut terminator, term_at, len as u32 - 1);
    let err = Bik::parse(&terminator).expect_err("short terminator refused");
    assert!(err.to_string().contains("terminator"), "{err}");

    // Two offsets swapped in the index.
    let mut order = base.bytes.clone();
    let first = order[base.index_at..base.index_at + 4].to_vec();
    let second = order[base.index_at + 4..base.index_at + 8].to_vec();
    order[base.index_at..base.index_at + 4].copy_from_slice(&second);
    order[base.index_at + 4..base.index_at + 8].copy_from_slice(&first);
    let err = Bik::parse(&order).expect_err("out-of-order index refused");
    assert!(err.to_string().contains("increasing"), "{err}");

    // A frame longer than the 0x0C largest-frame field.
    let mut largest = base.bytes.clone();
    write_u32(&mut largest, 0x0C, base.largest + 8);
    assert!(!verify(&largest, Layout::bink1()).largest_frame);
    assert!(Bik::parse(&largest).is_err());

    // Zero and odd picture sides.
    let mut zero_width = base.bytes.clone();
    write_u32(&mut zero_width, 0x14, 0);
    assert!(!verify(&zero_width, Layout::bink1()).dimensions);
    assert!(Bik::parse(&zero_width).is_err());

    // A zero frame-rate denominator.
    let mut zero_den = base.bytes.clone();
    write_u32(&mut zero_den, 0x20, 0);
    assert!(!verify(&zero_den, Layout::bink1()).frame_rate);
    assert!(Bik::parse(&zero_den).is_err());
}

// ---------------------------------------------------------------------------------------------
// The null the brief asks for: a wrong field width or offset must fail a check.
// ---------------------------------------------------------------------------------------------

#[test]
fn null_misread_field_width_or_offset_is_refused() {
    let video = authored(9, 720, 576, false);
    let audio = authored(9, 720, 576, true);

    // Index entries are four bytes: two or eight do not close the index.
    for width in [2usize, 8] {
        let layout = Layout {
            index_entry_len: width,
            ..Layout::bink1()
        };
        assert!(
            !verify(&video.bytes, layout).all(),
            "index entry width {width} must fail a check"
        );
        assert!(Bik::parse_with(&video.bytes, layout).is_err());
    }

    // The 0x04 field is the length minus eight: reading it as the length fails.
    let layout = Layout {
        size_bias: 0,
        ..Layout::bink1()
    };
    assert!(!verify(&video.bytes, layout).declared_size);
    assert!(Bik::parse_with(&video.bytes, layout).is_err());

    // The width is at 0x14; 0x1C holds the frame rate (25), which is not a plausible side.
    let layout = Layout {
        width_offset: 0x1C,
        ..Layout::bink1()
    };
    assert!(!verify(&video.bytes, layout).dimensions);
    assert!(Bik::parse_with(&video.bytes, layout).is_err());

    // The audio record is twelve bytes: ignoring it misreads the whole index.
    let layout = Layout {
        audio_track_len: 0,
        ..Layout::bink1()
    };
    assert!(
        !verify(&audio.bytes, layout).all(),
        "ignoring the 12-byte record must fail a check"
    );
    assert!(Bik::parse_with(&audio.bytes, layout).is_err());

    // The record width is also a real check on the shipped shape: four bytes would read the
    // sample-rate word as an index entry.
    let layout = Layout {
        audio_track_len: 4,
        ..Layout::bink1()
    };
    assert!(!verify(&audio.bytes, layout).all());
    assert!(Bik::parse_with(&audio.bytes, layout).is_err());
}

// ---------------------------------------------------------------------------------------------
// Untrusted input (§4.4): truncation and single-byte mutation never abort.
// ---------------------------------------------------------------------------------------------

#[test]
fn truncated_and_mutated_input_never_aborts() {
    let base = authored(7, 720, 576, true);

    for cut in 0..base.bytes.len() {
        let truncated = &base.bytes[..cut];
        assert!(
            Bik::parse(truncated).is_err(),
            "a truncated container at {cut} bytes must be refused"
        );
    }

    for i in 0..base.bytes.len() {
        let mut mutated = base.bytes.clone();
        mutated[i] ^= 0xFF;
        // Either outcome is fine; the requirement is that nothing aborts and the parse is a
        // `Result`. When it parses, the index must still close on the file.
        if let Ok(bik) = Bik::parse(&mutated) {
            assert_eq!(bik.terminator() as usize, mutated.len());
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The shipped corpus. Skip when `SPELLFORCE_INSTALL` is unset or not a directory.
// ---------------------------------------------------------------------------------------------

/// basename, frames, width, height, audio — measured on the canonical shard (see
/// `evidence/wave-ae-io.md`).
const EXPECTED: [(&str, usize, u32, u32, bool); 7] = [
    ("credits.bik", 5974, 720, 576, false),
    ("extro.bik", 980, 720, 576, true),
    ("extro2.bik", 9901, 640, 480, true),
    ("extro3.bik", 7633, 720, 576, true),
    ("intro.bik", 5890, 720, 576, true),
    ("intro2.bik", 1566, 720, 576, true),
    ("intro3.bik", 1298, 720, 576, true),
];

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn bik_dirs() -> Option<Vec<PathBuf>> {
    let install = env_dir("SPELLFORCE_INSTALL")?;
    let dirs: Vec<PathBuf> = [
        install.join("videos"),
        install.join("shard0").join("videos"),
    ]
    .into_iter()
    .filter(|p| p.is_dir())
    .collect();
    (!dirs.is_empty()).then_some(dirs)
}

fn bik_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .map(|e| e.eq_ignore_ascii_case("bik"))
                .unwrap_or(false)
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn basename(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn expected_row(name: &str) -> (&'static str, usize, u32, u32, bool) {
    EXPECTED
        .iter()
        .copied()
        .find(|(n, ..)| *n == name)
        .unwrap_or_else(|| panic!("unexpected .bik basename {name}"))
}

/// VID-1: the player's start-up summary reads only the head of the movie; it agrees with the
/// whole-file parse, takes a fraction of the time of reading the file, and a file cut short is
/// still refused (the size checks use the real file length, not the head's).
#[test]
fn corpus_summarize_file_reads_the_head_only_and_matches_parse() {
    let Some(dirs) = bik_dirs() else {
        eprintln!("SKIP corpus_summarize_file: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    let Some(path) = bik_files(&dirs)
        .into_iter()
        .find(|p| basename(p) == "extro2.bik")
    else {
        return;
    };
    let t = std::time::Instant::now();
    let head = Bik::summarize_file(&path).unwrap();
    let head_time = t.elapsed();
    let t = std::time::Instant::now();
    let data = std::fs::read(&path).unwrap();
    let whole = Bik::parse(&data).unwrap().summary();
    let whole_time = t.elapsed();
    eprintln!("extro2 summary: head {head_time:?}, whole file {whole_time:?}");
    assert_eq!(head, whole);
    assert!(head_time < whole_time, "{head_time:?} vs {whole_time:?}");

    // A truncated copy (the head intact, the tail missing) fails the length checks.
    let dir = std::env::temp_dir().join(format!("sf-io-bik-summary-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cut = dir.join("cut.bik");
    std::fs::write(&cut, data.get(..data.len() / 2).unwrap()).unwrap();
    let refused = Bik::summarize_file(&cut);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(refused.is_err(), "a truncated movie must not summarise");
}

#[test]
fn corpus_every_bik_parses_verifies_and_matches_the_measured_rows() {
    let Some(dirs) = bik_dirs() else {
        eprintln!("SKIP corpus_every_bik: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    let files = bik_files(&dirs);
    assert_eq!(
        files.len(),
        7 * dirs.len(),
        "every .bik directory holds the seven cutscenes"
    );

    let mut names: Vec<String> = Vec::new();
    let mut frames = 0usize;
    let mut seconds = 0.0f64;

    for path in &files {
        let data = std::fs::read(path).unwrap();
        let name = basename(path);
        let (_, want_frames, want_w, want_h, want_audio) = expected_row(&name);

        let report = verify(&data, Layout::bink1());
        assert!(
            report.all(),
            "{} failed {:?}",
            path.display(),
            report.failed()
        );

        let bik = Bik::parse(&data).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(bik.frame_count(), want_frames, "{name} frame count");
        assert_eq!(bik.width(), want_w, "{name} width");
        assert_eq!(bik.height(), want_h, "{name} height");
        assert_eq!(bik.frames_per_second(), 25.0, "{name} frame rate");
        assert_eq!(bik.has_audio(), want_audio, "{name} audio presence");
        assert_eq!(bik.terminator() as usize, data.len(), "{name} terminator");
        assert_eq!(bik.preamble_len(), 1, "{name} index-to-frame gap");
        assert!(
            bik.frame_data_offset() > bik.index_offset(),
            "{name} frame data follows the index"
        );

        // The table closes: every extent is inside the file and no extent exceeds the
        // 0x0C largest-frame field (which equals the longest extent exactly, on all seven).
        let mut longest = 0usize;
        for frame in bik.frames() {
            assert!(frame.end() <= data.len(), "{name} frame inside the file");
            longest = longest.max(frame.len);
        }
        assert_eq!(
            longest,
            bik.largest_frame() as usize,
            "{name} largest frame"
        );
        assert_eq!(
            bik.frames().last().map(|f| f.end()),
            Some(data.len()),
            "{name} last frame ends at EOF"
        );

        // Audio, when present, is one track whose second word ends in a standard rate.
        if want_audio {
            assert_eq!(bik.audio_tracks().len(), 1, "{name} one track");
            let rate = bik.audio_tracks()[0].sample_rate_hz().unwrap();
            assert!(rate == 44100 || rate == 48000, "{name} rate {rate}");
        }

        names.push(name);
        frames += bik.frame_count();
        seconds += bik.duration_seconds();
        eprintln!("{}: {}", basename(path), bik.summary().line());
    }

    names.sort();
    names.dedup();
    let mut want: Vec<String> = EXPECTED.iter().map(|(n, ..)| (*n).to_string()).collect();
    want.sort();
    assert_eq!(names, want, "exactly the seven cutscenes");

    // 33,242 frames at 25 fps = 1,329.68 s of cutscene, per copy of the seven files.
    let copies = dirs.len() as f64;
    assert_eq!(
        frames,
        (33_242.0 * copies) as usize,
        "total frames over every copy of the seven cutscenes"
    );
    assert!(
        (seconds - 1_329.68 * copies).abs() < 1e-6,
        "total duration {seconds} s"
    );
    eprintln!(
        "corpus: {} files, {frames} frames, {seconds:.2} s",
        files.len()
    );
}

#[test]
fn corpus_duplicate_copies_agree_in_shape() {
    let Some(dirs) = bik_dirs() else {
        eprintln!("SKIP corpus_duplicate_copies: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    if dirs.len() < 2 {
        eprintln!("SKIP corpus_duplicate_copies: only one .bik directory present");
        return;
    }
    // The installation ships the same seven files under `videos/` and `shard0/videos/`. Every
    // copy must have the same length and the same parse result; the byte-level SHA-256
    // equality is recorded in `evidence/wave-ae-io.md` (measured out of band).
    for (name, frames, width, height, audio) in EXPECTED {
        let mut summaries = Vec::new();
        for dir in &dirs {
            let path = dir.join(name);
            let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let bik = Bik::parse(&data).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let summary = bik.summary();
            assert_eq!(summary.frames, frames, "{name} in {}", dir.display());
            assert_eq!(summary.width, width, "{name} in {}", dir.display());
            assert_eq!(summary.height, height, "{name} in {}", dir.display());
            assert_eq!(summary.audio, audio, "{name} in {}", dir.display());
            summaries.push((data.len(), format!("{summary:?}")));
        }
        assert!(
            summaries.windows(2).all(|w| w[0] == w[1]),
            "{name}: the copies differ in length or shape: {summaries:?}"
        );
    }
}

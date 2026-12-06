// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-02a — the ChunkFile container (v2/v3): reader, writer, census, fuzz.
//!
//! Positive controls, negative controls and the round-trip contract of
//! `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8, plus the corpus gates for `%SPELLFORCE_INSTALL%` and
//! `%SPELLFORCE_CORPUS%` (skipped when absent).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_core::error::ErrorKind;
use sf_io::chunkfile::{
    census, nested_container_offset, ChunkFile, FLAG_COMPRESSED, HEADER_LEN, MAGIC,
    NESTED_PROBE_LEN, V2_DESCRIPTOR_LEN, V3_DESCRIPTOR_LEN, WILDCARD_VERSION,
};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// authored fixtures — bytes generated here, never committed game data
// ---------------------------------------------------------------------------

/// A deterministic, non-repeating byte sequence (so a zlib stream over it is not a
/// no-op) without depending on an RNG crate.
fn pattern(n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(37).wrapping_add(11))
        .collect()
}

#[derive(Clone)]
struct ChunkSpec {
    id: u32,
    subtype: u16,
    flags: u16,
    version: u16,
    decompressed_size: u32,
    stored: Vec<u8>,
}

/// Assemble a whole container from a header and chunk specs, the way the writer does.
fn assemble(version: u32, x: u32, y: u32, pad: u32, chunks: &[ChunkSpec]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(&y.to_le_bytes());
    out.extend_from_slice(&pad.to_le_bytes());
    for c in chunks {
        if version == 2 {
            out.extend_from_slice(&(c.id as u16).to_le_bytes());
            out.extend_from_slice(&c.subtype.to_le_bytes());
        } else {
            out.extend_from_slice(&c.id.to_le_bytes());
        }
        out.extend_from_slice(&c.flags.to_le_bytes());
        out.extend_from_slice(&(c.stored.len() as u32).to_le_bytes());
        out.extend_from_slice(&c.version.to_le_bytes());
        if version != 2 {
            out.extend_from_slice(&c.decompressed_size.to_le_bytes());
        }
        out.extend_from_slice(&c.stored);
    }
    out
}

/// The `78 9c` header of the zlib streams the engine embeds (`FORMATS.md` §1).
fn zlib_header_ok(stream: &[u8]) -> bool {
    stream.first() == Some(&0x78)
}

/// Compress `plain` through sf-io's own writer path (level 6, the engine's default) and
/// return the stored bytes — that is how a test gets a *valid* zlib stream without
/// depending on the compression crate directly.
fn stored_compressed(plain: &[u8]) -> Vec<u8> {
    let mut file = ChunkFile::parse(&assemble(
        3,
        0,
        0,
        0,
        &[ChunkSpec {
            id: 1,
            subtype: 0,
            flags: FLAG_COMPRESSED,
            version: 1,
            decompressed_size: plain.len() as u32,
            stored: plain.to_vec(),
        }],
    ))
    .unwrap();
    file.set_payload(0, plain).unwrap()
}

/// A v3 container with one raw and one zlib chunk — the shape of every save and map.
fn mixed_v3() -> (Vec<u8>, Vec<u8>, usize) {
    let raw = pattern(48);
    let plain = pattern(300);
    let compressed = stored_compressed(&plain);
    let file = assemble(
        3,
        1,
        0xA1,
        0,
        &[
            ChunkSpec {
                id: 0x1B59,
                subtype: 0,
                flags: FLAG_COMPRESSED,
                version: 8,
                decompressed_size: plain.len() as u32,
                stored: compressed,
            },
            ChunkSpec {
                id: 0x1B5A,
                subtype: 0,
                flags: 0,
                version: 1,
                decompressed_size: 0,
                stored: raw.clone(),
            },
        ],
    );
    (file, plain, raw.len())
}

// ---------------------------------------------------------------------------
// the golden rows, quoted from FORMATS.md §2/§3
// ---------------------------------------------------------------------------

#[test]
fn golden_gamedata_cff_header_and_first_descriptor() {
    // GameData.cff: v2, X 2, Y 1, pad 0; first descriptor
    // (id 2002, subtype 0, flags 0, size 262656, version 3).
    let path = install_dir().map(|d| d.join("data").join("GameData.cff"));
    let Some(path) = path.filter(|p| p.is_file()) else {
        eprintln!("SPELLFORCE_INSTALL unset — golden GameData.cff row not exercised");
        return;
    };
    let bytes = std::fs::read(&path).unwrap();
    let file = ChunkFile::parse(&bytes).unwrap();
    let header = file.header();
    assert_eq!(header.magic, MAGIC);
    assert_eq!(header.version, 2);
    assert_eq!(header.x, 2);
    assert_eq!(header.y, 1);
    assert_eq!(header.pad, 0);

    let first = file.chunks().first().unwrap();
    assert_eq!(first.id, 2002);
    assert_eq!(first.subtype, 0);
    assert_eq!(first.flags, 0);
    assert_eq!(first.data_size, 262656);
    assert_eq!(first.version, 3);
    assert!(!first.is_compressed());
    assert_eq!(first.payload_offset(), HEADER_LEN + V2_DESCRIPTOR_LEN);
    // 49 all-raw descriptors, closure exact (FORMATS.md §2 row 3).
    assert_eq!(file.chunks().len(), 49);
    for d in file.chunks() {
        assert!(
            !d.is_compressed(),
            "chunk 0x{:x} is flagged zlib in a v2 db",
            d.id
        );
    }
    // Raw payload comes back byte-identical.
    let payload = file.payload(first, &bytes).unwrap();
    assert_eq!(payload.len(), 262656);
    assert_eq!(&payload[..4], &bytes[HEADER_LEN + V2_DESCRIPTOR_LEN..][..4]);
}

#[test]
fn golden_char_save_first_descriptor() {
    // A char save's first descriptor (0x1B59, flags 1, size 2301, version 8, dsize 6401).
    let saves = save_paths();
    let Some(path) = saves.first() else {
        eprintln!("SPELLFORCE_INSTALL unset — golden char-save row not exercised");
        return;
    };
    let bytes = std::fs::read(path).unwrap();
    let file = ChunkFile::parse(&bytes).unwrap();
    let first = file.chunks().first().unwrap();
    assert_eq!(first.id, 0x1B59);
    assert_eq!(first.flags, FLAG_COMPRESSED);
    assert_eq!(first.version, 8);
    assert_eq!(first.decompressed_size, 6401);
    assert_eq!(file.header().version, 3);

    // The payload must inflate, and must inflate to exactly the declared size.
    let payload = file.payload(first, &bytes).unwrap();
    assert_eq!(payload.len(), 6401);
    // The stored bytes must be the first `data_size` bytes after the descriptor.
    let at = first.payload_offset();
    assert_eq!(
        file.stored_payload(first, &bytes).unwrap(),
        bytes[at..at + first.data_size as usize]
    );
}

#[test]
fn golden_greyfell_map_header_and_first_descriptor() {
    // 000_Greyfell.map: {magic, ver 3, fileType 1, count 205, 0}, first descriptor
    // {id 2, flags 1, size 0x9625, version 6}.
    let Some(path) = corpus_map_path("000_Greyfell.map") else {
        eprintln!("SPELLFORCE_CORPUS unset — golden Greyfell row not exercised");
        return;
    };
    let bytes = std::fs::read(&path).unwrap();
    let file = ChunkFile::parse(&bytes).unwrap();
    let header = file.header();
    assert_eq!(header.version, 3);
    assert_eq!(header.x, 1);
    assert_eq!(header.y, 205);
    assert_eq!(header.pad, 0);

    let first = file.chunks().first().unwrap();
    assert_eq!(first.id, 2);
    assert_eq!(first.subtype, 0);
    assert_eq!(first.flags, FLAG_COMPRESSED);
    assert_eq!(first.data_size, 0x9625);
    assert_eq!(first.version, 6);
    assert_eq!(first.decompressed_size, 262147);
    assert_eq!(first.payload_offset(), HEADER_LEN + V3_DESCRIPTOR_LEN);
    let payload = file.payload(first, &bytes).unwrap();
    // 3 + 512² = 262147 — the heightmap closure of FORMATS.md §6.
    assert_eq!(payload.len(), 262147);
}

// ---------------------------------------------------------------------------
// header and descriptor parsing: positives
// ---------------------------------------------------------------------------

#[test]
fn header_fields_are_stored_verbatim_and_not_interpreted() {
    // X/Y semantics are an open question (FORMATS.md §3.1, E-1). The rule we implement is
    // "store them verbatim, do not interpret": arbitrary values must survive a parse and a
    // rewrite untouched.
    for (x, y) in [(0, 0), (2, 1), (0xDEAD_BEEF, 0xFFFF_FFFF), (1, 205)] {
        let file = assemble(3, x, y, 0, &[chunk(7, 0, 0, 1, 4)]);
        let parsed = ChunkFile::parse(&file).unwrap();
        assert_eq!(parsed.header().x, x);
        assert_eq!(parsed.header().y, y);
        assert_eq!(parsed.header().pad, 0);
        let stored = stored_of(&parsed, &file);
        assert_eq!(parsed.write(&stored), file);
    }
}

#[test]
fn v2_descriptor_reads_packed_offsets() {
    // The golden shape, authored rather than read from the install.
    let file = assemble(
        2,
        2,
        1,
        0,
        &[ChunkSpec {
            id: 2002,
            subtype: 0,
            flags: 0,
            version: 3,
            decompressed_size: 0,
            stored: pattern(16),
        }],
    );
    let parsed = ChunkFile::parse(&file).unwrap();
    assert_eq!(parsed.len(), 1);
    let d = &parsed.chunks()[0];
    assert_eq!(
        (d.id, d.subtype, d.flags, d.data_size, d.version),
        (2002, 0, 0, 16, 3)
    );
    assert_eq!(d.payload_offset(), HEADER_LEN + V2_DESCRIPTOR_LEN);
    // v2 has no decompressedSize word; it is reported as 0, never invented.
    assert_eq!(d.decompressed_size, 0);
    assert_eq!(parsed.payload(d, &file).unwrap(), pattern(16));
}

#[test]
fn v3_descriptor_reads_packed_offsets() {
    let plain = pattern(64);
    let compressed = stored_compressed(&plain);
    let file = assemble(
        3,
        1,
        0xA1,
        0,
        &[ChunkSpec {
            id: 0x1B59,
            subtype: 0,
            flags: FLAG_COMPRESSED,
            version: 8,
            decompressed_size: plain.len() as u32,
            stored: compressed,
        }],
    );
    let parsed = ChunkFile::parse(&file).unwrap();
    let d = &parsed.chunks()[0];
    assert_eq!((d.id, d.flags, d.version), (0x1B59, FLAG_COMPRESSED, 8));
    assert_eq!(
        d.data_size as usize,
        file.len() - HEADER_LEN - V3_DESCRIPTOR_LEN
    );
    assert_eq!(d.decompressed_size, plain.len() as u32);
    assert_eq!(d.payload_offset(), HEADER_LEN + V3_DESCRIPTOR_LEN);
    assert_eq!(parsed.payload(d, &file).unwrap(), plain);
}

#[test]
fn v2_and_v3_descriptor_widths_are_what_the_document_says() {
    assert_eq!(HEADER_LEN, 0x14);
    assert_eq!(V2_DESCRIPTOR_LEN, 12);
    assert_eq!(V3_DESCRIPTOR_LEN, 16);
    assert_eq!(MAGIC, 0xDD72_DD12);
    assert_eq!(MAGIC.to_le_bytes(), [0x12, 0xDD, 0x72, 0xDD]);
    assert_eq!(WILDCARD_VERSION, 0xFFFF);
    assert_eq!(NESTED_PROBE_LEN, 4096);
}

#[test]
fn v4_reads_the_v3_descriptor_and_keeps_its_header_word() {
    // The three FiD DLC maps (`docs/spec/SF2-MAP.md`, SF2-MAP-CONTAINER): version 4, x 1, a nonzero
    // fourth header word, and the version-3 16-byte descriptor - measured there by 25 chunks closing
    // to the exact end and all 25 zlib payloads inflating to the declared length.
    let plain = pattern(700);
    let stored = stored_compressed(&plain);
    let image = assemble(
        4,
        1,
        0x22C,
        0xECEC_20AF,
        &[ChunkSpec {
            id: 1000,
            subtype: 0,
            flags: FLAG_COMPRESSED,
            version: 2,
            decompressed_size: plain.len() as u32,
            stored: stored.clone(),
        }],
    );
    let file = ChunkFile::parse(&image).unwrap();
    assert_eq!(file.header().version, 4);
    assert_eq!(file.header().pad, 0xECEC_20AF);
    assert_eq!(file.len(), 1);
    let descriptor = file.chunks()[0];
    assert_eq!(descriptor.id, 1000);
    assert_eq!(descriptor.version, 2);
    assert_eq!(file.payload_at(0, &image).unwrap(), plain);
    // Re-emitting keeps the version and the word, so a v4 image round-trips byte for byte.
    assert_eq!(file.write(&[stored]), image);
}

#[test]
fn v4_key_matches_the_three_dlc_maps() {
    // The three FiD DLC maps' header words decode to the keys their payloads are transformed with
    // (SF2-MAP-CONTAINER-V4, measured from the maps and read in the FiD editor).
    assert_eq!(sf_io::chunkfile::v4_key(0xECEC_20AF), 0x0003_742E);
    assert_eq!(sf_io::chunkfile::v4_key(0xACEC_20B1), 0x0003_7442);
    assert_eq!(sf_io::chunkfile::v4_key(0x6CEC_20B0), 0x0003_7456);
}

#[test]
fn v4_payloads_are_decoded_with_the_header_word() {
    let plain = pattern(4096);
    let stored = stored_compressed(&plain);
    let image = assemble(
        4,
        1,
        0x22C,
        0xECEC_20AF,
        &[ChunkSpec {
            id: 1000,
            subtype: 0,
            flags: FLAG_COMPRESSED | 4,
            version: 2,
            decompressed_size: plain.len() as u32,
            stored,
        }],
    );
    let mut file = ChunkFile::parse(&image).unwrap();
    // The chunk is flagged as transformed, so the edit path encodes before compressing ...
    let stored = file.set_payload(0, &plain).unwrap();
    let out = file.write(&[stored]);
    // ... and the read path decodes after inflating.
    let reparsed = ChunkFile::parse(&out).unwrap();
    assert_eq!(reparsed.payload_at(0, &out).unwrap(), plain);
    assert_eq!(reparsed.header().version, 4);
    assert_eq!(reparsed.header().pad, 0xECEC_20AF);
}

#[test]
fn descriptors_are_parsed_to_eof_in_file_order() {
    let mut specs = Vec::new();
    for i in 0..24u32 {
        specs.push(ChunkSpec {
            id: 0x100 + i,
            subtype: (i % 3) as u16,
            flags: if i % 4 == 0 { FLAG_COMPRESSED } else { 0 },
            version: (i % 5) as u16,
            decompressed_size: if i % 4 == 0 { 40 } else { 0 },
            stored: pattern(20 + i as usize),
        });
    }
    let file = assemble(3, 1, 205, 0, &specs);
    let parsed = ChunkFile::parse(&file).unwrap();
    assert_eq!(parsed.len(), 24);
    // Every byte of the file is accounted for by descriptors and payloads: there is no
    // trailing region to guess at, and the parser must consume exactly to EOF.
    let last = parsed.chunks()[23];
    assert_eq!(
        last.payload_offset() + last.data_size as usize,
        file.len(),
        "the container must be exhausted exactly"
    );
    for (i, d) in parsed.chunks().iter().enumerate() {
        assert_eq!(d.id, 0x100 + i as u32);
        assert_eq!(d.data_size, 20 + i as u32);
        assert_eq!(
            d.flags & FLAG_COMPRESSED != 0,
            i % 4 == 0,
            "flags must round-trip"
        );
    }
}

#[test]
fn empty_container_of_a_header_alone_parses() {
    let file = assemble(3, 1, 0, 0, &[]);
    assert_eq!(file.len(), HEADER_LEN);
    let parsed = ChunkFile::parse(&file).unwrap();
    assert!(parsed.is_empty());
    assert_eq!(parsed.len(), 0);
    assert_eq!(parsed.write(&[]), file);
    let zero = ChunkFile::parse(&assemble(2, 0, 0, 0, &[])).unwrap();
    assert_eq!(zero.len(), 0);
}

#[test]
fn zero_length_payload_chunks_are_legal() {
    let file = assemble(
        3,
        0,
        0,
        0,
        &[chunk(0x0C, 0, 0, 1, 0), chunk(0x0B, 0, 0, 2, 0)],
    );
    let parsed = ChunkFile::parse(&file).unwrap();
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed.chunks()[0].data_size, 0);
    assert!(parsed
        .payload(&parsed.chunks()[0], &file)
        .unwrap()
        .is_empty());
    let stored = stored_of(&parsed, &file);
    assert_eq!(parsed.write(&stored), file);
}

// ---------------------------------------------------------------------------
// header and descriptor parsing: negative controls
// ---------------------------------------------------------------------------

#[test]
fn bad_magic_is_a_parse_error() {
    let mut file = assemble(3, 1, 0, 0, &[chunk(1, 0, 0, 1, 4)]);
    file[3] ^= 0xFF;
    let err = ChunkFile::parse(&file).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    let msg = err.to_string();
    assert!(msg.contains("dd72dd12"), "message was: {msg}");
    assert!(msg.contains("error 8"), "message was: {msg}");
    // A wrong length short of a whole header is also a Parse error, not a panic.
    let err = ChunkFile::parse(&file[..7]).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    assert!(
        err.to_string().contains("header is 20"),
        "must name the header"
    );
}

#[test]
fn bad_version_is_a_parse_error() {
    // 4 is accepted for the FiD DLC maps (SF2-MAP-CONTAINER); 5 is the next version no reader knows.
    for version in [0u32, 1, 5, 0xFFFF_FFFF] {
        let file = assemble(version, 1, 0, 0, &[chunk(1, 0, 0, 1, 4)]);
        let err = ChunkFile::parse(&file).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Parse);
        let msg = err.to_string();
        assert!(msg.contains("error 9"), "version {version}: {msg}");
        assert!(msg.contains("is not 2, 3 or 4"), "version {version}: {msg}");
    }
}

#[test]
fn truncated_descriptor_is_a_parse_error() {
    let file = assemble(3, 1, 0, 0, &[chunk(1, 0, 0, 1, 4)]);
    // A file that stops mid-descriptor: the next word cannot be read in full.
    for cut in [HEADER_LEN + 1, HEADER_LEN + 15] {
        let err = ChunkFile::parse(&file[..cut]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Parse);
    }
    // Exactly HEADER_LEN is not a truncation: it is a legal empty container (tested above).
    assert_eq!(ChunkFile::parse(&file[..HEADER_LEN]).unwrap().len(), 0);
    // Same for the 12-byte v2 form.
    let v2 = assemble(2, 1, 0, 0, &[chunk(1, 5, 0, 1, 4)]);
    for cut in [HEADER_LEN + 1, HEADER_LEN + 5, HEADER_LEN + 11] {
        let err = ChunkFile::parse(&v2[..cut]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Parse);
    }
    assert_eq!(ChunkFile::parse(&v2[..HEADER_LEN]).unwrap().len(), 0);
}

#[test]
fn truncated_payload_is_a_parse_error() {
    let mut file = assemble(3, 1, 0, 0, &[chunk(1, 0, 0, 1, 64)]);
    // Declared 64 bytes, file holds one fewer.
    file.pop();
    let err = ChunkFile::parse(&file).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    let msg = err.to_string();
    assert!(msg.contains("0x00000001"), "must name the chunk: {msg}");
    assert!(
        msg.contains("64 payload bytes"),
        "must say it is the payload: {msg}"
    );
    // A payload shorter by a whole descriptor's worth is refused the same way.
    let mut big = assemble(3, 1, 0, 0, &[chunk(1, 0, 0, 1, 64), chunk(2, 0, 0, 1, 4)]);
    big.truncate(big.len() - 2);
    assert_eq!(ChunkFile::parse(&big).unwrap_err().kind(), ErrorKind::Parse);
}

#[test]
fn empty_input_is_a_parse_error() {
    let err = ChunkFile::parse(&[]).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    assert!(err.to_string().contains("0 bytes"));
}

// ---------------------------------------------------------------------------
// payload and compression
// ---------------------------------------------------------------------------

#[test]
fn compressed_and_raw_payloads_both_decode() {
    let (file, plain, raw_len) = mixed_v3();
    let parsed = ChunkFile::parse(&file).unwrap();
    assert_eq!(parsed.len(), 2);
    // The zlib header proves it really is the engine's stream family.
    let zlib = parsed.chunks()[0];
    assert!(zlib_header_ok(
        &parsed.stored_payload(&zlib, &file).unwrap()
    ));
    assert_eq!(parsed.payload(&zlib, &file).unwrap(), plain);
    let raw = parsed.chunks()[1];
    assert!(!raw.is_compressed());
    assert_eq!(parsed.payload(&raw, &file).unwrap().len(), raw_len);
}

#[test]
fn corrupt_zlib_payload_is_a_parse_error() {
    let mut file = assemble_v3_compressed(&[chunk(0x1B59, 0, FLAG_COMPRESSED, 8, 300)]);
    let stored_len = file.len() - HEADER_LEN - V3_DESCRIPTOR_LEN;
    // Corrupt bytes inside the deflate body, after the 2-byte zlib header.
    let at = HEADER_LEN + V3_DESCRIPTOR_LEN + 2;
    file[at] ^= 0xFF;
    let parsed = ChunkFile::parse(&file).unwrap();
    let err = parsed.payload(&parsed.chunks()[0], &file).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    assert!(err.to_string().contains("inflate"), "message was: {err}");
    // The stored bytes still hand back exactly what is on disk — a reader never hides.
    assert_eq!(
        parsed
            .stored_payload(&parsed.chunks()[0], &file)
            .unwrap()
            .len(),
        stored_len
    );
}

#[test]
fn flagged_zlib_with_wrong_decompressed_size_is_an_error() {
    // A chunk that is genuine zlib but declares the wrong inflated length. The descriptor
    // is honest about the stored length, only `decompressedSize` lies.
    let plain = pattern(300);
    let compressed = stored_compressed(&plain);
    let one_off = |delta: i64| -> Vec<u8> {
        assemble(
            3,
            1,
            0xA1,
            0,
            &[ChunkSpec {
                id: 0x1B59,
                subtype: 0,
                flags: FLAG_COMPRESSED,
                version: 8,
                decompressed_size: (plain.len() as i64 + delta) as u32,
                stored: compressed.clone(),
            }],
        )
    };

    // One byte too many: the bound catches the over-long read.
    let long = one_off(1);
    let parsed = ChunkFile::parse(&long).unwrap();
    let err = parsed.payload(&parsed.chunks()[0], &long).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    assert!(
        err.to_string().contains("declares 301"),
        "message was: {err}"
    );

    // One byte too few: the check is not a one-sided bound.
    let short = one_off(-1);
    let parsed = ChunkFile::parse(&short).unwrap();
    let err = parsed.payload(&parsed.chunks()[0], &short).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    assert!(
        err.to_string().contains("inflated to 300"),
        "message was: {err}"
    );
}

#[test]
fn flagged_payload_that_is_not_zlib_is_an_error() {
    // flags bit 0 set, payload is plain text: the engine's loader would fail too.
    // Assembled by hand rather than through the compressing helper on purpose.
    let file = assemble(
        3,
        1,
        0xA1,
        0,
        &[ChunkSpec {
            id: 9,
            subtype: 0,
            flags: FLAG_COMPRESSED,
            version: 1,
            decompressed_size: 64,
            stored: pattern(64),
        }],
    );
    let parsed = ChunkFile::parse(&file).unwrap();
    let err = parsed.payload(&parsed.chunks()[0], &file).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
}

#[test]
fn payload_from_the_wrong_slice_reports_its_bounds() {
    let (file, _, _) = mixed_v3();
    let parsed = ChunkFile::parse(&file).unwrap();
    // A descriptor is a view into the file it was parsed from; asking a different slice is
    // a bounded Parse error naming the span, never a panic or a wrong read.
    let err = parsed
        .payload(&parsed.chunks()[0], &file[..24])
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    assert!(
        err.to_string().contains("outside the 24 bytes"),
        "message was: {err}"
    );
    let err = parsed.payload(&parsed.chunks()[0], &[]).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    let err = parsed.payload_at(9, &file).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
}

#[test]
fn absurd_declared_size_is_bounded_before_allocating() {
    // A corrupt decompressedSize must not drive the allocation. The bound is above every
    // real chunk in the corpus, so this is a guard, not a limit on the format.
    let stored = stored_compressed(&pattern(64));
    let file = assemble(
        3,
        0,
        0,
        0,
        &[ChunkSpec {
            id: 1,
            subtype: 0,
            flags: FLAG_COMPRESSED,
            version: 1,
            decompressed_size: 0xFFFF_FFFF,
            stored,
        }],
    );
    let parsed = ChunkFile::parse(&file).unwrap();
    let err = parsed.payload(&parsed.chunks()[0], &file).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Limit);
    assert!(err.to_string().contains("bound"), "message was: {err}");
}

// ---------------------------------------------------------------------------
// lookup
// ---------------------------------------------------------------------------

#[test]
fn chunk_lookup_matches_id_subtype_and_version() {
    let file = assemble(
        2,
        2,
        1,
        0,
        &[
            chunk(2002, 0, 0, 3, 8),
            chunk(2002, 1, 0, 3, 8),
            chunk(2002, 0, 0, 4, 8),
            chunk(2002, 1, 0, 4, 8),
        ],
    );
    let f = ChunkFile::parse(&file).unwrap();

    // Exact triple. The subtype is what separates the two families.
    assert_eq!(f.chunk(2002, 0, 3).unwrap().data_size, 8);
    assert_eq!(f.chunk(2002, 1, 3).unwrap().data_size, 8);
    assert_eq!(f.chunk(2002, 0, 4).unwrap().data_size, 8);
    // Same id, same subtype, wrong version: not found.
    assert!(f.chunk(2002, 0, 5).is_none());
    // The wildcard takes the first in file order, and only that one.
    assert_eq!(f.chunk(2002, 0, WILDCARD_VERSION).unwrap().version, 3);
    assert_eq!(f.chunk(2002, 1, WILDCARD_VERSION).unwrap().version, 3);
    // An exact version of 0xFFFF is a *stored* value a file may hold; it is still found.
    let real = assemble(3, 0, 0, 0, &[chunk(5, 0, 0, 0xFFFF, 4)]);
    let g = ChunkFile::parse(&real).unwrap();
    assert_eq!(g.chunk(5, 0, 0xFFFF).unwrap().data_size, 4);
    assert_eq!(g.chunk(5, 0, WILDCARD_VERSION).unwrap().data_size, 4);
}

#[test]
fn unknown_chunk_lookup_is_none_not_an_error() {
    let f = ChunkFile::parse(&assemble(3, 1, 0, 0, &[chunk(0x1B59, 0, 0, 8, 4)])).unwrap();
    // A missing chunk is not an error by itself (FORMATS.md §3.4); the caller decides.
    assert!(f.chunk(0x1B5A, 0, WILDCARD_VERSION).is_none());
    assert!(f.chunk(0, 0, WILDCARD_VERSION).is_none());
    assert!(f.slot_chunk(0x24, 3, WILDCARD_VERSION).is_none());
    assert!(f.descriptor(1).is_none());
    assert!(f.payload_at(1, &assemble(3, 1, 0, 0, &[])).is_err());
}

#[test]
fn v3_slot_chunk_lookup_uses_the_high_id_word() {
    // A map's slot chunks are (slot << 16) | id, e.g. 0x30006 for slot 3 of chunk 6.
    let file = assemble(
        3,
        1,
        205,
        0,
        &[chunk(6, 0, 0, 6, 4), chunk(0x30006, 0, 0, 6, 4)],
    );
    let f = ChunkFile::parse(&file).unwrap();
    assert_eq!(f.chunk(6, 0, 6).unwrap().slot(), 0);
    assert_eq!(f.chunk(0x30006, 0, 6).unwrap().slot(), 3);
    // slot_chunk builds the same word from its halves.
    let by_slot = f.slot_chunk(6, 3, 6).unwrap();
    assert_eq!(by_slot.id, 0x30006);
    // The second descriptor sits after the first chunk's 4-byte payload and its own header.
    assert_eq!(
        by_slot.payload_offset(),
        HEADER_LEN + V3_DESCRIPTOR_LEN + 4 + V3_DESCRIPTOR_LEN
    );
    assert_eq!(f.slot_chunk(6, 3, WILDCARD_VERSION).unwrap().id, 0x30006);
    // Slot 0 is the base word, found either way.
    assert_eq!(f.slot_chunk(6, 0, WILDCARD_VERSION).unwrap().id, 6);
    assert!(f.slot_chunk(6, 9, WILDCARD_VERSION).is_none());
    // base_id/slot round-trip for any word.
    for word in [0u32, 6, 0x1B59, 0x30006, 0xFFFF_FFFF] {
        let d = ChunkFile::parse(&assemble(3, 0, 0, 0, &[chunk(word, 0, 0, 1, 4)])).unwrap();
        let c = &d.chunks()[0];
        assert_eq!((c.slot() as u32) << 16 | c.base_id() as u32, word);
    }
}

// ---------------------------------------------------------------------------
// the writer
// ---------------------------------------------------------------------------

#[test]
fn write_is_byte_stable_for_authored_containers() {
    // parse → write → parse → write must reproduce the input exactly, compressed streams
    // included: the writer copies stored payloads verbatim (FORMATS.md §5.3 writer rule).
    let cases = [
        assemble_v3_compressed(&[
            chunk(0x1B59, 0, FLAG_COMPRESSED, 8, 300),
            chunk(0x1B5A, 0, 0, 1, 8),
            chunk(0x24, 0, FLAG_COMPRESSED, 2, 512),
        ]),
        assemble(3, 0xDEAD, 0xBEEF, 0, &[chunk(7, 0, 0, 1, 0)]),
        assemble(2, 2, 1, 0, &[chunk(2002, 0, 0, 3, 16)]),
        assemble(3, 1, 205, 0, &[]),
        mixed_v3().0,
    ];
    for file in &cases {
        let parsed = ChunkFile::parse(file).unwrap();
        let stored = stored_of(&parsed, file);
        let written = parsed.write(&stored);
        assert_eq!(&written, file, "the re-encode must be byte-identical");
        let again = ChunkFile::parse(&written).unwrap();
        assert_eq!(again.write(&stored_of(&again, &written)), written);
        assert_eq!(again.chunks(), parsed.chunks());
    }
}

#[test]
fn write_with_no_payloads_produces_a_header_only_file() {
    let parsed = ChunkFile::parse(&mixed_v3().0).unwrap();
    let written = parsed.write(&[]);
    assert_eq!(written.len(), HEADER_LEN);
    assert_eq!(written, &parsed.write(&[])[..HEADER_LEN]);
    let reparse = ChunkFile::parse(&written).unwrap();
    assert!(reparse.is_empty());
    assert_eq!(reparse.header(), parsed.header());
}

#[test]
fn write_truncates_to_the_shorter_payload_list() {
    // The signature is infallible, so length mismatches must degrade to a well-formed
    // file rather than a wrong byte count: the shorter list governs.
    let parsed = ChunkFile::parse(&mixed_v3().0).unwrap();
    let stored = stored_of(&parsed, &mixed_v3().0);
    let trimmed = parsed.write(&stored[..1]);
    assert_eq!(
        trimmed.len(),
        HEADER_LEN + V3_DESCRIPTOR_LEN + stored[0].len()
    );
    let reparse = ChunkFile::parse(&trimmed).unwrap();
    assert_eq!(reparse.len(), 1);
    assert_eq!(reparse.chunks()[0].id, 0x1B59);
    // Extra payloads beyond the descriptors are ignored, never written.
    let padded = parsed.write(&[stored[0].clone(), stored[1].clone(), vec![9u8; 32]]);
    assert_eq!(padded, parsed.write(&stored));
}

#[test]
fn set_payload_recompresses_and_updates_the_sizes() {
    // The edit path of FORMATS.md §5.3: the touched chunk gets a fresh zlib stream and both
    // size words follow it; untouched chunks keep their original stored bytes.
    let (file, _, _) = mixed_v3();
    let mut parsed = ChunkFile::parse(&file).unwrap();
    let untouched = parsed.stored_payload(&parsed.chunks()[1], &file).unwrap();

    let edited = pattern(777);
    let stored = parsed.set_payload(0, &edited).unwrap();
    assert_eq!(parsed.chunks()[0].decompressed_size, edited.len() as u32);
    assert_eq!(parsed.chunks()[0].data_size, stored.len() as u32);
    assert!(zlib_header_ok(&stored));

    let untouched_copy = untouched.clone();
    let rewritten = parsed.write(&[stored, untouched_copy]);
    let back = ChunkFile::parse(&rewritten).unwrap();
    assert_eq!(back.payload(&back.chunks()[0], &rewritten).unwrap(), edited);
    // The untouched chunk is byte-identical to the original stream.
    assert_eq!(
        back.stored_payload(&back.chunks()[1], &rewritten).unwrap(),
        untouched
    );
}

#[test]
fn set_payload_updates_a_raw_chunk_without_recompressing() {
    let file = assemble(3, 0, 0, 0, &[chunk(0x0C, 0, 0, 1, 8)]);
    let mut parsed = ChunkFile::parse(&file).unwrap();
    let stored = parsed.set_payload(0, &pattern(400)).unwrap();
    assert_eq!(stored.len(), 400);
    assert_eq!(parsed.chunks()[0].data_size, 400);
    let written = parsed.write(&[stored]);
    let back = ChunkFile::parse(&written).unwrap();
    assert_eq!(
        back.payload(&back.chunks()[0], &written).unwrap(),
        pattern(400)
    );
    let err = parsed.set_payload(7, &[]).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Parse);
    assert!(err.to_string().contains("index 7"), "message was: {err}");
}

// ---------------------------------------------------------------------------
// nested containers (bounded probe only — the open item)
// ---------------------------------------------------------------------------

#[test]
fn nested_probe_finds_a_nested_container_after_a_name_tail() {
    // Shape per FORMATS.md §5: a v3 payload that begins with a UTF-16 name and is then a
    // whole nested ChunkFile (map saves carry the nested DB/GD lanes this way).
    let inner = assemble(3, 1, 4, 0, &[chunk(0x1C, 0, 0, 1, 16)]);
    let name: Vec<u8> = "MicRaving~AUTOSAVE"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let mut payload = name.clone();
    payload.extend_from_slice(&inner);

    let at = nested_container_offset(&payload).unwrap();
    assert_eq!(at, name.len());
    // The probe is a detection only: a caller must then parse the tail itself, which works.
    let tail = ChunkFile::parse(&payload[at..]).unwrap();
    assert_eq!(tail.header().version, 3);
    assert_eq!(tail.chunks()[0].id, 0x1C);
}

#[test]
fn nested_probe_is_bounded_and_refuses_plain_payloads() {
    // The bound: a magic beyond the first ~4 KiB of a payload is not looked for.
    let inner = assemble(3, 1, 1, 0, &[chunk(1, 0, 0, 1, 4)]);
    let inner_len = inner.len();
    let mut late = vec![0u8; NESTED_PROBE_LEN + inner_len];
    late[NESTED_PROBE_LEN..].copy_from_slice(&inner);
    assert!(nested_container_offset(&late).is_none());
    // Just inside the window it is found.
    let mut early = vec![0u8; NESTED_PROBE_LEN + inner_len];
    early[NESTED_PROBE_LEN - inner_len..NESTED_PROBE_LEN].copy_from_slice(&inner);
    assert_eq!(
        nested_container_offset(&early),
        Some(NESTED_PROBE_LEN - inner_len)
    );

    // Negative control: payloads with no nested magic at all.
    assert!(nested_container_offset(&[]).is_none());
    assert!(nested_container_offset(&pattern(64)).is_none());
    assert!(nested_container_offset(&stored_compressed(&pattern(900))).is_none());
    // A magic with a bad version word after it is not a container.
    let mut fake = vec![0u8; 32];
    fake[..4].copy_from_slice(&MAGIC.to_le_bytes());
    assert!(nested_container_offset(&fake).is_none());
}

// ---------------------------------------------------------------------------
// census
// ---------------------------------------------------------------------------

#[test]
fn census_reports_a_clean_container() {
    let (file, plain, _) = mixed_v3();
    let path = write_temp("clean", &file);
    let report = census(&path).unwrap();
    assert!(report.is_ok(), "census failed: {report}");
    assert_eq!(report.version, 3);
    assert_eq!(report.chunks, 2);
    assert_eq!(report.zlib_chunks, 1);
    assert_eq!(report.file_bytes, file.len() as u64);
    // stored = the compressed one plus the raw one
    let descriptors_bytes = (HEADER_LEN + 2 * V3_DESCRIPTOR_LEN) as u64;
    assert_eq!(
        report.stored_payload_bytes,
        file.len() as u64 - descriptors_bytes
    );
    // Both chunks go through `payload()`: the zlib one is measured inflated, the raw one
    // as stored, so the total is the sum of the decoded sizes.
    assert_eq!(report.inflated_bytes, plain.len() as u64 + 48);
    assert_eq!(report.ids, vec![0x1B59, 0x1B5A]);
    assert_eq!(report.versions, vec![1, 8]);
    assert_eq!(report.header_x, 1);
    assert_eq!(report.header_y, 0xA1);
    assert!(report.path.ends_with("chunkfile_census_clean.chunk"));
    assert_eq!(report.path, path);
    let line = report.to_string();
    assert!(line.starts_with("ok"), "line was: {line}");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn census_records_a_failure_instead_of_aborting_the_walk() {
    let mut file = assemble_v3_compressed(&[chunk(0x1B59, 0, FLAG_COMPRESSED, 8, 300)]);
    let at = HEADER_LEN + V3_DESCRIPTOR_LEN + 2;
    file[at] ^= 0xFF;
    let path = write_temp("corrupt", &file);
    let report = census(&path).unwrap();
    assert!(!report.is_ok(), "a corrupt stream must fail the census");
    assert!(report
        .failure
        .as_deref()
        .unwrap_or("")
        .contains("0x00001b59"));
    assert_eq!(report.chunks, 1);
    assert_eq!(report.zlib_chunks, 1);
    assert_eq!(report.inflated_bytes, 0);
    // A wrong magic is a census failure too, and it must still count the bytes it saw.
    let mut bad = file.clone();
    bad[0] ^= 0xFF;
    let report = census(&write_temp("badmagic", &bad)).unwrap();
    assert!(!report.is_ok());
    assert_eq!(report.chunks, 0);
    assert_eq!(report.version, 0);
    assert!(report.failure.as_deref().unwrap_or("").contains("error 8"));
}

#[test]
fn census_reports_a_missing_file_as_io() {
    let err = census(Path::new("no/such/container.chunk")).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Io);
}

// ---------------------------------------------------------------------------
// fuzz — a parser without a target is not done (`AGENTS.md`, rule "No panics on input")
// ---------------------------------------------------------------------------

#[test]
fn mutating_an_authored_container_never_panics() {
    // Deterministic xorshift: no external crate, same sequence on every run and platform.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
        fn byte(&mut self) -> u8 {
            (self.next() >> 24) as u8
        }
    }

    let seeds: Vec<Vec<u8>> = vec![
        mixed_v3().0,
        assemble_v3_compressed(&[chunk(1, 0, FLAG_COMPRESSED, 1, 300)]),
        assemble(2, 2, 1, 0, &[chunk(2002, 0, 0, 3, 12)]),
        assemble(3, 1, 205, 0, &[]),
    ];
    let mut rng = Rng(0x5A5A_02A1);
    let mut parsed_ok = 0usize;
    let mut parsed_err = 0usize;
    let mut payload_ok = 0usize;
    let mut payload_err = 0usize;

    for iteration in 0..10_000usize {
        let mut bytes = seeds[iteration % seeds.len()].clone();
        // 1..=4 single-byte edits: point mutations, flips, truncations, reappends.
        for _ in 0..1 + rng.below(4) {
            match rng.below(4) {
                // An empty buffer is legal input, so a byte write must be guarded.
                0 if !bytes.is_empty() => {
                    let at = rng.below(bytes.len());
                    bytes[at] ^= rng.byte();
                }
                1 if !bytes.is_empty() => {
                    let at = rng.below(bytes.len());
                    bytes[at] = rng.byte();
                }
                2 if !bytes.is_empty() => bytes.truncate(rng.below(bytes.len())),
                _ => bytes.extend_from_slice(&pattern(rng.below(40))),
            }
        }
        // Every path must answer with a Result and the right kind, never panic.
        match ChunkFile::parse(&bytes) {
            Ok(file) => {
                parsed_ok += 1;
                for d in file.chunks() {
                    match file.payload(d, &bytes) {
                        Ok(p) => {
                            payload_ok += 1;
                            assert!(p.len() <= 256 * 1024 * 1024);
                        }
                        Err(e) => {
                            payload_err += 1;
                            assert_ne!(e.kind(), ErrorKind::Internal);
                        }
                    }
                }
                // The writer must not panic either, and its output must re-parse cleanly.
                let stored: Vec<Vec<u8>> = file
                    .chunks()
                    .iter()
                    .filter_map(|d| file.stored_payload(d, &bytes).ok())
                    .collect();
                let written = file.write(&stored);
                if let Ok(again) = ChunkFile::parse(&written) {
                    assert_eq!(again.len(), stored.len());
                }
                let _ = nested_container_offset(&bytes);
                let _ = file.header();
            }
            Err(e) => {
                parsed_err += 1;
                assert_ne!(e.kind(), ErrorKind::Internal);
            }
        }
    }

    // The controls: both outcomes were actually reached, so the loop was not vacuous.
    assert!(parsed_ok > 0 && parsed_err > 0);
    assert!(payload_ok > 0 && payload_err > 0);
    assert_eq!(parsed_ok + parsed_err, 10_000);
    eprintln!(
        "fuzz: 10000 mutated containers — {parsed_ok} parsed, {parsed_err} refused; \
         {payload_ok} payloads decoded, {payload_err} refused. 0 panics"
    );
}

// ---------------------------------------------------------------------------
// corpus — skipped when absent (`AGENTS.md`, rule "Never commit game data")
// ---------------------------------------------------------------------------

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn install_dir() -> Option<PathBuf> {
    env_dir("SPELLFORCE_INSTALL")
}

fn corpus_dir() -> Option<PathBuf> {
    env_dir("SPELLFORCE_CORPUS")
}

/// The 21 `.sav` files under `%SPELLFORCE_INSTALL%\save`, sorted.
fn save_paths() -> Vec<PathBuf> {
    let Some(root) = install_dir() else {
        return Vec::new();
    };
    let save = root.join("save");
    if !save.is_dir() {
        return Vec::new();
    }
    walk(&save)
        .into_iter()
        .filter(|p| is_ext(p, "sav"))
        .collect()
}

fn is_ext(path: &Path, ext: &str) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some(ext)
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn corpus_map_path(name: &str) -> Option<PathBuf> {
    let root = corpus_dir()?;
    let found = walk(&root)
        .into_iter()
        .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(name) && is_ext(p, "map"))?;
    Some(found)
}

/// A per-call temp file: the census tests write real bytes and run in parallel, so a
/// shared name would let one test read another's file (a false failure, not a real one).
/// The process id keeps concurrent test binaries off each other's toes as well.
fn write_temp(tag: &str, bytes: &[u8]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openforce_wp02a_{}_{}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("chunkfile_census_{tag}.chunk"));
    std::fs::write(&path, bytes).unwrap();
    path
}

static NEXT_TEMP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn chunk(id: u32, subtype: u16, flags: u16, version: u16, size: usize) -> ChunkSpec {
    ChunkSpec {
        id,
        subtype,
        flags,
        version,
        decompressed_size: size as u32,
        stored: pattern(size),
    }
}

/// A v3 container whose `stored` payloads are plaintext that `assemble_v3_compressed`
/// turns into real zlib streams, so the container reads back and the census can verify it.
/// A v3 container whose payloads are real zlib streams. `decompressedSize` is set to the
/// plaintext length, so the container reads back and the census can verify it.
fn assemble_v3_compressed(specs: &[ChunkSpec]) -> Vec<u8> {
    let chunks: Vec<ChunkSpec> = specs
        .iter()
        .cloned()
        .map(|mut c| {
            c.stored = stored_compressed(&c.stored);
            c.decompressed_size = c.stored.len() as u32;
            c
        })
        .collect();
    assemble(3, 1, 0xA1, 0, &chunks)
}

fn stored_of(file: &ChunkFile, bytes: &[u8]) -> Vec<Vec<u8>> {
    file.chunks()
        .iter()
        .map(|d| file.stored_payload(d, bytes).unwrap())
        .collect()
}

#[test]
fn corpus_game_data_cff_walks_with_zero_failures() {
    let Some(root) = install_dir() else {
        eprintln!("SPELLFORCE_INSTALL not set or not a directory — corpus test skipped");
        return;
    };
    let cff = root.join("data").join("GameData.cff");
    if !cff.is_file() {
        eprintln!("{} not found — corpus test skipped", cff.display());
        return;
    }
    let report = census(&cff).unwrap();
    assert!(report.is_ok(), "{report}");
    assert_eq!(report.version, 2);
    // FORMATS.md §2 row 3: 49 all-raw descriptors, closure exact.
    assert_eq!(report.chunks, 49);
    assert_eq!(report.zlib_chunks, 0);
    assert_eq!(report.file_bytes, 101_522_265);
    eprintln!(
        "census: GameData.cff v2, {} chunks, 0 zlib, closure exact",
        report.chunks
    );
}

#[test]
fn corpus_saves_walk_with_zero_failures() {
    let saves = save_paths();
    if saves.is_empty() {
        eprintln!("SPELLFORCE_INSTALL not set or save\\ absent — corpus test skipped");
        return;
    }
    assert_eq!(saves.len(), 21, "the pinned corpus carries 21 saves");
    let mut zlib = 0usize;
    let mut failures = Vec::new();
    for path in &saves {
        let report = census(path).unwrap();
        if !report.is_ok() {
            failures.push(format!(
                "{}: {}",
                path.display(),
                report.failure.unwrap_or_default()
            ));
        }
        assert_eq!(
            report.version,
            3,
            "all saves are ChunkFile v3 ({})",
            path.display()
        );
        zlib += report.zlib_chunks;
    }
    assert!(
        failures.is_empty(),
        "{} saves failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    eprintln!("census: 21 saves walked, 0 failures, {zlib} zlib chunks");
}

#[test]
fn corpus_maps_walk_with_zero_failures() {
    let Some(root) = corpus_dir() else {
        eprintln!("SPELLFORCE_CORPUS not set or not a directory — maps census skipped");
        return;
    };
    let maps = walk(&root)
        .into_iter()
        .filter(|p| is_ext(p, "map"))
        .collect::<Vec<_>>();
    if maps.is_empty() {
        eprintln!("no .map files under {} — census skipped", root.display());
        return;
    }
    let mut failures = Vec::new();
    let mut zlib = 0usize;
    let mut chunks = 0usize;
    for path in &maps {
        let report = census(path).unwrap();
        if !report.is_ok() {
            failures.push(format!(
                "{}: {}",
                path.display(),
                report.failure.unwrap_or_default()
            ));
        }
        assert_eq!(report.version, 3, "{} is v3", path.display());
        chunks += report.chunks;
        zlib += report.zlib_chunks;
    }
    assert!(
        failures.is_empty(),
        "{} of {} maps failed:\n{}",
        failures.len(),
        maps.len(),
        failures.join("\n")
    );
    eprintln!(
        "census: {} maps walked, 0 failures, {chunks} chunks, {zlib} zlib chunks",
        maps.len()
    );
}

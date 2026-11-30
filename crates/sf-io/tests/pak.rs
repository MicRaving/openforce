// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-02b — PAK reader integration tests.
//!
//! Positive controls (a well-formed authored archive mounts, resolves and round-trips) and
//! negative controls (a corrupted CRC is refused by `with_crc_check`; a wrong stored hash is
//! detected; a truncated table is a `Parse` error with an offset) are both required by
//! `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8 — a check that cannot fail proves nothing. A deterministic fuzz loop
//! asserts every path returns a `Result` (never aborts, §4.4). The corpus tests honor
//! `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS` and skip when they are unset or not a directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_io::pak::{census, PakArchive};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------------------------
// A tiny PAK writer. Builds a byte-exact `MASSIVE PAKFILE V 4.0` the reader mounts, with the
// same reversed names, big-endian stored hashes, name offsets / `0x00FFFFFF` flags and the
// reflected CRC mount gate the format uses. No game data is committed — every byte is authored.
// ---------------------------------------------------------------------------------------------

/// One authored entry. `dir`/`name` are the *logical* bytes (may contain `\` or bytes ≥ 0x80,
/// Windows-1252); the writer stores them reversed behind the hash exactly like the packer.
struct Entry {
    dir: Vec<u8>,
    name: Vec<u8>,
    data: Vec<u8>,
    /// Value placed in the top byte of the `directoryOffset` field (the per-directory tag /
    /// "open" flag the reader must mask but preserve).
    dir_tag: u8,
    /// When set, a deliberately wrong stored hash is written (negative control for
    /// `stored_hash_matches`).
    override_hash: Option<u16>,
}

impl Entry {
    fn ascii(dir: &str, name: &str, data: &[u8]) -> Self {
        Entry {
            dir: dir.as_bytes().to_vec(),
            name: name.as_bytes().to_vec(),
            data: data.to_vec(),
            dir_tag: 0,
            override_hash: None,
        }
    }
    fn with_tag(mut self, tag: u8) -> Self {
        self.dir_tag = tag;
        self
    }
    fn with_bad_hash(mut self) -> Self {
        self.override_hash = Some(0xDEAD);
        self
    }
}

/// The recovered path hash: `h = h*0x1F + (u16)(i8)byte` over `dir\name`, low 16 bits. Mirrors
/// the reader so the authored `stored_hash` bytes are correct (and are exercised signed).
fn authored_hash(dir: &[u8], name: &[u8]) -> u16 {
    let mut h: u32 = 0;
    let feed = |h: &mut u32, b: u8| {
        let addend = if b & 0x80 != 0 {
            0xFF00 | u32::from(b)
        } else {
            u32::from(b)
        };
        *h = h.wrapping_mul(0x1F).wrapping_add(addend);
    };
    for &b in dir {
        feed(&mut h, b);
    }
    feed(&mut h, b'\\');
    for &b in name {
        feed(&mut h, b);
    }
    (h & 0xFFFF) as u16
}

fn crc32_mount_gate(chunks: &[&[u8]]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for chunk in chunks {
        for &b in *chunk {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
    }
    crc
}

const HEADER: usize = 0x5C;

/// Build a complete, mountable PAK image from authored entries.
fn build_pack(entries: &[Entry]) -> Vec<u8> {
    let count = entries.len();
    let name_base = HEADER + count * 16;

    // ---- name table: file records ([u16 BE hash][reversed name][NUL]) and dir records ----
    // (reversed dir, no hash prefix). Dirs are stored once; file names once each, in order.
    let mut name_bytes: Vec<u8> = Vec::new();
    let mut dir_offsets: HashMap<Vec<u8>, u32> = HashMap::new();
    let mut file_offsets: Vec<u32> = Vec::with_capacity(count);

    for entry in entries {
        let off = name_bytes.len() as u32;
        let h = entry
            .override_hash
            .unwrap_or_else(|| authored_hash(&entry.dir, &entry.name));
        name_bytes.push((h >> 8) as u8); // big-endian stored hash
        name_bytes.push((h & 0xFF) as u8);
        for &b in entry.name.iter().rev() {
            name_bytes.push(b);
        }
        name_bytes.push(0);
        file_offsets.push(off);

        dir_offsets.entry(entry.dir.clone()).or_insert_with(|| {
            let doff = name_bytes.len() as u32;
            for &b in entry.dir.iter().rev() {
                name_bytes.push(b);
            }
            name_bytes.push(0);
            doff
        });
    }

    // ---- data area ----
    let mut data_area: Vec<u8> = Vec::new();
    let mut rel_offsets: Vec<u32> = Vec::with_capacity(count);
    for entry in entries {
        rel_offsets.push(data_area.len() as u32);
        data_area.extend_from_slice(&entry.data);
    }

    // ---- header ----
    let mut header = [0u8; HEADER];
    header[0x00..0x04].copy_from_slice(&4u32.to_le_bytes());
    header[0x04..0x1B].copy_from_slice(b"MASSIVE PAKFILE V 4.0\r\n");
    // 0x1B..0x20 five zero bytes; 0x20..0x44 unknown metadata — a recognizable marker so a
    // reordering reader would change the CRC (it must not).
    for b in header[0x20..0x44].iter_mut() {
        *b = 0xA5;
    }
    header[0x44..0x48].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // wildcard gate kind
                                                                       // 0x48 left at 0xFFFFFFFF for CRC, filled below with the real value.
    header[0x48..0x4C].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    header[0x4C..0x50].copy_from_slice(&(count as u32).to_le_bytes());
    header[0x50..0x54].copy_from_slice(&0x5EED_1234u32.to_le_bytes()); // lookup seed
    header[0x54..0x58].copy_from_slice(&((name_base + name_bytes.len()) as u32).to_le_bytes());

    // ---- entry table ----
    let mut table: Vec<u8> = Vec::with_capacity(count * 16);
    for (i, entry) in entries.iter().enumerate() {
        table.extend_from_slice(&(entry.data.len() as u32).to_le_bytes());
        table.extend_from_slice(&rel_offsets[i].to_le_bytes());
        table.extend_from_slice(&file_offsets[i].to_le_bytes());
        let doff = dir_offsets[&entry.dir] | (u32::from(entry.dir_tag) << 24);
        table.extend_from_slice(&doff.to_le_bytes());
    }

    // totalFileSize @0x58 is inside the CRC-covered header region, so write it BEFORE the CRC.
    let total = (HEADER + table.len() + name_bytes.len() + data_area.len()) as u32;
    header[0x58..0x5C].copy_from_slice(&total.to_le_bytes());

    // ---- CRC mount gate: header (0x48 forced FF) + table + names; payload excluded ----
    let crc = crc32_mount_gate(&[&header, &table, &name_bytes]);
    header[0x48..0x4C].copy_from_slice(&crc.to_le_bytes());

    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&header);
    out.extend_from_slice(&table);
    out.extend_from_slice(&name_bytes);
    out.extend_from_slice(&data_area);
    out
}

/// Windows-1252 decode of authored name/dir bytes — the same decoding the reader applies, so the
/// expected lookup path matches what `find` compares against (incl. the ≥0x80 filename).
fn cp1252(bytes: &[u8]) -> String {
    encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned()
}

/// Deterministic payload for entry `idx`/`size`, covering the full byte range.
fn payload(idx: usize, size: usize) -> Vec<u8> {
    (0..size)
        .map(|k| ((k * 31 + idx * 7) & 0xFF) as u8)
        .collect()
}

/// A rich authored set (≥ 20 entries): long names, nested dirs, a ≥ 0x80 name byte, a
/// directory-offset tag byte, and a zero-length payload.
fn rich_entries() -> Vec<Entry> {
    let mut v = vec![
        Entry::ascii("data", "addon01.sem", &payload(0, 16)),
        Entry::ascii("data", "gold.sem", &payload(1, 16)),
        Entry::ascii("data", "creatures.dat", &payload(2, 255)),
        Entry::ascii("script\\p101", "quest_intro.lua", &payload(3, 300)),
        Entry::ascii("script\\p101", "n6973_dialog.lua", &payload(4, 512)),
        Entry::ascii("script\\p104", "battle_setup.lua", &payload(5, 64)),
        Entry::ascii("script\\p104\\chapter", "boss_arena.lua", &payload(6, 1024)),
        Entry::ascii("mesh", "terrain_heightmap.bin", &payload(7, 4096)),
        Entry::ascii("mesh", "unit.kf", &payload(8, 17)),
        Entry::ascii("texture\\ui", "ui_mainmenu5.dds", &payload(9, 262188)),
        Entry::ascii(
            "texture\\terrain",
            "landscape_island_060.tga",
            &payload(10, 65580),
        ),
        Entry::ascii("sound", "city_of_souls.mp3", &payload(11, 2048)),
        Entry::ascii("sound\\battle", "sword_hit.wav", &payload(12, 100)),
        Entry::ascii(
            "figure_template",
            "ft_runen_plattform.des",
            &payload(13, 48),
        ),
        Entry::ascii("world", "000_greyfell.map", &payload(14, 8192)),
        // a byte ≥ 0x80 in a file name (ß, Windows-1252 0xDF) exercises the signed-char hash
        Entry {
            dir: b"script\\p101".to_vec(),
            name: b"fu\xdfball.lua".to_vec(),
            data: payload(15, 33),
            dir_tag: 0,
            override_hash: None,
        },
        Entry::ascii("object\\clutter", "barrel_empty.bob", &payload(16, 90)),
        Entry::ascii("object\\clutter", "crate_wood.bob", &payload(17, 128)),
        // zero-length payload
        Entry::ascii("data", "empty.marker", &[]),
        // a directory-offset tag byte in the top byte (masked by 0x00FFFFFF, preserved)
        Entry::ascii("editor_data", "prefs.cfg", &payload(18, 24)).with_tag(0x5A),
        // a tag exactly at the documented 0x01 flag bit
        Entry::ascii("editor_data", "layout.cfg", &payload(19, 24)).with_tag(0x01),
        Entry::ascii("animation", "walk.msh", &payload(20, 256)),
    ];
    // pad to comfortably over the required 20 authored entries with more long names
    for k in 0..6 {
        v.push(Entry::ascii(
            "lore\\texts",
            &format!("chapter_{k:02}_narration.txt"),
            &payload(21 + k, 40 + k),
        ));
    }
    v
}

// ---------------------------------------------------------------------------------------------
// Positive controls
// ---------------------------------------------------------------------------------------------

#[test]
fn authored_archive_mounts_resolves_and_round_trips() {
    let entries = rich_entries();
    let bytes = build_pack(&entries);

    let archive = PakArchive::with_crc_check(&bytes).expect("authored archive must mount");
    assert_eq!(archive.entry_count(), entries.len(), "entry count");
    assert!(
        archive.gate_is_wildcard(),
        "gate kind is the shipped wildcard"
    );
    assert_eq!(
        archive.lookup_seed(),
        0x5EED_1234,
        "the @0x50 seed is stored"
    );
    assert_eq!(archive.version(), 4);

    // @0x54 (recovered data-area offset) cross-checks the scanned name-list end.
    assert_eq!(
        archive.data_area_declared() as usize,
        archive.data_base(),
        "field @0x54 equals the scanned data base"
    );
    // name-table base = 0x5C + count*16.
    assert_eq!(archive.name_base(), 0x5C + entries.len() * 16);

    for entry in &entries {
        // The reader decodes names as Windows-1252, so look up by the decoded path (the
        // ≥0x80 filename `fußball.lua` is not valid UTF-8 as raw cp1252 bytes).
        let dir = cp1252(&entry.dir);
        let name = cp1252(&entry.name);
        let full = if dir.is_empty() {
            name
        } else {
            format!("{dir}\\{name}")
        };
        // both separators resolve
        let by_backslash = archive.find(&full).expect("find with backslash");
        let with_fwd = full.replace('\\', "/");
        let by_forward = archive.find(&with_fwd).expect("find with forward slash");
        assert_eq!(by_backslash.full_path(), full);
        assert_eq!(by_forward.full_path(), full);

        // round-trip: the extracted bytes are exactly what was written
        let data = archive.read(&by_backslash).expect("read");
        assert_eq!(
            data,
            entry.data.as_slice(),
            "extraction round-trips for {full}"
        );

        // the recovered hash reproduces on the authored bytes (incl. the ≥0x80 filename)
        assert!(
            archive.stored_hash_matches(&by_backslash),
            "hash reproduces for {full}"
        );
    }
    // totalFileSize is the archive length.
    assert_eq!(archive.total_file_size() as usize, bytes.len());
}

#[test]
fn golden_sf27_shape_resolves() {
    // The worked byte-check from `docs/FORMATS.md` §7, reproduced with authored bytes:
    // dir `data`, entry0 `addon01.sem`, entry1 `gold.sem`.
    let entries = vec![
        Entry::ascii("data", "addon01.sem", &payload(0, 16)),
        Entry::ascii("data", "gold.sem", &payload(1, 16)),
    ];
    let bytes = build_pack(&entries);
    let archive = PakArchive::parse(&bytes).expect("parse");
    assert_eq!(archive.entry_count(), 2);
    assert_eq!(archive.name_base(), 0x7C, "0x5C + 2*16");

    let e0 = archive
        .find("data\\addon01.sem")
        .expect("addon01.sem resolves");
    assert_eq!(e0.name, "addon01.sem");
    assert_eq!(e0.dir, "data");
    assert_eq!(archive.read(&e0).unwrap(), payload(0, 16).as_slice());

    let e1 = archive
        .find("data/gold.sem")
        .expect("gold.sem resolves via /");
    assert_eq!(e1.name, "gold.sem");
    assert!(archive.stored_hash_matches(&e1));
    assert!(archive.mounted());
}

// ---------------------------------------------------------------------------------------------
// Negative controls
// ---------------------------------------------------------------------------------------------

#[test]
fn corrupted_crc_is_refused_by_the_mount_gate() {
    let entries = vec![Entry::ascii("data", "addon01.sem", &payload(0, 16))];
    let mut bytes = build_pack(&entries);
    // Structural parse is tolerant (it does not own the mount decision)...
    assert!(PakArchive::parse(&bytes).is_ok(), "parse ignores the CRC");
    // ...but corrupting the stored CRC is caught by the gate.
    bytes[0x48] ^= 0x01;
    let err = PakArchive::with_crc_check(&bytes).expect_err("CRC mismatch must refuse the mount");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Parse);
    let msg = err.to_string();
    assert!(msg.contains("CRC mismatch"), "message was: {msg}");
    assert!(msg.contains("stored 0x"), "message was: {msg}");
}

#[test]
fn corrupting_a_name_byte_fails_the_gate() {
    // Flip a byte inside the name list — names still resolve structurally, but the CRC (which
    // covers the name list) must mismatch.
    let entries = rich_entries();
    let mut bytes = build_pack(&entries);
    let name_base = 0x5C + entries.len() * 16;
    bytes[name_base + 3] ^= 0x40;
    assert!(PakArchive::parse(&bytes).is_ok());
    assert!(PakArchive::with_crc_check(&bytes).is_err());
}

#[test]
fn wrong_stored_hash_is_detected() {
    let good = Entry::ascii("script\\p101", "quest_intro.lua", &payload(0, 64));
    // Positive: correct stored hash verifies.
    let ok = build_pack(&[good]);
    let a = PakArchive::parse(&ok).unwrap();
    let e = a.find("script\\p101\\quest_intro.lua").unwrap();
    assert!(a.stored_hash_matches(&e));

    // Negative: an authored wrong hash does not verify, names still resolve.
    let bad = Entry::ascii("script\\p101", "quest_intro.lua", &payload(0, 64)).with_bad_hash();
    let ba = build_pack(&[bad]);
    let c = PakArchive::parse(&ba).expect("parse tolerates a bad hash");
    let be = c
        .find("script\\p101\\quest_intro.lua")
        .expect("name still resolves");
    assert!(!c.stored_hash_matches(&be), "wrong hash is detected");
}

#[test]
fn truncated_entry_table_is_a_parse_error_with_offset() {
    // A tiny archive so the claimed entry table genuinely overruns the (short) file.
    let small = vec![Entry::ascii("d", "n.sem", &payload(0, 8))];
    let bytes = build_pack(&small);
    // Claim far more entries than the buffer holds.
    let mut truncated = bytes.clone();
    truncated[0x4C..0x50].copy_from_slice(&1000u32.to_le_bytes());
    let err = PakArchive::parse(&truncated).expect_err("overrunning entry table must error");
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Parse);
    assert!(err.to_string().contains("entry table overruns"), "{err}");

    // Actually cutting the file shorter than the fixed header is an error naming the shortfall.
    let short = &bytes[..0x30];
    let err2 = PakArchive::parse(short).expect_err("short file must error");
    assert_eq!(err2.kind(), sf_core::error::ErrorKind::Parse);
    assert!(err2.to_string().contains("out of range"), "{err2}");
}

#[test]
fn bad_magic_and_version_are_rejected() {
    let entries = vec![Entry::ascii("d", "n.sem", &payload(0, 8))];
    let mut b = build_pack(&entries);
    b[0x04] = b'X';
    assert!(PakArchive::parse(&b).is_err(), "bad magic");

    let mut b2 = build_pack(&entries);
    b2[0x00] = 5;
    assert!(PakArchive::parse(&b2).is_err(), "bad version");
}

#[test]
fn directory_offset_flag_is_masked_but_preserved() {
    // One entry carries a 0x01 flag byte, another the 0x5A tag byte, in the dirOffset field.
    let entries = vec![
        Entry::ascii("editor_data", "layout.cfg", &payload(0, 24)).with_tag(0x01),
        Entry::ascii("editor_data", "prefs.cfg", &payload(1, 24)).with_tag(0x5A),
    ];
    let bytes = build_pack(&entries);
    let a = PakArchive::with_crc_check(&bytes).unwrap();

    let e0 = a.find("editor_data\\layout.cfg").unwrap();
    let e1 = a.find("editor_data\\prefs.cfg").unwrap();
    // The masked offset still resolves the correct directory.
    assert_eq!(e0.dir, "editor_data");
    assert_eq!(e1.dir, "editor_data");
    // The raw flag/tag byte is preserved and visible.
    assert_eq!(e0.dir_offset_field() >> 24, 0x01);
    assert_eq!(e1.dir_offset_field() >> 24, 0x5A);
    assert_eq!(
        e0.dir_offset_field() & 0x00FF_FFFF,
        e1.dir_offset_field() & 0x00FF_FFFF
    );
    // Extraction still lands on the right bytes behind a flagged offset.
    assert_eq!(a.read(&e0).unwrap(), payload(0, 24).as_slice());
    assert_eq!(a.read(&e1).unwrap(), payload(1, 24).as_slice());
}

// ---------------------------------------------------------------------------------------------
// Fuzz — every field is untrusted input; no path may abort.
// ---------------------------------------------------------------------------------------------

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
        (self.next() % n as u64) as usize
    }
}

#[test]
fn fuzz_mutation_never_panics() {
    let entries = rich_entries();
    let pristine = build_pack(&entries);
    let mut rng = Rng(0x1234_5678_9ABC_DEF0);
    let mut mounted = 0u32;
    let mut parsed_ok = 0u32;

    for _ in 0..10_000u32 {
        let mut bytes = pristine.clone();
        // 1..=6 single-byte mutations per round.
        let rounds = 1 + rng.below(6);
        for _ in 0..rounds {
            let idx = rng.below(bytes.len());
            bytes[idx] = (rng.next() & 0xFF) as u8;
        }
        // Occasionally truncate to a random length.
        if rng.below(8) == 0 {
            let n = rng.below(bytes.len());
            bytes.truncate(n);
        }

        // Every entry point must return a Result, never abort.
        if let Ok(a) = PakArchive::parse(&bytes) {
            parsed_ok += 1;
            if a.mounted() {
                mounted += 1;
            }
            for e in a.entries() {
                let _ = a.read(&e); // out-of-range -> Err, not a panic
                let _ = a.stored_hash_matches(&e);
                let _ = a.looks_zlib(&e);
            }
            let _ = a.find("data\\addon01.sem");
            let _ = a.find("no\\such\\file");
        }
        let _ = PakArchive::with_crc_check(&bytes);
    }

    // The pristine image is the one mutation that must mount (sanity on the harness).
    assert!(
        parsed_ok > 0 && mounted > 0,
        "the fuzz harness reached the parser"
    );
}

// ---------------------------------------------------------------------------------------------
// Census (the `sfkit verify containers` data path), exercised on authored temp files.
// ---------------------------------------------------------------------------------------------

fn scratch_dir(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("openforce_pak_census_{}_{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn census_aggregates_and_flags_failures() {
    let dir = scratch_dir("agg");
    let a_path = dir.join("aa.pak");
    let b_path = dir.join("bb.pak");

    let groups = vec![Entry::ascii("sound", "theme.mp3", &payload(0, 4096))];
    let group2 = vec![
        Entry::ascii("mesh", "ground.msh", &payload(1, 2048)),
        Entry::ascii("script\\p101", "intro.lua", &payload(2, 128)),
    ];
    std::fs::write(&a_path, build_pack(&groups)).unwrap();
    let bytes_b = build_pack(&group2);
    std::fs::write(&b_path, &bytes_b).unwrap();

    // Clean inventory: two archives (aa=1 entry, bb=2 entries), all resolve, hash, mount.
    let c = census(&dir).expect("census over a directory");
    assert_eq!(c.archives, 2);
    assert_eq!(c.entries, 3);
    assert_eq!(c.hash_matches, 3);
    assert_eq!(c.names_resolved, 3);
    assert!(c.zero_failure, "a clean inventory is zero-failure");
    assert!(c.per_archive.iter().all(|s| s.parse_ok && s.crc_ok));
    assert_eq!(c.bytes, 4096 + 2048 + 128);

    // Single-file census works too.
    let single = census(&a_path).unwrap();
    assert_eq!(single.archives, 1);
    assert_eq!(single.entries, 1);
    assert!(single.zero_failure);

    // A CRC-corrupted archive is *recorded* (crc_ok=false), not surfaced as an error.
    let mut corrupt = bytes_b.clone();
    corrupt[0x48] ^= 0x02;
    std::fs::write(&b_path, &corrupt).unwrap();
    let c2 = census(&dir).unwrap();
    assert!(!c2.zero_failure, "a broken CRC drops zero_failure");
    let b_stat = c2.per_archive.iter().find(|s| s.name == "bb.pak").unwrap();
    assert!(b_stat.parse_ok, "still parsed structurally");
    assert!(!b_stat.crc_ok, "CRC flagged");

    // A non-archive file is recorded as a parse failure, again not an error.
    std::fs::write(&b_path, b"not a pak at all").unwrap();
    let c3 = census(&dir).unwrap();
    assert!(!c3.zero_failure);
    assert!(c3.per_archive.iter().any(|s| !s.parse_ok));

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------------------------
// Corpus tests (skip when SPELLFORCE_INSTALL / SPELLFORCE_CORPUS are unset or not a directory).
// ---------------------------------------------------------------------------------------------

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn pak_number(p: &Path) -> u64 {
    p.file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.trim_start_matches("sf").parse().ok())
        .unwrap_or(u64::MAX)
}

fn install_paks() -> Option<Vec<PathBuf>> {
    let install = env_dir("SPELLFORCE_INSTALL")?;
    let pakdir = install.join("pak");
    if !pakdir.is_dir() {
        return None;
    }
    let mut v: Vec<PathBuf> = std::fs::read_dir(&pakdir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .map(|x| x.eq_ignore_ascii_case("pak"))
                .unwrap_or(false)
        })
        .collect();
    v.sort_by_key(|p| pak_number(p)); // numeric mount order sf0, sf1, sf2, ...
    if v.is_empty() {
        None
    } else {
        Some(v)
    }
}

#[test]
fn corpus_mounts_all_archives_and_resolves_every_name() {
    let Some(paks) = install_paks() else {
        eprintln!("SKIP corpus_mounts_all_archives: SPELLFORCE_INSTALL/pak absent");
        return;
    };

    let mut archives = 0usize;
    let mut total_entries = 0usize;
    let mut total_hash = 0usize;
    let mut crc_ok = 0usize;
    let mut declared_cross_check = 0usize;

    for p in &paks {
        let data = std::fs::read(p).unwrap();
        let Ok(a) = PakArchive::parse(&data) else {
            panic!("{} failed to parse", p.display());
        };
        archives += 1;
        assert!(a.gate_is_wildcard(), "{} gate not wildcard", p.display());
        if a.mounted() {
            crc_ok += 1;
        }
        if a.data_area_declared() as usize == a.data_base() {
            declared_cross_check += 1;
        }
        for e in a.entries() {
            if a.stored_hash_matches(&e) {
                total_hash += 1;
            }
            total_entries += 1;
        }
    }

    assert_eq!(
        total_hash, total_entries,
        "the stored hash reproduces for every entry"
    );
    assert_eq!(crc_ok, archives, "every archive passes the CRC mount gate");
    assert_eq!(
        declared_cross_check, archives,
        "@0x54 equals the scanned data base in every archive"
    );

    // Canonical corpus totals (measured on this machine; see evidence/wave-02b-report.md).
    assert_eq!(archives, 23, "the canonical shard has 23 archives");
    assert_eq!(
        total_entries, 59_587,
        "the canonical shard has 59,587 entries"
    );

    eprintln!(
        "corpus mount: {archives} archives, {total_entries} entries, {total_hash} hash matches, \
         {crc_ok} CRC ok"
    );
}

#[test]
fn corpus_extraction_matches_unpacked_originals() {
    let Some(corpus) = env_dir("SPELLFORCE_CORPUS") else {
        eprintln!("SKIP corpus_extraction: SPELLFORCE_CORPUS absent");
        return;
    };
    let Some(mut paks) = install_paks() else {
        eprintln!("SKIP corpus_extraction: SPELLFORCE_INSTALL/pak absent");
        return;
    };
    // Newest-first (mount resolution): the highest sfN copy of a path is the one on disk.
    paks.reverse();

    // Formats the reader expects to extract byte-identically from the unpacked tree.
    let verbatim = |ext: &str| matches!(ext, "msb" | "bob" | "bor" | "bsi" | "des" | "msh" | "tga");
    const CAP: usize = 3_000;

    let mut compared = 0usize;
    let mut matched = 0usize;
    let mut seen: HashSet<String> = HashSet::new();

    for p in &paks {
        if compared >= CAP {
            break;
        }
        let data = std::fs::read(p).unwrap();
        let Ok(a) = PakArchive::parse(&data) else {
            continue;
        };
        for e in a.entries() {
            if compared >= CAP {
                break;
            }
            let full = e.full_path();
            if !seen.insert(full.clone()) {
                continue;
            }
            let ext = full.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            if !verbatim(&ext) {
                continue;
            }
            let mut disk = corpus.clone();
            for part in full.split('\\') {
                disk.push(part);
            }
            if !disk.is_file() {
                continue;
            }
            let expected = std::fs::read(&disk).unwrap();
            let got = a.read(&e).unwrap();
            compared += 1;
            if expected == got {
                matched += 1;
            } else {
                panic!("extraction mismatch for {full} (in {})", p.display());
            }
        }
    }

    assert!(compared > 0, "the pinned sample found comparable files");
    assert_eq!(
        matched, compared,
        "every verbatim-format extraction equals its disk original"
    );
    eprintln!("corpus extraction: {matched}/{compared} verbatim-format entries matched disk");
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The VFS acceptance suite: mounts, precedence, read-through, scanning and the corpus
//! census (`docs/FORMATS.md` §3; `docs/ARCHITECTURE.md` §5).
//!
//! Positive and negative controls everywhere: a check that cannot fail is not a check
//! (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8), so every happy path here has a seeded failure beside it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sf_io::chunkfile::{ChunkFile, MAGIC};
use sf_io::vfs::{census, normalise, Vfs};

// --- authored containers ----------------------------------------------------------------------

struct ChunkSpec {
    base_id: u32,
    version: u16,
    plain: Vec<u8>,
    /// Compress (zlib) before storing, leaving the container's `flags` bit 0 set.
    compress: bool,
}

/// Assemble a ChunkFile **v3** image. Mirrors the landed container: a 20-byte header, then
/// for each chunk a 16-byte descriptor **immediately followed by its stored payload** (the
/// reader accumulates that way — `sf_io::chunkfile`'s parse loop is desc, payload, desc,
/// payload … to EOF).
fn assemble(specs: &[ChunkSpec]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes()); // version 3
    out.extend_from_slice(&1u32.to_le_bytes()); // fileType
    out.extend_from_slice(&(specs.len() as u32).to_le_bytes()); // informational count
    out.extend_from_slice(&0u32.to_le_bytes()); // pad
    for s in specs {
        let bytes = if s.compress {
            let mut enc =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            std::io::Write::write_all(&mut enc, &s.plain).unwrap();
            enc.finish().unwrap()
        } else {
            s.plain.clone()
        };
        // descriptor 16 B: id, flags, stored size, version, decompressed size
        out.extend_from_slice(&s.base_id.to_le_bytes());
        out.extend_from_slice(&u16::from(s.compress).to_le_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&s.version.to_le_bytes());
        out.extend_from_slice(&(s.plain.len() as u32).to_le_bytes());
        // then the payload itself
        out.extend_from_slice(&bytes);
    }
    out
}

fn spec(base_id: u32, plain: &[u8]) -> ChunkSpec {
    ChunkSpec {
        base_id,
        version: 6,
        plain: plain.to_vec(),
        compress: false,
    }
}

fn spec_z(base_id: u32, plain: &[u8]) -> ChunkSpec {
    ChunkSpec {
        base_id,
        version: 6,
        plain: plain.to_vec(),
        compress: true,
    }
}

fn scratch(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("openforce-vfs-{tag}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_file(dir: &Path, rel: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(rel.replace('\\', "/"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, bytes).unwrap();
    path
}

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    let s = *state;
    s.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

// --- key normalisation ------------------------------------------------------------------------

#[test]
fn key_normalisation_is_case_and_separator_insensitive() {
    assert_eq!(normalise("MESH\\X.msb"), normalise("mesh/x.msb"));
    assert_eq!(normalise("./mesh//x.msb"), normalise("mesh/x.msb"));
    assert_eq!(normalise("/MESH/x.msb"), normalise("mesh/x.msb"));
    assert_eq!(normalise("a\\b\\c"), "a/b/c");
    assert_eq!(normalise(""), "");
}

#[test]
fn the_same_file_is_reachable_under_every_spelling() {
    let dir = scratch("spelling");
    write_file(&dir, "mesh/x.msb", b"MSH");
    let mut vfs = Vfs::new();
    vfs.add_directory("install", &dir).unwrap();
    for spelling in [
        "install/mesh/x.msb",
        "INSTALL\\MESH\\X.msb",
        "/install/./mesh//x.msb",
        "install\\mesh\\x.msb",
    ] {
        let r = vfs
            .resolve(spelling)
            .unwrap_or_else(|| panic!("{spelling} must resolve"));
        assert_eq!(r.key, "install/mesh/x.msb");
        assert_eq!(vfs.read_virtual(spelling).unwrap(), b"MSH");
    }
    std::fs::remove_dir_all(&dir).ok();
}

// --- precedence ------------------------------------------------------------------------------

#[test]
fn the_later_mount_wins() {
    let base = scratch("prec-base");
    let overlay = scratch("prec-overlay");
    write_file(&base, "a/b.txt", b"base bytes");
    write_file(&overlay, "a/b.txt", b"overlay bytes");
    let mut vfs = Vfs::new();
    let base_id = vfs.add_directory("", &base).unwrap();
    let overlay_id = vfs.add_directory("", &overlay).unwrap();
    // Both mounts own the key; only the later one serves it.
    let r = vfs.resolve("a/b.txt").expect("resolves");
    assert_eq!(r.mount_id, overlay_id);
    assert_eq!(vfs.read_virtual("a/b.txt").unwrap(), b"overlay bytes");
    assert_eq!(
        vfs.serving_mount("a/b.txt").map(|m| m.id),
        Some(overlay_id),
        "the serving mount is the overlay"
    );
    assert_ne!(base_id, overlay_id);
    std::fs::remove_dir_all(&base).ok();
    std::fs::remove_dir_all(&overlay).ok();
}

#[test]
fn the_first_occurrence_inside_one_mount_wins() {
    let dir = scratch("first-in-mount");
    let pak = write_file(&dir, "archive.pak", b"not a real archive");
    let mut vfs = Vfs::new();
    // A synthetic entry table (exactly what `add_pak` builds from a real archive) that names
    // the same logical path twice with different payloads.
    let entries = vec![
        ("mesh\\dup.msb".to_string(), 0u64, 3u32, false),
        ("mesh\\dup.msb".to_string(), 3u64, 4u32, false),
    ];
    vfs.add_pak_index("", &pak, entries).unwrap();
    assert_eq!(
        vfs.read_virtual("mesh/dup.msb").unwrap(),
        b"not",
        "the first entry in one mount serves the key"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// --- PAK read-through -------------------------------------------------------------------------

#[test]
fn a_pak_entry_is_read_at_its_offset_and_reports_its_compression() {
    let dir = scratch("pak-read");
    // The stored payloads sit back to back; the entry table points at the second one.
    let first = b"AAAA";
    let second = b"payload-bytes";
    let mut blob = first.to_vec();
    let at = blob.len() as u64;
    blob.extend_from_slice(second);
    let pak = write_file(&dir, "archive.pak", &blob);
    let mut vfs = Vfs::new();
    let entries = vec![
        ("a\\first.bin".to_string(), 0u64, first.len() as u32, false),
        (
            "a\\second.bin".to_string(),
            at,
            second.len() as u32,
            true, // claims zlib: reported, never inflated by us
        ),
    ];
    vfs.add_pak_index("pak", &pak, entries).unwrap();
    assert_eq!(vfs.read_virtual("pak/a/second.bin").unwrap(), second);
    assert_eq!(
        vfs.read_stored("pak/a/second.bin").unwrap(),
        second,
        "a PAK payload is stored as-is: virtual and stored agree"
    );
    let r = vfs.resolve("pak/a/second.bin").expect("resolves");
    assert_eq!(r.stored_len, Some(second.len() as u64));
    assert!(r.compressed, "the table's claim is reported, not hidden");
    assert!(!vfs
        .resolve("pak/a/first.bin")
        .map(|r| r.compressed)
        .unwrap_or(true));
    std::fs::remove_dir_all(&dir).ok();
}

/// The 2026-12-12 audit's PAK finding: an entry that declares `u32::MAX` bytes is refused at
/// index time, so a read never reserves 4 GiB before failing. On the old code the entry was
/// indexed and the first read allocated the whole declared size; this test's "not indexed"
/// assert fails before any read could allocate.
#[test]
fn a_pak_entry_of_four_gigabytes_is_refused_before_it_is_allocated() {
    let dir = scratch("pak-huge");
    let pak = write_file(&dir, "archive.pak", b"four bytes here");
    let mut vfs = Vfs::new();
    let entries = vec![
        ("real.bin".to_string(), 0u64, 4u32, false),
        ("huge.bin".to_string(), 0u64, u32::MAX, false),
    ];
    vfs.add_pak_index("", &pak, entries).unwrap();
    assert_eq!(vfs.read_virtual("real.bin").unwrap(), b"four");
    assert!(
        vfs.resolve("huge.bin").is_none(),
        "the span past the archive is not indexed"
    );
    assert!(vfs.read_virtual("huge.bin").is_err());
    assert!(vfs.read_stored("huge.bin").is_err());
    std::fs::remove_dir_all(&dir).ok();
}

/// An entry that claims more than the archive holds is skipped (the entries that fit stay
/// readable) and reading it is an error. The old code indexed it and let `read_at` reserve the
/// declared size before the read found the file short.
#[test]
fn a_pak_entry_past_the_end_of_the_file_is_not_indexed() {
    let dir = scratch("pak-short");
    let pak = write_file(&dir, "archive.pak", b"short");
    let mut vfs = Vfs::new();
    vfs.add_pak_index(
        "",
        &pak,
        vec![
            ("ok.bin".to_string(), 0u64, 5u32, false),
            ("x.bin".to_string(), 3u64, 4096u32, false),
        ],
    )
    .unwrap();
    assert_eq!(vfs.read_virtual("ok.bin").unwrap(), b"short");
    assert!(
        vfs.resolve("x.bin").is_none(),
        "the oversized entry is skipped"
    );
    assert!(vfs.read_virtual("x.bin").is_err());
    assert!(vfs.read_stored("x.bin").is_err());
    std::fs::remove_dir_all(&dir).ok();
}

/// The index check is a snapshot of the mount: an archive that shrinks afterwards is still
/// refused at read time, before the declared length is reserved, and the error names the
/// span and the file's real length. The old code allocated the declared size and reported
/// only the failed read.
#[test]
fn a_span_past_an_archive_that_shrank_after_mounting_is_refused_at_read_time() {
    let dir = scratch("pak-shrink");
    let pak = write_file(&dir, "archive.pak", &[7u8; 64]);
    let mut vfs = Vfs::new();
    vfs.add_pak_index("", &pak, vec![("big.bin".to_string(), 0u64, 64u32, false)])
        .unwrap();
    std::fs::write(&pak, b"tiny").unwrap();
    let err = vfs.read_virtual("big.bin").expect_err("must not succeed");
    let text = err.to_string();
    assert!(
        text.contains("past the end") && text.contains("4 bytes"),
        "the read refuses the span against the file's real length: {text}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// --- container mount --------------------------------------------------------------------------

#[test]
fn a_container_mount_indexes_every_chunk_and_reads_stored_and_virtual() {
    let dir = scratch("chunk-mount");
    let plain = b"heightmap payload";
    let secret = b"compressed chunk payload!";
    let image = assemble(&[
        spec(0x2, plain),
        spec_z(0x6, secret),
        spec(0x2, b"second 2"),
    ]);
    let path = write_file(&dir, "world\\000_test.map", &image);
    let mut vfs = Vfs::new();
    vfs.add_chunk_file("maps", &path).unwrap();
    // The container's own descriptor order is projected: slot 0, base 2, v6.
    assert_eq!(
        vfs.read_virtual(&join("maps/0000-0002-v6")).unwrap(),
        plain,
        "an uncompressed chunk reads its payload"
    );
    assert_eq!(
        vfs.read_stored(&join("maps/0000-0002-v6")).unwrap(),
        plain,
        "stored equals virtual for an uncompressed chunk"
    );
    // The zlib-flagged chunk: virtual inflates, stored keeps the compressed bytes.
    assert_eq!(
        vfs.read_virtual(&join("maps/0000-0006-v6")).unwrap(),
        secret,
        "read_virtual inflates"
    );
    let stored = vfs.read_stored(&join("maps/0000-0006-v6")).unwrap();
    assert_ne!(stored, secret, "read_stored keeps the compressed stream");
    let r = vfs.resolve(&join("maps/0000-0006-v6")).expect("resolves");
    assert!(r.compressed, "the flagged chunk reports its compression");
    assert_eq!(r.stored_len, Some(stored.len() as u64));
    // A repeated (slot, base) stem is disambiguated with its occurrence number, never
    // silently shadowed.
    let duplicate = join("maps/0000-0002-v6#2");
    assert_eq!(
        vfs.read_virtual(&duplicate).unwrap(),
        b"second 2",
        "the second chunk with the same stem keeps its own key"
    );
    assert!(vfs.resolve(&join("maps/0000-0002-v6#2")).is_some());
    assert!(
        vfs.resolve("maps").is_none(),
        "a mount prefix is not an entry"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_container_descriptor_past_the_file_is_an_error_not_a_panic() {
    let dir = scratch("chunk-short");
    // A valid container whose last descriptor's payload is truncated.
    let mut image = assemble(&[spec(0x2, b"0123456789")]);
    image.truncate(image.len() - 3);
    let path = write_file(&dir, "broken.map", &image);
    assert!(
        ChunkFile::parse(&image).is_err(),
        "the container itself is broken"
    );
    let mut vfs = Vfs::new();
    assert!(
        vfs.add_chunk_file("", &path).is_err(),
        "mounting names the reason"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// --- scanning --------------------------------------------------------------------------------

#[test]
fn scan_root_mounts_the_sources_it_knows_and_skips_the_rest() {
    let root = scratch("scan");
    let container = write_file(&root, "maps\\ok.map", &assemble(&[spec(0x2, b"ok")]));
    write_file(&root, "paks\\bad.pak", b"NOT A PAK");
    write_file(&root, "readme.txt", b"not a resource");
    write_file(&root, "maps\\nested\\deep\\deep.iff", b"unknown extension");
    let mut vfs = Vfs::new();
    let scan = vfs.scan_root("", &root).unwrap();
    assert_eq!(
        scan.containers,
        vec![container.clone()],
        "one container found"
    );
    assert!(scan.archives.is_empty(), "the bad pak did not parse");
    assert_eq!(
        scan.skipped.len(),
        1,
        "the bad pak is skipped with a reason"
    );
    assert!(
        scan.skipped[0].0.ends_with("bad.pak"),
        "the skip names the file: {:?}",
        scan.skipped
    );
    assert_eq!(
        scan.other_files, 2,
        "readme.txt and deep.iff are just counted"
    );
    assert!(
        scan.dirs.len() >= 3,
        "the root and its subdirectories were listed: {:?}",
        scan.dirs
    );
    // The scanned container is mounted and readable.
    let key = join("0000-0002-v6");
    assert_eq!(vfs.read_virtual(&key).unwrap(), b"ok");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn scanning_an_empty_root_is_empty_not_an_error() {
    let root = scratch("empty");
    let mut vfs = Vfs::new();
    let scan = vfs.scan_root("base", &root).unwrap();
    assert!(scan.archives.is_empty() && scan.containers.is_empty());
    assert!(scan.skipped.is_empty());
    assert_eq!(vfs.key_count(), 0);
    std::fs::remove_dir_all(&root).ok();
}

// --- lookup misses ---------------------------------------------------------------------------

#[test]
fn a_missing_key_is_a_miss_not_a_panic() {
    let dir = scratch("miss");
    write_file(&dir, "a.txt", b"a");
    let mut vfs = Vfs::new();
    vfs.add_directory("", &dir).unwrap();
    assert!(vfs.resolve("nope.bin").is_none());
    assert!(vfs.serving_mount("nope.bin").is_none());
    assert!(vfs.read_virtual("nope.bin").is_err());
    assert!(vfs.read_stored("nope.bin").is_err());
    let keys = vfs.keys();
    assert_eq!(keys, vec!["a.txt"]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_file_that_disappears_after_the_mount_is_an_error() {
    let dir = scratch("vanish");
    let file = write_file(&dir, "gone.bin", b"here");
    let mut vfs = Vfs::new();
    vfs.add_directory("", &dir).unwrap();
    assert_eq!(vfs.read_virtual("gone.bin").unwrap(), b"here");
    std::fs::remove_file(&file).unwrap();
    let err = vfs.read_virtual("gone.bin").expect_err("the file is gone");
    assert!(err.to_string().contains("gone.bin"), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}

// --- fuzz -------------------------------------------------------------------------------------

#[test]
fn fuzz_mutations_never_panic() {
    let dir = scratch("fuzz");
    let path = write_file(
        &dir,
        "fuzz.map",
        &assemble(&[spec(0x2, b"abcdefgh"), spec_z(0x6, b"ijkl")]),
    );
    let original = std::fs::read(&path).unwrap();
    let mut state: u64 = 0x243F_6A88_85A3_08D3;
    let mut parsed = 0usize;
    let mut rejected = 0usize;
    let mut read = 0usize;
    for _ in 0..10_000 {
        let mut bytes = original.clone();
        let rounds = 1 + (next(&mut state) % 4);
        for _ in 0..rounds {
            let idx = (next(&mut state) as usize) % bytes.len().max(1);
            if let Some(b) = bytes.get_mut(idx) {
                *b ^= (next(&mut state) & 0xff) as u8;
            }
        }
        if next(&mut state).is_multiple_of(8) {
            let cut = (next(&mut state) as usize) % bytes.len().max(1);
            bytes.truncate(cut);
        }
        std::fs::write(&path, &bytes).unwrap();
        let mut vfs = Vfs::new();
        match vfs.add_chunk_file("", &path) {
            Ok(_) => {
                parsed += 1;
                for key in vfs.keys() {
                    let key = key.to_string();
                    // Both readers must answer, panic-free, whatever the bytes.
                    let _ = vfs.read_virtual(&key);
                    let _ = vfs.read_stored(&key);
                    read += 1;
                }
            }
            Err(_) => rejected += 1,
        }
        // A synthetic PAK table is fuzzed through the same path.
        let at = next(&mut state) % 4096;
        let len = (next(&mut state) % 4096) as u32;
        let mut vfs2 = Vfs::new();
        vfs2.add_pak_index(
            "",
            &path,
            vec![(
                "k.bin".to_string(),
                at,
                len,
                next(&mut state).is_multiple_of(2),
            )],
        )
        .unwrap();
        let _ = vfs2.read_virtual("k.bin");
        let _ = vfs2.read_stored("k.bin");
        // And the normaliser must stay idempotent on arbitrary input.
        let junk: String = (0..8)
            .map(|_| (b'a' + (next(&mut state) % 26) as u8) as char)
            .collect();
        let once = normalise(&junk);
        assert_eq!(normalise(&once), once);
    }
    assert!(
        parsed > 0 && rejected > 0,
        "the fuzz must exercise both paths"
    );
    println!("fuzz: {parsed} mounted, {rejected} rejected, {read} reads");
    std::fs::remove_dir_all(&dir).ok();
}

// --- corpus -----------------------------------------------------------------------------------

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn join(s: &str) -> String {
    s.to_string()
}

#[test]
#[ignore = "heavy: walks the whole install and unpacked corpus, minutes"]
fn corpus_census_and_real_reads() {
    let Some(install) = env_dir("SPELLFORCE_INSTALL") else {
        println!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let c = census(&install).expect("install census");
    println!(
        "install census: {} mounts, {} paks, {} containers, {} dir files, {} pak entries, {} container chunks, {} keys, {} skipped, {} ms",
        c.mounts,
        c.paks,
        c.containers,
        c.directory_files,
        c.pak_entries,
        c.container_chunks,
        c.keys,
        c.skipped.len(),
        c.walk_ms
    );
    assert!(c.ok(), "install failures: {:?}", c.skipped);
    // Pinned 2026-10-12 against `game_data\gamefiles_shard` (22,858 files). The PAK entry
    // count corroborates the M3 container census (46 archives / 119,174 entries) exactly,
    // and the walk is under a 15 s budget because mounting reads index tables, not data.
    assert_eq!(
        c.paks, 46,
        "the 46 PAK archives of the doubled install tree"
    );
    assert_eq!(
        c.pak_entries, 119_174,
        "matches the M3 container census exactly"
    );
    assert_eq!(c.directory_files, 22_858);
    assert_eq!(c.containers, 638);
    assert!(c.container_chunks > 0, "the install holds containers");
    assert!(c.walk_ms < 60_000, "index-only mounting stays bounded");

    // A real virtual read through a mounted container: the game database's text chunk
    // (base id 0x07E0 = 2016), whose closure the database crate asserts as 176,318x566.
    let gamedata = install.join("shard0").join("data").join("GameData.cff");
    if gamedata.is_file() {
        let mut vfs = Vfs::new();
        vfs.add_chunk_file("gamedata", &gamedata).unwrap();
        let key = join("gamedata/0000-07e0-v3");
        let bytes = vfs
            .read_virtual(&key)
            .unwrap_or_else(|e| panic!("{key} must read: {e}"));
        assert_eq!(bytes.len(), 176_318 * 566, "the text chunk's closure");
        assert_eq!(
            vfs.read_stored(&key).unwrap(),
            bytes,
            "an uncompressed chunk: stored and virtual agree"
        );
        // And a chunk that does not exist is a miss, not a panic.
        assert!(vfs.resolve(&join("gamedata/0000-07e0-v9")).is_none());
    }

    // And the unpacked corpus, where the maps live.
    let Some(corpus) = env_dir("SPELLFORCE_CORPUS") else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let cc = census(&corpus).expect("corpus census");
    println!(
        "corpus census: {} mounts, {} paks, {} containers, {} dir files, {} pak entries, {} container chunks, {} keys, {} skipped, {} ms",
        cc.mounts, cc.paks, cc.containers, cc.directory_files, cc.pak_entries,
        cc.container_chunks, cc.keys, cc.skipped.len(), cc.walk_ms
    );
    assert!(cc.ok(), "corpus failures: {:?}", cc.skipped);
    // The keys are unique and *collapse* overlaps: the tree mount contributes its 53,411
    // files, and container chunks sharing a name are shadowed, so keys <= entries and keys
    // >= the tree mount's own file count.
    assert!(
        cc.keys <= cc.entries(),
        "keys collapse duplicates: {} <= {}",
        cc.keys,
        cc.entries()
    );
    assert!(
        cc.keys >= cc.directory_files,
        "every directory file is reachable: {} >= {}",
        cc.keys,
        cc.directory_files
    );
}

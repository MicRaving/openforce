// SPDX-License-Identifier: GPL-3.0-or-later
//! The curated game folder's archive, read back against the folder (`docs/spec/ASSETS-04-PACK.md`).
//!
//! The corpus test of the archive: build an archive from the real game folder's `textures_hd`
//! `.ktx2` files, then read **every** entry back and compare it byte for byte with the loose
//! file it was packed from. It runs when `OPENFORCE_GAMEDATA` names a folder with textures and
//! skips (with a note) when it does not, as every corpus test does (`AGENTS.md` §2.3).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_pack::{Archive, Compression, EntryInput, PackWriter};

/// How many loose files the test packs when the folder is large (the first N by name).
const MAX_FILES: usize = 400;

fn gamedata() -> Option<std::path::PathBuf> {
    let root = std::env::var_os("OPENFORCE_GAMEDATA").filter(|v| !v.is_empty())?;
    let dir = std::path::PathBuf::from(root).join("textures_hd");
    dir.is_dir().then_some(dir)
}

#[test]
fn every_entry_of_a_real_archive_reads_back_identically() {
    let Some(dir) = gamedata() else {
        eprintln!("pack corpus: OPENFORCE_GAMEDATA unset or without textures_hd; skipped");
        return;
    };
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("ktx2"))
        })
        .collect();
    files.sort();
    files.truncate(MAX_FILES);
    if files.is_empty() {
        eprintln!("pack corpus: no .ktx2 in {}; skipped", dir.display());
        return;
    }
    let mut writer = PackWriter::new();
    let mut originals: Vec<(String, Vec<u8>)> = Vec::new();
    for path in &files {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let bytes = std::fs::read(path).unwrap();
        originals.push((name.clone(), bytes.clone()));
        // A KTX2 is already zstd inside: the packer stores it.
        writer.add(EntryInput::stored(format!("textures_hd/{name}"), bytes));
    }
    let archive_bytes = writer.finish().unwrap();
    let archive = Archive::open_bytes(archive_bytes).unwrap();
    assert_eq!(archive.entries().len(), originals.len());
    let mut reader = archive.open_reader().unwrap();
    for (name, original) in &originals {
        let key = format!("textures_hd/{name}");
        // A read that fails is a failed test: `Result::expect` names the entry and the reason.
        let read = reader.read(&key).expect(&key);
        assert_eq!(read.len(), original.len(), "{key}: size");
        assert!(read == *original, "{key}: bytes differ");
        assert_eq!(
            archive.entry(&key).map(|e| e.compression),
            Some(Compression::Stored),
            "{key}: a KTX2 is stored, not framed again"
        );
    }
}

#[test]
fn an_archive_of_the_folder_is_the_size_of_its_entries() {
    let Some(dir) = gamedata() else {
        eprintln!("pack corpus: OPENFORCE_GAMEDATA unset or without textures_hd; skipped");
        return;
    };
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("ktx2"))
        })
        .collect();
    files.sort();
    files.truncate(64);
    if files.is_empty() {
        eprintln!("pack corpus: no .ktx2 in {}; skipped", dir.display());
        return;
    }
    let mut writer = PackWriter::new();
    let mut loose = 0u64;
    for path in &files {
        let bytes = std::fs::read(path).unwrap();
        loose += bytes.len() as u64;
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        writer.add(EntryInput::stored(name, bytes));
    }
    let archive_bytes = writer.finish().unwrap();
    let archive = Archive::open_bytes(archive_bytes.clone()).unwrap();
    assert_eq!(archive.original_bytes(), loose);
    // The header, the index, the names and the ZIP side (a local header and a central
    // record per entry, each carrying the name once) are the archive's only overhead.
    let names: u64 = archive.entries().iter().map(|e| e.name.len() as u64).sum();
    let entries = archive.entries().len() as u64;
    let expected = 80 + 56 * entries + names + (30 + 46) * entries + 2 * names + 22;
    let overhead = archive_bytes.len() as u64 - loose;
    assert!(
        overhead <= expected + 1024,
        "overhead {overhead} bytes for {entries} entries, the ZIP-side layout expects {expected}"
    );
    assert!(sf_pack::has_zip_directory(&archive_bytes));
}

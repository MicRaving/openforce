// SPDX-License-Identifier: GPL-3.0-or-later
//! Dev-time corpus readers shared by this crate's examples.
//!
//! The examples here are instruments, not shipped code: they read the installation in place,
//! write nothing, and are built with the crate's `dev-dependencies` (`sf-io` for the PAK
//! reader). Everything they read is bounded: the number of archives, entries, chunks, bytes and
//! directory levels has a ceiling, so a pathological archive or a symlink loop is a refusal in
//! the instrument rather than an unbounded loop (`AGENTS.md`, rule "No panics on input").

#![allow(dead_code)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Archives one install may contribute.
pub const MAX_PAKS: usize = 4096;
/// Stored entries one archive may be walked for.
pub const MAX_ENTRIES_PER_ARCHIVE: usize = 200_000;
/// Distinct compiled chunks one census reads.
pub const MAX_CHUNKS: usize = 20_000;
/// Bytes one stored chunk may have before it is skipped as unreadable.
pub const MAX_CHUNK_BYTES: usize = 64 * 1024 * 1024;
/// Directory levels the walk descends (a guard against a symlink loop, not a corpus fact).
pub const MAX_DIR_DEPTH: usize = 16;

/// The install root: `%SPELLFORCE_INSTALL%`, else the tree this machine carries.
pub fn install_root() -> PathBuf {
    match std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard"),
    }
}

/// The Lua source corpus: `%SPELLFORCE_LUA%`, else the tree this machine carries.
pub fn source_root() -> PathBuf {
    match std::env::var_os("SPELLFORCE_LUA").filter(|v| !v.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => PathBuf::from(r"D:\spellforce_reconstruction\game_data\lua_sources"),
    }
}

/// Every `.pak` under `root`, sorted. Bounded by [`MAX_PAKS`].
pub fn collect_paks(root: &Path) -> Vec<PathBuf> {
    let mut paks: Vec<PathBuf> = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_DIR_DEPTH {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if paks.len() >= MAX_PAKS {
                break;
            }
            let path = entry.path();
            if path.is_dir() {
                stack.push((path, depth.saturating_add(1)));
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("pak"))
                .unwrap_or(false)
            {
                paks.push(path);
            }
        }
    }
    sf_io::pak::sort_mount_order(&mut paks);
    paks
}

/// The distinct compiled chunks an install ships.
pub struct Corpus {
    /// `case-folded stored path -> bytes`, sorted by path.
    pub chunks: Vec<(String, Vec<u8>)>,
    /// Stored `.lua` entries that are text, not a compiled dump.
    pub source_entries: usize,
    /// Archives or entries that could not be read.
    pub unreadable: usize,
}

/// Read every distinct compiled chunk, the way the load census (`sfkit verify luac`) does.
pub fn collect_chunks(root: &Path) -> Corpus {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut corpus = Corpus {
        chunks: Vec::new(),
        source_entries: 0,
        unreadable: 0,
    };
    for pak in collect_paks(root) {
        if corpus.chunks.len() >= MAX_CHUNKS {
            break;
        }
        let Ok(bytes) = std::fs::read(&pak) else {
            corpus.unreadable = corpus.unreadable.saturating_add(1);
            continue;
        };
        let Ok(archive) = sf_io::pak::PakArchive::parse(&bytes) else {
            corpus.unreadable = corpus.unreadable.saturating_add(1);
            continue;
        };
        for entry in archive.entries().iter().take(MAX_ENTRIES_PER_ARCHIVE) {
            if corpus.chunks.len() >= MAX_CHUNKS {
                break;
            }
            let stored = entry.full_path();
            if !stored.to_ascii_lowercase().ends_with(".lua") {
                continue;
            }
            let key = stored.to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            let Ok(data) = archive.read(entry) else {
                corpus.unreadable = corpus.unreadable.saturating_add(1);
                continue;
            };
            if data.len() > MAX_CHUNK_BYTES {
                corpus.unreadable = corpus.unreadable.saturating_add(1);
                continue;
            }
            if data.len() >= 5 && data[..5] == [0x1b, 0x4c, 0x75, 0x61, 0x40] {
                corpus.chunks.push((key, data.to_vec()));
            } else {
                corpus.source_entries = corpus.source_entries.saturating_add(1);
            }
        }
    }
    corpus.chunks.sort_by(|a, b| a.0.cmp(&b.0));
    corpus
}

/// The names a freshly installed standard library defines.
///
/// Read from a real `State` rather than from a list, so the set can never drift from
/// `sf_lua::stdlib::install`.
pub fn stdlib_names() -> BTreeSet<String> {
    sf_script::host_scan::stdlib_names()
}

/// The deepest compiled chunk nesting the scanners descend (a guard, not a corpus fact).
pub const MAX_PROTO_DEPTH: usize = 128;

/// Every instruction word in a proto tree, with the nesting bound.
pub fn count_words(proto: &sf_lua::BcProto) -> u64 {
    sf_script::host_scan::count_words(proto)
}

/// The globals a proto tree reads and writes, with the occurrence count per read name.
pub fn scan_globals(
    proto: &sf_lua::BcProto,
    reads: &mut std::collections::BTreeMap<String, u32>,
    writes: &mut std::collections::BTreeSet<String>,
) {
    sf_script::host_scan::scan_globals(proto, reads, writes)
}

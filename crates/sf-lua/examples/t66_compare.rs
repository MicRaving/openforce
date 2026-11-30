// SPDX-License-Identifier: GPL-3.0-or-later
//! T6.6b equivalence probe: compile loose sources with the 32-bit reference `luac -s`
//! and compare byte-for-byte against the same-path PAK bytecode entries. A match proves
//! the shipped bytecode is exactly this stripped dump format compiled from these exact
//! sources, which decides what the runtime must load.
//!
//! Usage: `run --example t66_compare -- <pak-name> <sample-count>`; the toolchain and
//! bin paths default to this tree's pins.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let pak_filter = args.next();
    let sample_count: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(30);

    let install = std::env::var("SPELLFORCE_INSTALL")
        .unwrap_or_else(|_| r"D:\spellforce_reconstruction\game_data\gamefiles_shard".into());
    let lua_root = PathBuf::from(r"D:\spellforce_reconstruction\game_data\lua_sources");
    let luac = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
        .join(r"Temp\opencode\lua40ref\bin\luac.exe");
    let work = std::env::temp_dir().join("t66_work");
    std::fs::create_dir_all(&work).unwrap_or_else(|e| panic!("create {work:?}: {e}"));

    // Map each loose source by its stored-style path (`dir\name`, case-folded).
    let mut loose: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut stack = vec![lua_root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {dir:?}: {e}")) {
            let entry = entry.unwrap_or_else(|e| panic!("entry {dir:?}: {e}"));
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("lua"))
                .unwrap_or(false)
            {
                let rel = path.strip_prefix(&lua_root).unwrap_or(&path);
                loose.insert(
                    rel.to_string_lossy()
                        .replace('/', "\\")
                        .to_ascii_lowercase(),
                    path,
                );
            }
        }
    }

    // Walk the PAKs, collect (stored path, pak) pairs, filter, sample.
    let mut paks = Vec::new();
    let mut dir_stack = vec![PathBuf::from(&install)];
    while let Some(dir) = dir_stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {dir:?}: {e}")) {
            let path = entry.unwrap_or_else(|e| panic!("entry: {e}")).path();
            if path.is_dir() {
                dir_stack.push(path);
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
    paks.sort();

    let mut candidates: Vec<(PathBuf, String, PathBuf)> = Vec::new(); // (pak, stored path, loose path)
    for pak in &paks {
        let name = pak
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("?")
            .to_string();
        if let Some(f) = &pak_filter {
            if !name.contains(f.as_str()) {
                continue;
            }
        }
        let bytes = std::fs::read(pak).unwrap_or_else(|e| panic!("read {pak:?}: {e}"));
        let archive =
            sf_io::pak::PakArchive::parse(&bytes).unwrap_or_else(|e| panic!("parse {pak:?}: {e}"));
        for entry in archive.entries() {
            let stored = entry.full_path().to_ascii_lowercase();
            if let Some(src) = loose.get(&stored) {
                candidates.push((pak.clone(), entry.full_path(), src.clone()));
            }
        }
    }

    // Deterministic sample: every k-th.
    println!("candidates={}", candidates.len());
    if candidates.is_empty() {
        return;
    }
    if let Some((pak, stored, src)) = candidates.first() {
        println!("first: {} {:?} {:?}", pak.display(), stored, src.display());
    }
    let step = candidates.len().max(1) / sample_count.max(1);
    let mut seen: std::collections::BTreeMap<String, ()> = std::collections::BTreeMap::new();
    let mut matched = 0usize;
    let mut mismatched = 0usize;
    let mut luac_failed = 0usize;
    let mut offf = Vec::new();
    for (i, (pak, stored, src)) in candidates.iter().enumerate() {
        if !seen.contains_key(stored.as_str()) {
            seen.insert(stored.clone(), ());
        } else {
            continue; // dedupe shard copies: one comparison per stored path
        }
        if step > 1 && i % step != 0 {
            continue;
        }
        if matched + mismatched + luac_failed >= sample_count {
            break;
        }
        let out = work.join(format!("c{:04}.luac", matched + mismatched + luac_failed));
        let status = std::process::Command::new(&luac)
            .arg("-s")
            .arg("-o")
            .arg(&out)
            .arg(src)
            .status()
            .unwrap_or_else(|e| panic!("spawn luac: {e}"));
        if !status.success() {
            luac_failed += 1;
            offf.push(format!("luac failed: {} {:?}", src.display(), stored));
            continue;
        }
        let compiled = std::fs::read(&out).unwrap_or_else(|e| panic!("read {out:?}: {e}"));
        let _ = std::fs::remove_file(&out);
        let bytes = std::fs::read(pak).unwrap_or_else(|e| panic!("read {pak:?}: {e}"));
        let archive =
            sf_io::pak::PakArchive::parse(&bytes).unwrap_or_else(|e| panic!("parse {pak:?}: {e}"));
        let entry = archive
            .find(stored)
            .unwrap_or_else(|| panic!("{pak:?}: entry {stored} vanished"));
        let shipped = archive.read(&entry).unwrap_or_else(|e| panic!("read: {e}"));
        if compiled == shipped {
            matched += 1;
        } else {
            // Keep the head diff length for diagnosis.
            let common = compiled.len().min(shipped.len());
            let mut first = common;
            for (i, (a, b)) in compiled.iter().zip(shipped.iter()).enumerate() {
                if a != b {
                    first = i;
                    break;
                }
            }
            mismatched += 1;
            offf.push(format!(
                "{}!{}: lens {} vs {}, first diff at {}",
                pak.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                stored,
                compiled.len(),
                shipped.len(),
                first
            ));
        }
    }

    println!(
        "compared={} matched={} mismatched={} luac_failures={} (one comparison per distinct stored path)",
        matched + mismatched + luac_failed,
        matched,
        mismatched,
        luac_failed
    );
    for m in &offf {
        println!("  {m}");
    }
}

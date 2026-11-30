// SPDX-License-Identifier: GPL-3.0-or-later
//! One-off T6.6 measurement: census the compiled-Lua-4.0 bytecode population in the
//! install's PAKs, and print the schema fields of a few sample entries. This is the
//! "compiled-bytecode decision" evidence (WP-06 T6.6) — run directly, results go into
//! the evidence ledger.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;

fn main() {
    let install = std::env::var("SPELLFORCE_INSTALL")
        .unwrap_or_else(|_| r"D:\spellforce_reconstruction\game_data\gamefiles_shard".into());
    let mut paks: Vec<PathBuf> = Vec::new();
    let mut stack = vec![PathBuf::from(&install)];
    while let Some(dir) = stack.pop() {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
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
    }
    paks.sort();

    let mut total_lua = 0usize;
    let mut compiled = 0usize;
    let mut other = 0usize;
    let mut unreadable = 0usize;
    let mut distinct: std::collections::BTreeMap<String, bool> = std::collections::BTreeMap::new();
    let mut source_paths: Vec<String> = Vec::new();
    let mut pak_names: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut first_compiled: Option<(String, Vec<u8>)> = None;
    for pak in &paks {
        let bytes = match std::fs::read(pak) {
            Ok(b) => b,
            Err(_) => {
                unreadable += 1;
                continue;
            }
        };
        let archive = match sf_io::pak::PakArchive::parse(&bytes) {
            Ok(a) => a,
            Err(_) => {
                unreadable += 1;
                continue;
            }
        };
        let pak_name = pak
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("?")
            .to_string();
        for entry in archive.entries() {
            let path = entry.full_path();
            if !path.to_ascii_lowercase().ends_with(".lua") {
                continue;
            }
            total_lua += 1;
            *pak_names.entry(pak_name.clone()).or_insert(0) += 1;
            let data = match archive.read(&entry) {
                Ok(d) => d,
                Err(_) => {
                    unreadable += 1;
                    continue;
                }
            };
            let is_compiled = data.len() >= 5 && data[..5] == [0x1b, 0x4c, 0x75, 0x61, 0x40];
            let path_key = path.to_ascii_lowercase();
            distinct.insert(path_key, is_compiled);
            if is_compiled {
                compiled += 1;
                if first_compiled.is_none() {
                    first_compiled = Some((
                        format!("{}!{}", pak.display(), path),
                        data[..data.len().min(96)].to_vec(),
                    ));
                }
            } else {
                other += 1;
                source_paths.push(format!(
                    "{}!{}",
                    pak.file_name().unwrap_or_default().to_string_lossy(),
                    path
                ));
            }
        }
    }
    let distinct_compiled = distinct.values().filter(|b| **b).count();
    let distinct_total = distinct.len();

    println!("paks={}", paks.len());
    println!(
        "pak .lua entries total={} compiled={} source={} read_failures={}",
        total_lua, compiled, other, unreadable
    );
    println!(
        "distinct stored paths: total={} compiled={}",
        distinct_total, distinct_compiled
    );
    println!("per-pak .lua counts:");
    for (name, n) in &pak_names {
        println!("  {name}: {n}");
    }
    for p in &source_paths {
        println!("source entry: {p}");
    }

    // Coverage gap: how many distinct stored paths have a same-suffix loose source under
    // lua_sources? This is what decides a bare "load loose sources" strategy.
    let lua_root = std::path::PathBuf::from(r"D:\spellforce_reconstruction\game_data\lua_sources");
    let mut loose: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut stack2 = vec![lua_root.clone()];
    while let Some(dir) = stack2.pop() {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack2.push(path);
                } else if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("lua"))
                    .unwrap_or(false)
                {
                    let rel = path.strip_prefix(&lua_root).unwrap_or(&path);
                    let key = rel.to_string_lossy().replace('\\', "/");
                    *loose.entry(key.to_ascii_lowercase()).or_insert(0) += 1;
                }
            }
        }
    }
    println!(
        "loose sources: {} files ({} distinct case-folded)",
        loose.values().sum::<usize>(),
        loose.len()
    );
    let mut covered = 0usize;
    let mut missing: Vec<String> = Vec::new();
    for path in distinct.keys() {
        let normalized = path.replace('\\', "/");
        if loose.contains_key(&normalized) {
            covered += 1;
        } else {
            missing.push(path.clone());
        }
    }
    println!("distinct PAK script paths covered by a loose source: {covered} / {distinct_total}");
    let shown = missing.iter().take(12);
    for m in shown {
        println!("  NOT covered: {m}");
    }
    if let Some((label, head)) = first_compiled {
        println!("sample first 96 B of {}", label);
        for chunk in head.chunks(16) {
            let hex: String = chunk
                .iter()
                .map(|b| format!("{:02x} ", b))
                .collect::<String>();
            let text: String = chunk
                .iter()
                .map(|b| {
                    if b.is_ascii_graphic() || *b == b' ' {
                        char::from(*b)
                    } else {
                        '.'
                    }
                })
                .collect();
            println!("  {:<48} {}", hex, text);
        }
    }
}

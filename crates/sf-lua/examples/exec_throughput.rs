// SPDX-License-Identifier: GPL-3.0-or-later
//! A machine-specific throughput observation for the bytecode executor on the *real* shipped
//! scripts (not a synthetic loop). R-axis figure per `docs/PARITY.md` §6.1: this is a
//! dev-machine observation, **not a budget**, and it is not comparable across profiles.
//!
//! Run in release and quote the profile:
//!   `cargo run --release -p sf-lua --example exec_throughput`
//!
//! Two figures:
//!   * the whole shipped corpus, executed chunk by chunk (the load-time workload), reporting
//!     total executed instructions per second of *execution* (undump and state setup are
//!     outside the timer);
//!   * the busiest single shipped chunk, run many times, reporting its own instructions/s.
//!
//! The standard library is installed outside the per-run timer too.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn budget() -> u64 {
    std::env::var("SF_CENSUS_BUDGET")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5_000_000)
}

fn collect_chunks(install: &Path) -> Vec<(String, Vec<u8>)> {
    let mut paks: Vec<PathBuf> = Vec::new();
    let mut stack = vec![install.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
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
    paks.sort();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut chunks: Vec<(String, Vec<u8>)> = Vec::new();
    for pak in &paks {
        let Ok(bytes) = std::fs::read(pak) else {
            continue;
        };
        let Ok(archive) = sf_io::pak::PakArchive::parse(&bytes) else {
            continue;
        };
        for entry in archive.entries() {
            let stored = entry.full_path();
            if !stored.to_ascii_lowercase().ends_with(".lua") {
                continue;
            }
            let key = stored.to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            let Ok(data) = archive.read(&entry) else {
                continue;
            };
            if data.len() >= 5 && data[..5] == [0x1b, 0x4c, 0x75, 0x61, 0x40] {
                chunks.push((key, data.to_vec()));
            }
        }
    }
    chunks.sort_by(|a, b| a.0.cmp(&b.0));
    chunks
}

fn main() {
    let install = std::env::var("SPELLFORCE_INSTALL")
        .unwrap_or_else(|_| r"D:\spellforce_reconstruction\game_data\gamefiles_shard".into());
    let install = PathBuf::from(install);
    if !install.is_dir() {
        println!(
            "skip: install root {} is absent (set SPELLFORCE_INSTALL)",
            install.display()
        );
        return;
    }
    let b = budget();
    let chunks = collect_chunks(&install);

    // Whole-corpus pass: time only the execution, not the undump or the install.
    let mut total_steps: u64 = 0;
    let mut exec_time = 0.0f64;
    let mut executed = 0usize;
    let mut busiest: Option<(String, u64)> = None;
    for (key, bytes) in &chunks {
        let Ok(proto) = sf_lua::undump("chunk", bytes) else {
            continue;
        };
        let mut st = sf_lua::State::new();
        sf_lua::install(&mut st);
        st.set_step_budget(Some(b));
        let closure = sf_lua::bytecode::chunk_value(proto);
        let t = Instant::now();
        let r = sf_lua::call_value(&mut st, &closure, Vec::new());
        let dt = t.elapsed().as_secs_f64();
        if r.is_ok() {
            let steps = st.steps();
            total_steps += steps;
            exec_time += dt;
            executed += 1;
            if busiest.as_ref().map(|(_, s)| steps > *s).unwrap_or(true) {
                busiest = Some((key.clone(), steps));
            }
        }
    }
    println!(
        "profile: {}; budget {b}; population {} shipped compiled chunks",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        chunks.len()
    );
    println!(
        "corpus pass: {executed} chunks ran to completion, {total_steps} instructions in \
         {exec_time:.3} s of execution -> {:.2} M instructions/s ({:.0} chunks/s)",
        total_steps as f64 / exec_time / 1e6,
        executed as f64 / exec_time
    );

    // The busiest single shipped chunk, repeated: a stable single-script figure.
    if let Some((key, steps)) = busiest {
        let Some(bytes) = chunks.iter().find(|(k, _)| *k == key).map(|(_, b)| b) else {
            return;
        };
        let proto = sf_lua::undump("chunk", bytes).expect("busiest chunk undumps");
        const RUNS: usize = 50;
        let mut best = f64::INFINITY;
        for _ in 0..RUNS {
            let mut st = sf_lua::State::new();
            sf_lua::install(&mut st);
            st.set_step_budget(Some(b));
            let closure = sf_lua::bytecode::chunk_value(proto.clone());
            let t = Instant::now();
            sf_lua::call_value(&mut st, &closure, Vec::new()).expect("busiest chunk runs");
            let dt = t.elapsed().as_secs_f64();
            if dt < best {
                best = dt;
            }
        }
        println!(
            "busiest chunk `{key}': {steps} instructions, best of {RUNS} runs {:.4} ms -> \
             {:.2} M instructions/s",
            best * 1e3,
            steps as f64 / best / 1e6
        );
    }
}

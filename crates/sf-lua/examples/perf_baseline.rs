// SPDX-License-Identifier: GPL-3.0-or-later
//! T6.5's baseline: what one script iteration costs in each of our two engines.
//!
//! The workpackage's other half - "a script dispatch budget for hundreds of actors" - needs
//! the simulation (WP-09) to exist before there is anything to budget. What can be measured
//! now, honestly, is the per-iteration cost of the two engines on one representative
//! workload, so the later budget has a floor rather than a guess.
//!
//! Run it in both profiles and quote which one:
//!   `cargo run -p sf-lua --example perf_baseline`
//!   `cargo run --release -p sf-lua --example perf_baseline`
//!
//! The workload is a numeric `for` loop with three arithmetic operations and one table
//! store per iteration - the shape the shipped gameplay scripts spend their time in.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::time::Instant;

/// The workload: `ITERATIONS` loop bodies, each with arithmetic and a table write.
const SOURCE: &str = "\
local t = {}
local s = 0
for i = 1, 200000 do
  s = s + i * 2 - 1
  t[mod(i, 64) + 1] = s
end
print(s)
";

const ITERATIONS: f64 = 200_000.0;
const RUNS: usize = 5;

/// Where the reference build lives, for compiling the workload. `SF_LUA40_BIN`, else the
/// pinned dev path, else `None` (source-only measurement).
fn reference_luac() -> Option<std::path::PathBuf> {
    let candidates: Vec<std::path::PathBuf> = match std::env::var_os("SF_LUA40_BIN") {
        Some(dir) => vec![std::path::PathBuf::from(dir).join("luac.exe")],
        None => {
            vec![
                std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                    .join(r"Temp\opencode\lua40ref\bin\luac.exe"),
            ]
        }
    };
    candidates.into_iter().find(|p| p.is_file())
}

fn compiled_workload(luac: &std::path::Path) -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join("sf-lua-perf");
    std::fs::create_dir_all(&dir).ok()?;
    let src = dir.join("workload.lua");
    let out = dir.join("workload.luac");
    std::fs::write(&src, SOURCE).ok()?;
    let status = std::process::Command::new(luac)
        .arg("-s")
        .arg("-o")
        .arg(&out)
        .arg(&src)
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    let bytes = std::fs::read(&out).ok()?;
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&out);
    Some(bytes)
}

fn time_bytecode(bytes: &[u8], runs: usize) -> f64 {
    let mut best = f64::INFINITY;
    for _ in 0..runs {
        let mut st = sf_lua::State::new();
        sf_lua::install(&mut st);
        let started = Instant::now();
        sf_lua::run_bytecode(&mut st, "file `workload.luac'", bytes).expect("workload runs");
        let elapsed = started.elapsed().as_secs_f64();
        if elapsed < best {
            best = elapsed;
        }
    }
    best
}

fn time_source(src: &str, runs: usize) -> f64 {
    let mut best = f64::INFINITY;
    for _ in 0..runs {
        let mut st = sf_lua::State::new();
        sf_lua::install(&mut st);
        let started = Instant::now();
        sf_lua::run(&mut st, "file `workload.lua'", src.as_bytes()).expect("workload runs");
        let elapsed = started.elapsed().as_secs_f64();
        if elapsed < best {
            best = elapsed;
        }
    }
    best
}

fn main() {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    println!(
        "workload: {ITERATIONS:.0} iterations, 3 arithmetic ops and 1 table store each; \
         best of {RUNS} runs; {profile} profile; parsing/undumping excluded from the timer"
    );

    let source_time = time_source(SOURCE, RUNS);
    println!(
        "tree-walker (source): {:.4} s -> {:.2} M iterations/s",
        source_time,
        ITERATIONS / source_time / 1e6
    );

    match reference_luac() {
        Some(luac) => match compiled_workload(&luac) {
            Some(bytes) => {
                let bytecode_time = time_bytecode(&bytes, RUNS);
                println!(
                    "bytecode machine:    {:.4} s -> {:.2} M iterations/s",
                    bytecode_time,
                    ITERATIONS / bytecode_time / 1e6
                );
                println!(
                    "ratio (tree-walker / bytecode): {:.2}x",
                    source_time / bytecode_time
                );
            }
            None => println!("bytecode machine:    skipped (luac could not compile the workload)"),
        },
        None => println!("bytecode machine:    skipped (no reference luac; set SF_LUA40_BIN)"),
    }
}

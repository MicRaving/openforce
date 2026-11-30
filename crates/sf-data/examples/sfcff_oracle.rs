// SPDX-License-Identifier: GPL-3.0-or-later
//! The `SFCFF.exe` oracle instrument (open item **E-19**).
//!
//! Runs the official CFF tool over the whole database in a scratch directory, parses its XML,
//! and diffs it against our reader field by field. Writes the full report as JSON into the run
//! directory (never into the repository or the installation) and prints a digest.
//!
//! ```text
//! SPELLFORCE_INSTALL=..\game_data\gamefiles_shard cargo run -p sf-data --example sfcff_oracle
//! cargo run -p sf-data --example sfcff_oracle -- --install ..\game_data\gamefiles_shard \
//!     --run-dir C:\Users\me\AppData\Local\Temp\openforce-sfcff-oracle
//! ```
//!
//! `--json <path>` writes the report somewhere else; `--all` prints every chunk, not just the
//! ones with a disagreement.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_data::oracle::{self, ChunkComparison, FieldStatus, OracleConfig};
use sf_data::Database;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut install: Option<PathBuf> = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from);
    let mut run_dir: Option<PathBuf> = None;
    let mut json: Option<PathBuf> = None;
    let mut all = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--install" => install = args.next().map(PathBuf::from),
            "--run-dir" => run_dir = args.next().map(PathBuf::from),
            "--json" => json = args.next().map(PathBuf::from),
            "--all" => all = true,
            "-h" | "--help" => {
                println!("sfcff_oracle [--install DIR] [--run-dir DIR] [--json PATH] [--all]");
                return Ok(());
            }
            other => eprintln!("ignoring unknown argument {other}"),
        }
    }

    let install = install.ok_or("set SPELLFORCE_INSTALL or pass --install")?;
    let run_dir = run_dir.unwrap_or_else(oracle::default_run_dir);
    let cfg = OracleConfig::from_install(&install, run_dir.clone());
    if !cfg.is_available() {
        return Err(format!(
            "the oracle is absent: need {} and {}",
            cfg.tool_dir.join("SFCFF.exe").display(),
            cfg.cff.display()
        )
        .into());
    }

    let db = Database::load(&cfg.cff)?;
    let report = oracle::run(&cfg, &db)?;

    println!("{}", report.headline());
    println!(
        "oracle chunks not in our map: {:?}; our chunks the oracle did not emit: {:?}",
        report.oracle_not_in_our_map(),
        report.our_not_in_oracle()
    );
    for chunk in &report.chunks {
        let interesting = all
            || chunk.record_count_differs()
            || chunk.mismatches() > 0
            || !chunk.name_diffs().is_empty()
            || chunk
                .fields
                .iter()
                .any(|f| f.status == FieldStatus::OracleOnly);
        if interesting {
            print!("{}", oracle::describe_chunk(chunk));
        }
    }
    let renamed: Vec<String> = report
        .chunks
        .iter()
        .flat_map(ChunkComparison::name_diffs)
        .map(|(oracle, ours)| format!("{oracle} <- {ours}"))
        .collect();
    println!("renames ({}):", renamed.len());
    for r in &renamed {
        println!("  {r}");
    }

    let path = json.unwrap_or_else(|| run_dir.join("oracle-report.json"));
    std::fs::write(&path, serde_json::to_string_pretty(&report)?)?;
    println!("report: {}", path.display());
    Ok(())
}

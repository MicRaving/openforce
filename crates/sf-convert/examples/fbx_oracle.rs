// SPDX-License-Identifier: GPL-3.0-or-later
//! The official `SF1_tool_fbx_io.exe` mesh oracle instrument (`docs/FORMATS.md` §13).
//!
//! Runs the retail installation's FBX converter over a **sample** of the `.msb` corpus in a
//! scratch directory, reads the FBX it writes, and compares the four quantities that survive the
//! tool's own quantisation and deduplication — submesh count, triangle count, material count and
//! bounding box — against our reader. Writes the full report as JSON into the run directory
//! (never into the repository or the installation) and prints a digest.
//!
//! ```text
//! SPELLFORCE_INSTALL=..\game_data\gamefiles_shard SPELLFORCE_CORPUS=..\game_data\unpacked \
//!     cargo run -p sf-convert --example fbx_oracle
//! cargo run -p sf-convert --example fbx_oracle -- --install DIR --corpus DIR \
//!     --run-dir C:\Users\me\AppData\Local\Temp\openforce-fbx-oracle --per-family 20
//! ```
//!
//! `--positive-control` prints the deliberate *wrong* comparison (raw vertex counts) so the
//! instrument's non-vacuity is visible: the tool deduplicates, so that count must disagree.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_convert::oracle::{self, describe_mismatch, OracleConfig};
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut install: Option<PathBuf> = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from);
    let mut corpus: Option<PathBuf> = std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from);
    let mut run_dir: Option<PathBuf> = None;
    let mut json: Option<PathBuf> = None;
    let mut per_family = 12usize;
    let mut positive_control = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--install" => install = args.next().map(PathBuf::from),
            "--corpus" => corpus = args.next().map(PathBuf::from),
            "--run-dir" => run_dir = args.next().map(PathBuf::from),
            "--json" => json = args.next().map(PathBuf::from),
            "--per-family" => {
                if let Some(n) = args.next().and_then(|s| s.parse().ok()) {
                    per_family = n;
                }
            }
            "--positive-control" => positive_control = true,
            "-h" | "--help" => {
                println!(
                    "fbx_oracle [--install DIR] [--corpus DIR] [--run-dir DIR] [--json PATH] \
                     [--per-family N] [--positive-control]"
                );
                return Ok(());
            }
            other => eprintln!("ignoring unknown argument {other}"),
        }
    }

    let install = install.ok_or("set SPELLFORCE_INSTALL or pass --install")?;
    let corpus = corpus.ok_or("set SPELLFORCE_CORPUS or pass --corpus")?;
    let run_dir = run_dir.unwrap_or_else(oracle::default_run_dir);
    let mut cfg = OracleConfig::from_install(&install, &corpus, run_dir.clone());
    cfg.per_family = per_family;
    if !cfg.is_available() {
        return Err(format!(
            "the oracle is absent: need {} and {}/mesh + /skinning",
            cfg.tool.display(),
            cfg.corpus.display()
        )
        .into());
    }

    let report = oracle::run(&cfg)?;
    println!("{}", report.headline());
    println!(
        "  crashed {} · no output {} · source errors {} · unusable bbox {} (the tool's corrupt \
         skinned exports)",
        report.crashed(),
        report.no_output(),
        report.source_errors(),
        report.bbox_unusable()
    );
    println!(
        "  compared: {} submeshes, {} triangles, {} materials over {} meshes; max bbox delta {} \
         (tolerance {})",
        report.submeshes_compared(),
        report.triangles_compared(),
        report.materials_compared(),
        report.meshes_compared(),
        report.max_bbox_delta(),
        oracle::BBOX_TOLERANCE
    );
    for o in &report.outcomes {
        if let Some(line) = describe_mismatch(o) {
            println!("  MISMATCH {line}");
        }
    }
    if positive_control {
        println!(
            "positive control (raw vertex counts, which must NOT agree): {} of {} compared meshes \
             differ (the tool deduplicates)",
            report.vertex_count_mismatches(),
            report.meshes_compared()
        );
        for o in &report.outcomes {
            if o.status == oracle::MeshStatus::Compared && !o.vertex_count_control_ok {
                println!(
                    "  dedup {} [{}]: ours {} vs tool {}",
                    o.name,
                    o.family.label(),
                    o.source_vertices,
                    o.fbx_vertices.unwrap_or(0)
                );
            }
        }
    }
    println!("tool log (last invocation):");
    for line in &report.tool_log {
        println!("  {line}");
    }

    let path = json.unwrap_or_else(|| run_dir.join("fbx-oracle-report.json"));
    std::fs::write(&path, serde_json::to_string_pretty(&report)?)?;
    println!("report: {}", path.display());
    Ok(())
}

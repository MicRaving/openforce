// SPDX-License-Identifier: GPL-3.0-or-later
//! The **official-tool mesh oracle census** (`docs/FORMATS.md` §13).
//!
//! Runs the retail installation's `SF1_tool_fbx_io.exe` over a sample of the `.msb` corpus in a
//! scratch directory and pins the comparison against our reader: the tool's own quantisation
//! (~0.001) and deduplication mean only **submesh / triangle / material counts and bounding
//! boxes** are comparable — never a raw vertex count, which is the deliberate positive control
//! here. The tool's limits (a reproducible crash, a corrupt skinned-mesh vertex array) are pinned
//! too, so a later reader change cannot quietly widen the sample past them.
//!
//! Every test **skips** when the tool or the corpus is absent (`AGENTS.md`, rule "Never commit game data").
//!
//! Read semantics of every count below: one run of the tool per sampled `.msb` in a scratch
//! directory, the FBX it writes read back by [`sf_convert::fbx`], and the four quantities diffed
//! against [`sf_assets::MsbDocument`].

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_convert::oracle::{self, describe_mismatch, Family, MeshStatus, OracleConfig, OracleReport};
use std::path::PathBuf;

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn install() -> Option<PathBuf> {
    env_dir("SPELLFORCE_INSTALL").or_else(|| {
        let p = PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard");
        p.is_dir().then_some(p)
    })
}

fn corpus() -> Option<PathBuf> {
    env_dir("SPELLFORCE_CORPUS").or_else(|| {
        let p = PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked");
        p.is_dir().then_some(p)
    })
}

/// One run at a time: several tests share the run directory, and two concurrent runs of the tool
/// would race over it.
fn run_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

/// The oracle report, built once per test binary.
fn report() -> Option<&'static OracleReport> {
    static REPORT: std::sync::OnceLock<Option<OracleReport>> = std::sync::OnceLock::new();
    REPORT
        .get_or_init(|| {
            let install = install()?;
            let corpus = corpus()?;
            let mut cfg = OracleConfig::from_install(&install, &corpus, oracle::default_run_dir());
            cfg.per_family = 20;
            if !cfg.is_available() {
                println!("skip: the official tool or the corpus is absent");
                return None;
            }
            let guard = run_lock().lock().unwrap_or_else(|e| e.into_inner());
            let report = oracle::run(&cfg).expect("the oracle runs");
            drop(guard);
            Some(report)
        })
        .as_ref()
}

macro_rules! needs_report {
    () => {
        match report() {
            Some(r) => r,
            None => return,
        }
    };
}

/// The headline: the tool describes every mesh it converts, and the four comparable quantities
/// agree; the tool's own limits are present and named.
#[test]
fn the_official_tool_agrees_with_our_reader_on_counts_and_boxes() {
    let report = needs_report!();

    // A wide floor on the sample size, so a truncated walk cannot pass as agreement.
    assert!(
        report.outcomes.len() >= 40,
        "sample too small: {} meshes",
        report.outcomes.len()
    );
    assert!(
        report.meshes_compared() >= 40,
        "too few meshes compared: {}",
        report.meshes_compared()
    );

    // The four comparable quantities. Submeshes and materials are the same tool number (one
    // `Material` object per source submesh); triangles are exact.
    assert_eq!(
        report.submesh_agreements(),
        report.meshes_compared(),
        "every converted mesh must agree on submesh count"
    );
    assert_eq!(
        report.triangle_agreements(),
        report.meshes_compared(),
        "every converted mesh must agree on triangle count"
    );
    assert_eq!(
        report.material_agreements(),
        report.meshes_compared(),
        "every converted mesh must agree on material count"
    );
    assert!(
        report.triangles_compared() >= 5_000,
        "triangles compared: {} (wide floor 5,000)",
        report.triangles_compared()
    );
    assert!(
        report.submeshes_compared() >= 40,
        "submeshes compared: {} (wide floor 40)",
        report.submeshes_compared()
    );

    // The bounding box, within the quantisation tolerance, wherever the tool's vertex array was
    // usable.
    assert!(
        report.bbox_checks() >= 20,
        "too few boxes compared: {}",
        report.bbox_checks()
    );
    assert_eq!(
        report.bbox_agreements(),
        report.bbox_checks(),
        "every usable box must agree within tolerance"
    );
    assert!(
        report.max_bbox_delta() <= oracle::BBOX_TOLERANCE,
        "max box delta {} exceeds the tolerance {}",
        report.max_bbox_delta(),
        oracle::BBOX_TOLERANCE
    );

    // No mismatch line at all.
    let mismatches: Vec<String> = report
        .outcomes
        .iter()
        .filter_map(describe_mismatch)
        .collect();
    assert!(
        mismatches.is_empty(),
        "the tool disagrees with our reader: {mismatches:#?}"
    );

    // The sample spans all four families (`docs/FORMATS.md` §8, §10).
    for family in [
        Family::Static,
        Family::Terrain,
        Family::Ui,
        Family::Skinning,
    ] {
        assert!(
            report.outcomes.iter().any(|o| o.family == family),
            "the sample does not cover the {} family",
            family.label()
        );
    }

    // The tool's own limits, pinned so a later reader change cannot hide them.
    assert!(
        report.crashed() >= 1,
        "the tool is expected to crash on at least one valid mesh; none did"
    );
    assert!(
        report.bbox_unusable() >= 1,
        "the tool's corrupt skinned-mesh export is expected in the sample; none was seen"
    );

    // Read semantics for the report.
    println!("{}", report.headline());
    println!(
        "read semantics: {} meshes sampled (per_family 20 + 2 goldens), {} converted; the tool \
         quantises positions (~0.001) and deduplicates vertices, so only submesh/triangle/\
         material counts and bounding boxes are compared",
        report.outcomes.len(),
        report.meshes_compared()
    );
}

/// The tool's documented limits: a reproducible crash, and a corrupt vertex array for the
/// `skinning\b20\*.msb` sidecars (which are `.msb2` skin files renamed, and which the tool
/// mishandles as meshes). Named so the census cannot silently lose them.
#[test]
fn the_tools_limits_are_named() {
    let report = needs_report!();

    let crashed: Vec<(&str, Option<i32>)> = report
        .outcomes
        .iter()
        .filter(|o| o.status == MeshStatus::ToolCrashed)
        .map(|o| (o.name.as_str(), o.exit_code))
        .collect();
    assert!(
        !crashed.is_empty(),
        "the tool crashed on no sampled mesh; expected at least one"
    );
    for (name, code) in &crashed {
        // 0xC0000409 (STATUS_STACK_BUFFER_OVERRUN / __fastfail) is what the tool returns here.
        println!("tool crash: {name} exit {code:?}");
    }

    let unusable: Vec<&str> = report
        .outcomes
        .iter()
        .filter(|o| o.status == MeshStatus::Compared && o.bbox_ok.is_none())
        .map(|o| o.name.as_str())
        .collect();
    assert!(
        !unusable.is_empty(),
        "no skinned mesh produced an unusable vertex array; the tool's limit moved"
    );
    for name in unusable.iter().take(3) {
        println!("unusable vertex array: {name}");
    }
    // Every unusable box is a `skinning\` mesh, not a `mesh\` mesh: the defect is family-specific.
    for o in &report.outcomes {
        if o.status == MeshStatus::Compared && o.bbox_ok.is_none() {
            assert_eq!(
                o.family,
                Family::Skinning,
                "{} produced an unusable box outside the skinning family",
                o.name
            );
        }
    }
}

/// **The positive control.** The instrument also compares the raw vertex count — the one thing
/// the tool's deduplication guarantees must *not* agree — and must report a mismatch. A run where
/// nothing disagrees would prove the comparison is vacuous (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
#[test]
fn the_raw_vertex_count_control_reports_the_dedup_it_must_not_agree_on() {
    let report = needs_report!();
    assert!(
        report.vertex_count_mismatches() >= 1,
        "the raw vertex count agreed everywhere: the instrument is not discriminating"
    );

    // A named, deterministic case: `building_darkelf_arcanum.msb` has 2,043 source vertices and
    // the tool exports 1,391 (deduplicated) — and the four comparable quantities still agree.
    let arcanum = report
        .outcomes
        .iter()
        .find(|o| o.name == "building_darkelf_arcanum.msb")
        .expect("the sample always includes the arcanum golden");
    assert_eq!(arcanum.status, MeshStatus::Compared);
    assert_eq!(arcanum.source_vertices, 2_043);
    assert_eq!(arcanum.fbx_vertices, Some(1_391));
    assert!(
        !arcanum.vertex_count_control_ok,
        "the raw counts must differ (the tool deduplicates)"
    );
    assert!(arcanum.counts_ok(), "the four comparable quantities agree");
    assert_eq!(arcanum.bbox_ok, Some(true), "and the box agrees");
}

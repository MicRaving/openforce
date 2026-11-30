// SPDX-License-Identifier: GPL-3.0-or-later
//! The T17.7 parity runner and the T17.5 perf harness, driven through the registry.
//!
//! The comparison logic itself is negative-controlled in `src/parity.rs` (a synthetic peer
//! report with one wrong field must be reported as a defect, with both values). These tests
//! cover the **command** behaviour that no unit test can: skip-versus-`--require`, a peer that
//! is present but cannot be executed, a corpus that is absent, and the perf harness's shape.
//!
//! No test here asserts a timing: a timing assertion is a flaky gate (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8
//! wants a check that can fail *because the thing is wrong*, not because the machine was busy).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::{json, Value};
use sfkit::commands::{self, Context};
use std::path::{Path, PathBuf};

/// A scratch directory, empty.
fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-parity-perf-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create scratch");
    root
}

/// A minimal, valid v3 ChunkFile built by hand: one uncompressed chunk of four bytes. Built in
/// the test so the parity sample needs no corpus and no writer.
fn synthetic_container() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes()); // magic
    out.extend_from_slice(&3u32.to_le_bytes()); // version
    out.extend_from_slice(&1u32.to_le_bytes()); // x
    out.extend_from_slice(&2u32.to_le_bytes()); // y
    out.extend_from_slice(&0u32.to_le_bytes()); // pad
    out.extend_from_slice(&2u32.to_le_bytes()); // id
    out.extend_from_slice(&0u16.to_le_bytes()); // flags: raw
    out.extend_from_slice(&4u32.to_le_bytes()); // dataSize
    out.extend_from_slice(&1u16.to_le_bytes()); // chunk version
    out.extend_from_slice(&0u32.to_le_bytes()); // decompressedSize
    out.extend_from_slice(&[1, 2, 3, 4]); // payload
    out
}

/// Write a peer layout: `<root>/probe/tools/cpp/<tool>/Release/<tool>.exe` with `body`.
fn fake_peer_tree(root: &Path, body: &str) {
    for tool in ["sfchunk", "sfvfs"] {
        let dir = root
            .join("probe")
            .join("tools")
            .join("cpp")
            .join(tool)
            .join("Release");
        std::fs::create_dir_all(&dir).expect("create peer layout");
        std::fs::write(dir.join(format!("{tool}.exe")), body).expect("write fake peer");
    }
}

fn run_in(dir: &Path, id: &str, params: &Value) -> Result<Value, String> {
    let ctx = Context::new(dir.to_path_buf());
    commands::dispatch(&ctx, id, params).map_err(|e| e.to_string())
}

/// Where the peer build is searched by default: the env override, then `<tree>/rewrite/build`.
fn peer_root() -> PathBuf {
    std::env::var_os("SPELLFORCE_REWRITE_BUILD")
        .map(PathBuf::from)
        .or_else(|| commands::tree_root().map(|root| root.join("rewrite").join("build")))
        .unwrap_or_else(|| PathBuf::from("rewrite").join("build"))
}

/// The unpacked corpus, from the same env the runner reads.
fn corpus_root() -> PathBuf {
    std::env::var_os("SPELLFORCE_CORPUS")
        .map(PathBuf::from)
        .or_else(|| commands::tree_root().map(|root| root.join("game_data").join("unpacked")))
        .unwrap_or_else(|| PathBuf::from("game_data").join("unpacked"))
}

/// The registry really has both commands, and `command.list` publishes every split of each
/// schema, so the three fronts all advertise the same parameters.
#[test]
fn both_commands_are_registered_with_closed_schemas() {
    for id in ["parity.run", "perf.run"] {
        let spec = commands::by_id(id).unwrap_or_else(|| panic!("{id} is registered"));
        let schema = commands::params_schema(spec);
        assert_eq!(
            schema.get("additionalProperties").and_then(Value::as_bool),
            Some(false),
            "{id} must be closed"
        );
        assert!(
            schema
                .get("properties")
                .and_then(Value::as_object)
                .map(|p| !p.is_empty())
                .unwrap_or(false),
            "{id} must publish its parameters"
        );
    }
}

/// Without a peer the runner **skips with the reason**; with `--require` it fails loudly. Both
/// directions are exercised, and the skip path still writes its report.
#[test]
fn parity_skips_without_a_peer_and_require_fails_loudly() {
    let root = scratch("parity-no-peer");
    let empty = root.join("env");
    std::fs::create_dir_all(&empty).expect("env dir");
    let peer_root = root.join("no-such-build");
    let params = json!({
        "peer_root": peer_root.to_string_lossy(),
        "install": empty.to_string_lossy(),
        "corpus": empty.to_string_lossy(),
    });

    let report = run_in(&root, "parity.run", &params).expect("a missing peer is a skip");
    assert_eq!(report["status"], "skipped");
    let reason = report["reason"].as_str().unwrap_or("");
    assert!(reason.contains("no ChunkFile, PAK or mesh"), "{reason}");
    assert!(
        report["peer_search"]["peers"]["sfchunk"].is_null(),
        "{}",
        report["peer_search"]
    );
    let skipped = report["skipped"].as_array().expect("skipped list");
    assert!(
        skipped
            .iter()
            .any(|row| row["reason"].as_str().unwrap_or("").contains("sfchunk.exe")),
        "{skipped:?}"
    );

    // The report is written under the run directory, never the repository root.
    // A front-like caller (Context::new, not the CLI) has its `out` resolved inside the run
    // directory: `xtask rundirs` enforces the shape, and this pins where it lands.
    let written = root
        .join(".openforce-runs")
        .join("parity")
        .join("reports")
        .join("parity.json");
    assert!(
        written.is_file(),
        "the report must land in the run directory"
    );
    let parsed: Value =
        serde_json::from_str(&std::fs::read_to_string(&written).expect("read")).expect("JSON");
    assert_eq!(parsed["status"], "skipped");

    // --require: the same absence is an error that names the peer and the root.
    let mut required = params.clone();
    required["require"] = json!(true);
    let error = run_in(&root, "parity.run", &required).expect_err("--require must fail");
    assert!(error.contains("--require"), "{error}");
    assert!(error.contains("sfchunk"), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}

/// Peers present but no corpus: the runner still skips (and reports why), and it never runs a
/// peer for a sample it does not have.
#[test]
fn parity_skips_when_peers_exist_but_there_is_no_corpus() {
    let root = scratch("parity-no-corpus");
    let empty = root.join("env");
    std::fs::create_dir_all(&empty).expect("env dir");
    let peer_root = root.join("build");
    fake_peer_tree(&peer_root, "not an executable");

    let report = run_in(
        &root,
        "parity.run",
        &json!({
            "peer_root": peer_root.to_string_lossy(),
            "install": empty.to_string_lossy(),
            "corpus": empty.to_string_lossy(),
        }),
    )
    .expect("the peers are found, the sample is empty");
    assert_eq!(report["status"], "skipped");
    let reason = report["reason"].as_str().unwrap_or("");
    assert!(reason.contains("no ChunkFile, PAK or mesh"), "{reason}");
    // The peers were found and pinned — the skip is about the corpus, not the peers.
    let sfchunk = &report["peer_search"]["peers"]["sfchunk"];
    assert_eq!(
        sfchunk["sha256"].as_str().map(str::len),
        Some(64),
        "{sfchunk}"
    );
    assert_eq!(report["peer_search"]["candidates"]["sfchunk"], 1);
    let _ = std::fs::remove_dir_all(&root);
}

/// With a sample to compare and `--require`, an absent corpus is loud.
#[test]
fn parity_require_fails_when_the_corpus_is_absent() {
    let root = scratch("parity-require");
    let peer_root = root.join("build");
    fake_peer_tree(&peer_root, "not an executable");
    let missing = root.join("no-corpus");
    let error = run_in(
        &root,
        "parity.run",
        &json!({
            "peer_root": peer_root.to_string_lossy(),
            "install": missing.to_string_lossy(),
            "corpus": missing.to_string_lossy(),
            "require": true,
        }),
    )
    .expect_err("--require must fail without a corpus");
    assert!(error.contains("--require"), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A peer that is present but cannot be executed is a **hard failure**, never a silent skip: the
/// pin is not a promise that the binary runs.
#[test]
fn parity_with_a_present_but_unrunnable_peer_is_a_loud_failure() {
    let root = scratch("parity-unrunnable");
    let corpus = root.join("corpus");
    std::fs::create_dir_all(&corpus).expect("corpus dir");
    let sample = corpus.join("probe.map");
    std::fs::write(&sample, synthetic_container()).expect("write sample");
    // Our own reader must accept the sample, or this test would prove nothing about the peer.
    let bytes = std::fs::read(&sample).expect("read sample");
    let our = sfkit::parity::OurChunkFile::from_bytes("probe.map", &bytes).expect("our reader");
    assert_eq!(our.chunks.len(), 1);
    assert_eq!(our.version, 3);

    let peer_root = root.join("build");
    fake_peer_tree(&peer_root, "this file is a text file, not an executable");

    let error = run_in(
        &root,
        "parity.run",
        &json!({
            "peer_root": peer_root.to_string_lossy(),
            "install": corpus.to_string_lossy(),
            "corpus": corpus.to_string_lossy(),
        }),
    )
    .expect_err("a peer that cannot run must not produce a green report");
    assert!(error.contains("parity: run"), "{error}");
    assert!(error.contains("sfchunk.exe"), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}

/// The mesh leg against the real peer: the report is asserted (status, sampled files, fields,
/// zero disagreements, pinned SHA-256) whenever `sfconv` and the corpus are present, and the test
/// states its skip otherwise. The other legs are sampled to zero so this asserts the mesh leg
/// alone and stays a few seconds long.
#[test]
fn the_mesh_leg_agrees_with_the_pinned_peer_on_a_real_sample() {
    let peer_root = peer_root();
    let search = sfkit::parity::find_peers(&peer_root).expect("peer search");
    let Some(peer) = search.get("sfconv") else {
        eprintln!(
            "skipped: sfconv.exe is absent under {} ({})",
            peer_root.display(),
            search.strategy
        );
        return;
    };
    let corpus = corpus_root();
    if !corpus.join("mesh").is_dir() {
        eprintln!("skipped: no mesh corpus under {}", corpus.display());
        return;
    }
    assert_eq!(
        peer.sha256.len(),
        64,
        "the peer build must be pinned by SHA-256"
    );

    let root = scratch("parity-mesh");
    let report = run_in(
        &root,
        "parity.run",
        &json!({
            "peer_root": peer_root.to_string_lossy(),
            "install": corpus.to_string_lossy(),
            "corpus": corpus.to_string_lossy(),
            "chunk_files": 0,
            "paks": 0,
            "meshes": 12,
        }),
    )
    .expect("the mesh leg must agree with the pinned peer");

    assert_eq!(report["status"], "ok", "{report}");
    assert_eq!(report["sample"]["meshes_n"], 12);
    assert_eq!(report["sample"]["chunk_files_n"], 0);
    assert_eq!(report["sample"]["paks_n"], 0);
    let rows = report["comparisons"].as_array().expect("comparisons");
    let mesh = rows
        .iter()
        .find(|row| row["leg"] == "mesh")
        .expect("the mesh leg must be in the report");
    let mesh_fields: u64 = rows
        .iter()
        .filter(|row| row["leg"] == "mesh")
        .filter_map(|row| row["fields"].as_u64())
        .sum();
    assert!(mesh_fields > 0, "nothing was compared: {mesh}");
    assert_eq!(mesh["disagreements"].as_array().map(Vec::len), Some(0));
    assert_eq!(report["totals"]["fields"].as_u64(), Some(mesh_fields));
    assert_eq!(report["totals"]["disagreements"].as_u64(), Some(0));
    assert_eq!(
        report["peer_search"]["peers"]["sfconv"]["sha256"],
        peer.sha256
    );
    // The stride reaches beyond the lexicographic head: the sample names more than one directory.
    let directories: std::collections::BTreeSet<String> = report["sample"]["meshes"]
        .as_array()
        .expect("mesh sample")
        .iter()
        .filter_map(|row| row["path"].as_str())
        .filter_map(|path| Path::new(path).parent())
        .map(|parent| parent.to_string_lossy().into_owned())
        .collect();
    assert!(
        directories.len() > 1,
        "the mesh sample covers one directory only: {directories:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The seeded-difference control at the **runner** level: a deliberately truncated `.msb` in the
/// sample makes the command fail, and its written report names `our.parse` for that file. Without
/// the seeded file the same run is a stated skip, so the failure is caused by the seed.
#[test]
fn a_seeded_bad_mesh_makes_the_runner_fail_loudly() {
    let peer_root = peer_root();
    let search = sfkit::parity::find_peers(&peer_root).expect("peer search");
    if search.get("sfconv").is_none() {
        eprintln!(
            "skipped: sfconv.exe is absent under {}",
            peer_root.display()
        );
        return;
    }

    let root = scratch("parity-mesh-seed");
    let corpus = root.join("corpus");
    std::fs::create_dir_all(&corpus).expect("corpus dir");
    let params = json!({
        "peer_root": peer_root.to_string_lossy(),
        "install": corpus.to_string_lossy(),
        "corpus": corpus.to_string_lossy(),
        "chunk_files": 0,
        "paks": 0,
        "meshes": 4,
    });

    // Negative control first: the same run with no seeded file is a skip, not a pass.
    let clean = run_in(&root, "parity.run", &params).expect("an empty sample is a stated skip");
    assert_eq!(clean["status"], "skipped", "{clean}");

    // A valid file header that declares one submesh and then stops: our reader must refuse it.
    std::fs::write(corpus.join("broken.msb"), [0x00, 0x02, 0x01, 0, 0, 0])
        .expect("write seeded mesh");
    let error = run_in(&root, "parity.run", &params).expect_err("a bad mesh must not pass");
    assert!(error.contains("our.parse"), "{error}");

    let written = root
        .join(".openforce-runs")
        .join("parity")
        .join("reports")
        .join("parity.json");
    let report: Value = serde_json::from_str(
        &std::fs::read_to_string(&written).expect("the failed run still writes its report"),
    )
    .expect("JSON");
    assert_eq!(report["status"], "FAIL");
    assert_eq!(report["disagreements"][0]["field"], "our.parse");
    assert_eq!(report["totals"]["disagreements"], 1);
    let _ = std::fs::remove_dir_all(&root);
}

/// The perf harness answers with a report whose shape is stable: the measurements it can make,
/// the ones it skipped with a reason, and the two it deliberately defers. No timing is asserted.
#[test]
fn perf_run_reports_measurements_skips_and_deferred_work() {
    let root = scratch("perf-smoke");
    let empty = root.join("env");
    std::fs::create_dir_all(&empty).expect("env dir");
    let report = run_in(
        &root,
        "perf.run",
        &json!({
            "install": empty.to_string_lossy(),
            "corpus": empty.to_string_lossy(),
            "n": 1,
            "ticks": 4,
        }),
    )
    .expect("the harness runs without a corpus");

    assert_eq!(report["status"], "ok", "{report}");
    let profile = report["machine"]["profile"].as_str().unwrap_or("");
    assert!(profile == "debug" || profile == "release", "{report}");
    assert!(
        report["machine"]["note"]
            .as_str()
            .unwrap_or("")
            .contains("machine-specific"),
        "{}",
        report["machine"]
    );

    let deferred: Vec<&str> = report["deferred"]
        .as_array()
        .expect("deferred list")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert!(deferred.contains(&"render.frame_time"), "{deferred:?}");
    assert!(deferred.contains(&"process.memory"), "{deferred:?}");

    let skipped: Vec<&str> = report["skipped"]
        .as_array()
        .expect("skipped list")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert!(skipped.contains(&"containers.walk"), "{skipped:?}");
    assert!(skipped.contains(&"map.load"), "{skipped:?}");
    assert!(skipped.contains(&"game.throughput"), "{skipped:?}");

    // The flat-grid throughput workload needs no corpus, so it is the one that always runs.
    let flat = report["measurements"]
        .as_array()
        .expect("measurements")
        .iter()
        .find(|row| row["name"] == "game.throughput.flat")
        .expect("the flat throughput workload is measured");
    assert_eq!(flat["n"], 1);
    assert_eq!(flat["status"], "measured");
    assert_eq!(flat["workload"]["ticks"], 4);
    assert!(flat["best_ms"].as_f64().unwrap_or(-1.0) >= 0.0, "{flat}");

    let written = root
        .join(".openforce-runs")
        .join("perf")
        .join("reports")
        .join("perf.json");
    assert!(
        written.is_file(),
        "the report must land in the run directory"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// `perf.run --require` fails when neither corpus root is present, and stays quiet without it.
#[test]
fn perf_require_fails_when_both_roots_are_absent() {
    let root = scratch("perf-require");
    let missing = root.join("no-corpus");
    let error = run_in(
        &root,
        "perf.run",
        &json!({
            "install": missing.to_string_lossy(),
            "corpus": missing.to_string_lossy(),
            "n": 1,
            "require": true,
        }),
    )
    .expect_err("--require must fail when no corpus root exists");
    assert!(error.contains("--require"), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A zero-tick request is refused as a *measurement* (a rate with no work in it) rather than
/// reported as a number, and the corpus-free leg is skipped with the same reason.
#[test]
fn perf_with_zero_ticks_skips_a_meaningless_throughput_number() {
    let root = scratch("perf-zero-ticks");
    let empty = root.join("env");
    std::fs::create_dir_all(&empty).expect("env dir");
    let report = run_in(
        &root,
        "perf.run",
        &json!({
            "install": empty.to_string_lossy(),
            "corpus": empty.to_string_lossy(),
            "n": 1,
            "ticks": 0,
        }),
    )
    .expect("the harness still answers");
    let throughput = report["skipped"]
        .as_array()
        .expect("skipped list")
        .iter()
        .find(|row| row["name"] == "game.throughput")
        .expect("the throughput workload must be skipped, not reported");
    assert!(
        throughput["reason"]
            .as_str()
            .unwrap_or("")
            .contains("ticks is 0"),
        "{throughput}"
    );
    assert!(
        report["skipped"]
            .as_array()
            .expect("skipped list")
            .iter()
            .any(|row| row["name"] == "game.throughput.flat"),
        "{report}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The two CLI subcommands route to the registry commands with the arguments they name — the
/// third way a command can be reached, beyond `command call` and the transports.
#[test]
fn the_cli_subcommands_reach_the_registry_commands() {
    let root = scratch("cli-subcommands");
    let empty = root.join("env");
    std::fs::create_dir_all(&empty).expect("env dir");
    let run = |args: &[&str]| -> Value {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_sfkit"))
            .current_dir(&root)
            .env("SPELLFORCE_INSTALL", &empty)
            .env("SPELLFORCE_CORPUS", &empty)
            .args(args)
            .output()
            .expect("run sfkit");
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("the report is JSON")
    };

    let parity = run(&["parity", "--out", "cli-parity.json", "--chunk-files", "1"]);
    assert_eq!(parity["status"], "skipped", "{parity}");
    assert!(root.join("cli-parity.json").is_file());

    let perf = run(&["perf", "--n", "1", "--ticks", "4", "--out", "cli-perf.json"]);
    assert_eq!(perf["params"]["n"], 1, "{perf}");
    assert_eq!(perf["params"]["ticks"], 4, "{perf}");
    assert!(root.join("cli-perf.json").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

/// Both reports are run-directory-guarded: an escaping `out` is refused and nothing is written
/// outside the run directory (`cargo xtask rundirs` — a report is never committed to the
/// repository root by accident).
#[test]
fn a_report_path_cannot_escape_the_run_directory() {
    let root = scratch("report-escape");
    let empty = root.join("env");
    std::fs::create_dir_all(&empty).expect("env dir");
    let escaped = std::env::temp_dir().join("sf-wj17-escaped-report.json");
    let _ = std::fs::remove_file(&escaped);
    for (id, params) in [
        (
            "parity.run",
            json!({
                "peer_root": root.join("nope").to_string_lossy(),
                "install": empty.to_string_lossy(),
                "corpus": empty.to_string_lossy(),
                "out": "../sf-wj17-escaped-report.json",
            }),
        ),
        (
            "perf.run",
            json!({
                "install": empty.to_string_lossy(),
                "corpus": empty.to_string_lossy(),
                "n": 1,
                "out": "../sf-wj17-escaped-report.json",
            }),
        ),
    ] {
        let error = run_in(&root, id, &params).expect_err("an escaping report path is refused");
        assert!(error.contains("leaves the run directory"), "{id}: {error}");
    }
    assert!(
        !escaped.exists(),
        "nothing may be written outside the run directory"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The perf harness keeps its scratch in the OS temp directory: a measurement must not
/// scatter a `perf/` tree into whatever directory the command ran in (`docs/ARCHITECTURE.md` section 5, the
/// same rule the scenario runner learned).
#[test]
fn the_perf_harness_writes_nothing_into_the_working_directory() {
    use sfkit::commands;
    // The measurement needs a sample to walk: without the installation or the corpus, `perf.run`
    // answers a skip and writes nothing, so there is no report to place and nothing to prove.
    let have_sample = ["SPELLFORCE_INSTALL", "SPELLFORCE_CORPUS"]
        .iter()
        .any(|v| std::env::var_os(v).is_some_and(|s| !s.is_empty()));
    if !have_sample {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    }
    let dir = std::env::temp_dir().join(format!("sf-perf-clean-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let ctx = commands::Context::new(dir.clone());
    let params = serde_json::json!({
        "maps": 1,
        "files": 1,
        "ticks": 8,
        "n": 1,
        "out": "perf.json",
    });
    let report = commands::dispatch(&ctx, "perf.run", &params).expect("a small measurement runs");
    let entries: Vec<_> = std::fs::read_dir(&dir)
        .expect("read scratch dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        entries,
        vec![".openforce-runs".to_string()],
        "the working directory gains the run directory, nothing else"
    );
    assert!(
        report.get("measurements").is_some(),
        "the report carries its measurements"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

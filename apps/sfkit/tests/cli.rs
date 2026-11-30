// SPDX-License-Identifier: GPL-3.0-or-later
//! CLI-level tests for the first front of the command registry.
//!
//! Exercises the real binary: discovery (`command list --json`), a call, and the corpus modes (skip-when-absent, and fail-with-`--require`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::process::Command;

fn sfkit() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_sfkit"));
    c.current_dir(std::env::temp_dir());
    c
}

#[test]
fn command_list_json_contains_the_registry() {
    let out = sfkit()
        .args(["command", "list", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let ids: Vec<&str> = json
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.get("id").and_then(|i| i.as_str()))
        .collect();
    for expected in ["tool.version", "echo", "corpus.manifest", "game.step"] {
        assert!(ids.contains(&expected), "missing {expected} in {ids:?}");
    }
}

#[test]
fn command_call_echo_round_trips_params() {
    let out = sfkit()
        .args(["command", "call", "echo", "--params", "{\"value\":\"s1\"}"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json.get("value").and_then(|v| v.as_str()), Some("s1"));
}

#[test]
fn unknown_command_fails_cleanly() {
    let out = sfkit().args(["command", "call", "nope"]).output().unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("unknown command"), "stderr: {err}");
}

#[test]
fn verify_containers_with_empty_roots_is_ok_and_require_fails() {
    let dir = std::env::temp_dir().join(format!("sf-verify-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let empty_s = empty.to_string_lossy().into_owned();
    // No containers in the roots: the census is empty, not an error.
    let out = sfkit()
        .args([
            "verify",
            "containers",
            "--install",
            &empty_s,
            "--corpus",
            &empty_s,
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "empty roots must verify clean");
    let out = sfkit()
        .args([
            "verify",
            "containers",
            "--install",
            &empty_s,
            "--corpus",
            &empty_s,
            "--require",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "present-but-empty roots satisfy --require"
    );
    // A truly absent root fails --require with a clear error and exits non-zero.
    let missing = dir.join("nope-xyz");
    let missing_s = missing.to_string_lossy().into_owned();
    let out = sfkit()
        .args([
            "verify",
            "containers",
            "--install",
            &missing_s,
            "--corpus",
            &missing_s,
            "--require",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err_text = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(err_text.contains("not present"), "stderr: {err_text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corpus_skips_when_absent_and_require_fails() {
    let bogus = std::env::temp_dir().join("sf-nonexistent-corpus-xyz");
    let _ = std::fs::remove_dir_all(&bogus);
    let bogus_s = bogus.to_string_lossy().into_owned();
    let out = sfkit()
        .args(["corpus", "--install", &bogus_s, "--corpus", &bogus_s])
        .output()
        .unwrap();
    assert!(out.status.success(), "skip mode must stay green");
    let out = sfkit()
        .args([
            "corpus",
            "--install",
            &bogus_s,
            "--corpus",
            &bogus_s,
            "--require",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success(), "--require must fail when absent");
    let err_text = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(err_text.contains("not present"), "stderr: {err_text}");
}

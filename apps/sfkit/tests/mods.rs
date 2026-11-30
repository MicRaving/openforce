// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-16 on the `sfkit` front: the `mods.*` commands end to end.
//!
//! These tests drive the real binary over the CLI transport with a synthetic installation, so
//! the published schemas, the dispatch validation and the run-directory write rule are all
//! exercised the way a user would.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-mods-cmd-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, bytes).unwrap();
}

fn sfkit(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sfkit"));
    command.current_dir(root);
    command
        .env("SPELLFORCE_INSTALL", root)
        .env("SPELLFORCE_CORPUS", root)
        .env("SPELLFORCE_LUA", root);
    command
}

/// A minimal ChunkFile **v2** image with one `Spells` record.
fn one_spell_cff(spell_id: u16, marker: u8) -> Vec<u8> {
    let mut record = vec![marker; 76];
    record[0..2].copy_from_slice(&spell_id.to_le_bytes());
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&2002u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(record.len() as u32).to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&record);
    out
}

fn one_mod_config() -> String {
    "[ModData]\n{\n\t[AvailableMods]\n\t{\n\t\tNumOfMods = 1\n\t\t[M0]\n\t\t{\n\t\t\tName = alpha\n\t\t\tLocation = mods/alpha\n\t\t\tAssetsSize = 0\n\t\t}\n\t}\n\t[InstalledMods]\n\t{\n\t\tNumOfMods = 1\n\t\t[M0]\n\t\t{\n\t\t\tID = 0\n\t\t}\n\t}\n}\n".to_string()
}

fn call(root: &Path, id: &str, params: &Value) -> Value {
    let out = sfkit(root)
        .args(["command", "call", id, "--params", &params.to_string()])
        .output()
        .expect("run sfkit");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{id} did not print JSON: {e}; stderr={}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn mods_list_discovers_a_synthetic_mod_and_writes_under_the_run_directory() {
    let root = scratch("list");
    write(&root, "script/base.lua", b"base_value = 1\n");
    write(&root.join("mod"), "config.des", one_mod_config().as_bytes());
    write(&root, "mods/alpha/data.cff", &one_spell_cff(1, 0xAA));
    write(
        &root,
        "mods/alpha/assets/script/alpha.lua",
        b"alpha_value = 2\n",
    );

    let report = call(
        &root,
        "mods.list",
        &serde_json::json!({ "out": "reports/mods-list.json" }),
    );
    assert_eq!(report.get("status").and_then(Value::as_str), Some("ok"));
    assert_eq!(
        report.get("mount_order").and_then(Value::as_str),
        Some("recorded"),
        "the record default must be the recorded order"
    );
    assert_eq!(
        report.get("mod_list_source").and_then(Value::as_str),
        Some("installed-list")
    );
    assert_eq!(report.get("mod_count").and_then(Value::as_u64), Some(1));
    let entries = report
        .get("entries")
        .and_then(Value::as_array)
        .expect("entries");
    // base tree, then the mod's loose tree (no assets.pak here).
    let kinds: Vec<&str> = entries
        .iter()
        .filter_map(|e| e.get("kind").and_then(Value::as_str))
        .collect();
    assert_eq!(kinds, vec!["base-tree", "mod-loose-tree"], "{entries:?}");
    let mods = report.get("mods").and_then(Value::as_array).expect("mods");
    assert_eq!(mods.len(), 1);
    assert_eq!(mods[0].get("name").and_then(Value::as_str), Some("alpha"));
    assert!(
        mods[0].get("database").and_then(Value::as_str).is_some(),
        "the mod's data.cff must be found"
    );
    // The report was written under the run directory.
    assert!(root.join("reports/mods-list.json").is_file());
}

#[test]
fn mods_inspect_measures_the_merged_database_and_the_mod_script() {
    let root = scratch("inspect");
    write(&root, "script/entry.lua", b"base_value = 1\n");
    write(&root.join("mod"), "config.des", one_mod_config().as_bytes());
    write(&root, "mods/alpha/data.cff", &one_spell_cff(2, 0xBB));
    write(
        &root,
        "mods/alpha/assets/script/mod.lua",
        b"mod_value = 5\n",
    );
    write(&root, "data/GameData.cff", &one_spell_cff(1, 0xAA));

    let report = call(
        &root,
        "mods.inspect",
        &serde_json::json!({
            "base": root.join("data/GameData.cff").to_string_lossy(),
            "reads": ["base_value", "mod_value"],
            "out": "reports/mods-inspect.json",
        }),
    );
    assert_eq!(report.get("status").and_then(Value::as_str), Some("ok"));
    let overlay = report.get("overlay").expect("overlay");
    assert_eq!(
        overlay.pointer("/base/records").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        overlay.pointer("/merged/records").and_then(Value::as_u64),
        Some(2),
        "SpellID 2 is new and is appended"
    );
    assert_eq!(
        overlay
            .pointer("/deltas/appended_records")
            .and_then(Value::as_u64),
        Some(1)
    );
    let scripts = report.get("scripts").expect("scripts");
    let readbacks = scripts
        .get("readbacks")
        .and_then(Value::as_array)
        .expect("readbacks");
    let mod_value = readbacks
        .iter()
        .find(|r| r.get("name").and_then(Value::as_str) == Some("mod_value"))
        .expect("mod_value readback");
    assert_eq!(
        mod_value.get("type").and_then(Value::as_str),
        Some("number")
    );
    assert_eq!(mod_value.get("value").and_then(Value::as_str), Some("5"));
    let mod_globals = scripts
        .get("mod_globals")
        .and_then(Value::as_array)
        .expect("mod_globals");
    assert!(mod_globals.iter().any(|g| g.as_str() == Some("mod_value")));
    assert!(root.join("reports/mods-inspect.json").is_file());
}

#[test]
fn an_unknown_mount_order_is_refused_by_the_schema_validated_dispatch() {
    let root = scratch("bad-order");
    write(&root, "script/base.lua", b"base_value = 1\n");
    let out = sfkit(&root)
        .args([
            "command",
            "call",
            "mods.mount",
            "--params",
            r#"{"order":"sideways"}"#,
        ])
        .output()
        .expect("run sfkit");
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("unknown mount order"), "stderr: {text}");
}

#[test]
fn a_published_parameter_the_command_does_not_read_is_still_refused_when_unpublished() {
    // `mods.list` publishes no `database`; the dispatch closes the object, so it is a typo.
    let root = scratch("bad-param");
    let out = sfkit(&root)
        .args([
            "command",
            "call",
            "mods.list",
            "--params",
            r#"{"database":"x.cff"}"#,
        ])
        .output()
        .expect("run sfkit");
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains("unknown parameter 'database'"),
        "stderr: {text}"
    );
}

#[test]
fn mods_list_skips_when_the_install_root_is_absent() {
    let root = scratch("absent");
    let missing = root.join("no-such-install");
    let report = call(
        &root,
        "mods.list",
        &serde_json::json!({ "install": missing.to_string_lossy() }),
    );
    assert_eq!(
        report.get("status").and_then(Value::as_str),
        Some("skipped")
    );
}

#[test]
fn no_report_is_written_when_the_caller_names_no_out_path() {
    // The observation commands write only where they are told to: with no `out`, the run
    // directory gains nothing.
    let root = scratch("no-write");
    write(&root, "script/base.lua", b"base_value = 1\n");
    let report = call(&root, "mods.list", &serde_json::json!({}));
    assert_eq!(report.get("status").and_then(Value::as_str), Some("ok"));
    assert!(report.get("report").is_none());
    assert!(
        !root.join("reports").exists(),
        "no report directory may appear without an out path"
    );
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! T16.3 tests: mod script loading and the merged-state effect.
//!
//! The synthetic trees are authored here; the real check loads the shipped modding example
//! (`mods/workshop/assets/script/conuserinit.lua`) through the installation, and skips when the
//! corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_mod::{apply, discover, plan_mounts, run_scripts, MountOrder, PlanOptions, ScriptReport};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-mod-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, text.as_bytes()).unwrap();
}

fn install_dir() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// A `mod\config.des` declaring one installed mod at `location`.
fn one_mod_config(location: &str) -> String {
    format!(
        "[ModData]\n{{\n\t[AvailableMods]\n\t{{\n\t\tNumOfMods = 1\n\t\t[M0]\n\t\t{{\n\t\t\tName = alpha\n\t\t\tLocation = {location}\n\t\t\tAssetsSize = 0\n\t\t}}\n\t}}\n\t[InstalledMods]\n\t{{\n\t\tNumOfMods = 1\n\t\t[M0]\n\t\t{{\n\t\t\tID = 0\n\t\t}}\n\t}}\n}}\n"
    )
}

/// Mount a tree and return `(vfs, mount report)`.
fn mount(root: &Path, order: MountOrder) -> (sf_io::vfs::Vfs, sf_mod::MountReport) {
    let d = discover(root).unwrap();
    let plan = plan_mounts(
        root,
        &d,
        PlanOptions {
            order,
            ..PlanOptions::default()
        },
    );
    let mut vfs = sf_io::vfs::Vfs::new();
    let report = apply(&mut vfs, &plan).unwrap();
    (vfs, report)
}

fn readback<'a>(report: &'a ScriptReport, name: &str) -> &'a sf_mod::GlobalValue {
    report
        .readbacks
        .iter()
        .find(|g| g.name == name)
        .unwrap_or_else(|| panic!("no readback named {name}"))
}

#[test]
fn a_mod_script_runs_after_the_base_and_its_effect_is_readable() {
    let root = scratch("scripts-order");
    write(&root, "script/entry.lua", "base_value = 7\n");
    write(&root, "mod/config.des", &one_mod_config("mods/alpha"));
    write(
        &root,
        "mods/alpha/assets/script/mod_extra.lua",
        "mod_value = 42\n",
    );

    let (vfs, mounts) = mount(&root, MountOrder::Recorded);
    let mut state = sf_mod::new_script_state();
    let report = run_scripts(
        &vfs,
        &mounts,
        &["script/entry.lua".to_string()],
        true,
        &["base_value".to_string(), "mod_value".to_string()],
        &mut state,
    )
    .unwrap();

    // The base script first, then the mod's own script — and the mod's effect is readable.
    assert_eq!(report.runs.len(), 2, "{:?}", report.runs);
    assert_eq!(report.runs[0].key, "script/entry.lua");
    assert!(!report.runs[0].is_mod);
    assert_eq!(report.runs[0].status, "ran");
    assert_eq!(report.runs[1].key, "script/mod_extra.lua");
    assert!(report.runs[1].is_mod);
    assert_eq!(report.runs[1].status, "ran");
    assert_eq!(report.runs[1].new_globals, vec!["mod_value".to_string()]);

    let base = readback(&report, "base_value");
    assert_eq!(base.type_name, "number");
    assert_eq!(base.value, "7");
    let modded = readback(&report, "mod_value");
    assert_eq!(modded.type_name, "number");
    assert_eq!(modded.value, "42");
    assert!(report.mod_globals.contains(&"mod_value".to_string()));
}

#[test]
fn a_mod_script_shadows_the_base_and_the_order_is_load_bearing() {
    let root = scratch("scripts-shadow");
    write(&root, "script/conuserinit.lua", "who = \"base\"\n");
    write(&root, "mod/config.des", &one_mod_config("mods/alpha"));
    write(
        &root,
        "mods/alpha/assets/script/conuserinit.lua",
        "who = \"mod\"\nfunction ModHook() end\n",
    );

    let keys = ["script/conuserinit.lua".to_string()];
    let (vfs, mounts) = mount(&root, MountOrder::Recorded);
    let mut state = sf_mod::new_script_state();
    let recorded = run_scripts(
        &vfs,
        &mounts,
        &keys,
        false,
        &["who".to_string()],
        &mut state,
    )
    .unwrap();
    assert_eq!(recorded.runs.len(), 1);
    assert!(recorded.runs[0].is_mod);
    assert!(recorded.runs[0].served_by.contains("alpha"));
    assert_eq!(readback(&recorded, "who").value, "mod");
    assert!(recorded.mod_globals.contains(&"ModHook".to_string()));
    assert_eq!(recorded.shadowed_base_keys.len(), 1);
    assert_eq!(recorded.shadowed_base_keys[0].0, "script/conuserinit.lua");

    // Negative control: with the diagnostic order the base tree mounts last and wins, so the
    // recorded order is what makes the mod shadow — the order is load-bearing.
    let (vfs2, mounts2) = mount(&root, MountOrder::Inverted);
    let mut state2 = sf_mod::new_script_state();
    let inverted = run_scripts(
        &vfs2,
        &mounts2,
        &keys,
        false,
        &["who".to_string()],
        &mut state2,
    )
    .unwrap();
    assert_eq!(readback(&inverted, "who").value, "base");
    assert!(!inverted.runs[0].is_mod);
    assert!(inverted.mod_globals.is_empty());
    assert!(inverted.shadowed_base_keys.is_empty());
}

#[test]
fn a_failing_mod_script_is_recorded_and_loading_continues() {
    let root = scratch("scripts-error");
    write(&root, "mod/config.des", &one_mod_config("mods/alpha"));
    // The first script indexes a nil global; the second must still run.
    write(&root, "mods/alpha/assets/script/a_bad.lua", "nope.x = 1\n");
    write(
        &root,
        "mods/alpha/assets/script/z_good.lua",
        "good_value = 9\n",
    );

    let (vfs, mounts) = mount(&root, MountOrder::Recorded);
    let mut state = sf_mod::new_script_state();
    let report = run_scripts(
        &vfs,
        &mounts,
        &[],
        true,
        &["good_value".to_string()],
        &mut state,
    )
    .unwrap();
    assert_eq!(report.runs.len(), 2, "{:?}", report.runs);
    assert_eq!(report.runs[0].status, "error");
    assert!(
        report.runs[0]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("nil"),
        "the refusal must name the cause: {:?}",
        report.runs[0].error
    );
    assert_eq!(report.runs[1].status, "ran");
    assert_eq!(readback(&report, "good_value").value, "9");
    // The failed script contributed nothing.
    assert!(!report.mod_globals.contains(&"nope".to_string()));
}

#[test]
fn mod_scripts_can_be_excluded_and_then_the_effect_is_absent() {
    let root = scratch("scripts-excluded");
    write(&root, "script/entry.lua", "base_value = 7\n");
    write(&root, "mod/config.des", &one_mod_config("mods/alpha"));
    write(
        &root,
        "mods/alpha/assets/script/mod_extra.lua",
        "mod_value = 42\n",
    );
    let (vfs, mounts) = mount(&root, MountOrder::Recorded);
    let mut state = sf_mod::new_script_state();
    let report = run_scripts(
        &vfs,
        &mounts,
        &["script/entry.lua".to_string()],
        false,
        &["mod_value".to_string()],
        &mut state,
    )
    .unwrap();
    assert_eq!(report.runs.len(), 1, "only the base key runs");
    assert!(report.mod_globals.is_empty());
    // The negative control: the value the mod would set is nil.
    assert_eq!(readback(&report, "mod_value").type_name, "nil");
}

#[test]
fn the_real_workshop_mod_shadows_the_base_and_its_sfsf_bootstrap_is_skipped() {
    let Some(install) = install_dir() else {
        println!("skip: SPELLFORCE_INSTALL unset");
        return;
    };
    let Some(tree) = install.parent() else {
        println!("skip: no tree root above the install");
        return;
    };
    let workshop = tree.join("mods").join("workshop");
    let hook = workshop
        .join("assets")
        .join("script")
        .join("conuserinit.lua");
    if !hook.is_file() {
        println!("skip: the workshop mod hook is absent");
        return;
    }
    let root = if install.join("pak").is_dir() {
        install.clone()
    } else {
        install.join("shard0")
    };

    let d = sf_mod::discover_candidates(&root, &[workshop]).unwrap();
    let plan = plan_mounts(&root, &d, PlanOptions::default());
    let mut vfs = sf_io::vfs::Vfs::new();
    let mounts = apply(&mut vfs, &plan).unwrap();
    let mut state = sf_mod::new_script_state();
    let report = run_scripts(
        &vfs,
        &mounts,
        &[sf_mod::DEFAULT_BASE_SCRIPT.to_string()],
        true,
        &["ConStartMenuUserInit".to_string()],
        &mut state,
    )
    .unwrap();

    // The mod's copy of the base key is what ran, and it shadowed the base's own copy.
    let run = report
        .runs
        .iter()
        .find(|r| r.key == "script/conuserinit.lua")
        .expect("the base key resolved");
    assert!(run.is_mod, "the workshop mod's copy must win: {run:?}");
    assert!(run.served_by.contains("workshop"), "{}", run.served_by);
    // r59 (SFSF-COMPAT 0, MODS.md 4): the workshop copy is the SFSF Steam bootstrap, whose only job
    // is writing the native sfsf.asi; OpenForce loads no native code, so the script is skipped and
    // its two hooks are not defined (they ran before r59 and are retired with this decision).
    assert_eq!(run.status, "skipped_sfsf_asi");
    assert_eq!(run.bytes, 1_856_209);
    assert!(!run.compiled, "the workshop hook is source, not bytecode");
    assert!(!report
        .mod_globals
        .contains(&"ConStartMenuUserInit".to_string()));
    assert!(!report.shadowed_base_keys.is_empty());
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! T16.1 tests: discovery, the mount list and the mount order.
//!
//! The synthetic trees here are **authored by this test**: no real installation is required, and
//! a test that needs the corpus skips when `SPELLFORCE_INSTALL` is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_mod::{
    apply, discover, discover_candidates, plan_mounts, MountKind, MountOrder, PlanOptions,
};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-mod-{}-{name}", std::process::id()));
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

fn install_dir() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// A `mod\config.des` in the shape this crate's reader defines (see `config.rs`).
fn config_text(mods: &[(&str, &str)], installed: &[u32]) -> String {
    let mut s = String::from("[ModData]\n{\n\t[AvailableMods]\n\t{\n");
    s.push_str(&format!("\t\tNumOfMods = {}\n", mods.len()));
    for (i, (name, location)) in mods.iter().enumerate() {
        s.push_str(&format!(
            "\t\t[M{i}]\n\t\t{{\n\t\t\tName = {name}\n\t\t\tLocation = {location}\n\t\t\tAssetsSize = 0\n\t\t}}\n"
        ));
    }
    s.push_str("\t}\n\t[InstalledMods]\n\t{\n");
    s.push_str(&format!("\t\tNumOfMods = {}\n", installed.len()));
    for (i, id) in installed.iter().enumerate() {
        s.push_str(&format!("\t\t[M{i}]\n\t\t{{\n\t\t\tID = {id}\n\t\t}}\n"));
    }
    s.push_str("\t}\n}\n");
    s
}

#[test]
fn a_zero_mod_config_declares_no_mods() {
    let root = scratch("zero-mods");
    write(&root, "mod/config.des", config_text(&[], &[]).as_bytes());
    let d = discover(&root).unwrap();
    assert!(d.config_present);
    assert_eq!(d.declared_available, Some(0));
    assert_eq!(d.declared_installed, Some(0));
    assert!(d.mods.is_empty());
    assert_eq!(d.unresolved, 0);
}

#[test]
fn the_shipped_config_declares_zero_mods() {
    let Some(install) = install_dir() else {
        println!("skip: SPELLFORCE_INSTALL unset");
        return;
    };
    let root = if install.join("mod").join("config.des").is_file() {
        install.clone()
    } else if install
        .join("shard0")
        .join("mod")
        .join("config.des")
        .is_file()
    {
        install.join("shard0")
    } else {
        println!("skip: no mod/config.des under the install");
        return;
    };
    let d = discover(&root).unwrap();
    assert!(
        d.config_present,
        "{} must be present",
        d.config_path.display()
    );
    assert_eq!(
        d.declared_available,
        Some(0),
        "the shipped install declares no available mods"
    );
    assert_eq!(
        d.declared_installed,
        Some(0),
        "the shipped install declares no installed mods"
    );
    assert!(d.mods.is_empty());
}

#[test]
fn an_installed_list_resolves_in_installed_order() {
    let root = scratch("installed-order");
    // Available: 0 = alpha, 1 = beta. Installed: [1, 0] — so beta loads first.
    write(
        &root,
        "mod/config.des",
        config_text(&[("alpha", "mods/alpha"), ("beta", "mods/beta")], &[1, 0]).as_bytes(),
    );
    std::fs::create_dir_all(root.join("mods/alpha")).unwrap();
    std::fs::create_dir_all(root.join("mods/beta")).unwrap();
    let d = discover(&root).unwrap();
    assert_eq!(d.mods.len(), 2);
    assert_eq!(d.mods[0].name, "beta");
    assert_eq!(d.mods[0].declared_id, Some(1));
    assert_eq!(d.mods[0].ordinal, 0);
    assert_eq!(d.mods[1].name, "alpha");
    assert_eq!(d.mods[1].declared_id, Some(0));
}

#[test]
fn a_missing_available_record_is_skipped_and_reported() {
    let root = scratch("bounds-miss");
    write(
        &root,
        "mod/config.des",
        config_text(&[("alpha", "mods/alpha")], &[0, 7]).as_bytes(),
    );
    std::fs::create_dir_all(root.join("mods/alpha")).unwrap();
    let d = discover(&root).unwrap();
    assert_eq!(
        d.mods.len(),
        1,
        "index 7 addresses no record and is skipped"
    );
    assert_eq!(d.unresolved, 1);
}

#[test]
fn a_mod_with_no_database_is_reported_and_the_walk_continues() {
    let root = scratch("no-cff");
    write(
        &root,
        "mod/config.des",
        config_text(&[("alpha", "mods/alpha"), ("beta", "mods/beta")], &[0, 1]).as_bytes(),
    );
    write(&root, "mods/alpha/data.cff", b"not really a cff but a file");
    std::fs::create_dir_all(root.join("mods/beta")).unwrap();
    let d = discover(&root).unwrap();
    assert_eq!(d.mods.len(), 2);
    assert!(d.mods[0].database.is_some(), "alpha ships data.cff");
    assert!(d.mods[1].database.is_none(), "beta ships no data.cff");
    assert!(
        d.notes
            .iter()
            .any(|n| n.contains("beta") && n.contains("data.cff")),
        "the absent database must be a note: {:?}",
        d.notes
    );
}

#[test]
fn a_mod_with_no_scripts_contributes_none() {
    let root = scratch("no-scripts");
    write(
        &root,
        "mod/config.des",
        config_text(&[("alpha", "mods/alpha")], &[0]).as_bytes(),
    );
    write(&root, "mods/alpha/readme.txt", b"nothing to load");
    let d = discover(&root).unwrap();
    let source = &d.mods[0];
    assert!(
        source.loose_root.is_some(),
        "the directory is the loose payload root"
    );
    let plan = plan_mounts(&root, &d, PlanOptions::default());
    let mut vfs = sf_io::vfs::Vfs::new();
    let report = apply(&mut vfs, &plan).unwrap();
    assert!(report.shadowed_total == 0);
    let mut state = sf_mod::new_script_state();
    let scripts = sf_mod::run_scripts(
        &vfs,
        &report,
        &["script/conuserinit.lua".to_string()],
        true,
        &[],
        &mut state,
    )
    .unwrap();
    // The key is missing entirely; the loader reports it and does not invent a mod effect.
    assert_eq!(scripts.runs.len(), 1);
    assert_eq!(scripts.runs[0].status, "missing");
    assert!(scripts.mod_globals.is_empty());
}

#[test]
fn the_plan_is_base_paks_then_the_base_tree_then_mods() {
    let root = scratch("plan-order");
    write(&root, "pak/sf0.pak", b"placeholder");
    write(&root, "pak/sf2.pak", b"placeholder");
    write(&root, "script/base.lua", b"base_value = 1\n");
    write(
        &root,
        "mod/config.des",
        config_text(&[("alpha", "mods/alpha")], &[0]).as_bytes(),
    );
    write(
        &root,
        "mods/alpha/assets/script/alpha.lua",
        b"alpha_value = 2\n",
    );
    let d = discover(&root).unwrap();
    let plan = plan_mounts(&root, &d, PlanOptions::default());
    let kinds: Vec<MountKind> = plan.entries.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![
            MountKind::BasePak,
            MountKind::BasePak,
            MountKind::BaseTree,
            MountKind::ModLooseTree,
        ],
        "recorded order: base paks ascending, base tree, then mods"
    );
    assert_eq!(plan.base_pak_count, 2);
    assert_eq!(plan.mod_count, 1);
    // The attested flags tell an engine mount from our loose extension.
    assert!(plan.entries[0].attested && plan.entries[1].attested);
    assert!(!plan.entries[2].attested, "the base tree is ours");
    assert!(!plan.entries[3].attested, "a loose mod tree is ours");
}

#[test]
fn the_mount_order_is_a_parameter_and_the_shadow_winner_moves_with_it() {
    let root = scratch("order-load-bearing");
    write(&root, "script/shared.lua", b"who = \"base\"\n");
    write(
        &root,
        "mod/config.des",
        config_text(&[("alpha", "mods/alpha")], &[0]).as_bytes(),
    );
    write(
        &root,
        "mods/alpha/assets/script/shared.lua",
        b"who = \"mod\"\n",
    );
    let d = discover(&root).unwrap();

    let recorded = plan_mounts(
        &root,
        &d,
        PlanOptions {
            order: MountOrder::Recorded,
            ..PlanOptions::default()
        },
    );
    let mut vfs = sf_io::vfs::Vfs::new();
    let report = apply(&mut vfs, &recorded).unwrap();
    assert!(
        report.shadowed_total > 0,
        "the mod must shadow the base key: {report:?}"
    );
    let winner = report.winner_of(&vfs, "script/shared.lua").unwrap();
    assert!(
        winner.contains("alpha"),
        "the mod wins in the recorded order: {winner}"
    );
    assert!(
        report
            .shadowed_sample
            .iter()
            .any(|s| s.key == "script/shared.lua" && s.winner.contains("alpha")),
        "the shadowed sample names the winner"
    );

    let inverted = plan_mounts(
        &root,
        &d,
        PlanOptions {
            order: MountOrder::Inverted,
            ..PlanOptions::default()
        },
    );
    let mut vfs2 = sf_io::vfs::Vfs::new();
    let report2 = apply(&mut vfs2, &inverted).unwrap();
    let winner2 = report2.winner_of(&vfs2, "script/shared.lua").unwrap();
    assert!(
        winner2.contains("base tree"),
        "inverted order lets the base win — proving the order is load-bearing: {winner2}"
    );
    assert_ne!(winner, winner2);
}

#[test]
fn a_failing_mod_archive_is_recorded_and_the_walk_continues() {
    let root = scratch("bad-mod-pak");
    write(&root, "script/base.lua", b"base_value = 1\n");
    write(
        &root,
        "mod/config.des",
        config_text(&[("alpha", "mods/alpha")], &[0]).as_bytes(),
    );
    // A file named assets.pak that is not an archive: the mount must fail, be recorded, and
    // not stop the loose tree behind it.
    write(&root, "mods/alpha/assets.pak", b"this is not a pak");
    write(
        &root,
        "mods/alpha/assets/script/alpha.lua",
        b"alpha_value = 2\n",
    );
    let d = discover(&root).unwrap();
    assert!(
        d.mods[0].assets_pak.is_some(),
        "the plan must see the archive"
    );
    let plan = plan_mounts(&root, &d, PlanOptions::default());
    let mut vfs = sf_io::vfs::Vfs::new();
    let report = apply(&mut vfs, &plan).unwrap();
    assert_eq!(
        report.failures.len(),
        1,
        "exactly one refusal: {:?}",
        report.failures
    );
    assert!(
        report.failures[0].contains("assets.pak"),
        "{:?}",
        report.failures
    );
    assert!(
        vfs.resolve("script/alpha.lua").is_some(),
        "the loose tree after the failure still mounted"
    );
    assert!(vfs.resolve("script/base.lua").is_some());
}

#[test]
fn a_caller_mod_list_overrides_the_installed_one() {
    let root = scratch("caller-candidates");
    write(
        &root,
        "mod/config.des",
        config_text(&[("alpha", "mods/alpha")], &[0]).as_bytes(),
    );
    write(&root, "mods/alpha/assets/script/alpha.lua", b"a = 1\n");
    write(&root, "mods/beta/assets/script/beta.lua", b"b = 1\n");
    let d = discover_candidates(&root, &[root.join("mods/beta")]).unwrap();
    assert_eq!(d.source.as_str(), "caller-candidates");
    assert_eq!(d.mods.len(), 1);
    assert_eq!(d.mods[0].name, "beta");
    // The config was still read, so its declared counts are still facts.
    assert_eq!(d.declared_installed, Some(1));
}

#[test]
fn an_unknown_mount_order_spelling_is_refused() {
    assert_eq!(MountOrder::parse("recorded"), Some(MountOrder::Recorded));
    assert_eq!(MountOrder::parse("inverted"), Some(MountOrder::Inverted));
    assert_eq!(MountOrder::parse("newest-first"), None);
}

#[test]
fn a_real_archive_mounts_as_a_mod_assets_pak() {
    let Some(install) = install_dir() else {
        println!("skip: SPELLFORCE_INSTALL unset");
        return;
    };
    let pak_dir = if install.join("pak").join("sf27.pak").is_file() {
        install.join("pak")
    } else {
        install.join("shard0").join("pak")
    };
    let Some(source) = ["sf27.pak", "sf9.pak", "sf6.pak"]
        .iter()
        .map(|n| pak_dir.join(n))
        .find(|p| p.is_file())
    else {
        println!("skip: no small PAK under the install");
        return;
    };
    let root = scratch("real-mod-pak");
    std::fs::create_dir_all(root.join("mods/alpha/assets")).unwrap();
    std::fs::copy(&source, root.join("mods/alpha/assets.pak")).unwrap();
    write(
        &root,
        "mod/config.des",
        config_text(&[("alpha", "mods/alpha")], &[0]).as_bytes(),
    );
    let d = discover(&root).unwrap();
    let plan = plan_mounts(&root, &d, PlanOptions::default());
    let mut vfs = sf_io::vfs::Vfs::new();
    let report = apply(&mut vfs, &plan).unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    let mod_mount = report
        .entries
        .iter()
        .find(|e| e.kind == MountKind::ModAssetsPak)
        .expect("the mod archive is planned");
    assert!(
        mod_mount.keys > 0,
        "the real archive contributed entries: {mod_mount:?}"
    );
    assert!(mod_mount.attested, "an assets.pak is the attested mount");
}

/// `measure_dir` reports the same size and file count `hash_dir` does (it is the same
/// population, stat-only), so a caller that only needs those never reads the bytes.
#[test]
fn measure_dir_agrees_with_hash_dir_without_reading() {
    let root = scratch("measure");
    write(&root, "a.bin", &[1u8; 100]);
    write(&root, "sub/b.bin", &[2u8; 23]);
    write(&root, "sub/deeper/c.bin", &[3u8; 7]);
    let (bytes, files, _hash) = sf_mod::hash_dir(&root).unwrap();
    let (measured_bytes, measured_files) = sf_mod::measure_dir(&root).unwrap();
    assert_eq!((measured_bytes, measured_files), (bytes, files));
    assert_eq!(files, 3);
    let _ = std::fs::remove_dir_all(&root);
}

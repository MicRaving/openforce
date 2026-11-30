// SPDX-License-Identifier: GPL-3.0-or-later
//! A mod's `script/` shadows the install's platform scripts in the game (`docs/MODS.md` 4):
//! the script host mounts the mod set's script folders between the paks and the campaign
//! payload. Skips when no install is configured.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use sf_scriptapi::files::ScriptFiles;

fn install() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    dir.join("pak").is_dir().then_some(dir)
}

fn scratch(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let root = target.join("campfix-r59").join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_mods_ai_free_game_table_is_the_one_the_ai_reads() {
    let Some(install) = install() else {
        return;
    };
    let root = scratch("ai-free-game");
    // The mod ships the free game's table with the raid keys the shipped file leaves to the
    // goal's ctor (0x00775AD0): the times in Lua seconds, the size in figures (AI-04).
    write(
        &root,
        "mods.json",
        br#"{ "mods": [ { "id": "raid", "path": "raid" } ] }"#,
    );
    write(
        &root,
        "raid/sfmod.json",
        br#"{ "id": "raid", "version": "1.0.0", "name": "raid" }"#,
    );
    write(
        &root,
        "raid/script/AiFreeGame.lua",
        br#"
Agressive = {
  MinimalHomePointCrew = 6,
  MaximalHomePointCrew = 12,
  StandbyCrew = 2,
  ScoutGroupSize = 1,
  MaximalNumberScoutGroups = 2,
  AlarmedWaitTime = 100,
  AttackWaitTime = 300,
  AttackFrequency = 50,
  AttackGroupSize = 3,
  Range = 64,
  Enemy = { Clan = Player },
}
Defensive = { MinimalHomePointCrew = 5, Range = 64 }
"#,
    );
    let set = sf_mod::ModSet::resolve(&root);
    assert_eq!(set.ids(), ["raid"]);
    let mount = |vfs: &mut sf_io::vfs::Vfs| {
        assert!(set.mount_scripts(vfs).is_empty());
    };
    let installed = sf_scriptapi::ai::read_ai_script(&install, 63);
    let shipped = installed.free_raid();
    // The shipped file sets the crews and the scout group; the times and the wave size are the
    // goal's ctor values.
    assert_eq!(shipped.min_home_crew, 5);
    assert_eq!(shipped.max_home_crew, 20);
    assert_eq!(shipped.scout_group_size, 2);
    assert_eq!(shipped.attack_wait, 12_000);
    assert_eq!(shipped.attack_frequency, 3_000);
    assert_eq!(shipped.attack_group_size, 0);
    // The mod's copy is the one read when its script folder is mounted (the engine reads the
    // file through the same VFS, so the later mount wins).
    let mounted = sf_scriptapi::ai::read_ai_script_mounted(&install, &mount, 63);
    let raid = mounted.free_raid();
    assert_eq!(raid.min_home_crew, 6);
    assert_eq!(raid.max_home_crew, 12);
    assert_eq!(raid.standby_crew, 2);
    assert_eq!(raid.scout_group_size, 1);
    // Below the engine's floor of 4: the ctor's 4 stays.
    assert_eq!(raid.max_scout_groups, 4);
    // Lua seconds, stored as ticks (x10).
    assert_eq!(raid.alarmed_wait, 1_000);
    assert_eq!(raid.attack_wait, 3_000);
    assert_eq!(raid.attack_frequency, 500);
    assert_eq!(raid.attack_group_size, 3);
    assert_eq!(raid.range, 64);
    // The Defensive table is the mod's too, not the install's.
    assert!(matches!(
        mounted
            .free_defensive
            .as_ref()
            .and_then(|t| t.get("Range")),
        Some(sf_game::ai::AiValue::Number(n)) if *n == 64.0
    ));
}

#[test]
fn a_mods_platform_script_shadows_the_installs() {
    let Some(install) = install() else {
        return;
    };
    let root = scratch("script-shadow");
    write(
        &root,
        "mods.json",
        br#"{ "mods": [ { "id": "early", "path": "early" }, { "id": "late", "path": "late" } ] }"#,
    );
    for (id, body) in [("early", "-- early"), ("late", "-- late")] {
        write(
            &root,
            &format!("{id}/sfmod.json"),
            format!(r#"{{ "id": "{id}", "version": "1.0.0", "name": "{id}" }}"#).as_bytes(),
        );
        write(&root, &format!("{id}/script/p63/n0.lua"), body.as_bytes());
    }
    // Only `early` carries this one: it is served, and the install's other scripts stay.
    write(&root, "early/script/p63/n1.lua", b"-- only early");

    let plain = ScriptFiles::open(&install).unwrap();
    let base = plain.read("script/p63/n0.lua").expect("the install's n0");
    assert_ne!(base, b"-- late");

    let set = sf_mod::ModSet::resolve(&root);
    assert_eq!(set.ids(), ["early", "late"]);
    let files = ScriptFiles::open_mounted(
        &install,
        &|vfs| {
            assert!(set.mount_scripts(vfs).is_empty());
        },
        None,
    )
    .unwrap();
    // The later mod wins over the earlier and over the install.
    assert_eq!(files.read("script/p63/n0.lua").unwrap(), b"-- late");
    assert_eq!(files.read("script\\P63\\n1.lua").unwrap(), b"-- only early");
    // Anything the mods do not carry is the install's.
    assert_eq!(
        files.read("script/p63/n2.lua"),
        plain.read("script/p63/n2.lua")
    );
    // The map roots put the later mod first.
    let roots = set.loose_roots();
    assert!(
        roots.first().is_some_and(|r| r.ends_with("late")),
        "{roots:?}"
    );
}

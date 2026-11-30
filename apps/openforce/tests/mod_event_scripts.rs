// SPDX-License-Identifier: GPL-3.0-or-later
//! A mod's `sfmod.json` `scripts` run at a platform load (`docs/spec/EVENTS-01.md` §4.9): the
//! game reads the manifest's keys, skips a key the install itself serves, and hands the rest to
//! `ScriptApi::set_event_scripts`, exactly as the loading screen does. Skips without an install.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use sf_scriptapi::ScriptApi;

fn install() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    dir.join("pak").is_dir().then_some(dir)
}

fn scratch(name: &str) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let root = target.join("modhooks12").join(name);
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
fn a_manifests_script_runs_at_the_platform_load_and_a_shadow_is_skipped() {
    let Some(install) = install() else {
        return;
    };
    let root = scratch("event-script");
    write(
        &root,
        "mods.json",
        br#"{ "mods": [ { "id": "hooks12", "path": "hooks12" } ] }"#,
    );
    write(
        &root,
        "hooks12/sfmod.json",
        br#"{ "id": "hooks12", "version": "1",
             "scripts": [ { "script": "script/mod/hooks12.lua", "platform": "*" },
                          { "script": "script/conuserinit.lua", "platform": "*" } ] }"#,
    );
    write(
        &root,
        "hooks12/script/mod/hooks12.lua",
        b"GdsMain:SetVariableInt('gfModHooks12Loaded', GlobalVariable, 1)\nEvents.On('figure.death', function(e) end)\n",
    );
    // The second entry shadows a base file the platform load does not run by itself; with the
    // filter it is skipped, without it the event pass would run it once. The counter proves
    // which happened.
    write(
        &root,
        "hooks12/script/conuserinit.lua",
        b"gfModHooksShadow = (gfModHooksShadow or 0) + 1\n",
    );

    let set = sf_mod::ModSet::resolve(&root);
    assert_eq!(set.ids(), ["hooks12"]);
    assert_eq!(
        set.event_scripts(63),
        vec!["script/mod/hooks12.lua", "script/conuserinit.lua"]
    );

    let mut api = ScriptApi::new_mounted(
        &install,
        &|vfs| {
            assert!(set.mount_scripts(vfs).is_empty());
        },
        None,
        63,
    )
    .unwrap();
    assert!(
        api.base_script_exists("script/conuserinit.lua"),
        "the fixture's shadow names a base script"
    );
    let scripts: Vec<String> = set
        .event_scripts(63)
        .into_iter()
        .filter(|key| !api.base_script_exists(key))
        .collect();
    assert_eq!(scripts, vec!["script/mod/hooks12.lua"]);
    api.set_event_scripts(scripts);
    api.load_with(&[], &[]);

    assert_eq!(
        api.global_flag("gfModHooks12Loaded"),
        Some(1),
        "the manifest's script ran: {:?}",
        api.errors()
    );
    let shadow = api
        .eval("return gfModHooksShadow")
        .ok()
        .and_then(|v| v.first().and_then(|v| v.as_number()));
    assert_eq!(
        shadow, None,
        "the shadowed copy was skipped (the base load does not run it)"
    );
    let _ = std::fs::remove_dir_all(&root);
}

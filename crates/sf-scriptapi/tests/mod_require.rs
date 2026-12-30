// SPDX-License-Identifier: GPL-3.0-or-later
//! `require` in a mod script (LUA-55-PLAN §8.1): a mod's 5.5 script requires the mod's own
//! module files, resolved relative to the requiring file through the same mounted set, with
//! `package.loaded` kept apart per mod and no way out of the mod's folder.
//!
//! The fixture mods are written under the lane's `target/` and mounted like a mod's script
//! folders; skips when the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};

use sf_scriptapi::ScriptApi;

/// Write a fixture mod (its files under `root`) and return the root.
fn write_mod(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let root = target.join("script-lua163").join("mod-require").join(tag);
    for (rel, body) in files {
        let path = root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
    }
    root
}

fn text(api: &mut ScriptApi, name: &str) -> String {
    api.eval(&format!("return {name}"))
        .ok()
        .and_then(|v| v.first().and_then(|v| v.to_bytes()))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

#[test]
fn a_mod_requires_its_own_modules() {
    let Some(install) = common::install_root() else {
        return;
    };
    let a = write_mod(
        "moda",
        &[
            (
                "script/moda/main.lua",
                "--!lua55\nseen = require('util')\nseen_loaded = package.loaded['script/moda/util.lua']\nlocal ok = pcall(require, '../modb/util')\nescaped = tostring(ok)\n",
            ),
            ("script/moda/util.lua", "return 'A'\n"),
        ],
    );
    let b = write_mod(
        "modb",
        &[
            (
                "script/modb/main.lua",
                "--!lua55\nseen2 = require('util')\n",
            ),
            ("script/modb/util.lua", "return 'B'\n"),
        ],
    );
    let mut api = ScriptApi::new_mounted(
        &install,
        &|vfs| {
            vfs.add_directory("", &a).unwrap();
            vfs.add_directory("", &b).unwrap();
        },
        None,
        63,
    )
    .expect("script host");
    api.set_event_scripts(vec![
        "script/moda/main.lua".to_string(),
        "script/modb/main.lua".to_string(),
    ]);
    api.run_event_scripts();
    assert!(api.errors().is_empty(), "{:?}", api.errors());
    // Each mod got its own `util`, and `package.loaded` holds both under their paths.
    assert_eq!(text(&mut api, "seen"), "A");
    assert_eq!(text(&mut api, "seen2"), "B");
    assert_eq!(text(&mut api, "seen_loaded"), "A");
    // `..` cannot leave the mod's folder.
    assert_eq!(text(&mut api, "escaped"), "false");
}

#[test]
fn a_mod_handler_is_budgeted() {
    let Some(install) = common::install_root() else {
        return;
    };
    let a = write_mod(
        "modd",
        &[(
            "script/modd/main.lua",
            "--!lua55\nfunction endless()\n  load(function() return 'x' end)\nend\n",
        )],
    );
    let mut api = ScriptApi::new_mounted(
        &install,
        &|vfs| {
            vfs.add_directory("", &a).unwrap();
        },
        None,
        63,
    )
    .expect("script host");
    api.set_event_scripts(vec!["script/modd/main.lua".to_string()]);
    api.run_event_scripts();
    assert!(api.errors().is_empty(), "{:?}", api.errors());
    // The handler runs under HANDLER_STEP_BUDGET: an endless load reader is stopped.
    let r = api.call_ui_handler("endless");
    let e = match r {
        Ok(v) => panic!("the endless reader must be stopped, got {v:?}"),
        Err(e) => e,
    };
    assert!(e.contains("step budget"), "{e}");
}

#[test]
fn a_module_outside_the_folder_is_not_found() {
    let Some(install) = common::install_root() else {
        return;
    };
    let a = write_mod(
        "modc",
        &[(
            "script/modc/main.lua",
            "--!lua55\nlocal ok, err = pcall(require, 'missing')\nmissing = tostring(ok)\nmissing_err = err\n",
        )],
    );
    let mut api = ScriptApi::new_mounted(
        &install,
        &|vfs| {
            vfs.add_directory("", &a).unwrap();
        },
        None,
        63,
    )
    .expect("script host");
    api.set_event_scripts(vec!["script/modc/main.lua".to_string()]);
    api.run_event_scripts();
    assert_eq!(text(&mut api, "missing"), "false");
    assert!(text(&mut api, "missing_err").contains("not found"));
}

/// The asking file is the one the calling function was written in: a handler that runs after its
/// file ended still finds its modules, a module in a folder finds its neighbours, and a chunk made
/// by `load` asks for the file that made it.
#[test]
fn a_handler_and_a_nested_module_ask_from_their_own_file() {
    let Some(install) = common::install_root() else {
        return;
    };
    let a = write_mod(
        "mode",
        &[
            (
                "script/mode/main.lua",
                "--!lua55\nouter = require('lib/first')\nfunction later()\n  late = require('util')\n  made = load(\"return require('util')\")()\nend\n",
            ),
            ("script/mode/util.lua", "return 'main'\n"),
            ("script/mode/lib/first.lua", "return require('util')\n"),
            ("script/mode/lib/util.lua", "return 'lib'\n"),
        ],
    );
    let mut api = ScriptApi::new_mounted(
        &install,
        &|vfs| {
            vfs.add_directory("", &a).unwrap();
        },
        None,
        63,
    )
    .expect("script host");
    api.set_event_scripts(vec!["script/mode/main.lua".to_string()]);
    api.run_event_scripts();
    assert!(api.errors().is_empty(), "{:?}", api.errors());
    assert_eq!(text(&mut api, "outer"), "lib");
    api.call_ui_handler("later").unwrap();
    assert_eq!(text(&mut api, "late"), "main");
    assert_eq!(text(&mut api, "made"), "main");
}

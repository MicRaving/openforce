// SPDX-License-Identifier: GPL-3.0-or-later
//! A call the script host cannot carry out is logged once per call site and kind (r63, item 5):
//! not per call, not per tick. The line names the name, the bucket and the file whose chunk made
//! the call, so a map's gaps can be read straight off a run's log.
//!
//! Needs the install (`SPELLFORCE_INSTALL`); skips when it is absent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;

fn install_root() -> Option<PathBuf> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard")
        });
    (install.join("pak").is_dir() && install.join("data/GameData.cff").is_file()).then_some(install)
}

fn gaps(api: &sf_scriptapi::ScriptApi) -> Vec<String> {
    api.log()
        .into_iter()
        .filter(|l| l.starts_with("script gap:"))
        .collect()
}

#[test]
fn a_recorded_no_op_is_logged_once_for_the_call_site() {
    let Some(install) = install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    // `AddBuilding` is on the engine's surface (0x0067A2A0) and has no binding: the host records
    // it as a no-op, and the gap log says so once for the call site.
    api.eval("AddBuilding(1, 2, 3)").unwrap();
    api.eval("AddBuilding(4, 5, 6)").unwrap();
    api.eval("AddBuilding(7, 8, 9)").unwrap();
    let logged = gaps(&api);
    assert_eq!(logged.len(), 1, "one line, not one per call: {logged:?}");
    assert!(logged[0].contains("AddBuilding"), "{logged:?}");
    assert!(logged[0].contains("recorded no-op"), "{logged:?}");
    assert!(logged[0].contains("outside a file"), "{logged:?}");
    // The name is counted in the coverage report as well, so the census sees it.
    assert_eq!(api.coverage().noop.get("AddBuilding").copied(), Some(3));
}

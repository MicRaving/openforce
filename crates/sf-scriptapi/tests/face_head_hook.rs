// SPDX-License-Identifier: GPL-3.0-or-later
//! The face family's one call (FACE-02-36): `SFSF.Face.ModelledHead(npc, on)` queues a request
//! for the presentation's modelled head of a figure named by its npc id, in call order; the host
//! takes the queue once. A call without an npc id raises; the sim state is not touched.
//!
//! Needs the install (`SPELLFORCE_INSTALL`); skips when it is absent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;

fn install_root() -> Option<PathBuf> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    (install.join("pak").is_dir() && install.join("data/GameData.cff").is_file()).then_some(install)
}

#[test]
fn a_script_requests_and_releases_a_modelled_head_by_npc_id() {
    let Some(install) = install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    assert!(api.take_face_head_requests().is_empty());
    api.eval("SFSF.Face.ModelledHead(1398, 1)").unwrap();
    api.eval("SFSF.Face.ModelledHead(42)").unwrap();
    api.eval("SFSF.Face.ModelledHead(1398, 0)").unwrap();
    assert_eq!(
        api.take_face_head_requests(),
        vec![(1398, true), (42, true), (1398, false)]
    );
    // Taken once.
    assert!(api.take_face_head_requests().is_empty());
    // No npc id: an error, nothing queued.
    assert!(api.eval("SFSF.Face.ModelledHead()").is_err());
    assert!(api.eval("SFSF.Face.ModelledHead(0, 1)").is_err());
    assert!(api.take_face_head_requests().is_empty());
}

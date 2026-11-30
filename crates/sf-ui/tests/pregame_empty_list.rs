// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign screen with no saved hero (S-020): Delete Character, Delete, Load Game and the
//! Accept check are drawn disabled; a hero enables them.
//!
//! Needs the install and the unpacked art (`SPELLFORCE_INSTALL`, `SPELLFORCE_CORPUS`); skips
//! without them.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_ui::pregame::{Pregame, PregameAction};
use sf_ui::text::{UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{AddOns, AssetLoader, DirSource};

fn build() -> Option<Pregame> {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    };
    let (install, corpus) = (dir("SPELLFORCE_INSTALL")?, dir("SPELLFORCE_CORPUS")?);
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    Some(Pregame::new(&mut loader, &strings, AddOns::detect(&install), Some(1)).unwrap())
}

fn enabled(screen: &Pregame, which: impl Fn(&PregameAction) -> bool) -> Vec<bool> {
    screen
        .tree()
        .buttons()
        .filter(|b| b.action().is_some_and(&which))
        .map(|b| b.is_enabled())
        .collect()
}

#[test]
fn no_hero_means_nothing_to_delete_or_load() {
    let Some(mut screen) = build() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let acts = |a: &PregameAction| {
        matches!(
            a,
            PregameAction::DeleteCharacter | PregameAction::DeleteSave | PregameAction::LoadGame
        )
    };
    screen.set_hero_nav(0, 0);
    let off = enabled(&screen, acts);
    assert_eq!(off.len(), 4, "Delete Character, Delete, Load Game, Accept");
    assert!(off.iter().all(|e| !e), "all disabled with no hero");
    // The creating buttons stay live.
    assert!(enabled(&screen, |a| *a == PregameAction::NewCharacter)
        .iter()
        .all(|e| *e));
    screen.set_hero_nav(0, 1);
    assert!(
        enabled(&screen, acts).iter().all(|e| *e),
        "a hero enables them"
    );
}

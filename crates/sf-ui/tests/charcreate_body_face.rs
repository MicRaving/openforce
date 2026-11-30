// SPDX-License-Identifier: GPL-3.0-or-later
//! The Body and Face buttons of the creation screen (PLAY-01-20): a radio pair with Body chosen at
//! the start; Face shows the head arrows (`navToggle`) and the close-up, Body hides them.
//!
//! Needs the install (`SPELLFORCE_INSTALL`) and the unpacked art (`SPELLFORCE_CORPUS`); skips
//! when either is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_ui::text::{UiStrings, LANGUAGE_ENGLISH};
use sf_ui::widget::Widget;
use sf_ui::{AbilityNames, AddOns, AssetLoader, CharAction, CharCreate, DirSource};

fn build() -> Option<CharCreate> {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    };
    let (install, corpus) = (dir("SPELLFORCE_INSTALL")?, dir("SPELLFORCE_CORPUS")?);
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let abilities = AbilityNames::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    Some(
        CharCreate::new(
            &mut loader,
            &strings,
            abilities,
            AddOns::detect(&install),
            40,
            Vec::new(),
            sf_ui::Campaign::OrderOfDawn,
        )
        .unwrap(),
    )
}

fn has_button(cc: &CharCreate, name: &str) -> bool {
    cc.screen()
        .widgets()
        .iter()
        .any(|w| matches!(w, Widget::Button(b) if b.name == name))
}

#[test]
fn body_is_chosen_at_the_start_and_face_brings_the_head_arrows() {
    let Some(mut cc) = build() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    assert!(!cc.face_mode(), "Body is the chosen button at the start");
    assert!(!has_button(&cc, "navToggleLeft") && !has_button(&cc, "navToggleRight"));
    // The arrows do nothing while Body is chosen.
    let head = cc.choice().head;
    cc.act(CharAction::HeadNext);
    assert_eq!(cc.choice().head, head);

    cc.act(CharAction::Face);
    assert!(cc.face_mode());
    assert!(has_button(&cc, "navToggleLeft") && has_button(&cc, "navToggleRight"));
    cc.act(CharAction::HeadNext);
    assert_eq!(cc.choice().head, head + 1);
    cc.act(CharAction::HeadPrev);
    assert_eq!(cc.choice().head, head);

    cc.act(CharAction::Body);
    assert!(!cc.face_mode());
    assert!(!has_button(&cc, "navToggleLeft"));
}

#[test]
fn each_sex_keeps_its_own_head() {
    let Some(mut cc) = build() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    cc.act(CharAction::Face);
    cc.act(CharAction::HeadNext);
    cc.act(CharAction::HeadNext);
    let male_head = cc.choice().head;
    cc.act(CharAction::Female);
    assert!(cc.choice().female);
    assert_eq!(cc.choice().head, 1, "the female head starts at the first");
    cc.act(CharAction::HeadNext);
    let female_head = cc.choice().head;
    cc.act(CharAction::Male);
    assert_eq!(cc.choice().head, male_head);
    cc.act(CharAction::Female);
    assert_eq!(cc.choice().head, female_head);
}

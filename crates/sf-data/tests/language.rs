// SPDX-License-Identifier: GPL-3.0-or-later
//! The text languages of the shipped table (LANG-01): which are present, how each decodes, and the
//! per-row fallback. Corpus test: skipped without `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use std::path::PathBuf;

use sf_data::language::{self, scan_text_languages};
use sf_data::Database;

fn db() -> Option<Database> {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    let shard = install.join("shard0").join("data").join("GameData.cff");
    let path = if shard.is_file() {
        shard
    } else {
        install.join("data").join("GameData.cff")
    };
    Database::load(&path).ok()
}

#[test]
fn the_table_holds_the_seven_languages_and_each_decodes_in_its_code_page() {
    let Some(db) = db() else { return };
    assert_eq!(scan_text_languages(&db), 0b111_1111, "seven languages");
    // "Player data is invalid" (30727) in each language.
    assert_eq!(
        db.text_exact(30727, 1).as_deref(),
        Some("Player data is invalid")
    );
    assert_eq!(
        db.text_exact(30727, 0).as_deref(),
        Some("Spielerdaten sind ungültig")
    );
    assert_eq!(
        db.text_exact(30727, 6).as_deref(),
        Some("Dane gracza są uszkodzone")
    );
    // Russian decodes to Cyrillic letters, not the 1252 mojibake.
    let ru = db.text_exact(30727, 5).unwrap_or_default();
    assert!(
        ru.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)),
        "{ru}"
    );
}

#[test]
fn a_row_the_language_lacks_falls_back_to_english() {
    let Some(db) = db() else { return };
    // Italian holds about half of the texts: find one it lacks and English has.
    let table = db.text_table().expect("text table");
    let lacking = table
        .iter()
        .filter(|r| r.u8("LanguageID") == Some(1))
        .filter_map(|r| r.u16("TextID"))
        .find(|id| db.text_exact(*id, 4).is_none())
        .expect("Italian lacks some text English has");
    assert_eq!(db.text_exact(lacking, 4), None);
    assert_eq!(db.text(lacking, 4), db.text_exact(lacking, 1));
    assert!(db.text(lacking, 4).is_some());
    // The text of the current language follows the setting.
    language::set_text_language(0);
    assert_eq!(
        db.text_now(30727).as_deref(),
        Some("Spielerdaten sind ungültig")
    );
    language::set_text_language(1);
    assert_eq!(
        db.text_now(30727).as_deref(),
        Some("Player data is invalid")
    );
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Every character of every shipped text language reaches a glyph (fonts19, LANG-01).
//!
//! The owner saw French and Spanish text without its special characters. The accented Latin-1
//! letters always drew; what was dropped as a blank were the Windows-1252 characters above
//! U+00FF that the rows use (`…` `’` `œ` `Œ` `“` `”` `–`), because the character-to-cell rule only
//! knew Latin-1. Corpus test: skipped without `SPELLFORCE_CORPUS` and `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::language::{decode_text, font_code_in, font_prefix};
use sf_render::font::FontTable;

fn env_dir(name: &str) -> Option<PathBuf> {
    let dir = std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    dir.is_dir().then_some(dir)
}

#[test]
fn every_character_of_every_language_has_a_glyph_in_every_sheet() {
    let (Some(corpus), Some(install)) =
        (env_dir("SPELLFORCE_CORPUS"), env_dir("SPELLFORCE_INSTALL"))
    else {
        eprintln!("skip: no corpus");
        return;
    };
    let cff = install.join("shard0").join("data").join("GameData.cff");
    let Ok(db) = sf_data::Database::load(&cff) else {
        eprintln!("skip: no GameData.cff");
        return;
    };
    let table = db.text_table().expect("text table");
    let sizes = [
        "0256_06px_l8",
        "0256_08px_l8",
        "0512_10px_l9",
        "0512_12px_l9",
        "0512_14px_l9",
        "1024_18px_l10",
        "1024_24px_l10",
    ];
    for language in 0u8..7 {
        let mut chars = std::collections::BTreeSet::new();
        for record in table
            .iter()
            .filter(|r| r.u8("LanguageID") == Some(language))
        {
            if let Some(bytes) = record.raw_field("String") {
                chars.extend(decode_text(bytes, language).chars());
            }
        }
        assert!(!chars.is_empty(), "language {language} has rows");
        let prefix = font_prefix(language);
        for size in sizes {
            let name = format!("font_fonttable_{prefix}{size}.tga");
            let Ok(bytes) = std::fs::read(corpus.join("texture").join(&name)) else {
                eprintln!("skip {name}");
                continue;
            };
            let face = FontTable::from_tga(&bytes).expect("a font table");
            let missing: Vec<String> = chars
                .iter()
                // The no-break space has an empty cell in every sheet (a blank with the face's
                // fallback advance, as the engine's table gives it).
                .filter(|c| !c.is_control() && **c != '\u{a0}')
                .filter(|&&c| {
                    font_code_in(c, language)
                        .and_then(|code| face.glyph(code))
                        .is_none()
                })
                .map(|c| format!("{c:?} U+{:04X}", u32::from(*c)))
                .collect();
            assert!(
                missing.is_empty(),
                "language {language} {name}: no glyph for {missing:?}"
            );
        }
    }
}

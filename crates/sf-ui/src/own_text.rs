// SPDX-License-Identifier: GPL-3.0-or-later
//! OpenForce's own texts in the languages the game ships (UI-01-324, owner 2026-12-02).
//!
//! The original's text table (chunk 2016) has no row for the labels OpenForce adds: the General and
//! Graphics tabs, the Mods page, the extra options, the Controls page, CUSTOM CAMPAIGNS and
//! QUICKLOAD. They are written here once per language, in `assets/own_text.json`, keyed by their
//! **English text** (which stays the fallback). An entry either reuses a row of the table (`row`:
//! all six languages are that row's text, checked by a corpus test) or is our own translation
//! (`from` names the rows whose words it borrows, when it does).
//!
//! Marked as ours, correctable: a mod (or a player's mod folder) ships `ui/text/own_text.json`, the
//! same shape with only the entries that change, and the app registers it with
//! [`register_overrides`] (the same route as `ui/layout/*.json`); an override wins over the built-in
//! text, in any language, including English.

use std::collections::{BTreeMap, HashMap};
use std::sync::{OnceLock, RwLock};

/// The built-in table (the file is part of the program).
const BUILT_IN: &str = include_str!("../assets/own_text.json");

/// Where a mod keeps its corrections.
pub const OVERRIDE_PATH: &str = "ui/text/own_text.json";

/// One built-in entry: the text per `LanguageID` (English is the key, so its slot is `None`).
struct Entry {
    texts: [Option<String>; 7],
    row: Option<u16>,
}

fn built_in() -> &'static BTreeMap<String, Entry> {
    static TABLE: OnceLock<BTreeMap<String, Entry>> = OnceLock::new();
    TABLE.get_or_init(|| parse(BUILT_IN.as_bytes()).0)
}

type Overrides = RwLock<HashMap<(String, u8), String>>;

fn overrides() -> &'static Overrides {
    static TABLE: OnceLock<Overrides> = OnceLock::new();
    TABLE.get_or_init(Default::default)
}

/// Read a table of this shape: `{"format": 1, "texts": {"<English>": {"ger": "...", "row": 1}}}`.
/// A malformed document gives an empty table and its reason (a mod is untrusted data).
fn parse(bytes: &[u8]) -> (BTreeMap<String, Entry>, Vec<String>) {
    let mut notes = Vec::new();
    let mut map = BTreeMap::new();
    let value: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(v) => v,
        Err(e) => {
            notes.push(format!("not JSON: {e}"));
            return (map, notes);
        }
    };
    let Some(texts) = value.get("texts").and_then(serde_json::Value::as_object) else {
        notes.push("no \"texts\" object".to_string());
        return (map, notes);
    };
    for (english, entry) in texts {
        let Some(entry) = entry.as_object() else {
            notes.push(format!("{english}: not an object"));
            continue;
        };
        let mut out = Entry {
            texts: Default::default(),
            row: entry
                .get("row")
                .and_then(serde_json::Value::as_u64)
                .and_then(|r| u16::try_from(r).ok()),
        };
        for language in sf_data::language::LANGUAGES {
            if let Some(text) = entry.get(language.tag).and_then(serde_json::Value::as_str) {
                if let Some(slot) = out.texts.get_mut(usize::from(language.index)) {
                    *slot = Some(text.to_string());
                }
            }
        }
        map.insert(english.clone(), out);
    }
    (map, notes)
}

/// Every English key of the built-in table.
pub fn keys() -> impl Iterator<Item = &'static str> {
    built_in().keys().map(String::as_str)
}

/// The row of the original's text table an entry reuses whole, if it does.
pub fn row_of(english: &str) -> Option<u16> {
    built_in().get(english)?.row
}

/// The built-in text of `english` in `language` (`None` for English and for a missing text).
pub fn built_in_text(english: &str, language: u8) -> Option<&'static str> {
    built_in()
        .get(english)?
        .texts
        .get(usize::from(language))?
        .as_deref()
}

/// `english` in `language`: a mod's correction, else the built-in text, else the English itself.
pub fn tr_in(english: &str, language: u8) -> String {
    if let Ok(map) = overrides().read() {
        if let Some(text) = map.get(&(english.to_string(), language)) {
            return text.clone();
        }
    }
    built_in_text(english, language)
        .unwrap_or(english)
        .to_string()
}

/// `english` in the text language now in force.
pub fn tr(english: &str) -> String {
    tr_in(english, sf_data::language::text_language())
}

/// `english` in the text language with its `{}` replaced by `value`.
pub fn tr_with(english: &str, value: &str) -> String {
    tr(english).replacen("{}", value, 1)
}

/// Replace the registered corrections (the app fills them from the mod set when it opens the UI's
/// asset source; an empty answer clears them). Returns the log lines for skipped entries.
pub fn register_overrides(read: impl Fn(&str) -> Option<Vec<u8>>) -> Vec<String> {
    let mut lines = Vec::new();
    let mut map = HashMap::new();
    if let Some(bytes) = read(OVERRIDE_PATH) {
        let (entries, notes) = parse(&bytes);
        lines.extend(notes.into_iter().map(|n| format!("{OVERRIDE_PATH}: {n}")));
        // English (`eng`) is a language of the table too: a mod may rename an English label.
        for (key, entry) in entries {
            for (index, text) in entry.texts.into_iter().enumerate() {
                if let (Some(text), Ok(index)) = (text, u8::try_from(index)) {
                    map.insert((key.clone(), index), text);
                }
            }
        }
    }
    if let Ok(mut guard) = overrides().write() {
        *guard = map;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use sf_data::language::{ENGLISH, LANGUAGES};

    /// Every English label the program draws from this table (the lists in the sources).
    fn drawn_labels() -> Vec<String> {
        let mut labels: Vec<String> = crate::options::own_label_texts()
            .into_iter()
            .map(str::to_string)
            .collect();
        labels.extend(crate::keymap::ACTIONS.iter().map(|a| a.label.to_string()));
        // The values and tips of our rows: window modes, key words, the Reset tip, the reasons a
        // language is greyed.
        labels.extend(crate::options::WINDOW_MODE_NAMES.map(str::to_string));
        labels.extend(crate::keymap::DISPLAY_WORDS.map(str::to_string));
        labels.extend((0..10).map(|n| format!("Numpad {n}")));
        labels.extend(
            [
                crate::options::RESET_TIP,
                crate::options_language::NEEDS_FONTS,
                crate::options_language::NO_TEXT_ROWS,
                crate::options_language::NO_SPEECH,
                crate::options_levels::NO_EXTREME,
            ]
            .map(str::to_string),
        );
        labels.extend(
            [
                crate::main_menu::CUSTOM_CAMPAIGNS_LABEL,
                crate::main_menu::QUICKLOAD_LABEL,
                crate::custom::PLAY_LABEL,
                crate::custom::GET_MORE_LABEL,
                crate::custom::UNKNOWN_AUTHOR,
                crate::custom::BY_AUTHOR,
                crate::custom::NOT_REGISTERED,
                crate::custom::AND_MORE,
                crate::custom::NOT_CONVERTED,
                crate::custom::LEGACY_BANNER,
                crate::custom::LEGACY_BANNER_HINT,
                crate::custom::SHADOWED_LEGACY,
                crate::custom::SHADOWED_OTHER,
                crate::modspage::EMPTY_TEXT,
                crate::lanmods::FIX_LABEL,
                crate::lanmods::JOIN_ANYWAY_LABEL,
                crate::lanmods::BACK_LABEL,
                crate::lanmods::OPTIONS_DIFFER,
                crate::lanmods::OPTION_UNKNOWN,
                crate::lanmods::OPTIONS_HINT,
                // MODREPO L5: the browser buttons, the apply banner and the LAN mod warning.
                "Get more mods",
                "Mod changes are ready",
                "Restart now",
                "Later",
                "New campaign available: {}",
                "The host plays with other mods",
                "The game may go out of sync.",
                "Missing",
                "Other version",
                "Extra (will be switched off)",
                "Order differs",
                "Not available: ask the host for it",
                "Your mods already match the host's.",
                "OpenForce Setup was not found",
                // FORMATION-01-10: the formation button's tooltip line.
                "Right click: dissolve the formation.",
                crate::options::PRESS_A_KEY,
                crate::options::NO_KEY,
                crate::options_levels::LOADING_TEXTURES,
            ]
            .map(str::to_string),
        );
        labels.extend(crate::netbox::TEXTS.map(str::to_string));
        labels.extend(crate::extra_hints::TEXTS.map(str::to_string));
        labels.push(crate::options_sound::TIP.to_string());
        labels.push(crate::options_variety::TIP.to_string());
        labels.extend(crate::freegame::OWN_TEXTS.map(str::to_string));
        labels.extend([crate::game_speed::LABEL, crate::game_speed::NETWORK].map(str::to_string));
        labels
    }

    #[test]
    fn every_key_name_the_controls_page_draws_is_a_letter_a_function_key_or_has_a_text() {
        // Every key an action can be bound to by default, and every word of the translated list.
        for info in crate::keymap::ACTIONS {
            for binding in info.defaults {
                let name = crate::keymap::key_name(binding.key);
                let plain = name.chars().count() == 1
                    || name
                        .strip_prefix('F')
                        .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()));
                assert!(
                    plain
                        || built_in_text(name, 0).is_some()
                        || crate::keymap::DISPLAY_WORDS.contains(&name),
                    "key {name} of {} has no text",
                    info.name
                );
            }
        }
        let german = crate::keymap::Binding::ctrl_shift_alt(sf_render::LiveKey::Space);
        assert_eq!(tr_in("Ctrl", 0), "Strg");
        assert_eq!(
            german.text(),
            "Ctrl+Shift+Alt+Space",
            "the settings file stays English"
        );
    }

    #[test]
    fn every_label_has_a_text_in_every_language() {
        let mut missing = Vec::new();
        for label in drawn_labels() {
            for language in LANGUAGES {
                if language.index != ENGLISH && built_in_text(&label, language.index).is_none() {
                    missing.push(format!("{label} / {}", language.tag));
                }
            }
        }
        assert!(missing.is_empty(), "no text for: {missing:?}");
    }

    #[test]
    fn the_table_holds_no_entry_nothing_draws() {
        let drawn: std::collections::BTreeSet<String> = drawn_labels().into_iter().collect();
        let unused: Vec<&str> = keys().filter(|k| !drawn.contains(*k)).collect();
        assert!(unused.is_empty(), "entries nothing draws: {unused:?}");
    }

    #[test]
    fn the_built_in_file_is_a_table() {
        let (map, notes) = parse(BUILT_IN.as_bytes());
        assert!(notes.is_empty(), "{notes:?}");
        assert!(map.len() > 100);
    }

    #[test]
    fn a_text_fits_the_languages_font() {
        // The Russian and Polish sheets are in the language's code page (Windows-1251 / 1250).
        let mut bad = Vec::new();
        for key in keys() {
            for language in LANGUAGES {
                let Some(text) = built_in_text(key, language.index) else {
                    continue;
                };
                for c in text.chars() {
                    if sf_data::language::font_code_in(c, language.index).is_none() {
                        bad.push(format!("{key} / {}: {c:?}", language.tag));
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "characters the font has no cell for: {bad:?}"
        );
    }

    /// The Russian sheets have a cell for the letter io (U+0451, U+0401) in their code page and
    /// nothing drawn in it, so a word with it showed a gap. Russian is as usually written with ie.
    #[test]
    fn a_russian_text_is_written_without_the_letter_the_sheets_leave_empty() {
        let io = |c: char| matches!(c, '\u{451}' | '\u{401}');
        let bad: Vec<&str> = keys()
            .filter(|key| built_in_text(key, 5).is_some_and(|t| t.contains(io)))
            .collect();
        assert!(bad.is_empty(), "written with io: {bad:?}");
    }

    #[test]
    fn every_character_of_a_text_is_drawn_in_every_sheet_of_its_language() {
        // Corpus test: skips without the unpacked game. A cell can carry an advance and no ink
        // (the Russian io): the code page alone does not say that a sheet draws a character.
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") else {
            println!("skip: SPELLFORCE_CORPUS is not set");
            return;
        };
        let dir = std::path::Path::new(&corpus).join("texture");
        let mut bad = std::collections::BTreeSet::new();
        let mut sheets = 0;
        for language in LANGUAGES {
            let texts = keys().filter_map(|key| {
                if language.index == ENGLISH {
                    Some(key)
                } else {
                    built_in_text(key, language.index)
                }
            });
            let used: std::collections::BTreeSet<char> = texts
                .flat_map(str::chars)
                .filter(|c| !c.is_whitespace())
                .collect();
            // The heights of the size steps, a plain face and a `_neg` one.
            for (height, level) in [
                (480, 8),
                (600, 8),
                (768, 9),
                (1024, 9),
                (1200, 9),
                (1440, 10),
                (2160, 10),
            ] {
                for face in [6, 7] {
                    let stem = crate::text::face_stem_in(face, height, language.index)
                        .expect("a measured face");
                    let Ok(bytes) = std::fs::read(dir.join(format!("{stem}_l{level}.tga"))) else {
                        println!("skip: {stem}");
                        continue;
                    };
                    let sheet = sf_render::FontTable::from_tga(&bytes).expect("a font table");
                    sheets += 1;
                    for &c in &used {
                        let drawn = sf_data::language::font_code_in(c, language.index)
                            .and_then(|code| sheet.glyph(code))
                            .is_some_and(|glyph| glyph.ink.is_some());
                        if !drawn {
                            bad.insert(format!("{stem}: {c:?}"));
                        }
                    }
                }
            }
        }
        assert!(sheets > 0, "no font sheet under {}", dir.display());
        assert!(bad.is_empty(), "characters no sheet draws: {bad:?}");
    }

    #[test]
    fn a_borrowed_row_is_the_tables_text_in_every_language() {
        // Corpus test: skips without an install. Every entry that names a `row` carries exactly
        // that row's text in each language (the original's own words, not ours).
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            return;
        };
        let mut wrong = Vec::new();
        let mut rows = 0;
        for key in keys() {
            let Some(row) = row_of(key) else { continue };
            rows += 1;
            for language in LANGUAGES {
                if language.index == ENGLISH {
                    continue;
                }
                let table = db.text_exact(row, language.index);
                if table.as_deref() != built_in_text(key, language.index) {
                    wrong.push(format!("{key} / {}: row {row} = {table:?}", language.tag));
                }
            }
        }
        assert!(rows >= 8, "only {rows} borrowed rows");
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    #[test]
    fn an_unknown_label_and_english_stay_as_they_are() {
        assert_eq!(tr_in("No such label", 0), "No such label");
        assert_eq!(tr_in("General", ENGLISH), "General");
        assert_eq!(tr_in("General", 0), "Allgemein");
        assert_eq!(tr_in("General", 2), "Général");
        assert_eq!(tr_in("General", 6), "Ogólne");
        assert_eq!(tr_in("by {}", 0).replacen("{}", "X", 1), "von X");
    }

    #[test]
    fn a_mod_can_correct_a_text() {
        // The overrides are process-wide: this is the only test that registers any.
        // ("Pause" is asserted by no other test, which read the table at the same time.)
        let doc = br#"{"format":1,"texts":{"Pause":{"ger":"Anhalten","eng":"Halt"}}}"#;
        let lines = register_overrides(|path| (path == OVERRIDE_PATH).then(|| doc.to_vec()));
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(tr_in("Pause", 0), "Anhalten");
        assert_eq!(tr_in("Pause", ENGLISH), "Halt");
        assert_eq!(tr_in("Pause", 3), "Pausa", "the other languages stay");
        let lines = register_overrides(|_| Some(b"not json".to_vec()));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(
            tr_in("Pause", 0),
            "Pause",
            "a bad file clears the corrections"
        );
        register_overrides(|_| None);
    }
}

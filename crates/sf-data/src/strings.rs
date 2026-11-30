// SPDX-License-Identifier: GPL-3.0-or-later
//! String/text lookup over chunk 2016, and the localisation chain (`docs/FORMATS.md` §4).
//!
//! CFF record fields carry a `*ID` field that indexes the text chunk by `TextID`; the game's
//! default language is `LanguageID = 1`. The attributes of the localisation chain
//! (7164 → 30727 "Player data is invalid", …) are measured facts asserted in the tests.

use crate::database::{Database, Record};

/// The German text language (`LanguageID` 0): the shipped table's master set, the last step of
/// the fallback chain (see [`Database::text`]; ours, UI-01-132).
pub const GERMAN: u8 = 0;

impl Database {
    /// The text chunk (2016), whatever schema it resolved to.
    pub fn text_table(&self) -> Option<&crate::database::Table> {
        self.table(2016)
    }

    /// All text rows whose `TextID` matches, in file order (duplicates are kept, never
    /// silently collapsed — the first match is the lookup result).
    pub fn text_by_id(&self, text_id: u16) -> Vec<&Record> {
        let Some(table) = self.text_table() else {
            return Vec::new();
        };
        // One pass over the text table on first use; the table has tens of thousands of rows
        // and boot looks up thousands of ids.
        let index = self.text_index.get_or_init(|| {
            let mut index: std::collections::HashMap<u16, Vec<usize>> =
                std::collections::HashMap::new();
            for (at, r) in table.iter().enumerate() {
                if let Some(id) = r.u16("TextID") {
                    index.entry(id).or_default().push(at);
                }
            }
            index
        });
        index
            .get(&text_id)
            .map(|at| at.iter().filter_map(|i| table.records.get(*i)).collect())
            .unwrap_or_default()
    }

    /// The first text row with the matching `TextID` and exactly this language, decoded in the
    /// language's own code page and NUL-cut for display. No fallback.
    pub fn text_exact(&self, text_id: u16, language: u8) -> Option<String> {
        self.text_by_id(text_id)
            .into_iter()
            .find(|r| r.u8("LanguageID").unwrap_or(1) == language)
            .and_then(|r| r.text_in("Content", language))
    }

    /// The text of `text_id` in `language`; a row the language lacks (the Italian table holds
    /// 13.7 k of the 26 k texts) falls back to the install's own language, then English, then
    /// **German (language 0)** - the shipped table's most complete set (39,070 rows against
    /// English's 25,997) and the only row a few ids have at all (item 7433's body,
    /// `PLAY-01-10`), so a screen never shows a hole (LANG-01; the German step is **ours**,
    /// UI-01-132). The first fallback of each language is logged.
    ///
    /// The engine has no fallback of its own: its text loader (`0x0066B230`) keeps the rows of
    /// the one language `langid.lua`'s `ClientLanguage` names and drops the rest, so a text that
    /// language lacks reads as an empty string (`0x0066E510` zeroes its output). Ours names the
    /// text in German instead of showing nothing.
    pub fn text(&self, text_id: u16, language: u8) -> Option<String> {
        if let Some(t) = self.text_exact(text_id, language) {
            return Some(t);
        }
        let install = crate::language::install_language();
        for fallback in [install, crate::language::ENGLISH, GERMAN] {
            if fallback == language {
                continue;
            }
            if let Some(t) = self.text_exact(text_id, fallback) {
                crate::language::note_text_fallback(language, text_id, fallback);
                return Some(t);
            }
        }
        None
    }

    /// Every text of `language` by `TextID` in one pass (first row wins), with the texts the
    /// language lacks filled from the install's language, then English, then German (language
    /// 0, the most complete set - see [`Database::text`]). The one lookup the catalogue readers
    /// (unit, item and set names, quest texts) share, so they all follow the text-language
    /// setting (LANG-01).
    pub fn text_map(&self, language: u8) -> std::collections::HashMap<u16, String> {
        let mut out = std::collections::HashMap::new();
        let Some(table) = self.text_table() else {
            return out;
        };
        let install = crate::language::install_language();
        for lang in [language, install, crate::language::ENGLISH, GERMAN] {
            for r in table.iter() {
                if r.u8("LanguageID").unwrap_or(1) != lang {
                    continue;
                }
                if let (Some(id), Some(text)) = (r.u16("TextID"), r.text_in("Content", lang)) {
                    out.entry(id).or_insert(text);
                }
            }
        }
        out
    }

    /// [`Database::text_map`] for the language the options say the text reads in.
    pub fn text_map_now(&self) -> std::collections::HashMap<u16, String> {
        self.text_map(crate::language::text_language())
    }

    /// The text of `text_id` in the language the options say the text reads in
    /// ([`crate::language::text_language`]).
    pub fn text_now(&self, text_id: u16) -> Option<String> {
        self.text(text_id, crate::language::text_language())
    }

    /// The localisation chain as `(string_id, text_id, content)`, measured against the real
    /// database. An absent row is reported with an empty content rather than skipped.
    pub fn localisation_chain(&self) -> Vec<(u16, u16, String)> {
        const CHAIN: &[(u16, u16)] = &[
            (7164, 30727),
            (7167, 31437),
            (7168, 31438),
            (7169, 31439),
            (7170, 31440),
        ];
        CHAIN
            .iter()
            .map(|(sid, tid)| (*sid, *tid, self.text_exact(*tid, 1).unwrap_or_default()))
            .collect()
    }

    /// Look up an item's display name through the text chain (`items.NameID`).
    pub fn item_name(&self, item_id: u16) -> Option<String> {
        let item = self
            .table(2003)?
            .find_u16("ItemID", item_id)
            .into_iter()
            .next()?;
        let name_id = item.u16("NameID")?;
        self.text_now(name_id)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::{Database, GERMAN};

    /// A `GameData.cff` image with one text table (chunk 2016, the 566-byte `Text` schema:
    /// u16 `TextID`, u8 `LanguageID`, u8 `Mode`, 50-byte handle, 512-byte content).
    fn texts_database(rows: &[(u16, u8, &str)]) -> Database {
        let mut payload = Vec::new();
        for &(id, language, text) in rows {
            let bytes = text.as_bytes();
            let mut content = vec![0u8; 512];
            content
                .get_mut(..bytes.len())
                .expect("the text fits the content field")
                .copy_from_slice(bytes);
            payload.extend_from_slice(&id.to_le_bytes());
            payload.push(language);
            payload.push(0); // mode: UI text
            payload.extend_from_slice(&[0u8; 50]); // handle
            payload.extend_from_slice(&content);
        }
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 12]);
        out.extend_from_slice(&2016u16.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&payload);
        Database::parse(&out).expect("the text table parses")
    }

    /// UI-01-132 (ours): a text whose only row is German reads in German in an English install
    /// (item 7433's body, PLAY-01-10) - the last step of the chain, after the install's language
    /// and English.
    #[test]
    fn a_german_only_text_reads_in_german() {
        crate::language::set_install_language(crate::language::ENGLISH);
        let db = texts_database(&[
            (7, GERMAN, "Fake chest phoenix"),
            (8, crate::language::ENGLISH, "English only"),
            (9, GERMAN, "Deutsch"),
            (9, crate::language::ENGLISH, "English"),
        ]);
        // The row exists only in language 0: the strict lookup misses, the chain finds German.
        assert_eq!(db.text_exact(7, crate::language::ENGLISH), None);
        assert_eq!(
            db.text(7, crate::language::ENGLISH).as_deref(),
            Some("Fake chest phoenix")
        );
        // A language that has its own row keeps it (German wins over English where both exist).
        assert_eq!(
            db.text(9, crate::language::ENGLISH).as_deref(),
            Some("English")
        );
        assert_eq!(db.text(9, GERMAN).as_deref(), Some("Deutsch"));
        // A text French lacks goes to the install's language (English here) before German.
        assert_eq!(
            db.text(8, 2).as_deref(),
            Some("English only"),
            "the install's language comes before German"
        );
        // The one-pass map has the same chain.
        let map = db.text_map(crate::language::ENGLISH);
        assert_eq!(map.get(&7).map(String::as_str), Some("Fake chest phoenix"));
        assert_eq!(map.get(&9).map(String::as_str), Some("English"));
        // An id in no language stays missing.
        assert_eq!(db.text(4242, crate::language::ENGLISH), None);
    }

    /// The shipped table: item 7433's name row is German only, and the chain now reads it in an
    /// English install instead of leaving the UI to print the id.
    #[test]
    fn the_shipped_tables_german_only_item_name_reads() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            println!("skip: no install");
            return;
        };
        let path = std::path::PathBuf::from(install)
            .join("data")
            .join("GameData.cff");
        let Ok(db) = Database::load(&path) else {
            println!("skip: the install has no readable GameData.cff");
            return;
        };
        crate::language::set_install_language(crate::language::ENGLISH);
        let Some(row) = db.table(2003).and_then(|t| {
            t.find_u16("ItemID", 7433)
                .first()
                .and_then(|r| r.u16("NameID"))
        }) else {
            println!("skip: no item 7433 in this table");
            return;
        };
        assert_eq!(
            db.text_exact(row, crate::language::ENGLISH),
            None,
            "item 7433's name has no English row"
        );
        let german = db.text_exact(row, GERMAN).expect("the German row");
        assert!(!german.trim().is_empty());
        assert_eq!(
            db.text(row, crate::language::ENGLISH).as_deref(),
            Some(german.as_str()),
            "the English UI reads the German row instead of nothing"
        );
        assert_eq!(
            db.item_name(7433).as_deref(),
            Some(german.as_str()),
            "the item's display name follows the chain"
        );
    }
}

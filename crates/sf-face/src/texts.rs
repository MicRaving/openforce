// SPDX-License-Identifier: GPL-3.0-or-later
//! The spoken text of a speech tag, from the text chunk 2016 (`Tag` and `String` columns, as
//! the dialog box reads it: DIALOG-01-15). Used for captions on the diagnostic pictures and by
//! the text-alignment pass (FACE-01 WP-F4).

use sf_data::Database;
use std::collections::HashMap;

/// Lower-cased tag -> text of the given language (rows without a language count as it).
pub fn tag_texts(db: &Database, language: u8) -> HashMap<String, String> {
    let mut by_tag = HashMap::new();
    let Some(table) = db.text_table() else {
        return by_tag;
    };
    for rec in table.iter() {
        if rec.u8("Language").unwrap_or(language) != language {
            continue;
        }
        let Some(tag) = rec.string_display("Tag") else {
            continue;
        };
        let tag = tag.trim().to_ascii_lowercase();
        if tag.is_empty() {
            continue;
        }
        if let Some(text) = rec.string_display("String") {
            by_tag.entry(tag).or_insert(text);
        }
    }
    by_tag
}

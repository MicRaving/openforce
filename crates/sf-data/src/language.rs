// SPDX-License-Identifier: GPL-3.0-or-later
//! The languages of the SpellForce Platinum v1.66 release, and the one shared lookup that says
//! which of them the text and the speech use right now (ours, LANG-01).
//!
//! The text table (chunk 2016) of the shipped `GameData.cff` carries **seven** languages in one
//! file, indexed by `LanguageID`: `0` German, `1` English, `2` French, `3` Spanish, `4` Italian,
//! `5` Russian (Windows-1251) and `6` Polish (Windows-1250). The speech is **not** per language
//! in the data: the speech paths carry no language component, an install holds one language's
//! recordings and `sound\speech\langid.lua` names it (`docs/spec/LANG-01.md`).
//!
//! Two settings pick the language, separately: [`text_language`] (the string table, quest book,
//! dialog subtitles, unit names) and [`audio_language`] (the speech and movie files). Both are
//! process-wide so every reader of language data goes through the same lookup; the shell sets
//! them from the settings and rebuilds what it cached from the text.

use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};

use crate::database::Database;

/// One language of the release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    /// The `LanguageID` of the text rows (and the value the settings store).
    pub index: u8,
    /// The three-letter tag of `langid.lua`'s comment (`ger`, `eng`, ...). Speech overlays live in
    /// a folder of this name.
    pub tag: &'static str,
    /// The language's own name, as the options screen lists it.
    pub name: &'static str,
    /// Whether the base font sheets (`font_fonttable_<size>`, Windows-1252 glyphs) draw the
    /// language. Russian and Polish have their own sheets (`font_fonttable_ru_<size>`,
    /// `font_fonttable_pl_<size>`, codes in Windows-1251 / 1250); see [`font_present`].
    pub font: bool,
}

/// Every language of the text table, by `LanguageID`.
pub const LANGUAGES: [Language; 7] = [
    Language {
        index: 0,
        tag: "ger",
        name: "Deutsch",
        font: true,
    },
    Language {
        index: 1,
        tag: "eng",
        name: "English",
        font: true,
    },
    Language {
        index: 2,
        tag: "fra",
        name: "Français",
        font: true,
    },
    Language {
        index: 3,
        tag: "spa",
        name: "Español",
        font: true,
    },
    Language {
        index: 4,
        tag: "ita",
        name: "Italiano",
        font: true,
    },
    Language {
        index: 5,
        tag: "rus",
        name: "Russian",
        font: false,
    },
    Language {
        index: 6,
        tag: "pol",
        name: "Polski",
        font: false,
    },
];

/// The English text language (the default install's, and the last-resort fallback).
pub const ENGLISH: u8 = 1;

/// The language of a `LanguageID`.
pub fn language(index: u8) -> Option<&'static Language> {
    LANGUAGES.iter().find(|l| l.index == index)
}

/// The language of a three-letter tag (`ger`, `eng`, ...), case-insensitive.
pub fn language_of_tag(tag: &str) -> Option<&'static Language> {
    let tag = tag.trim();
    LANGUAGES.iter().find(|l| l.tag.eq_ignore_ascii_case(tag))
}

/// How the bytes of a language's text rows decode: the Windows code page the release stored them
/// in (`docs/FORMATS.md` §4: language 5 is CP1251, language 6 CP1250, the rest CP1252).
pub fn encoding(language: u8) -> &'static encoding_rs::Encoding {
    match language {
        5 => encoding_rs::WINDOWS_1251,
        6 => encoding_rs::WINDOWS_1250,
        _ => encoding_rs::WINDOWS_1252,
    }
}

/// Decode a text row's bytes in `language`'s code page, cut at the first NUL.
pub fn decode_text(bytes: &[u8], language: u8) -> String {
    let cut = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    let (text, _, _) = encoding(language).decode(bytes.get(..cut).unwrap_or(bytes));
    text.into_owned()
}

/// Encode `text` into `language`'s code page: the bytes a text row stores. `None` when the code
/// page lacks one of its characters.
pub fn encode_text(text: &str, language: u8) -> Option<Vec<u8>> {
    let (bytes, _, unmappable) = encoding(language).encode(text);
    (!unmappable).then(|| bytes.into_owned())
}

static TEXT: AtomicU8 = AtomicU8::new(ENGLISH);
static AUDIO: AtomicU8 = AtomicU8::new(ENGLISH);
static INSTALL: AtomicU8 = AtomicU8::new(ENGLISH);
/// Bit `n` set: the text rows of language `n` are present in the loaded table.
static TEXT_PRESENT: AtomicU32 = AtomicU32::new(1 << ENGLISH);
/// Bit `n` set: speech for language `n` is on disk (the install's own, or an overlay folder).
static AUDIO_PRESENT: AtomicU32 = AtomicU32::new(1 << ENGLISH);

/// The language the text reads in now.
pub fn text_language() -> u8 {
    TEXT.load(Ordering::Relaxed)
}

/// The language the speech and movies play in now.
pub fn audio_language() -> u8 {
    AUDIO.load(Ordering::Relaxed)
}

/// The language the install itself is (`langid.lua`'s `ClientLanguage`): the default of both
/// settings and the language a missing text row or speech file falls back to.
pub fn install_language() -> u8 {
    INSTALL.load(Ordering::Relaxed)
}

/// Record the install's own language.
pub fn set_install_language(index: u8) {
    INSTALL.store(index, Ordering::Relaxed);
}

/// Pick the text language (an unknown index is ignored). Returns whether it changed.
pub fn set_text_language(index: u8) -> bool {
    if language(index).is_none() {
        return false;
    }
    TEXT.swap(index, Ordering::Relaxed) != index
}

/// Pick the speech language (an unknown index is ignored). Returns whether it changed.
pub fn set_audio_language(index: u8) -> bool {
    if language(index).is_none() {
        return false;
    }
    AUDIO.swap(index, Ordering::Relaxed) != index
}

/// Record which text languages the loaded table holds (see [`scan_text_languages`]).
pub fn set_text_present(mask: u32) {
    TEXT_PRESENT.store(mask | (1 << install_language()), Ordering::Relaxed);
}

/// Record which languages have speech on disk.
pub fn set_audio_present(mask: u32) {
    AUDIO_PRESENT.store(mask | (1 << install_language()), Ordering::Relaxed);
}

/// Whether the loaded table holds text rows for `index`.
pub fn text_present(index: u8) -> bool {
    TEXT_PRESENT.load(Ordering::Relaxed) & (1u32 << u32::from(index.min(31))) != 0
}

/// Whether speech for `index` is on disk.
pub fn audio_present(index: u8) -> bool {
    AUDIO_PRESENT.load(Ordering::Relaxed) & (1u32 << u32::from(index.min(31))) != 0
}

/// Bit `n` set: the language's own font sheets (Russian, Polish) were found.
static FONT_PRESENT: AtomicU32 = AtomicU32::new(0);

/// Record which languages have their own font sheets on this machine.
pub fn set_font_present(mask: u32) {
    FONT_PRESENT.store(mask, Ordering::Relaxed);
}

/// Whether a font sheet set that draws `index` exists: the base sheets for the Windows-1252
/// languages, the language's own sheets for Russian and Polish once found.
pub fn font_present(index: u8) -> bool {
    language(index).is_some_and(|l| l.font)
        || FONT_PRESENT.load(Ordering::Relaxed) & (1u32 << u32::from(index.min(31))) != 0
}

/// The name part of the font sheets of `language`: `ru_` / `pl_` for the languages with their own
/// sheets (`font_fonttable_ru_0512_12px`), empty for the base sheets.
pub fn font_prefix(language: u8) -> &'static str {
    match language {
        5 => "ru_",
        6 => "pl_",
        _ => "",
    }
}

/// The sheet cell (code) that draws `c` in the text language's font: the character's byte in the
/// language's code page (Windows-1251 Cyrillic, Windows-1250 Polish), and for the other languages
/// the Latin-1 byte. `None` when the sheet has no cell for it.
pub fn font_code(c: char) -> Option<u8> {
    let scalar = u32::from(c);
    if scalar < 0x80 {
        return u8::try_from(scalar).ok();
    }
    font_code_in(c, text_language())
}

/// [`font_code`] for an explicit language.
pub fn font_code_in(c: char, language: u8) -> Option<u8> {
    let scalar = u32::from(c);
    if scalar < 0x80 {
        return u8::try_from(scalar).ok();
    }
    // The row's own code page decides the cell (the sheet's cells are the code page's bytes): for
    // the base sheets that is Windows-1252, whose 0x80..0x9F block holds `…` `’` `œ` `Œ` `“` `”`
    // `–` `™` and the like, which the French, Spanish, Italian and German rows use. A scalar
    // below 0x100 that the code page leaves unassigned keeps its own value as the cell.
    let mut buf = [0u8; 4];
    let (bytes, _, unmappable) = encoding(language).encode(c.encode_utf8(&mut buf));
    if unmappable {
        return if font_prefix(language).is_empty() {
            u8::try_from(scalar).ok()
        } else {
            None
        };
    }
    match bytes.as_ref() {
        [one] => Some(*one),
        _ => None,
    }
}

/// Whether the options screen lets the player pick `index` as the **text** language: its rows
/// are in the table and a font draws its letters.
pub fn text_selectable(index: u8) -> bool {
    text_present(index) && font_present(index)
}

static FALLBACK_NOTED: AtomicU32 = AtomicU32::new(0);

/// Log, once per language, that a text row fell back to another language.
pub fn note_text_fallback(language: u8, text_id: u16, fallback: u8) {
    let bit = 1u32 << u32::from(language.min(31));
    if FALLBACK_NOTED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        eprintln!(
            "spellforce: note: text {text_id} has no row in language {language}; \
             falling back to language {fallback} (logged once per language)"
        );
    }
}

/// The bit set of the languages the text table holds rows for.
pub fn scan_text_languages(db: &Database) -> u32 {
    let mut mask = 0u32;
    if let Some(table) = db.text_table() {
        for r in table.iter() {
            if let Some(l) = r.u8("LanguageID") {
                mask |= 1u32 << u32::from(l.min(31));
            }
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seven_languages_are_indexed_in_order() {
        for (i, l) in LANGUAGES.iter().enumerate() {
            assert_eq!(usize::from(l.index), i);
        }
        assert_eq!(language_of_tag("FRA").map(|l| l.index), Some(2));
        assert_eq!(language_of_tag("xx"), None);
    }

    #[test]
    fn rows_decode_in_their_languages_code_page() {
        // "Dane gracza są" in CP1250 and a Cyrillic word in CP1251, NUL padded.
        assert_eq!(decode_text(b"Du\xbfy\0\0\0", 6), "Duży");
        assert_eq!(decode_text(b"\xcf\xf0\xe8\xe2\xe5\xf2\0", 5), "Привет");
        assert_eq!(decode_text(b"ung\xfcltig\0\0", 0), "ungültig");
    }

    #[test]
    fn every_byte_of_every_code_page_round_trips() {
        let all: Vec<u8> = (1..=255).collect();
        for language in 0..7 {
            let text = decode_text(&all, language);
            assert_eq!(
                encode_text(&text, language),
                Some(all.clone()),
                "{language}"
            );
        }
        assert_eq!(encode_text("\u{41f}", 1), None);
        assert_eq!(encode_text("\u{fc}", 5), None);
    }

    #[test]
    fn only_languages_a_font_draws_are_selectable_text() {
        set_text_present(0b111_1111);
        set_font_present(0);
        assert!(text_selectable(0));
        assert!(text_selectable(4));
        assert!(!text_selectable(5));
        assert!(!text_selectable(6));
        assert!(!text_selectable(9));
        // The Russian sheets are found: Russian opens, Polish stays shut.
        set_font_present(1 << 5);
        assert!(text_selectable(5));
        assert!(!text_selectable(6));
        set_font_present(0);
        set_text_present(0);
    }

    #[test]
    fn a_character_maps_to_the_cell_of_its_code_page() {
        // Latin text is the same in every language's sheet.
        assert_eq!(font_code_in('A', 5), Some(b'A'));
        assert_eq!(font_code_in('\u{fc}', 0), Some(0xfc));
        // Cyrillic Pe (U+041F) is 0xCF in Windows-1251; Polish l-stroke (U+0142) is 0xB3 in 1250.
        assert_eq!(font_code_in('\u{41f}', 5), Some(0xcf));
        assert_eq!(font_code_in('\u{142}', 6), Some(0xb3));
        // A letter the code page lacks has no cell; the base sheets have none for Cyrillic.
        assert_eq!(font_code_in('\u{41f}', 6), None);
        assert_eq!(font_code_in('\u{41f}', 1), None);
        // The Windows-1252 block above Latin-1: French `œ` `’` `…`, Spanish and German quotes.
        for (c, byte) in [
            ('\u{153}', 0x9c),
            ('\u{152}', 0x8c),
            ('\u{2019}', 0x92),
            ('\u{2026}', 0x85),
            ('\u{201c}', 0x93),
            ('\u{201d}', 0x94),
            ('\u{2013}', 0x96),
            ('\u{e9}', 0xe9),
            ('\u{f1}', 0xf1),
            ('\u{bf}', 0xbf),
            ('\u{a1}', 0xa1),
            ('\u{e7}', 0xe7),
        ] {
            for language in 0..5 {
                assert_eq!(font_code_in(c, language), Some(byte), "{c:?} in {language}");
            }
        }
        assert_eq!(font_prefix(5), "ru_");
        assert_eq!(font_prefix(1), "");
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The two language rows of the options dialog (ours, LANG-01): the language the **text** reads in
//! and the language the **speech** plays in, chosen separately. The engine's own dialog has no
//! such rows (the original is one language per install), so both are ours.
//!
//! The settings file stores the language's `LanguageID` (`0` German .. `6` Polish): `Language.Text`
//! and `Language.Audio`. Both default to the install's own language and act at once. A language
//! whose data is not on this machine stays in the list greyed, with the reason as its tooltip.

use sf_data::language::{self, LANGUAGES};

use crate::options::{Honour, Kind, List, Spec};

/// The text row's label id (ours).
pub const LABEL_TEXT_LANGUAGE: u16 = 0xF0D0;
/// The speech row's label id (ours).
pub const LABEL_AUDIO_LANGUAGE: u16 = 0xF0D1;
/// The text row's label.
pub const TEXT_ROW: &str = "Text language";
/// The speech row's label.
pub const AUDIO_ROW: &str = "Speech language";
/// The settings key of the text language: `[Language] Text`.
pub const TEXT_KEY: (&str, &str) = ("Language", "Text");
/// The settings key of the speech language: `[Language] Audio`.
pub const AUDIO_KEY: (&str, &str) = ("Language", "Audio");

/// The text language row: the Game page, after the AI-knowledge row.
pub const TEXT_SPEC: Spec = Spec {
    mode: 2,
    row: 2,
    section: TEXT_KEY.0,
    key: TEXT_KEY.1,
    label: LABEL_TEXT_LANGUAGE,
    tip: 0,
    kind: Kind::Choice(List::TextLanguage),
    default: language::ENGLISH as i32,
    honour: Honour::Now,
};

/// The speech language row, under the text row.
pub const AUDIO_SPEC: Spec = Spec {
    mode: 2,
    row: 3,
    section: AUDIO_KEY.0,
    key: AUDIO_KEY.1,
    label: LABEL_AUDIO_LANGUAGE,
    tip: 0,
    kind: Kind::Choice(List::AudioLanguage),
    default: language::ENGLISH as i32,
    honour: Honour::Now,
};

/// The reasons a language is greyed (ours; translated by `own_text`).
pub const NEEDS_FONTS: &str =
    "Needs the {} language files: the font sheets with its letters are not installed.";
pub const NO_TEXT_ROWS: &str = "This install's text table has no {} rows.";
pub const NO_SPEECH: &str =
    "No {} speech on this machine: put its files in languages\\{}\\ beside the game.";

/// The name the list shows for entry `n`.
pub fn entry_name(n: usize) -> String {
    LANGUAGES
        .get(n)
        .map_or_else(String::new, |l| l.name.to_string())
}

/// Whether entry `n` of the `list` can be picked on this machine.
pub fn entry_enabled(list: List, n: usize) -> bool {
    let Ok(index) = u8::try_from(n) else {
        return false;
    };
    match list {
        List::TextLanguage => language::text_selectable(index),
        List::AudioLanguage => language::audio_present(index),
        _ => true,
    }
}

/// Why entry `n` is greyed: the tooltip of a language this install cannot offer.
pub fn disabled_reason(list: List, n: usize) -> Option<String> {
    if entry_enabled(list, n) {
        return None;
    }
    let l = LANGUAGES.get(n)?;
    Some(match list {
        List::TextLanguage
            if language::text_present(l.index) && !language::font_present(l.index) =>
        {
            crate::own_text::tr_with(NEEDS_FONTS, l.name)
        }
        List::TextLanguage => crate::own_text::tr_with(NO_TEXT_ROWS, l.name),
        _ => crate::own_text::tr(NO_SPEECH)
            .replacen("{}", l.name, 1)
            .replacen("{}", l.tag, 1),
    })
}

/// The default of a language row: the install's own language.
pub fn install_default() -> i32 {
    i32::from(language::install_language())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_without_its_data_is_greyed_with_a_reason() {
        language::set_install_language(1);
        language::set_text_present(0b111_1111);
        language::set_audio_present(0);
        language::set_font_present(0);
        // Text: Russian has rows but no font sheets; German is fine.
        assert!(entry_enabled(List::TextLanguage, 0));
        assert!(!entry_enabled(List::TextLanguage, 5));
        assert!(disabled_reason(List::TextLanguage, 5)
            .is_some_and(|t| t.contains("Needs the Russian language files")));
        language::set_font_present(1 << 5);
        assert!(entry_enabled(List::TextLanguage, 5));
        language::set_font_present(0);
        // Audio: only the install's own language until an overlay is found.
        assert!(entry_enabled(List::AudioLanguage, 1));
        assert!(!entry_enabled(List::AudioLanguage, 0));
        assert!(
            disabled_reason(List::AudioLanguage, 0).is_some_and(|t| t.contains("languages\\ger"))
        );
        language::set_audio_present(1 << 0);
        assert!(entry_enabled(List::AudioLanguage, 0));
    }
}

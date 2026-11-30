// SPDX-License-Identifier: GPL-3.0-or-later
//! Language names for the pickers.
//!
//! The text table (2016) and the speech folders number their languages with the same index that
//! the install's `langid.lua` documents in its own comment: `0 = ger ; 1 = eng ; 2 = fra ;
//! 3 = spa ; 4 = ita` (`sf_audio::speech::Language`). The editor shows the language's name instead
//! of that number; an index the comment does not cover keeps a plain "Language N" label.

use sf_audio::speech::Language;

/// The name of the language an index stands for, in English: "German", "English", "French",
/// "Spanish" and "Italian" for 0 to 4, otherwise "Language N".
pub fn language_name(index: usize) -> String {
    match u8::try_from(index).ok().and_then(Language::from_index) {
        Some(Language::German) => "German".to_string(),
        Some(Language::English) => "English".to_string(),
        Some(Language::French) => "French".to_string(),
        Some(Language::Spanish) => "Spanish".to_string(),
        Some(Language::Italian) => "Italian".to_string(),
        None => format!("Language {index}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_indices_are_named() {
        assert_eq!(language_name(0), "German");
        assert_eq!(language_name(1), "English");
        assert_eq!(language_name(4), "Italian");
    }

    #[test]
    fn unknown_indices_keep_a_plain_label() {
        assert_eq!(language_name(7), "Language 7");
        assert_eq!(language_name(100_000), "Language 100000");
    }
}

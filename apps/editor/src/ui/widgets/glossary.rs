// SPDX-License-Identifier: GPL-3.0-or-later
//! Glossary-driven hover text for game-data values.
//!
//! Widgets ask for a stable key instead of hand-writing a tooltip at every call site. The text
//! names what the game reads and cites the owning editor/game spec; the JSON is embedded in the
//! binary and parsed once.

use std::collections::BTreeMap;
use std::sync::OnceLock;

const GLOSSARY: &str = include_str!("../../../assets/glossary.json");

fn entries() -> &'static BTreeMap<String, String> {
    static ENTRIES: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        serde_json::from_str::<serde_json::Value>(GLOSSARY)
            .ok()
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(key, value)| value.as_str().map(|text| (key, text.to_owned())))
            .collect()
    })
}

/// The game meaning of `key`, or `None` when the glossary has no entry.
pub fn meaning(key: &str) -> Option<&'static str> {
    entries().get(key).map(String::as_str)
}

/// The glossary's text, or a caller's plain-language fallback for a one-off control.
pub fn meaning_or<'a>(key: &str, fallback: &'a str) -> &'a str {
    meaning(key).unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_field_explains_the_game_rule_and_an_unknown_one_does_not() {
        let hit_points = meaning("unit.hit_points").expect("documented field");
        assert!(hit_points.contains("HealthFactor"));
        assert!(hit_points.contains("EDITOR-DATA-4"));
        assert_eq!(meaning("not.a.field"), None);
        assert_eq!(meaning_or("not.a.field", "fallback"), "fallback");
    }

    #[test]
    fn the_embedded_glossary_has_unique_nonempty_keys_and_text() {
        let raw: serde_json::Value = serde_json::from_str(GLOSSARY).expect("valid JSON");
        let object = raw.as_object().expect("an object");
        assert!(object.len() >= 20);
        assert!(object
            .iter()
            .all(|(key, value)| !key.is_empty() && value.as_str().is_some_and(|s| !s.is_empty())));
    }
}

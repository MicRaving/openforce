// SPDX-License-Identifier: GPL-3.0-or-later
//! Attribute lists that keep every attribute, including the ones this crate does not name.
//!
//! An effect XML's vocabulary is large (the track type list alone has 63 entries in Gold, and the
//! BattleForge successor has 190), so a reader that drops what it does not know loses information.
//! [`Attrs`] is an ordered `Vec<(String, String)>`: typed accessors read the names this crate uses
//! and everything else stays, in file order, and is printed back by [`Attrs::unknown`] for a report.

/// One element's attributes, in file order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attrs {
    pairs: Vec<(String, String)>,
}

impl Attrs {
    /// Build from pairs (used by the parser and the tests).
    #[must_use]
    pub fn new(pairs: Vec<(String, String)>) -> Self {
        Self { pairs }
    }

    /// Add one pair.
    pub fn push(&mut self, name: String, value: String) {
        self.pairs.push((name, value));
    }

    /// Every pair, in file order.
    #[must_use]
    pub fn pairs(&self) -> &[(String, String)] {
        &self.pairs
    }

    /// The value of an attribute.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// A float attribute.
    #[must_use]
    pub fn f32(&self, name: &str) -> Option<f32> {
        self.get(name)?.trim().parse().ok()
    }

    /// An integer attribute.
    #[must_use]
    pub fn u32(&self, name: &str) -> Option<u32> {
        self.get(name)?.trim().parse().ok()
    }

    /// A flag attribute (0/1).
    #[must_use]
    pub fn flag(&self, name: &str) -> bool {
        self.u32(name).is_some_and(|value| value != 0)
    }

    /// Whether the attribute is present.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// The pairs whose name this crate does not name, so a report can list what was preserved.
    #[must_use]
    pub fn unknown<'a>(&'a self, known: &'a [&'a str]) -> Vec<(&'a str, &'a str)> {
        self.pairs
            .iter()
            .filter(|(key, _)| !known.contains(&key.as_str()))
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_typed_values_and_keeps_the_rest() {
        let attrs = Attrs::new(vec![
            ("type".to_string(), "Translate".to_string()),
            ("length".to_string(), "1.5".to_string()),
            ("mode".to_string(), "Loop".to_string()),
            ("something_new".to_string(), "42".to_string()),
        ]);
        assert_eq!(attrs.get("type"), Some("Translate"));
        assert_eq!(attrs.f32("length"), Some(1.5));
        assert_eq!(attrs.u32("something_new"), Some(42));
        assert!(!attrs.flag("mode"));
        assert_eq!(
            attrs.unknown(&["type", "length", "mode"]),
            vec![("something_new", "42")]
        );
    }
}

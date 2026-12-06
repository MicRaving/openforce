// SPDX-License-Identifier: GPL-3.0-or-later
//! The display text of script lines: a text tag's record in the language databases
//! (`SF2-TEXT-LANGUAGE`, `SF2-TEXT-MOUNT`, `SF2-TEXT-TAG`).
//!
//! The scripts pass the German developer text beside the tag only as a fallback, and the shipped
//! Gold files have lost its umlauts, so a line is shown from the tag whenever the language file
//! knows it.

use std::collections::BTreeMap;

use sf2_data::plan::Value;
use sf2_data::Database;

/// The language a product without a `language.xml` speaks (`SF2-TEXT-LANGUAGE`).
const DEFAULT_LANGUAGE: &str = "english";
/// The file that names the language.
const LANGUAGE_XML: &str = "base/sound/speech/language.xml";
/// The layers' data folders, in slot order (`SF2-TEXT-MOUNT`).
const SLOTS: [&str; 2] = ["base/data/", "addon1/data/"];
/// The chunk of the dialog, outcry, cutscene and tutorial lines (`SF2-TEXT-DOMAIN`).
const LINES: u16 = 9050;

/// The lines of the product's language, by tag.
#[derive(Debug, Clone, Default)]
pub struct Texts {
    lines: BTreeMap<String, String>,
}

/// The `name` of the `Language` node of a `language.xml`.
fn language_of(xml: &str) -> Option<&str> {
    let node = xml.get(xml.find("<Language ")?..)?;
    let node = node.get(..node.find('>')?)?;
    let value = node.get(node.find("name=\"")? + "name=\"".len()..)?;
    let name = value.get(..value.find('"')?)?;
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric())).then_some(name)
}

impl Texts {
    /// Read the language files of a product through `read`. A missing file is skipped; one that
    /// does not decode is reported in the returned problems. A later layer's key wins
    /// (`SF2-TEXT-LAYER`: shipped keys never collide).
    #[must_use]
    pub fn load(read: &dyn Fn(&str) -> Option<Vec<u8>>) -> (Self, Vec<String>) {
        let xml = read(LANGUAGE_XML).map(|b| String::from_utf8_lossy(&b).into_owned());
        let language = xml
            .as_deref()
            .and_then(language_of)
            .unwrap_or(DEFAULT_LANGUAGE);
        let mut texts = Self::default();
        let mut problems = Vec::new();
        for slot in SLOTS {
            let path = format!("{slot}{language}.cff");
            let Some(bytes) = read(&path) else {
                continue;
            };
            let database = match Database::from_bytes(&bytes) {
                Ok(database) => database,
                Err(e) => {
                    problems.push(format!("{path}: {e}"));
                    continue;
                }
            };
            let Some(records) = database.records(LINES) else {
                problems.push(format!("{path}: chunk {LINES} is not readable"));
                continue;
            };
            for record in records {
                if let [Value::Str(tag), Value::WStr(text)] = record.fields.as_slice() {
                    texts.lines.insert(tag.clone(), text.clone());
                }
            }
        }
        (texts, problems)
    }

    /// The line of a tag.
    #[must_use]
    pub fn line(&self, tag: &str) -> Option<&str> {
        self.lines.get(tag).map(String::as_str)
    }

    /// How many lines are known.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Whether none is.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// What a line of `tag` shows: the language's record, else `[tag] fallback`
    /// (`SF2-TEXT-TAG`), the script's own text standing in.
    #[must_use]
    pub fn show(&self, tag: &str, fallback: &str) -> String {
        match self.line(tag) {
            Some(text) => text.to_string(),
            None if fallback.is_empty() => format!("[{tag}]"),
            None if tag.is_empty() => fallback.to_string(),
            None => format!("[{tag}] {fallback}"),
        }
    }

    /// A table made from pairs, for tests.
    #[cfg(test)]
    pub(crate) fn of(pairs: &[(&str, &str)]) -> Self {
        Self {
            lines: pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_node_names_the_language() {
        assert_eq!(
            language_of(
                "<Localization><Language name=\"german\" videotrackid=\"1\"/></Localization>"
            ),
            Some("german")
        );
        assert_eq!(language_of("<Localization/>"), None);
        assert_eq!(language_of("<Language name=\"../x\"/>"), None);
    }

    #[test]
    fn a_known_tag_shows_its_record_and_a_miss_the_tag_and_the_script_text() {
        let texts = Texts::of(&[("Bor0", "Brother.")]);
        assert_eq!(texts.show("Bor0", "Bruder."), "Brother.");
        assert_eq!(texts.show("Bor1", "Bruder."), "[Bor1] Bruder.");
        assert_eq!(texts.show("Bor1", ""), "[Bor1]");
        assert_eq!(texts.show("", "Bruder."), "Bruder.");
    }
}

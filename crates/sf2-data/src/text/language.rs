// SPDX-License-Identifier: GPL-3.0-or-later
//! The two language settings of the one SF2 client: the **text** language and the **speech**
//! language.
//!
//! The original has one value: `base/sound/speech/language.xml`'s `Language name`, which it uses both
//! as the language database's file base name and as the speech directory's voice set
//! (`docs/spec/SF2-TEXT.md`, SF2-TEXT-LANGUAGE, `src: 0x006f3850`). The owner's decision binds the
//! port to **two** settings instead: **text defaults to English** (all seven language files are
//! shipped), while **speech follows the install** (`language.xml`, i.e. German on the owner's Faith
//! in Destiny and Demons of the Past copies), so a player hears the voices that are installed.
//!
//! `src: [data]` `base/sound/speech/language.xml`: Gold is `<Language name="english"/>`, Faith in
//! Destiny and Demons of the Past say `german`, and Demons of the Past adds `videotrackid="1"`.

use std::collections::BTreeMap;
use std::fmt;

use sf2_pak::{Layer, ProductMount};

/// The language file the exe opens; its `name` attribute is the language it speaks.
pub const LANGUAGE_XML: &str = "base/sound/speech/language.xml";

/// The literal default of the language reader when the file is absent (`src: 0x006f3850 [decomp]`,
/// the string at `0x00b6d338`).
pub const DEFAULT_LANGUAGE: &str = "english";

/// A language name as the file names spell it (`english`, `german`, …).
///
/// The name is not normalised: Gold spells the Italian file `italien.cff`, Faith in Destiny and
/// Demons of the Past spell it `Italiano.cff`, and the engine derives the file name from this word
/// unchanged (SF2-TEXT-FILES). A setting therefore carries the spelling of the install it was chosen
/// from, and [`shipped`] lists those spellings.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextLanguage(String);

impl TextLanguage {
    /// The default text language of the port (owner decision, binding): English.
    pub fn english() -> Self {
        Self(DEFAULT_LANGUAGE.to_string())
    }

    /// A language by the name a shipped file (or `language.xml`) spells.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// The name as written: the file's base name and the `language.xml` value.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Default for TextLanguage {
    fn default() -> Self {
        Self::english()
    }
}

impl fmt::Display for TextLanguage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
    }
}

/// The language of the shipped speech files (`base/sound/speech/<male|female>/<tag>.mp3`,
/// SF2-TEXT-SPEECH).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpeechLanguage(String);

impl SpeechLanguage {
    /// A language by the name `language.xml` spells.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// The language the install speaks: the `Language name` of its `language.xml`, or the reader's
    /// default (`english`) when the file or the attribute is absent.
    ///
    /// `src: 0x006f3850 [decomp]`: the default is the literal `english`; the routine reads
    /// `base/sound/speech/language.xml` and copies the `Language` node's name attribute. Nothing is
    /// selected per install here: the file is the install's own statement.
    pub fn installed(mount: &ProductMount) -> Self {
        Self(name_attribute(mount).unwrap_or_else(|| DEFAULT_LANGUAGE.to_string()))
    }

    /// The name as written.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Default for SpeechLanguage {
    fn default() -> Self {
        Self(DEFAULT_LANGUAGE.to_string())
    }
}

impl fmt::Display for SpeechLanguage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
    }
}

/// The `name` value of the first `<Language …>` node of `language.xml`, when the install has one.
fn name_attribute(mount: &ProductMount) -> Option<String> {
    let bytes = mount.read(LANGUAGE_XML).ok()?;
    let xml: String = bytes.iter().map(|b| char::from(*b)).collect();
    language_name(&xml)
}

/// The `name` attribute of the first `<Language` tag: the attribute value only, with neither quotes.
///
/// Hand-rolled because the file is eleven lines of one known shape and a whole XML parser is not
/// worth a dependency; every step is a checked `get`, so a malformed file answers `None`.
pub fn language_name(xml: &str) -> Option<String> {
    let open = xml.find("<Language")?;
    let rest = xml.get(open..)?;
    let tag_end = rest.find('>')?;
    let tag = rest.get(..tag_end)?;
    let mut cursor = 0;
    while let Some(found) = tag.get(cursor..)?.find("name") {
        let at = cursor.checked_add(found)?;
        let after = tag.get(at + 4..)?;
        let trimmed = after.trim_start();
        let Some(value) = trimmed.strip_prefix('=') else {
            cursor = at + 4;
            continue;
        };
        let value = value.trim_start();
        let quote = value.chars().next()?;
        if quote != '"' && quote != '\'' {
            cursor = at + 4;
            continue;
        }
        let body = value.get(1..)?;
        let end = body.find(quote)?;
        let name = body.get(..end)?;
        return (!name.is_empty()).then(|| name.to_string());
    }
    None
}

/// Every text language an install ships, in name order, with the spelling its files use.
///
/// A language file is any `<layer>/data/*.cff` except the databases that sit beside it: the layer's
/// `GameData.cff`, Demons of the Past's `Survival.cff` and its `Achievements.cff` (SF2-TEXT-FILES,
/// SF2-ADDONS). Gold keeps its files inside the layer's paks, Faith in Destiny and Demons of the Past
/// ship them unpacked, so both sources are listed. The earliest layer's spelling wins (`italien` on
/// Gold, `Italiano` on the two add-ons).
pub fn shipped(mount: &ProductMount) -> Vec<TextLanguage> {
    const DATABASES: [&str; 3] = ["gamedata", "survival", "achievements"];
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for layer in Layer::ALL {
        // `Mount::keys` is lower-cased with backslashes; the entry keeps the shipped spelling.
        let prefix = format!("{}\\data\\", layer.name().to_lowercase());
        let mut stems: Vec<String> = Vec::new();
        for key in mount.mount().keys() {
            let Some(rest) = key.strip_prefix(prefix.as_str()) else {
                continue;
            };
            if !rest.ends_with(".cff") || rest.contains(['/', '\\']) {
                continue;
            }
            // `keys()` is lower-cased; the entry keeps the shipped spelling.
            let path = format!("{}/data/{rest}", layer.name());
            if let Some((_, entry)) = mount.mount().resolve(&path) {
                if let Some(stem) = entry
                    .name()
                    .rsplit(['/', '\\'])
                    .next()
                    .and_then(|file| file.strip_suffix(".cff"))
                {
                    stems.push(stem.to_string());
                }
            }
        }
        let dir = mount.root().join(layer.name()).join("data");
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_cff = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("cff"));
                if is_cff {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        stems.push(stem.to_string());
                    }
                }
            }
        }
        stems.sort_by_key(|s| s.to_lowercase());
        for stem in stems {
            let lower = stem.to_lowercase();
            if DATABASES.contains(&lower.as_str()) {
                continue;
            }
            found.entry(lower).or_insert(stem);
        }
    }
    found.into_values().map(TextLanguage::new).collect()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn the_name_attribute_is_read_from_the_language_node() {
        let gold = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Localization>\n\t<Language name=\"english\" />\n</Localization>\n";
        assert_eq!(language_name(gold).as_deref(), Some("english"));
        let dotp = "<Localization><Language name='german' videotrackid=\"1\" /></Localization>";
        assert_eq!(language_name(dotp).as_deref(), Some("german"));
    }

    #[test]
    fn a_file_without_the_node_answers_none() {
        assert_eq!(language_name(""), None);
        assert_eq!(language_name("<Localization/>"), None);
        assert_eq!(language_name("<Language name=\"\"/>"), None);
        assert_eq!(language_name("<Language name>"), None);
        assert_eq!(language_name("<Language name=\"english"), None);
    }

    #[test]
    fn the_settings_defaults_are_english_and_the_readers_default_is_english() {
        assert_eq!(TextLanguage::default().as_str(), "english");
        assert_eq!(SpeechLanguage::default().as_str(), DEFAULT_LANGUAGE);
        assert_eq!(TextLanguage::new("german").to_string(), "german");
    }
}

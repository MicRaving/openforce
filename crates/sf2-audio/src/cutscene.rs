// SPDX-License-Identifier: GPL-3.0-or-later
//! Cutscene voice lines: a `CutsceneSay` text tag's entry in the map's `dialog\cutscenetext.lua`,
//! and the voice file that entry names.
//!
//! A cutscene script says `CutsceneSay { TextTag = "Bor0", Tag = "Bor" }`. The text and the voice
//! of that line are a **9050** record whose key is the full take name
//! (`P301_CUT_01INTRO_T001_BOR`), and the voice file is that key lower-cased under
//! `<layer>/sound/speech/` - the shipped `p301_cut_01intro_t001_bor.mp3` [data]. The short tag
//! `Bor0` is the developer's name of the line: the map's `dialog\cutscenetext.lua` lists it with
//! the `Group`, `Take` and `Speaker` the take name is built from, the German source text and the
//! voice direction ([`SF2-TEXT-TAG-SOURCES`](../../docs/spec/SF2-TEXT.md)).
//!
//! ```text
//! Bor0 = { Group = "01Intro", Take = 1, Speaker = "Bor", Text = "..." }
//!        -> p301_cut_01intro_t001_bor.mp3        (voice, 9050 key `P301_CUT_01INTRO_T001_BOR`)
//! ```
//!
//! The builder is the shipped Lua `base/script/gds/GdsCutsceneOutcrySystem.lua`
//! (`GetCutsceneOutcryText`): it loads the map's `dialog/cutscenetext.lua` with `dofile` and
//! formats `"%s_%s_%s_T%003i_%s"` from `GetPlatform()` (`P301`), `"CUT"`, the group, the take and
//! the speaker, upper-cased - or uses the entry's own `Tag` when it has one (`P301_DLG_THORA_001`).
//! A `CutsceneSay` reaches the engine with that take name already as its first parameter
//! (`GetCutsceneSayText`), so the engine's `0x00642E10` builds the file from the take name, not
//! from the short developer tag. This module is the same rule in Rust, for a short tag (a mod's
//! script, or a line the script host did not expand) and for the take name's 9050 text key.
//!
//! This module reads the developer file **as data for the voice file's name only**; the display
//! text stays the 9050 record of the take name (`SF2-TEXT-TAG-SOURCES`). It never executes Lua,
//! keeps no string, and never panics on a file it cannot read.

use std::collections::BTreeMap;

use sf2_pak::Mount;

/// The file under a map's folder that names a cutscene line's take, relative to the map folder.
pub const CUTSCENE_TEXT_FILE: &str = "dialog\\cutscenetext.lua";

/// The infix every built cutscene voice file carries (`p301_cut_<group>_t<take>_<speaker>.mp3`).
pub const CUTSCENE_INFIX: &str = "_cut_";

/// The largest cutscene text file this reader looks at; a larger one is refused rather than read.
pub const MAX_BYTES: usize = 4 << 20;

/// The most entries one file may add (a bound before allocating).
const MAX_ENTRIES: usize = 4096;

/// The most fields one entry may have (a bound against a malformed file).
const MAX_FIELDS: usize = 256;

/// The longest string this reader keeps from the file (a group or a speaker name).
const MAX_STRING: usize = 1024;

/// One cutscene line's take: the three fields the voice file's name is built from, and the
/// optional `Tag` override the shipped builder honours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutsceneLine {
    /// The take's group as the file spells it (`01Intro`).
    pub group: String,
    /// The take number inside the group (`1`).
    pub take: u32,
    /// The speaker's name as the file spells it (`Bor`, `Avatar`).
    pub speaker: String,
    /// The entry's own tag (`P301_DLG_THORA_001`), which wins over the built name when present.
    pub tag: Option<String>,
}

/// The map's `dialog\cutscenetext.lua` entries, keyed by the short text tag a script passes
/// (`Bor0`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CutsceneText {
    entries: BTreeMap<String, CutsceneLine>,
}

impl CutsceneText {
    /// An empty table (a map without the developer file).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Read the shipped `return { ... }` table: one entry per `Name = { Group = "...", Take = n,
    /// Speaker = "..." }`. Comments (`--` and `--[[ ]]`), both quote styles and nested tables are
    /// skipped; an entry without all three fields is left out, and a malformed tail ends the read
    /// with what was found so far. Never panics and never allocates past [`MAX_ENTRIES`].
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Self {
        if bytes.len() > MAX_BYTES {
            return Self::default();
        }
        let mut scan = Scan::new(bytes);
        let mut entries = BTreeMap::new();
        while entries.len() < MAX_ENTRIES {
            scan.skip_space();
            let Some(name) = scan.ident() else {
                if scan.peek().is_some() {
                    scan.bump();
                    continue;
                }
                break;
            };
            scan.skip_space();
            if scan.peek() != Some(b'=') {
                continue;
            }
            scan.bump();
            scan.skip_space();
            if scan.peek() != Some(b'{') {
                if !scan.skip_value(0) {
                    break;
                }
                continue;
            }
            scan.bump();
            match scan.body() {
                Some(line) => {
                    entries.insert(name.to_string(), line);
                }
                None => break,
            }
        }
        Self { entries }
    }

    /// Read a map's developer file through the install's mount.
    ///
    /// # Errors
    ///
    /// The map names no `.map` file, or the map folder carries no readable
    /// `dialog\cutscenetext.lua`.
    pub fn read(mount: &Mount, map: &str) -> Result<Self, String> {
        let key =
            script_key(map).ok_or_else(|| format!("cutscene text: {map} is not a .map path"))?;
        let bytes = mount
            .read(&key)
            .map_err(|error| format!("cutscene text: {key}: {error}"))?;
        Ok(Self::parse(&bytes))
    }

    /// The entry a script's short text tag names (`Bor0`), when the file lists it.
    #[must_use]
    pub fn entry(&self, text_tag: &str) -> Option<&CutsceneLine> {
        self.entries.get(text_tag)
    }

    /// Every entry, tag order.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &CutsceneLine)> + '_ {
        self.entries.iter().map(|(tag, line)| (tag.as_str(), line))
    }

    /// How many entries the file listed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the file listed no entry.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The developer file of the map `map` (`base\map\campaign\p301_iron_fields.map` ->
/// `base\map\campaign\p301_iron_fields\dialog\cutscenetext.lua`), in the mount's key case.
#[must_use]
pub fn script_key(map: &str) -> Option<String> {
    let path = map.replace('/', "\\");
    let lower = path.to_ascii_lowercase();
    let stem = lower.strip_suffix(".map")?;
    Some(format!("{stem}\\{CUTSCENE_TEXT_FILE}"))
}

/// The map's own prefix (`p301`) that a take name starts with, taken from the map file's stem
/// before its first `_`. `None` when `map` is not a `.map` path.
#[must_use]
pub fn map_prefix(map: &str) -> Option<&str> {
    let file = map.rsplit(['\\', '/']).next()?;
    let stem = file
        .rsplit_once('.')
        .filter(|(_, extension)| extension.eq_ignore_ascii_case("map"))
        .map(|(stem, _)| stem)?;
    let prefix = stem.split('_').next()?;
    (!prefix.is_empty()).then_some(prefix)
}

/// The **9050** key of a cutscene line, in upper case (`P301_CUT_01INTRO_T001_BOR`), whose record
/// is the line's display text. An entry's own `Tag` wins over the built name, as the shipped
/// builder does (`P301_DLG_THORA_001`).
///
/// Group and speaker have `_`, whitespace, control and punctuation removed before the name is
/// built, exactly as `GdsCutsceneOutcrySystem.lua` does.
#[must_use]
pub fn text_key(map: &str, line: &CutsceneLine) -> Option<String> {
    if let Some(tag) = line.tag.as_deref().filter(|tag| !tag.is_empty()) {
        return Some(tag.to_ascii_uppercase());
    }
    let prefix = map_prefix(map)?;
    Some(
        format!(
            "{}_CUT_{}_T{:03}_{}",
            sanitise(prefix),
            sanitise(&line.group),
            line.take,
            sanitise(&line.speaker)
        )
        .to_ascii_uppercase(),
    )
}

/// The voice file's stem for a cutscene line of `map`: `p301_cut_01intro_t001_bor`, lower-cased
/// as every shipped speech file is (SF2-AUDIO-SPEECH-PATH).
#[must_use]
pub fn voice_stem(map: &str, line: &CutsceneLine) -> Option<String> {
    text_key(map, line).map(|tag| tag.to_ascii_lowercase())
}

/// The characters the shipped builder keeps: `_`, whitespace, control characters and punctuation
/// are stripped from a group and a speaker.
fn sanitise(text: &str) -> String {
    text.chars()
        .filter(|character| character.is_alphanumeric())
        .collect()
}

/// A bounded scanner over the developer file. Nothing here indexes past the buffer.
struct Scan<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Scan<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.at.saturating_add(offset)).copied()
    }

    fn bump(&mut self) {
        self.at = self.at.saturating_add(1);
    }

    /// Skip whitespace and both Lua comment forms.
    fn skip_space(&mut self) {
        loop {
            match self.peek() {
                Some(b) if b.is_ascii_whitespace() => self.bump(),
                Some(b'-') if self.peek_at(1) == Some(b'-') => {
                    self.bump();
                    self.bump();
                    if self.peek() == Some(b'[') && self.peek_at(1) == Some(b'[') {
                        self.bump();
                        self.bump();
                        while self.peek().is_some() {
                            if self.peek() == Some(b']') && self.peek_at(1) == Some(b']') {
                                self.bump();
                                self.bump();
                                break;
                            }
                            self.bump();
                        }
                    } else {
                        while self.peek().is_some_and(|b| b != b'\n') {
                            self.bump();
                        }
                    }
                }
                _ => return,
            }
        }
    }

    fn ident(&mut self) -> Option<&'a str> {
        let start = self.at;
        match self.peek() {
            Some(b) if b.is_ascii_alphabetic() || b == b'_' => {}
            _ => return None,
        }
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            self.bump();
        }
        self.bytes
            .get(start..self.at)
            .and_then(|raw| std::str::from_utf8(raw).ok())
    }

    /// A quoted string with its simple escapes; at most [`MAX_STRING`] bytes.
    fn quoted(&mut self) -> Option<String> {
        let quote = self.peek()?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        self.bump();
        let mut raw: Vec<u8> = Vec::new();
        while let Some(byte) = self.peek() {
            self.bump();
            if byte == quote {
                return Some(String::from_utf8_lossy(&raw).into_owned());
            }
            if raw.len() >= MAX_STRING {
                return None;
            }
            if byte == b'\\' {
                let escaped = self.peek()?;
                self.bump();
                raw.push(match escaped {
                    b'n' => b'\n',
                    b't' => b'\t',
                    b'r' => b'\r',
                    other => other,
                });
            } else {
                raw.push(byte);
            }
        }
        None
    }

    fn unsigned(&mut self) -> Option<u32> {
        let start = self.at;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.bump();
        }
        self.bytes
            .get(start..self.at)
            .and_then(|raw| std::str::from_utf8(raw).ok())
            .and_then(|digits| digits.parse().ok())
    }

    /// One entry body, after its opening `{`: the fields up to the matching `}`.
    fn body(&mut self) -> Option<CutsceneLine> {
        let (mut group, mut take, mut speaker, mut tag) = (None, None, None, None);
        let mut fields = 0usize;
        loop {
            fields = fields.saturating_add(1);
            if fields > MAX_FIELDS {
                return None;
            }
            self.skip_space();
            match self.peek()? {
                b'}' => {
                    self.bump();
                    break;
                }
                b',' => {
                    self.bump();
                    continue;
                }
                _ => {}
            }
            let key = self.ident()?;
            self.skip_space();
            if self.peek() != Some(b'=') {
                return None;
            }
            self.bump();
            self.skip_space();
            match key {
                "Group" => group = self.quoted(),
                "Take" => take = self.unsigned(),
                "Speaker" => speaker = self.quoted(),
                "Tag" => tag = self.quoted(),
                _ => {
                    if !self.skip_value(0) {
                        return None;
                    }
                }
            }
        }
        Some(CutsceneLine {
            group: group.filter(|value| !value.is_empty())?,
            take: take?,
            speaker: speaker.filter(|value| !value.is_empty())?,
            tag: tag.filter(|value| !value.is_empty()),
        })
    }

    /// Skip one value: a string, a number or identifier, or a nested table.
    fn skip_value(&mut self, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        self.skip_space();
        match self.peek() {
            None => false,
            Some(b'"') | Some(b'\'') => self.quoted().is_some(),
            Some(b'{') => {
                self.bump();
                loop {
                    self.skip_space();
                    match self.peek() {
                        None => return false,
                        Some(b'}') => {
                            self.bump();
                            return true;
                        }
                        Some(b',') => self.bump(),
                        _ => {
                            let start = self.at;
                            if self.ident().is_some() {
                                self.skip_space();
                                if self.peek() == Some(b'=') {
                                    self.bump();
                                    self.skip_space();
                                } else if self.at == start {
                                    return false;
                                }
                            }
                            if !self.skip_value(depth.saturating_add(1)) {
                                return false;
                            }
                        }
                    }
                }
            }
            _ => {
                let start = self.at;
                while self
                    .peek()
                    .is_some_and(|b| b != b',' && b != b'}' && b != b'\n')
                {
                    self.bump();
                }
                self.at > start
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = br#"
        -- Cs 1 Tutorial
        return
        {
            Bor0 =
            {
                Comment = "finding avatar after searching for a while",
                Description = "Bor, human/Shaikan, male, {not a table}",
                Group = "01Intro",
                Take = 1,
                Speaker = "Bor",
                Text = '<wave>Wusste ich doch, dass du zuerst hierher kommen wuerdest?'
            },
            Avatar1 =
            {
                Group = '01Intro',
                Take = 2,
                Speaker = "Avatar",
                Tag = "P301_DLG_THORA_002PC",
                Text = "Bruder.",
            },
            Broken =
            {
                Group = "01Intro",
                Text = "no take and no speaker"
            },
        }
    "#;

    #[test]
    fn the_shipped_shape_yields_group_take_and_speaker() {
        let text = CutsceneText::parse(SAMPLE);
        assert_eq!(text.len(), 2);
        assert_eq!(
            text.entry("Bor0"),
            Some(&CutsceneLine {
                group: "01Intro".to_string(),
                take: 1,
                speaker: "Bor".to_string(),
                tag: None,
            })
        );
        assert_eq!(text.entry("Avatar1").map(|line| line.take), Some(2));
        assert_eq!(
            text.entry("Avatar1").and_then(|line| line.tag.as_deref()),
            Some("P301_DLG_THORA_002PC"),
            "an entry's own Tag is read"
        );
        assert_eq!(
            text.entry("Broken"),
            None,
            "an incomplete entry is left out"
        );
    }

    #[test]
    fn a_file_it_cannot_read_is_empty_not_a_panic() {
        assert!(CutsceneText::parse(b"").is_empty());
        assert!(CutsceneText::parse(b"return { Bor0 =").is_empty());
        assert!(CutsceneText::parse(b"\xff\xfe\x00garbage").is_empty());
        assert!(CutsceneText::parse(&vec![b'x'; MAX_BYTES + 1]).is_empty());
    }

    #[test]
    fn the_take_name_is_the_map_prefix_the_group_the_take_and_the_speaker() {
        let map = "base\\map\\campaign\\p301_iron_fields.map";
        let line = CutsceneLine {
            group: "01Intro".to_string(),
            take: 2,
            speaker: "Avatar".to_string(),
            tag: None,
        };
        assert_eq!(map_prefix(map), Some("p301"));
        assert_eq!(
            voice_stem(map, &line).as_deref(),
            Some("p301_cut_01intro_t002_avatar")
        );
        assert_eq!(
            text_key(map, &line).as_deref(),
            Some("P301_CUT_01INTRO_T002_AVATAR")
        );
        // A take above 99 keeps its digits.
        let late = CutsceneLine {
            group: "13HydraDaed".to_string(),
            take: 120,
            speaker: "NightSong".to_string(),
            tag: None,
        };
        assert_eq!(
            voice_stem(map, &late).as_deref(),
            Some("p301_cut_13hydradaed_t120_nightsong")
        );
        // The shipped builder strips `_`, whitespace, control and punctuation from both names.
        let spaced = CutsceneLine {
            group: "01 Intro".to_string(),
            take: 3,
            speaker: "Night-Song".to_string(),
            tag: None,
        };
        assert_eq!(
            voice_stem(map, &spaced).as_deref(),
            Some("p301_cut_01intro_t003_nightsong")
        );
        // An entry's own Tag wins, upper-cased for the 9050 record and lower-cased for the file.
        let overridden = CutsceneLine {
            group: "07ThoraTalk".to_string(),
            take: 1,
            speaker: "Thora".to_string(),
            tag: Some("P301_DLG_THORA_001".to_string()),
        };
        assert_eq!(
            text_key(map, &overridden).as_deref(),
            Some("P301_DLG_THORA_001")
        );
        assert_eq!(
            voice_stem(map, &overridden).as_deref(),
            Some("p301_dlg_thora_001")
        );
    }

    #[test]
    fn the_developer_file_sits_beside_the_map_file() {
        assert_eq!(
            script_key("base\\map\\campaign\\p301_iron_fields.map").as_deref(),
            Some("base\\map\\campaign\\p301_iron_fields\\dialog\\cutscenetext.lua")
        );
        assert_eq!(
            script_key("addon1/map/campaign/p401_winterlight_peak.map").as_deref(),
            Some("addon1\\map\\campaign\\p401_winterlight_peak\\dialog\\cutscenetext.lua")
        );
        assert_eq!(script_key("p301_iron_fields"), None);
        assert_eq!(map_prefix("p301_iron_fields"), None);
    }
}

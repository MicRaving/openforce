// SPDX-License-Identifier: GPL-3.0-or-later
//! The project file: `.sfedit`, JSON (`docs/EDITOR-PLAN.md` §4.10).
//!
//! A project names the mod it builds — id, display name, version, the mod ids it depends on — and
//! the content files it references (maps, overlays). The file is plain JSON with a schema tag, so
//! a later milestone can extend it without guessing what it reads.
//!
//! # Rules this module keeps
//!
//! * **No panics on input.** Every read is a `serde_json` parse into typed fields; a bad file is
//!   an [`Error`], never a crash. Unknown fields are refused (`deny_unknown_fields`), so a typo in
//!   a hand-edited project is reported instead of silently dropped.
//! * **Bounded.** The file is read with a size cap, and every list is capped, so a hostile or
//!   corrupt file cannot make the editor allocate without bound.
//! * **Round-trip.** [`Project::to_json`] then [`Project::from_json`] returns the same project,
//!   and the bytes are stable (sorted keys by field order, two-space indentation).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sf_mod::manifest::MANIFEST_MAX_BYTES;
use sf_mod::MANIFEST_NAME;

/// The schema tag every project file carries.
pub const SCHEMA: &str = "openforce.sfedit.v1";

/// The file extension a project is saved with.
pub const EXTENSION: &str = "sfedit";

/// The largest project file the editor reads, in bytes. A project is a list of names; a file
/// larger than this is not one.
pub const MAX_PROJECT_BYTES: u64 = 8 * 1024 * 1024;

/// The most entries any one list may hold.
pub const MAX_ENTRIES: usize = 4096;

/// The longest string field (an id, a name, a path), in bytes.
pub const MAX_TEXT_BYTES: usize = 1024;

/// What went wrong reading or writing a project.
#[derive(Debug)]
pub enum Error {
    /// The file could not be read or written.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The file is larger than [`MAX_PROJECT_BYTES`].
    TooLarge { path: PathBuf, bytes: u64 },
    /// The bytes are not a project (bad JSON, a wrong field, a list past its cap).
    Format { path: PathBuf, message: String },
    /// The project is well-formed JSON but not a valid project (an empty id, a bad version).
    Invalid { message: String },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Error::TooLarge { path, bytes } => write!(
                f,
                "{}: {bytes} bytes is larger than the {MAX_PROJECT_BYTES}-byte project limit",
                path.display()
            ),
            Error::Format { path, message } => write!(f, "{}: {message}", path.display()),
            Error::Invalid { message } => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

/// One content file the project references.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentFile {
    /// The file's path, relative to the project file's directory.
    pub path: String,
    /// What kind of content it is (`map`, `overlay`, …). Free text: later milestones add kinds
    /// and older projects keep reading.
    #[serde(default)]
    pub kind: String,
}

/// How the Play button starts the game (UX-22, `docs/spec/EDITOR-HUB.md`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlayTarget {
    /// The saved map in [`PlaySettings::map`], else the map that is open.
    #[default]
    Map,
    /// The game itself, at its campaign (the mod is mounted).
    Campaign,
    /// The game itself, at its free game (the mod is mounted).
    FreeGame,
}

impl PlayTarget {
    /// Every target, in the order the hub lists them.
    pub const ALL: [PlayTarget; 3] = [PlayTarget::Map, PlayTarget::Campaign, PlayTarget::FreeGame];

    /// The word the hub shows.
    pub fn label(self) -> &'static str {
        match self {
            PlayTarget::Map => "A map",
            PlayTarget::Campaign => "The campaign",
            PlayTarget::FreeGame => "Free game",
        }
    }

    /// A script word or the label back to the target.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "map" | "a map" | "open map" => Some(PlayTarget::Map),
            "campaign" | "the campaign" => Some(PlayTarget::Campaign),
            "free-game" | "free game" | "freegame" => Some(PlayTarget::FreeGame),
            _ => None,
        }
    }
}

/// What the Play button starts, and the folders it starts in: stored in the project file, so a
/// project reopens with the same game in view (UX-22).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlaySettings {
    /// A map, the campaign or the free game.
    pub target: PlayTarget,
    /// The map Play starts, relative to the project file's folder (absolute is kept as typed).
    /// Empty: the map that is open.
    pub map: String,
    /// The SpellForce folder this project is played and read with. Empty: the editor's folder.
    pub install: String,
    /// The language the project's texts are written in (the text table's language index; 1 is
    /// English, the game's own). `None` (a file from before UX-22): the editor's own language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<u8>,
}

impl Default for PlaySettings {
    fn default() -> Self {
        Self {
            target: PlayTarget::Map,
            map: String::new(),
            install: String::new(),
            // None: the editor's own language. Its default is 1, English, the game's own
            // (`docs/spec/CAMPAIGN-01.md`: the text table's languages start at 0 = German, so
            // "the first row" is not the game's default).
            language: None,
        }
    }
}

impl PlaySettings {
    /// The map path the project names, resolved against its folder; `None` when it names none.
    pub fn map_path(&self, project_file: Option<&Path>) -> Option<PathBuf> {
        let typed = self.map.trim();
        if typed.is_empty() {
            return None;
        }
        let path = PathBuf::from(typed);
        if path.is_absolute() {
            return Some(path);
        }
        project_file
            .and_then(Path::parent)
            .map(|folder| folder.join(path))
    }

    /// Store `map` the way the project file keeps it: relative to `folder` when it is inside it,
    /// else absolute. The bytes stay plain (`/` on every platform).
    pub fn set_map(&mut self, map: Option<&Path>, folder: Option<&Path>) {
        self.map = match (map, folder) {
            (Some(map), Some(folder)) => match map.strip_prefix(folder) {
                Ok(inner) => inner.to_string_lossy().replace('\\', "/"),
                Err(_) => map.to_string_lossy().replace('\\', "/"),
            },
            (Some(map), None) => map.to_string_lossy().replace('\\', "/"),
            (None, _) => String::new(),
        };
    }

    /// What a hub sentence says Play starts.
    pub fn summary(&self) -> String {
        match self.target {
            PlayTarget::Map => {
                if self.map.trim().is_empty() {
                    "the map that is open".to_string()
                } else {
                    self.map.clone()
                }
            }
            PlayTarget::Campaign => "the campaign".to_string(),
            PlayTarget::FreeGame => "the free game".to_string(),
        }
    }
}

/// Where a project was left: the tab and the selected item, so reopening it puts the modder back
/// (UX-22). Written by the project Save; an empty `tab` means "wherever the editor is".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectSession {
    /// The tab's stable id (`map`, `data`, `campaign`, …).
    pub tab: String,
    /// The selected item, `<owner>:<words>` (`row:2024:12`, `quest:1:1200`, `spell:2100`,
    /// `race:3`, `script:script/p1/Ai.lua`); empty when nothing is selected.
    pub selection: String,
}

/// A `.sfedit` project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// [`SCHEMA`]; checked on read.
    pub schema: String,
    /// The mod's id (lowercase, digits, `-` and `_`).
    pub mod_id: String,
    /// The name a player sees.
    pub display_name: String,
    /// The mod's version, `major.minor.patch`.
    pub version: String,
    /// The mod ids this one loads after (its dependencies).
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// The content files the project references.
    #[serde(default)]
    pub content: Vec<ContentFile>,
    /// What Play starts and the folders it starts in (UX-22).
    #[serde(default)]
    pub play: PlaySettings,
    /// Where the project was left (UX-22).
    #[serde(default)]
    pub session: ProjectSession,
    /// The Assets hub's shortlist: the virtual names of the files the modder starred
    /// (`texture/ember_sword.ktx2`). It lives in the project so a shortlist outlives the session
    /// (`docs/spec/EDITOR-ASSETS.md`, EDITOR-ASSETS-8).
    #[serde(default)]
    pub favourites: Vec<String>,
    /// The maps' named places (EDAUD-49): a quest's Reach place picked by name instead of raw
    /// cells, drawn on the map it names.
    #[serde(default)]
    pub markers: Vec<MapMarker>,
}

/// One named place on one map (EDAUD-49): what SC2's and WC3's markers and regions are to a
/// campaign — a name, a cell and a reach, saved with the project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapMarker {
    /// The name the quest editor's picker and the map's overlay show.
    pub name: String,
    /// The map the marker sits on, as the campaign's platform row names it
    /// (`Campaign\001_liannon`, no `.map`).
    pub map: String,
    /// The marked cell.
    pub cell: (u16, u16),
    /// How many cells around the cell the marker reaches.
    pub radius: u16,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            schema: SCHEMA.to_string(),
            mod_id: "new-mod".to_string(),
            display_name: "New mod".to_string(),
            version: "0.1.0".to_string(),
            dependencies: Vec::new(),
            content: Vec::new(),
            play: PlaySettings::default(),
            session: ProjectSession::default(),
            favourites: Vec::new(),
            markers: Vec::new(),
        }
    }
}

impl Project {
    /// A fresh, empty project: the state "File → New" starts from.
    pub fn new() -> Self {
        Self::default()
    }

    /// Read a project from a file.
    pub fn load(path: &Path) -> Result<Self, Error> {
        let meta = std::fs::metadata(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if meta.len() > MAX_PROJECT_BYTES {
            return Err(Error::TooLarge {
                path: path.to_path_buf(),
                bytes: meta.len(),
            });
        }
        let bytes = std::fs::read(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_json(&bytes).map_err(|e| match e {
            Error::Format { message, .. } => Error::Format {
                path: path.to_path_buf(),
                message,
            },
            other => other,
        })
    }

    /// Write the project to a file, and its mod manifest (`sfmod.json`, `docs/MODS.md` §3a) into
    /// the same folder: the folder the project is the mod of.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let text = self.to_json()?;
        let dir = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("."),
        };
        // The manifest is built before anything is written: a hand-edited `sfmod.json` this code
        // cannot read stops the save, so the two files are never left half-updated.
        let manifest = self.manifest_text(&dir)?;
        std::fs::create_dir_all(&dir).map_err(|source| Error::Io {
            path: dir.clone(),
            source,
        })?;
        write_atomic(path, text.as_bytes())?;
        write_atomic(&dir.join(MANIFEST_NAME), manifest.as_bytes())
    }

    /// Write only the project file (no manifest, no content): the editor's own bookkeeping (the
    /// tab and selected item a project reopens to, UX-22) is written this way, so a tab switch
    /// never rewrites the mod's files. Atomic: a reader sees the old file or the new one.
    pub fn write_file(&self, path: &Path) -> Result<(), Error> {
        let text = self.to_json()?;
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|source| Error::Io {
                path: dir.to_path_buf(),
                source,
            })?;
        }
        write_atomic(path, text.as_bytes())
    }

    /// The `sfmod.json` a save writes into `dir`: the project's id, name, version and dependencies
    /// set over what the file holds now, so a field added by hand (`author`, `licence`, `description`,
    /// a dependency's `min_version`) survives. The project owns `depends`: an entry it no longer
    /// names is dropped, and a kept entry keeps its own spelling.
    fn manifest_text(&self, dir: &Path) -> Result<String, Error> {
        let path = dir.join(MANIFEST_NAME);
        let mut object = read_manifest_object(&path)?;
        object.insert("id".to_string(), Value::String(self.mod_id.clone()));
        object.insert("name".to_string(), Value::String(self.display_name.clone()));
        object.insert("version".to_string(), Value::String(self.version.clone()));
        let existing = match object.remove("depends") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(entries)) => entries,
            Some(_) => {
                return Err(Error::Format {
                    path,
                    message: "\"depends\" is not an array; fix it before saving".to_string(),
                })
            }
        };
        let mut depends: Vec<Value> = existing
            .into_iter()
            .filter(|entry| {
                depends_id(entry).is_some_and(|id| self.dependencies.iter().any(|d| d == id))
            })
            .collect();
        for dep in &self.dependencies {
            if !depends
                .iter()
                .any(|entry| depends_id(entry) == Some(dep.as_str()))
            {
                depends.push(Value::String(dep.clone()));
            }
        }
        object.insert("depends".to_string(), Value::Array(depends));
        let mut text =
            serde_json::to_string_pretty(&Value::Object(object)).map_err(|e| Error::Format {
                path,
                message: format!("serialise the manifest: {e}"),
            })?;
        text.push('\n');
        Ok(text)
    }

    /// The project as pretty JSON plus a final newline.
    pub fn to_json(&self) -> Result<String, Error> {
        let mut text = serde_json::to_string_pretty(self).map_err(|e| Error::Format {
            path: PathBuf::new(),
            message: format!("serialise the project: {e}"),
        })?;
        text.push('\n');
        Ok(text)
    }

    /// Parse a project from bytes. Never panics; every problem is an [`Error`].
    pub fn from_json(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() as u64 > MAX_PROJECT_BYTES {
            return Err(Error::TooLarge {
                path: PathBuf::new(),
                bytes: bytes.len() as u64,
            });
        }
        let project: Project = serde_json::from_slice(bytes).map_err(|e| Error::Format {
            path: PathBuf::new(),
            message: format!("not a project file: {e}"),
        })?;
        project.validate()?;
        Ok(project)
    }

    /// Check the fields a JSON parse cannot: the schema tag, the id shape, the version, the caps.
    pub fn validate(&self) -> Result<(), Error> {
        let invalid = |message: String| Err(Error::Invalid { message });
        if self.schema != SCHEMA {
            return invalid(format!("schema is '{}', expected '{SCHEMA}'", self.schema));
        }
        check_id("mod id", &self.mod_id)?;
        check_text("display name", &self.display_name)?;
        if self.display_name.trim().is_empty() {
            return invalid("display name is empty".to_string());
        }
        check_version(&self.version)?;
        if self.dependencies.len() > MAX_ENTRIES {
            return invalid(format!(
                "{} dependencies is more than the {MAX_ENTRIES} a project may list",
                self.dependencies.len()
            ));
        }
        for (i, dep) in self.dependencies.iter().enumerate() {
            check_id(&format!("dependency {i}"), dep)?;
            if dep == &self.mod_id {
                return invalid(format!("the mod depends on itself ('{dep}')"));
            }
        }
        if self.content.len() > MAX_ENTRIES {
            return invalid(format!(
                "{} content files is more than the {MAX_ENTRIES} a project may list",
                self.content.len()
            ));
        }
        for (i, file) in self.content.iter().enumerate() {
            check_text(&format!("content file {i} path"), &file.path)?;
            if file.path.trim().is_empty() {
                return invalid(format!("content file {i} has an empty path"));
            }
            check_text(&format!("content file {i} kind"), &file.kind)?;
        }
        check_text("play map", &self.play.map)?;
        check_text("play install", &self.play.install)?;
        if let Some(language) = self.play.language {
            if language > 4 {
                return invalid(format!(
                    "play language {language} is not one of the text table's languages (0 to 4)"
                ));
            }
        }
        check_text("session tab", &self.session.tab)?;
        check_text("session selection", &self.session.selection)?;
        if self.favourites.len() > MAX_ENTRIES {
            return invalid(format!(
                "{} favourites is more than the {MAX_ENTRIES} a project may list",
                self.favourites.len()
            ));
        }
        for (i, name) in self.favourites.iter().enumerate() {
            check_text(&format!("favourite {i}"), name)?;
            if name.trim().is_empty() {
                return invalid(format!("favourite {i} is empty"));
            }
        }
        Ok(())
    }

    /// The shortlist as the Assets hub stores it: trimmed, each name once, in the project's order.
    /// A name the project cannot hold (empty, a control character) is dropped rather than making
    /// the next Save refuse the whole project.
    pub fn favourite_names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for name in &self.favourites {
            let name = name.trim();
            if name.is_empty()
                || name.len() > MAX_TEXT_BYTES
                || name.chars().any(char::is_control)
                || out.iter().any(|kept| kept == name)
            {
                continue;
            }
            out.push(name.to_string());
            if out.len() >= MAX_ENTRIES {
                break;
            }
        }
        out
    }

    /// Add a content file, unless the same path is listed already (the content editors call
    /// this when a map or an overlay is created; the shell only lists what is there).
    pub fn add_content(&mut self, path: impl Into<String>, kind: impl Into<String>) {
        let file = ContentFile {
            path: path.into(),
            kind: kind.into(),
        };
        if !self.content.contains(&file) && self.content.len() < MAX_ENTRIES {
            self.content.push(file);
        }
    }
}

/// The id a `depends` entry names: a plain string, or the `id` of an object entry.
fn depends_id(entry: &Value) -> Option<&str> {
    match entry {
        Value::String(id) => Some(id.as_str()),
        Value::Object(object) => object.get("id").and_then(Value::as_str),
        _ => None,
    }
}

/// The JSON object a manifest file holds now, or an empty one when there is no file. A file that
/// is not one JSON object (or is too large to be a manifest) is an error: the save never
/// overwrites a file it cannot read.
fn read_manifest_object(path: &Path) -> Result<Map<String, Value>, Error> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(source) => {
            return Err(Error::Io {
                path: path.to_path_buf(),
                source,
            })
        }
    };
    if meta.len() > MANIFEST_MAX_BYTES {
        return Err(Error::Format {
            path: path.to_path_buf(),
            message: format!(
                "{} bytes is larger than the {MANIFEST_MAX_BYTES}-byte manifest limit; not overwritten",
                meta.len()
            ),
        });
    }
    let bytes = std::fs::read(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(object)) => Ok(object),
        _ => Err(Error::Format {
            path: path.to_path_buf(),
            message: "is not one JSON object; fix or remove it, it was not overwritten".to_string(),
        }),
    }
}

/// Write `bytes` to `path` through a temporary file beside it, so a reader sees the old file or
/// the new one, never half of one.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut tmp_name = path.as_os_str().to_os_string();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    std::fs::write(&tmp, bytes).map_err(|source| Error::Io {
        path: tmp.clone(),
        source,
    })?;
    std::fs::rename(&tmp, path).map_err(|source| {
        let _ = std::fs::remove_file(&tmp);
        Error::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

fn check_text(what: &str, text: &str) -> Result<(), Error> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(Error::Invalid {
            message: format!("{what} is longer than {MAX_TEXT_BYTES} bytes"),
        });
    }
    if text.chars().any(char::is_control) {
        return Err(Error::Invalid {
            message: format!("{what} contains a control character"),
        });
    }
    Ok(())
}

/// A mod id: lowercase ASCII letters and digits, `-` and `_`, at least one character.
fn check_id(what: &str, id: &str) -> Result<(), Error> {
    check_text(what, id)?;
    if id.is_empty() {
        return Err(Error::Invalid {
            message: format!("{what} is empty"),
        });
    }
    let ok = id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !ok {
        return Err(Error::Invalid {
            message: format!("{what} '{id}' must be lowercase letters, digits, '-' or '_'"),
        });
    }
    Ok(())
}

/// A version: three dot-separated decimal numbers.
fn check_version(version: &str) -> Result<(), Error> {
    check_text("version", version)?;
    let parts: Vec<&str> = version.split('.').collect();
    let ok = parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()));
    if !ok {
        return Err(Error::Invalid {
            message: format!("version '{version}' is not major.minor.patch"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Project {
        let mut project = Project::new();
        project.mod_id = "demo-campaign".to_string();
        project.display_name = "Demo campaign".to_string();
        project.version = "1.2.3".to_string();
        project.dependencies.push("base-rules".to_string());
        project.add_content("maps/start.sfmap", "map");
        project.add_content("overlays/units.toml", "overlay");
        project.play.target = PlayTarget::Campaign;
        project.play.map = "maps/start_edited.map".to_string();
        project.play.install = "D:/SpellForce".to_string();
        project.play.language = Some(3);
        project.session.tab = "campaign".to_string();
        project.session.selection = "quest:1:1200".to_string();
        project
            .favourites
            .push("texture/ember_sword.ktx2".to_string());
        project.markers.push(MapMarker {
            name: "The old bridge".to_string(),
            map: "Campaign\\001_liannon".to_string(),
            cell: (120, 84),
            radius: 6,
        });
        project
    }

    #[test]
    fn a_new_project_is_valid_and_empty() {
        let project = Project::new();
        assert_eq!(project.schema, SCHEMA);
        assert!(project.dependencies.is_empty());
        assert!(project.content.is_empty());
        project.validate().expect("a fresh project is valid");
    }

    #[test]
    fn a_project_round_trips_through_json() {
        let project = sample();
        let text = project.to_json().expect("serialise");
        let back = Project::from_json(text.as_bytes()).expect("parse");
        assert_eq!(project, back);
        // The bytes are stable: a second save writes the same file.
        assert_eq!(text, back.to_json().expect("serialise again"));
    }

    #[test]
    fn the_json_is_readable_and_tagged() {
        let text = sample().to_json().expect("serialise");
        assert!(text.starts_with("{\n  \"schema\": \"openforce.sfedit.v1\","));
        assert!(text.contains("\"mod_id\": \"demo-campaign\""));
        assert!(text.ends_with("}\n"));
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["content"][0]["path"], "maps/start.sfmap");
    }

    #[test]
    fn a_minimal_file_reads_with_defaults() {
        let text =
            r#"{"schema":"openforce.sfedit.v1","mod_id":"m","display_name":"M","version":"0.0.1"}"#;
        let project = Project::from_json(text.as_bytes()).expect("minimal project");
        assert!(project.dependencies.is_empty());
        assert!(project.content.is_empty());
        assert_eq!(project.play, PlaySettings::default());
        assert_eq!(project.play.target, PlayTarget::Map);
        assert_eq!(project.play.language, None, "the editor's own language");
        assert!(project.session.tab.is_empty());
        assert!(project.session.selection.is_empty());
        assert!(project.markers.is_empty(), "a file from before EDAUD-49");
    }

    /// The Play settings and the session round-trip through the project file, and the old
    /// spelling still reads (a file from before UX-22 has no `play` or `session` object).
    #[test]
    fn the_play_settings_and_the_session_round_trip() {
        let project = sample();
        let text = project.to_json().expect("serialise");
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["play"]["target"], "campaign");
        assert_eq!(value["play"]["install"], "D:/SpellForce");
        assert_eq!(value["play"]["language"], 3);
        assert_eq!(value["session"]["selection"], "quest:1:1200");
        let back = Project::from_json(text.as_bytes()).expect("parse");
        assert_eq!(back.play, project.play);
        assert_eq!(back.session, project.session);

        for name in ["map", "campaign", "free-game"] {
            assert_eq!(
                PlayTarget::from_name(name).map(|t| serde_json::to_value(t).unwrap()),
                Some(serde_json::Value::String(name.to_string())),
                "{name}"
            );
        }
    }

    #[test]
    fn a_project_names_its_map_inside_its_own_folder() {
        let mut play = PlaySettings::default();
        let folder = Path::new("C:/mods/demo");
        play.set_map(Some(Path::new("C:/mods/demo/maps/a.map")), Some(folder));
        assert_eq!(play.map, "maps/a.map");
        assert_eq!(
            play.map_path(Some(Path::new("C:/mods/demo/demo.sfedit"))),
            Some(PathBuf::from("C:/mods/demo/maps/a.map"))
        );
        // A map outside the project stays absolute.
        play.set_map(Some(Path::new("D:/other/b.map")), Some(folder));
        assert_eq!(play.map, "D:/other/b.map");
        play.set_map(None, Some(folder));
        assert!(play.map.is_empty());
        assert_eq!(play.map_path(None), None);
        assert_eq!(play.summary(), "the map that is open");
        play.target = PlayTarget::FreeGame;
        assert_eq!(play.summary(), "the free game");
    }

    #[test]
    fn bad_input_is_an_error_never_a_panic() {
        let cases: &[&str] = &[
            "",
            "not json",
            "[]",
            "null",
            r#"{"schema":"openforce.sfedit.v1"}"#,
            r#"{"schema":"wrong","mod_id":"m","display_name":"M","version":"0.0.1"}"#,
            r#"{"schema":"openforce.sfedit.v1","mod_id":"M","display_name":"M","version":"0.0.1"}"#,
            r#"{"schema":"openforce.sfedit.v1","mod_id":"","display_name":"M","version":"0.0.1"}"#,
            r#"{"schema":"openforce.sfedit.v1","mod_id":"m","display_name":"","version":"0.0.1"}"#,
            r#"{"schema":"openforce.sfedit.v1","mod_id":"m","display_name":"M","version":"1.0"}"#,
            r#"{"schema":"openforce.sfedit.v1","mod_id":"m","display_name":"M","version":"0.0.1","extra":1}"#,
            r#"{"schema":"openforce.sfedit.v1","mod_id":"m","display_name":"M","version":"0.0.1","dependencies":["m"]}"#,
            r#"{"schema":"openforce.sfedit.v1","mod_id":"m","display_name":"M","version":"0.0.1","content":[{"path":""}]}"#,
            r#"{"schema":"openforce.sfedit.v1","mod_id":"m","display_name":"M","version":"0.0.1","content":[{"kind":"map"}]}"#,
            // UX-22: the Play settings and the session validate like every other field.
            r#"{"schema":"openforce.sfedit.v1","mod_id":"m","display_name":"M","version":"0.0.1","play":{"language":9}}"#,
            r#"{"schema":"openforce.sfedit.v1","mod_id":"m","display_name":"M","version":"0.0.1","play":{"target":"nonsense"}}"#,
            r#"{"schema":"openforce.sfedit.v1","mod_id":"m","display_name":"M","version":"0.0.1","session":{"tab":"bad\u0007tab"}}"#,
        ];
        for case in cases {
            assert!(
                Project::from_json(case.as_bytes()).is_err(),
                "expected an error for {case:?}"
            );
        }
    }

    #[test]
    fn the_session_bookkeeping_writes_only_the_project_file() {
        let dir = scratch_folder("session-file");
        std::fs::create_dir_all(&dir).expect("folder");
        let mut project = sample();
        project.session.tab = "data".to_string();
        project.session.selection = "row:2024:1".to_string();
        let path = dir.join("demo.sfedit");
        project.write_file(&path).expect("write");
        assert!(
            !dir.join("sfmod.json").exists(),
            "the bookkeeping write leaves the manifest alone"
        );
        let back = Project::load(&path).expect("load");
        assert_eq!(back.session, project.session);
        assert_eq!(back.play, project.play);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_control_character_in_a_name_is_refused() {
        let mut project = sample();
        project.display_name = "bad\u{7}name".to_string();
        assert!(project.validate().is_err());
    }

    #[test]
    fn a_self_dependency_is_refused() {
        let mut project = sample();
        project.dependencies.push(project.mod_id.clone());
        assert!(project.validate().is_err());
    }

    #[test]
    fn lists_past_the_cap_are_refused() {
        let mut project = sample();
        project.dependencies = (0..=MAX_ENTRIES).map(|i| format!("dep-{i}")).collect();
        assert!(project.validate().is_err());
        // `add_content` never grows past the cap either.
        let mut project = Project::new();
        for i in 0..(MAX_ENTRIES + 10) {
            project.add_content(format!("maps/{i}.sfmap"), "map");
        }
        assert_eq!(project.content.len(), MAX_ENTRIES);
        // The shortlist is capped the same way, and an empty entry is refused.
        let mut project = Project::new();
        project.favourites = (0..=MAX_ENTRIES)
            .map(|i| format!("texture/t{i}.dds"))
            .collect();
        assert!(project.validate().is_err());
        let mut project = Project::new();
        project.favourites.push("  ".to_string());
        assert!(project.validate().is_err());
    }

    #[test]
    fn the_shortlist_round_trips_and_is_cleaned() {
        let mut project = sample();
        // A list the file may hold round-trips unchanged.
        project.favourites = vec![
            "texture/ember_sword.ktx2".to_string(),
            "mesh/hero.msb".to_string(),
        ];
        let text = project.to_json().expect("serialise");
        let back = Project::from_json(text.as_bytes()).expect("parse");
        assert_eq!(back.favourites, project.favourites);
        // The hub's reader drops what the project cannot hold, so a stray edit never splits a
        // selection and never makes the next Save refuse the project.
        let mut hand_edited = sample();
        hand_edited.favourites = vec![
            " texture/ember_sword.ktx2 ".to_string(),
            "texture/ember_sword.ktx2".to_string(),
            String::new(),
            "mesh/hero.msb".to_string(),
            "bad\u{7}name".to_string(),
        ];
        assert_eq!(
            hand_edited.favourite_names(),
            ["texture/ember_sword.ktx2", "mesh/hero.msb"]
        );
    }

    #[test]
    fn adding_the_same_content_twice_keeps_one_entry() {
        let mut project = Project::new();
        project.add_content("maps/a.sfmap", "map");
        project.add_content("maps/a.sfmap", "map");
        assert_eq!(project.content.len(), 1);
    }

    #[test]
    fn save_and_load_round_trip_through_a_file() {
        let dir = std::env::temp_dir().join(format!("sfedit-test-{}", std::process::id()));
        let path = dir.join("demo.sfedit");
        let project = sample();
        project.save(&path).expect("save");
        let back = Project::load(&path).expect("load");
        assert_eq!(project, back);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A scratch mod folder under the temp directory, emptied first.
    fn scratch_folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sfedit-manifest-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_save_writes_the_manifest_the_game_reads() {
        let dir = scratch_folder("discover");
        let mut project = sample();
        project.dependencies.clear();
        project.save(&dir.join("demo.sfedit")).expect("save");

        // The manifest reader sees the project's id, name and version.
        let manifest = sf_mod::ModManifest::load(&dir)
            .expect("readable")
            .expect("written");
        assert_eq!(manifest.id, "demo-campaign");
        assert_eq!(manifest.name, "Demo campaign");
        assert_eq!(manifest.version.to_string(), "1.2.3");

        // The runtime mod set, resolved from a mount root that lists the folder, finds it.
        let root = dir.join("mount");
        std::fs::create_dir_all(&root).expect("mount root");
        let list = serde_json::json!({
            "mods": [{ "id": "demo-campaign", "path": dir.to_string_lossy() }]
        });
        std::fs::write(root.join("mods.json"), list.to_string()).expect("mods.json");
        let set = sf_mod::ModSet::resolve(&root);
        assert_eq!(
            set.notes(),
            &[] as &[String],
            "a clean list: {:?}",
            set.notes()
        );
        assert_eq!(set.ids(), vec!["demo-campaign".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hand_added_field_survives_a_save() {
        let dir = scratch_folder("keeps");
        std::fs::create_dir_all(&dir).expect("folder");
        std::fs::write(
            dir.join("sfmod.json"),
            r#"{ "id": "old-id", "version": "0.0.1", "author": "Someone",
                 "licence": "CC-BY-4.0",
                 "depends": [ { "id": "base-rules", "min_version": "1.0" }, "gone" ] }"#,
        )
        .expect("hand-written manifest");

        let mut project = sample();
        project.version = "2.0.0".to_string();
        project.save(&dir.join("demo.sfedit")).expect("save");

        let text = std::fs::read_to_string(dir.join("sfmod.json")).expect("read");
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["id"], "demo-campaign", "the project owns the id");
        assert_eq!(value["version"], "2.0.0", "the project owns the version");
        assert_eq!(value["author"], "Someone", "a hand-added field survives");
        assert_eq!(value["licence"], "CC-BY-4.0", "a hand-added field survives");
        // The kept dependency keeps its `min_version`; the one the project no longer names goes.
        assert_eq!(value["depends"][0]["min_version"], "1.0");
        assert_eq!(value["depends"].as_array().map(Vec::len), Some(1));
        assert!(!text.contains("gone"));
        assert!(!dir.join("sfmod.json.tmp").exists(), "no temp file left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_manifest_that_is_not_an_object_is_never_overwritten() {
        let dir = scratch_folder("refuses");
        std::fs::create_dir_all(&dir).expect("folder");
        let before = "[ this is not an object";
        std::fs::write(dir.join("sfmod.json"), before).expect("write");
        assert!(sample().save(&dir.join("demo.sfedit")).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("sfmod.json")).expect("read"),
            before,
            "the unreadable file is left as it was"
        );
        assert!(
            !dir.join("demo.sfedit").exists(),
            "a refused save writes no project either"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A save that cannot replace the project file leaves the old one whole: the project is
    /// written through a temporary file and a rename (like the manifest and the bookkeeping
    /// write), never truncated in place. The blocked temporary file is the fault injection: the
    /// replacement cannot be written, and the previous bytes must survive it.
    #[test]
    fn a_failed_save_keeps_the_old_project() {
        let dir = scratch_folder("atomic");
        std::fs::create_dir_all(&dir).expect("folder");
        let path = dir.join("demo.sfedit");
        sample().save(&path).expect("the first save");
        let before = std::fs::read(&path).expect("read");
        // A folder sits where the replacement's temporary file goes, so writing it fails.
        std::fs::create_dir(dir.join("demo.sfedit.tmp")).expect("block the temporary file");
        let mut changed = sample();
        changed.version = "9.9.9".to_string();
        assert!(
            changed.save(&path).is_err(),
            "the blocked save reports its failure"
        );
        assert_eq!(
            std::fs::read(&path).expect("read"),
            before,
            "the old project survives a failed save"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_file_is_an_io_error() {
        let path = std::env::temp_dir().join("sfedit-does-not-exist-9f3a.sfedit");
        match Project::load(&path) {
            Err(Error::Io { .. }) => {}
            other => panic!("expected an io error, got {other:?}"),
        }
    }
}

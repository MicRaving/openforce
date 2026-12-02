// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a file is used: the Assets hub's **Used in** panel for the chosen asset (EDT-10).
//!
//! The scan answers one question — *which place names this file?* — for the four kinds the hub
//! browses:
//!
//! | Asset | What names it | Where |
//! |---|---|---|
//! | a model (`mesh/<stem>.msb`) | a row's string field equal to the stem | the game database (`MeshName`, `MeshName` of the upgrade and the spell line) |
//! | a picture (`texture/<stem>.dds`) | a mesh's material texture | every `mesh/*.msb`/`mesh/*.msh` the mounts hold |
//! | a sound (`sound/<stem>.wav`) | the sound table's `File` list | `script/DrwSound.lua` |
//! | any of them | the stem in a Lua source | the mod's scripts, the install's, the official text, the corpus |
//!
//! # The rules this module keeps
//!
//! * **A reference is an exact name, never a guess.** The database field has to equal the stem;
//!   a material's texture name has to have the stem; a script has to carry the stem as a whole
//!   word (case-insensitive, not part of a longer identifier). A line that merely contains the
//!   letters is not a use.
//! * **Bounded.** A scan reads at most [`MAX_TOTAL_BYTES`] and lists at most [`MAX_HITS`] places;
//!   the totals line says what it scanned and whether it stopped at a cap. An install with ten
//!   thousand scripts or five thousand meshes cannot freeze the window, and the panel never
//!   claims to be complete when it was cut short (`capped`).
//! * **Once per asset.** The answer is cached by asset name until the catalogue is read again
//!   ([`super::AssetsState::ensure_usages`]); a second selection of the same tile is free.
//! * **Off the UI thread.** [`Worker`] scans on its own thread and hands the answer back through
//!   a channel the frame polls; the window keeps drawing while five thousand meshes are read.
//!
//! The scan is the editor's own search over the game's files and rows. It states no engine rule:
//! the table names and the field names are `docs/spec/EDITOR-ASSETS.md`'s, and a hit's jump is a
//! jump to the place, not a claim that the game loads the file from there at run time.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use crate::assets::{Asset, Category};
use crate::cinematic::audio::Source;
use crate::dbedit::model::TableDoc;

/// The most places one asset's panel lists.
pub const MAX_HITS: usize = 24;
/// The most meshes one picture's scan reads.
pub const MAX_MESH_FILES: usize = 6000;
/// The most script files one scan reads (sorted, the mod's first): the shipped tree holds ten
/// thousand map scripts, and a scan that opened every one would hold the answer back by ten
/// seconds. The panel says when the scan stopped at this cap.
pub const MAX_SCRIPT_FILES: usize = 2500;
/// The most bytes one scan reads, all files together.
pub const MAX_TOTAL_BYTES: u64 = 320 * 1024 * 1024;
/// The most bytes one file may be and still be read (a script or a mesh).
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// How many script roots are walked (the mod's, the install's, the official text, the corpus's).
const MAX_SCRIPT_ROOTS: usize = 8;

/// What kind of place names an asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UsageKind {
    /// A row of `GameData.cff` whose string field holds the stem.
    GameData,
    /// A mesh whose material names the picture.
    Material,
    /// The game's sound table (`script/DrwSound.lua`).
    SoundTable,
    /// A Lua source that mentions the stem.
    Script,
}

impl UsageKind {
    /// The word the panel groups the hits under.
    pub fn label(self) -> &'static str {
        match self {
            UsageKind::GameData => "Game data",
            UsageKind::Material => "Materials",
            UsageKind::SoundTable => "Sound table",
            UsageKind::Script => "Scripts",
        }
    }

    /// A stable word for a script step and the log.
    #[allow(dead_code)] // The spec names the kinds by these words; the panel draws the titles.
    pub fn id(self) -> &'static str {
        match self {
            UsageKind::GameData => "game-data",
            UsageKind::Material => "material",
            UsageKind::SoundTable => "sound-table",
            UsageKind::Script => "script",
        }
    }

    /// Every kind, in the panel's order.
    pub const ALL: [UsageKind; 4] = [
        UsageKind::GameData,
        UsageKind::Material,
        UsageKind::SoundTable,
        UsageKind::Script,
    ];
}

/// Where a hit's jump goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Jump {
    /// A row of the game database: the Data tab on that table's row.
    GameData { chunk: u16, key: i64 },
    /// Another asset of the hub: the Browse page searched to its tile.
    Asset(String),
    /// A Lua source: the Scripts tab opened on it.
    Script(PathBuf),
}

/// One place that names the asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    pub kind: UsageKind,
    /// What the place is called (`Unit: Warden`, `mesh/figure_elf_ranger.msb`, `DrwSound.lua: water`,
    /// `script/p63/n2865.lua:142`).
    pub label: String,
    /// The one line under it: the table and field, the material, the line's words.
    pub detail: String,
    /// Where the panel's jump goes; `None` when the place has no section to show it in (a file a
    /// pack holds, which has no path on disk).
    pub jump: Option<Jump>,
}

/// What one asset's scan found, and what it read to find it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageSet {
    pub items: Vec<Usage>,
    /// The scan is still running on its thread.
    pub scanning: bool,
    /// Files read (scripts and meshes together).
    pub files: usize,
    /// Bytes read.
    pub bytes: u64,
    /// The scan stopped at a cap: more places may exist than the panel lists.
    pub capped: bool,
}

impl UsageSet {
    /// How many places the panel lists.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the panel has nothing to show.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The totals line: `12 place(s) in 812 file(s)` or that the scan stopped at a cap.
    pub fn totals(&self) -> String {
        if self.scanning {
            return format!("scanning… {} file(s) read so far", self.files);
        }
        let places = format!("{} place(s) in {} file(s)", self.items.len(), self.files);
        if self.capped {
            format!("{places} — stopped at the scan's limit, there may be more")
        } else {
            places
        }
    }
}

/// The stem a name is looked up by: the file name, no folder, no extension, lower case
/// (`texture/Landscape_Grass_L0.DDS` → `landscape_grass_l0`).
pub fn stem_of(name: &str) -> String {
    let leaf = name.rsplit('/').next().unwrap_or(name);
    leaf.rsplit_once('.')
        .map_or(leaf, |(stem, _)| stem)
        .to_ascii_lowercase()
}

/// Whether `text` holds `stem` as a whole word, case-insensitively: `stem` alone, then every
/// occurrence that is not part of a longer identifier (`ui_arrow` does not name `ui_arrow_02`).
pub fn mentions(text: &str, stem: &str) -> Option<usize> {
    if stem.is_empty() {
        return None;
    }
    let haystack = text.to_ascii_lowercase();
    let mut from = 0usize;
    while let Some(at) = haystack[from..].find(stem) {
        let start = from + at;
        let end = start + stem.len();
        let before = haystack[..start].chars().next_back();
        let after = haystack[end..].chars().next();
        let boundary = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        if boundary(before) && boundary(after) {
            return Some(start);
        }
        from = end;
        if from >= haystack.len() {
            break;
        }
    }
    None
}

/// The 1-based line a byte offset falls on.
fn line_of(text: &str, offset: usize) -> usize {
    text.as_bytes()
        .iter()
        .take(offset.min(text.len()))
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

/// The first line of `text` that holds the stem as a whole word, as `(line number, the line)`.
fn first_mention(text: &str, stem: &str) -> Option<(usize, String)> {
    let at = mentions(text, stem)?;
    let line = line_of(text, at);
    let start = text[..at].rfind('\n').map_or(0, |nl| nl + 1);
    let end = text[at..].find('\n').map_or(text.len(), |nl| at + nl);
    Some((line, text[start..end].trim().chars().take(120).collect()))
}

/// The rows of the game database whose string field equals `stem`, as Game data hits. The text
/// table (2016) is skipped: its rows are the names themselves, never a use of a file.
pub fn scan_database(doc: &TableDoc, asset: &Asset) -> Vec<Usage> {
    let stem = stem_of(&asset.name);
    if stem.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for chunk in doc.chunks() {
        if chunk == 2016 || out.len() >= MAX_HITS {
            continue;
        }
        let fields: Vec<&'static str> = doc
            .fields(chunk)
            .iter()
            .filter(|field| matches!(field.kind, sf_data::Kind::Str(_)))
            .map(|field| field.name)
            .collect();
        if fields.is_empty() {
            continue;
        }
        for key in doc.keys(chunk) {
            for field in &fields {
                let Some(value) = doc.value_of(chunk, key, field) else {
                    continue;
                };
                let Some(text) = value.as_str() else {
                    continue;
                };
                if !text.eq_ignore_ascii_case(&stem) {
                    continue;
                }
                let name = doc.display_name(chunk, key);
                let label = if name.trim().is_empty() {
                    format!("#{key}")
                } else {
                    name
                };
                out.push(Usage {
                    kind: UsageKind::GameData,
                    label: format!("{} — {label}", table_label(chunk)),
                    detail: format!("table {chunk}, row {key} · {field}"),
                    jump: Some(Jump::GameData { chunk, key }),
                });
                if out.len() >= MAX_HITS {
                    break;
                }
            }
        }
    }
    out
}

/// The word the panel uses for a table: the catalogue's kind name where it has one, else the
/// editor's own table name, else `table 2050`.
fn table_label(chunk: u16) -> String {
    let named = [
        (2002u16, "Spell"),
        (2003, "Item"),
        (2012, "Item"),
        (2024, "Unit"),
        (2029, "Building"),
        (2036, "Upgrade"),
        (2050, "Object"),
        (2054, "Spell line"),
    ]
    .into_iter()
    .find(|(id, _)| *id == chunk)
    .map(|(_, word)| word.to_string());
    named.unwrap_or_else(|| {
        sf_data::fields::spec(chunk).map_or_else(
            || format!("table {chunk}"),
            |spec| spec.name.replace('_', " "),
        )
    })
}

/// The roots a script can live in, the mod's first: the mod's `script/`, the install's `script/`,
/// the official Lua text (`install::lua_text_root`), and the unpacked corpus's `script/` and
/// `object/` when it is set. Each root is a folder whose tree mirrors the game's.
pub fn script_roots(install: Option<&Path>, mod_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let push = |root: PathBuf, roots: &mut Vec<PathBuf>| {
        if roots.len() < MAX_SCRIPT_ROOTS && !roots.contains(&root) {
            roots.push(root);
        }
    };
    if let Some(dir) = mod_dir {
        push(dir.join("script"), &mut roots);
    }
    if let Some(dir) = install {
        push(dir.join("script"), &mut roots);
        if let Some(text) = crate::install::lua_text_root(dir) {
            for folder in ["script", "object"] {
                let root = text.join(folder);
                if root.is_dir() {
                    push(root, &mut roots);
                }
            }
        }
    }
    if let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) {
        for folder in ["script", "object"] {
            let root = PathBuf::from(&corpus).join(folder);
            if root.is_dir() {
                push(root, &mut roots);
            }
        }
    }
    roots
}

/// Every Lua file below `root`, with its label (the path under the root), sorted and bounded.
fn lua_files(root: &Path, cap: usize) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if files.len() >= cap || depth > 8 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            if files.len() >= cap {
                break;
            }
            let hidden = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with('.'));
            if path.is_dir() {
                if !hidden {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"))
            {
                continue;
            }
            let label = path
                .strip_prefix(root)
                .map(|rel| {
                    rel.components()
                        .filter_map(|part| part.as_os_str().to_str())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_default();
            if !label.is_empty() {
                files.push((path, label));
            }
        }
    }
    files.sort_by(|a, b| a.1.cmp(&b.1));
    files
}

/// A scan's budget: what it read so far and whether it must stop.
struct Budget {
    files: usize,
    bytes: u64,
    capped: bool,
}

impl Budget {
    fn new() -> Budget {
        Budget {
            files: 0,
            bytes: 0,
            capped: false,
        }
    }

    /// Take one file: `None` when the budget refuses it (too large, or the total is spent).
    fn take(&mut self, bytes: u64) -> Option<()> {
        if bytes > MAX_FILE_BYTES || self.bytes.saturating_add(bytes) > MAX_TOTAL_BYTES {
            self.capped = true;
            return None;
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.files += 1;
        Some(())
    }
}

/// Every place the game's files name `asset`: the sound table, the scripts, and — for a picture —
/// the meshes whose materials use it. Runs on the usage thread; bounded by the module's caps.
pub fn scan_files(
    install: Option<&Path>,
    mod_dir: Option<&Path>,
    asset: &Asset,
    source: Option<&Source>,
) -> UsageSet {
    let mut set = UsageSet::default();
    let stem = stem_of(&asset.name);
    if stem.is_empty() {
        return set;
    }
    let mut budget = Budget::new();
    let roots = script_roots(install, mod_dir);

    // 1. The sound table: `script/DrwSound.lua`'s cues name the files they play. The readable
    // copy lives in the install's own `script/` tree or the official Lua text; a pack's copy is
    // the same text, so the loose roots are enough and need no archive index.
    if asset.category == Category::Sounds {
        for root in &roots {
            // A retail tree may spell it `DrwSound.lua`, the corpus `drwsound.lua`.
            let Some(path) = sf_io::casefs::resolve(root, "DrwSound.lua") else {
                continue;
            };
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if budget.take(bytes.len() as u64).is_none() {
                break;
            }
            let text = String::from_utf8_lossy(&bytes);
            if let Some((line, words)) = first_mention(&text, &stem) {
                let cue = cue_key(&text, line);
                set.items.push(Usage {
                    kind: UsageKind::SoundTable,
                    label: match &cue {
                        Some(cue) => format!("DrwSound.lua: {cue}"),
                        None => "DrwSound.lua".to_string(),
                    },
                    detail: format!("line {line}: {words}"),
                    jump: Some(Jump::Script(path.clone())),
                });
            }
            break;
        }
    }

    // 2. Scripts: the stem as a whole word in a Lua source.
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut scripts = 0usize;
    'roots: for root in &roots {
        for (path, label) in lua_files(root, MAX_SCRIPT_FILES) {
            if scripts >= MAX_SCRIPT_FILES {
                set.capped = true;
                break 'roots;
            }
            if set.items.len() >= MAX_HITS {
                set.capped = true;
                break 'roots;
            }
            if !seen.insert(label.to_ascii_lowercase()) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if budget.take(meta.len()).is_none() {
                if budget.bytes >= MAX_TOTAL_BYTES {
                    break 'roots;
                }
                continue;
            }
            scripts += 1;
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            if let Some((line, words)) = first_mention(&text, &stem) {
                set.items.push(Usage {
                    kind: UsageKind::Script,
                    label: format!("{label}:{line}"),
                    detail: words,
                    jump: Some(Jump::Script(path.clone())),
                });
            }
        }
    }

    // 3. Materials: a mesh's texture names are the stems of the pictures it draws. The mounts
    // hold the install's meshes (a packed install keeps them inside its archives), so this part
    // reads through the media library's source.
    if asset.category == Category::Pictures {
        if let Some(source) = source {
            let names = source.names_under("mesh/", MAX_MESH_FILES);
            for name in names {
                if set.items.len() >= MAX_HITS {
                    set.capped = true;
                    break;
                }
                if !(name.ends_with(".msb") || name.ends_with(".msh")) {
                    continue;
                }
                let Some(bytes) = source.read_any(&name) else {
                    continue;
                };
                if budget.take(bytes.len() as u64).is_none() {
                    if budget.bytes >= MAX_TOTAL_BYTES {
                        break;
                    }
                    continue;
                }
                if let Some(detail) = material_use(&name, &bytes, &stem) {
                    set.items.push(Usage {
                        kind: UsageKind::Material,
                        label: name.clone(),
                        detail,
                        jump: Some(Jump::Asset(name.clone())),
                    });
                }
            }
        }
    }

    set.files = budget.files;
    set.bytes = budget.bytes;
    set.capped |= budget.capped;
    set
}

/// The cue key above the line `line` of the sound table: the nearest `word =` line above it.
fn cue_key(text: &str, line: usize) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let above = lines.get(..line.saturating_sub(1))?;
    for candidate in above.iter().rev().take(12) {
        let trimmed = candidate.trim();
        let Some((key, rest)) = trimmed.split_once('=') else {
            continue;
        };
        if !rest.trim().is_empty() {
            continue;
        }
        let key = key.trim();
        if !key.is_empty()
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        {
            return Some(key.to_string());
        }
    }
    None
}

/// Whether a mesh's materials name the picture `stem`; the line says which material and map.
fn material_use(name: &str, bytes: &[u8], stem: &str) -> Option<String> {
    if name.ends_with(".msh") {
        let doc = sf_assets::MshDocument::parse(bytes).ok()?;
        for (index, material) in doc.materials().iter().enumerate() {
            for map in &material.maps {
                let Some(bitmap) = &map.bitmap else {
                    continue;
                };
                if stem_of(bitmap) == stem {
                    let what = material.name.clone().unwrap_or_else(|| format!("M{index}"));
                    return Some(format!("material {what} · {} = {bitmap}", map.kind));
                }
            }
        }
        return None;
    }
    let doc = sf_assets::MsbDocument::parse(bytes).ok()?;
    for index in 0..doc.submeshes.len() {
        for (stage, texture) in [
            (1, doc.material_texture_name(index)),
            (2, doc.material_second_texture_name(index)),
        ] {
            let Some(texture) = texture else {
                continue;
            };
            if stem_of(&texture) == stem {
                let what = doc
                    .material_name(index)
                    .unwrap_or_else(|| format!("submesh {index}"));
                return Some(format!("material {what} · texture {stage} = {texture}"));
            }
        }
    }
    None
}

/// One request to a usage scan.
#[derive(Clone)]
pub struct Request {
    /// The asset's name, the key the hub caches its answer by (`sound/step_titan_01.wav`).
    pub key: String,
    pub install: Option<PathBuf>,
    pub mod_dir: Option<PathBuf>,
    pub asset: Asset,
    /// The media library's mounted source, for a picture's meshes (the archives are indexed once
    /// per install, by the media library, and shared here).
    pub source: Option<Arc<Source>>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("key", &self.key)
            .field("install", &self.install)
            .field("mod_dir", &self.mod_dir)
            .field("asset", &self.asset)
            .finish_non_exhaustive()
    }
}

/// One answer from a usage scan.
#[derive(Clone, Debug)]
pub struct Answer {
    pub key: String,
    pub set: UsageSet,
}

/// Run one scan on its own thread. `None` when the platform refuses a thread: the caller then
/// scans on its own (bounded by the same caps).
pub fn scan_on_thread(request: Request) -> Option<Receiver<Answer>> {
    let (answers, rx) = mpsc::channel::<Answer>();
    let spawned = std::thread::Builder::new()
        .name("assets-usages".to_string())
        .spawn(move || {
            let started = std::time::Instant::now();
            let set = scan_files(
                request.install.as_deref(),
                request.mod_dir.as_deref(),
                &request.asset,
                request.source.as_deref(),
            );
            eprintln!(
                "editor: assets: {} named in {} place(s), {} file(s) read in {:.2} s{}",
                request.key,
                set.items.len(),
                set.files,
                started.elapsed().as_secs_f64(),
                if set.capped {
                    " (at the scan's limit)"
                } else {
                    ""
                }
            );
            let _ = answers.send(Answer {
                key: request.key,
                set,
            });
        });
    spawned.ok().map(|_| rx)
}

/// Every answer a scan's channel holds now, without waiting, and whether the thread has ended.
pub fn poll(rx: &Receiver<Answer>) -> (Vec<Answer>, bool) {
    let mut out = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(answer) => out.push(answer),
            Err(TryRecvError::Empty) => return (out, false),
            Err(TryRecvError::Disconnected) => return (out, true),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("of_assets_used_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn asset(name: &str, category: Category) -> Asset {
        Asset {
            name: name.to_string(),
            file: PathBuf::new(),
            category,
            from_mod: true,
            detail: String::new(),
            bytes: 0,
            playable: None,
            licence: String::new(),
            author: String::new(),
            date: String::new(),
        }
    }

    #[test]
    fn a_stem_is_the_file_name_lower_case_without_its_extension() {
        assert_eq!(
            stem_of("texture/Landscape_Grass_L0.DDS"),
            "landscape_grass_l0"
        );
        assert_eq!(stem_of("sound/step_titan_01.wav"), "step_titan_01");
        assert_eq!(stem_of("plain"), "plain");
        assert_eq!(stem_of(""), "");
    }

    #[test]
    fn a_mention_is_a_whole_word_only() {
        assert_eq!(
            mentions("PlaySound(\"step_titan_01\")", "step_titan_01"),
            Some(11)
        );
        assert!(mentions("step_titan_010", "step_titan_01").is_none());
        assert!(mentions("xstep_titan_01", "step_titan_01").is_none());
        assert!(mentions("STEP_TITAN_01", "step_titan_01").is_some());
        assert!(mentions("nothing here", "step_titan_01").is_none());
        assert!(mentions("anything", "").is_none());
    }

    #[test]
    fn the_first_mention_gives_its_line() {
        let text = "local a = 1\n-- step_titan_01 plays\nreturn a\n";
        let (line, words) = first_mention(text, "step_titan_01").unwrap();
        assert_eq!(line, 2);
        assert!(words.contains("step_titan_01"), "{words}");
    }

    #[test]
    fn the_sound_table_names_the_cue_above_the_file_list() {
        let text = "local Data = {\n\twater =\n\t{\n\t\tFile = {\"atmo_water_loop_01\"},\n\t},\n}";
        let at = mentions(text, "atmo_water_loop_01").unwrap();
        let line = line_of(text, at);
        assert_eq!(line, 4);
        assert_eq!(cue_key(text, line).as_deref(), Some("water"));
    }

    #[test]
    fn a_scripts_and_the_sound_table_are_found_in_a_scratch_tree() {
        let root = scratch("tree");
        let install = root.join("install");
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(install.join("script")).unwrap();
        std::fs::create_dir_all(mod_dir.join("script")).unwrap();
        std::fs::write(
            install.join("script/DrwSound.lua"),
            "local Data = {\n\twater =\n\t{\n\t\tFile = {\"atmo_water_loop_01\"},\n\t},\n}\n",
        )
        .unwrap();
        std::fs::write(
            install.join("script/DrwFiles.lua"),
            "-- nothing\nPlaySound(\"atmo_water_loop_01\")\n",
        )
        .unwrap();
        std::fs::write(
            install.join("script/Other.lua"),
            "-- atmo_water_loop_01_extra is a different sound\n",
        )
        .unwrap();

        let set = scan_files(
            Some(&install),
            Some(&mod_dir),
            &asset("sound/atmo_water_loop_01.wav", Category::Sounds),
            None,
        );
        let kinds: Vec<UsageKind> = set.items.iter().map(|usage| usage.kind).collect();
        assert!(kinds.contains(&UsageKind::SoundTable), "{:?}", set.items);
        assert!(kinds.contains(&UsageKind::Script), "{:?}", set.items);
        let table = set
            .items
            .iter()
            .find(|usage| usage.kind == UsageKind::SoundTable)
            .unwrap();
        assert_eq!(table.label, "DrwSound.lua: water");
        assert!(set.items.iter().all(|usage| !usage.label.contains("Other")));
        // The scratch install and mod hold the sound table and the one script that names it; the
        // scan may read the machine's Lua corpus too (the media source mounts it when the
        // environment names one), so the count is a lower bound.
        assert!(set.files >= 2, "{set:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pictures_materials_are_the_meshes_that_name_it() {
        let root = scratch("mesh");
        let install = root.join("install");
        std::fs::create_dir_all(install.join("mesh")).unwrap();
        // A `.msh` is text: a material whose diffuse map is the picture.
        let msh = "[Vertex]\n{\n\tNumOfV = 0\n}\n[Material]\n{\n\tNumOfM = 1\n\t[M0]\n\t{\n\t\tName = \"wood\"\n\t\t[Map_Diffuse]\n\t\t{\n\t\t\tBitmap = \"Landscape_Grass_L0\"\n\t\t}\n\t}\n}\n";
        std::fs::write(install.join("mesh/gate.msh"), msh).unwrap();
        std::fs::write(
            install.join("mesh/other.msh"),
            "[Vertex]\n{\n\tNumOfV = 0\n}\n",
        )
        .unwrap();
        let source = Source::open(&install, None);
        let set = scan_files(
            Some(&install),
            None,
            &asset("texture/landscape_grass_l0.dds", Category::Pictures),
            Some(&source),
        );
        let material = set
            .items
            .iter()
            .find(|usage| usage.kind == UsageKind::Material)
            .expect("the gate's material names the texture");
        assert_eq!(material.label, "mesh/gate.msh");
        assert!(
            material.detail.contains("Map_Diffuse"),
            "{}",
            material.detail
        );
        assert!(matches!(material.jump, Some(Jump::Asset(_))));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_budget_refuses_a_file_over_the_limit() {
        let mut budget = Budget::new();
        assert!(budget.take(MAX_FILE_BYTES + 1).is_none());
        assert!(budget.capped);
        // The total is spent after the budget takes its fill; the next file is refused.
        let mut budget = Budget::new();
        let chunk = MAX_FILE_BYTES;
        for _ in 0..(MAX_TOTAL_BYTES / chunk) {
            assert!(budget.take(chunk).is_some());
        }
        assert!(budget.take(1).is_none());
    }

    /// The thread delivers its answer and the channel keeps it after the sender exits.
    #[test]
    fn a_scan_thread_hands_its_answer_back() {
        let request = Request {
            key: "sound/none.wav".to_string(),
            install: None,
            mod_dir: None,
            asset: asset("sound/none.wav", Category::Sounds),
            source: None,
        };
        let Some(rx) = scan_on_thread(request) else {
            println!("skip: no thread on this platform");
            return;
        };
        let mut answers = Vec::new();
        for _ in 0..1000 {
            let (mut got, ended) = poll(&rx);
            answers.append(&mut got);
            if !answers.is_empty() || ended {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(answers.len(), 1, "the thread answered");
        assert_eq!(answers[0].key, "sound/none.wav");
    }

    /// The shipped corpus: a landscape texture is named by the meshes' materials. Heavy: it reads
    /// the mesh corpus (about 90 MB), so it runs only when called
    /// (`cargo test -p editor --bin editor corpus_a_texture -- --ignored`).
    #[test]
    #[ignore = "heavy: reads the mesh corpus (about 90 MB, a few seconds)"]
    fn corpus_a_texture_is_named_by_the_meshes_materials() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let source = Source::open(std::path::Path::new(&install), None);
        let set = scan_files(
            Some(std::path::Path::new(&install)),
            None,
            &asset("texture/landscape_lake_gray.dds", Category::Pictures),
            Some(&source),
        );
        let materials: Vec<&Usage> = set
            .items
            .iter()
            .filter(|usage| usage.kind == UsageKind::Material)
            .collect();
        assert!(!materials.is_empty(), "{:?}", set.items);
        assert!(
            materials
                .iter()
                .any(|usage| usage.label.contains("effect_caustic")),
            "{:?}",
            materials
                .iter()
                .map(|usage| &usage.label)
                .collect::<Vec<_>>()
        );
    }

    /// One record of a table's field map, with the named values laid in.
    fn record(chunk: u16, values: &[(&str, i64)]) -> Vec<u8> {
        let spec = sf_data::fields::spec(chunk).unwrap();
        let mut row = vec![0u8; usize::from(spec.record_size)];
        let mut at = 0usize;
        for field in spec.fields {
            if let Some((_, value)) = values.iter().find(|(name, _)| *name == field.name) {
                match field.kind.size() {
                    1 => row[at] = *value as u8,
                    2 => row[at..at + 2].copy_from_slice(&(*value as u16).to_le_bytes()),
                    4 => row[at..at + 4].copy_from_slice(&(*value as u32).to_le_bytes()),
                    _ => {}
                }
            }
            at += field.kind.size();
        }
        row
    }

    /// An icon row that names a mesh: the model is "used" by the item it belongs to.
    #[test]
    fn the_database_names_a_model_in_its_icon_row() {
        let mut mesh = [0u8; 64];
        mesh[..9].copy_from_slice(b"ui_sword\0");
        let row = {
            let spec = sf_data::fields::spec(2012).unwrap();
            let mut row = record(2012, &[("ItemID", 7), ("Count", 1)]);
            let mut at = 0usize;
            for field in spec.fields {
                if field.name == "MeshName" {
                    row[at..at + 9].copy_from_slice(&mesh[..9]);
                }
                at += field.kind.size();
            }
            row
        };
        let db = sf_data::Database::parse(&crate::dbedit::model::testutil::cff(&[(2012, 1, row)]))
            .unwrap();
        let doc = TableDoc::new(db);
        let hits = scan_database(&doc, &asset("mesh/ui_sword.msb", Category::Models));
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].kind, UsageKind::GameData);
        assert!(
            hits[0].detail.contains("table 2012, row 7"),
            "{}",
            hits[0].detail
        );
        assert!(matches!(
            hits[0].jump,
            Some(Jump::GameData {
                chunk: 2012,
                key: 7
            })
        ));
        // A mesh nothing names has no game-data use.
        assert!(scan_database(&doc, &asset("mesh/ui_shield.msb", Category::Models)).is_empty());
    }
}

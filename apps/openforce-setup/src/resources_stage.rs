// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's `resources\` folder (owner row 2026-11-25, SETUP-01-17).
//!
//! The editor needs the original's **readable Lua text** and its **map files** as files. A retail
//! install keeps the text in `modding\Original Scripts\` (the modding kit's copy of the campaign
//! scripts, 10.5k `.lua` files) and the maps in `map\`, which the setup's pack stage seals into
//! `map.ofpak`. This stage copies both into one folder the editor reads beside the game's data:
//!
//! ```text
//! <install>\resources\scripts\script\p63\n2865.lua        (relative to modding\Original Scripts)
//! <install>\resources\scripts\object\check_building.lua
//! <install>\resources\map\campaign\000_Greyfell.map       (the original map file, unchanged)
//! <install>\resources\manifest.json                       (a source hash per file)
//! ```
//!
//! The folder is the owner-approved exception to the archives-only layout
//! (`docs/spec/ASSETS-04-PACK.md`): the editor reads a script by path and a map by path, and
//! neither reader wants an archive. The setup never packs `resources\`, never removes it, and a
//! second run writes nothing ([`fill`] skips a file whose recorded source hash is unchanged and
//! whose output is there).
//!
//! # Why there is no second source of script text
//!
//! The paks carry the campaign scripts **compiled** (Lua 4.0's `luaU_dump`; `sf_lua::bytecode`
//! reads them, `sf_lua::bcexec` runs them). A text form of a chunk the install keeps only
//! compiled would need a Lua 4.0 bytecode decompiler, and this tree has none: `sf-lua` has the
//! reader and the executor and no `BcProto -> source` bridge, `sf-luamigrate` rewrites Lua 4.0
//! *text* into 5.5, and `docs/spec/LUA-55-PLAN.md` §3 records the decompiler as a project of its
//! own ("jumping soup back into loops"). So when `modding\Original Scripts` is absent this stage
//! writes no script text and says why, instead of inventing a source form. The maps are the
//! original files whatever the install keeps them in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sf_core::error::{Error, ErrorKind, R};

/// The folder in the install the editor reads (owner-approved exception to the archives-only layout).
pub const RESOURCES_DIR: &str = "resources";
/// The Lua text tree inside it.
pub const SCRIPTS_DIR: &str = "scripts";
/// The original map files inside it.
pub const MAPS_DIR: &str = "map";
/// The record inside it (never packed, always loose).
pub const RECORD: &str = "manifest.json";

/// The record's format and tool, so a layout change makes every file stale once.
pub const FORMAT: &str = "openforce.resources.v1";
pub const TOOL: &str = "resources-1";

/// The modding kit's readable copy of the campaign scripts, relative to the install.
pub const TEXT_SOURCE: &str = "modding/Original Scripts";

/// How many files one report line counts before it moves the bar again.
const BATCH: usize = 200;

/// A file's record: the source's hash and size, so an unchanged source is not written again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// FNV-1a of the source bytes (the converters' own hash; `sfkit::assets_convert::fnv1a64`).
    pub hash: u64,
    pub bytes: u64,
}

/// One family of the record (the scripts, the maps).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Family {
    /// The folder the files were read from, as the line reports it.
    pub source: String,
    /// Files, by their name below `resources\`.
    pub files: BTreeMap<String, Entry>,
}

/// `resources\manifest.json`: every file this stage wrote and the source it came from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub tool: String,
    pub scripts: Family,
    pub maps: Family,
}

impl Manifest {
    fn load(root: &Path) -> Manifest {
        std::fs::read(root.join(RECORD))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok())
            .filter(|m| m.format == FORMAT)
            .unwrap_or_else(|| Manifest {
                format: FORMAT.to_string(),
                tool: TOOL.to_string(),
                ..Manifest::default()
            })
    }

    /// The record as it is written (`None` while the JSON cannot be made).
    fn text(&self) -> R<String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| Error::new(ErrorKind::Internal).context(format!("resources: {e}")))
    }

    /// Whether the file at `root` already holds exactly this record.
    fn current(&self, root: &Path) -> bool {
        self.text().is_ok_and(|text| {
            std::fs::read_to_string(root.join(RECORD)).is_ok_and(|old| old == text)
        })
    }

    /// Write the record, atomically, only when its text changed (a re-run writes nothing).
    fn save(&self, root: &Path) -> R<bool> {
        let text = self.text()?;
        let path = root.join(RECORD);
        if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
            return Ok(false);
        }
        std::fs::create_dir_all(root)
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("resources: {e}")))?;
        let tmp = root.join(format!("{RECORD}.tmp"));
        std::fs::write(&tmp, &text)
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("resources: {e}")))?;
        std::fs::rename(&tmp, &path)
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("resources: {e}")))?;
        Ok(true)
    }
}

/// What one fill did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FillReport {
    /// The folder the script text came from (`modding\Original Scripts` of the install or the
    /// original), or `None` when the install carries no readable text.
    pub text_source: Option<PathBuf>,
    pub scripts: usize,
    pub scripts_current: usize,
    pub maps: usize,
    pub maps_current: usize,
    /// The files a dry run would write (scripts, maps and the record together).
    pub would_write: usize,
    /// Whether the record itself had to be written (a real run).
    pub record_written: bool,
    /// The files and folders a dry run would remove (empty: this stage removes nothing).
    pub failed: usize,
    /// The first failures, bounded.
    pub failures: Vec<String>,
    /// Why nothing was written for one family, when that is the honest answer.
    pub note: Option<String>,
}

impl FillReport {
    /// One line for the log and the stage bar.
    pub fn line(&self, dry: bool) -> String {
        let scripts = match &self.text_source {
            Some(source) => {
                let name = source.display().to_string();
                if dry {
                    format!(
                        "{} script file(s) from {name} ({} current, {} would be written)",
                        self.scripts + self.scripts_current,
                        self.scripts_current,
                        self.scripts
                    )
                } else {
                    format!(
                        "{} script file(s) from {name} ({} written, {} current)",
                        self.scripts + self.scripts_current,
                        self.scripts,
                        self.scripts_current
                    )
                }
            }
            None => "no readable script text".to_string(),
        };
        let maps = if dry {
            format!(
                "{} map file(s) ({} current, {} would be written)",
                self.maps + self.maps_current,
                self.maps_current,
                self.maps
            )
        } else {
            format!(
                "{} map file(s) ({} written, {} current)",
                self.maps + self.maps_current,
                self.maps,
                self.maps_current
            )
        };
        let note = self
            .note
            .as_ref()
            .map(|n| format!("; {n}"))
            .unwrap_or_default();
        format!("{scripts}, {maps}{note}")
    }
}

/// Every regular file below `root`, as `(relative name with '/', path)`.
fn files_below(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                if let Ok(rel) = path.strip_prefix(root) {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    out.push((rel, path));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The folder the readable Lua text is read from: the install's copy first (the self-contained
/// install carries `modding\`), then the original's.
fn text_root(location: &Path, original: &Path) -> Option<PathBuf> {
    [location.join(TEXT_SOURCE), original.join(TEXT_SOURCE)]
        .into_iter()
        .find(|dir| dir.is_dir() && !files_below(dir).is_empty())
}

/// Where the original maps are read from, and how: a loose `map\` folder (the original's, else
/// the install's) or the install's `map.ofpak` (the setup packs it after the copy).
enum MapSource {
    Folder(PathBuf),
    /// The archive, and its normalised entry prefix (`map/`).
    Pack(PathBuf),
}

impl MapSource {
    fn label(&self) -> String {
        match self {
            MapSource::Folder(path) => path.display().to_string(),
            MapSource::Pack(path) => format!("{} (the archive)", path.display()),
        }
    }

    /// Every map file as `(name below the map folder, bytes)`.
    fn files(&self) -> R<Vec<(String, Vec<u8>)>> {
        match self {
            MapSource::Folder(root) => Ok(files_below(root)
                .into_iter()
                .filter_map(|(rel, path)| std::fs::read(&path).ok().map(|bytes| (rel, bytes)))
                .collect()),
            MapSource::Pack(path) => {
                let archive =
                    sf_pack::Archive::open(path).map_err(sf_pack::PackError::into_error)?;
                let mut out = Vec::new();
                for entry in archive.entries() {
                    let name = entry.name.as_str();
                    let Some(rel) = name.strip_prefix("map/") else {
                        continue;
                    };
                    if rel.is_empty() {
                        continue;
                    }
                    let bytes = archive.read(name).map_err(sf_pack::PackError::into_error)?;
                    out.push((rel.to_string(), bytes));
                }
                out.sort_by(|a, b| a.0.cmp(&b.0));
                Ok(out)
            }
        }
    }
}

/// The map source, in the order the install may keep it: the original's loose `map\` (unchanged
/// by anything we do), the install's loose `map\` (before the pack stage seals it) and the
/// install's `map.ofpak` (after).
fn map_source(location: &Path, original: &Path) -> Option<MapSource> {
    for folder in [original.join("map"), location.join("map")] {
        if folder.is_dir() && !files_below(&folder).is_empty() {
            return Some(MapSource::Folder(folder));
        }
    }
    let pack = location.join(format!("map.{}", sf_pack::PACK_EXTENSION));
    pack.is_file().then_some(MapSource::Pack(pack))
}

/// A relative name that may reach the disk: no empty part, no `.` or `..`.
fn safe(relative: &str) -> bool {
    !relative.is_empty()
        && relative
            .split(['/', '\\'])
            .filter(|part| !part.is_empty())
            .all(|part| part != "." && part != "..")
}

/// Where one output lives: `<resources>\<family>\<relative>`.
fn output_path(location: &Path, family: &str, relative: &str) -> PathBuf {
    let mut path = location.join(RESOURCES_DIR).join(family);
    for part in relative.split('/').filter(|p| !p.is_empty()) {
        path.push(part);
    }
    path
}

/// Write one family: every file whose recorded source hash is unchanged and whose output is there
/// is skipped; the rest is written (or, in a dry run, counted). Returns
/// `(written, current, record, failures)`.
#[allow(clippy::too_many_arguments)] // the folder, the family, its files, the record and the flags
fn fill_family(
    location: &Path,
    family: &str,
    files: &[(String, Vec<u8>)],
    previous: &Family,
    dry: bool,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(usize, usize),
) -> (usize, usize, BTreeMap<String, Entry>, Vec<String>) {
    let mut written = 0usize;
    let mut current = 0usize;
    let mut record = BTreeMap::new();
    let mut failures = Vec::new();
    for (at, (relative, bytes)) in files.iter().enumerate() {
        if cancelled() {
            break;
        }
        if at % BATCH == 0 {
            progress(at, files.len());
        }
        if !safe(relative) {
            continue;
        }
        let name = format!("{family}/{relative}");
        let hash = sfkit::assets_convert::fnv1a64(bytes);
        let entry = Entry {
            hash,
            bytes: bytes.len() as u64,
        };
        let target = output_path(location, family, relative);
        let unchanged = previous.files.get(&name).is_some_and(|old| *old == entry)
            && std::fs::metadata(&target).is_ok_and(|m| m.len() == entry.bytes);
        if unchanged {
            current += 1;
            record.insert(name, entry);
            continue;
        }
        if dry {
            written += 1;
        } else {
            let write = target
                .parent()
                .ok_or_else(|| "no parent folder".to_string())
                .and_then(|parent| {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("create {}: {e}", parent.display()))
                })
                .and_then(|()| {
                    std::fs::write(&target, bytes)
                        .map_err(|e| format!("write {}: {e}", target.display()))
                });
            match write {
                Ok(()) => written += 1,
                Err(e) => {
                    if failures.len() < 10 {
                        failures.push(e);
                    }
                    continue;
                }
            }
        }
        record.insert(name, entry);
    }
    (written, current, record, failures)
}

/// Fill `<location>\resources` from the original install: the readable Lua text and the maps.
///
/// A dry run reads and hashes every source exactly as a real run does, so its counters are the
/// real run's, and writes nothing (no file, no record).
pub fn fill(
    original: &Path,
    location: &Path,
    dry: bool,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(usize, usize),
) -> R<FillReport> {
    let root = location.join(RESOURCES_DIR);
    let previous = Manifest::load(&root);
    let mut report = FillReport::default();
    let mut manifest = Manifest {
        format: FORMAT.to_string(),
        tool: TOOL.to_string(),
        ..Manifest::default()
    };
    let mut notes: Vec<String> = Vec::new();

    match text_root(location, original) {
        Some(source) => {
            let files: Vec<(String, Vec<u8>)> = files_below(&source)
                .into_iter()
                .filter(|(rel, _)| rel.to_ascii_lowercase().ends_with(".lua"))
                .filter_map(|(rel, path)| std::fs::read(&path).ok().map(|b| (rel, b)))
                .collect();
            if files.is_empty() {
                notes.push(format!("{} holds no .lua file", source.display()));
            } else {
                let (written, current, record, failures) = fill_family(
                    location,
                    SCRIPTS_DIR,
                    &files,
                    &previous.scripts,
                    dry,
                    cancelled,
                    progress,
                );
                report.scripts = written;
                report.scripts_current = current;
                report.failed += failures.len();
                report.failures.extend(failures);
                manifest.scripts = Family {
                    source: source.display().to_string(),
                    files: record,
                };
                report.text_source = Some(source);
            }
        }
        None => notes.push(format!(
            "no readable Lua text: neither the install nor the original has `{TEXT_SOURCE}`; the \
             paks carry the scripts compiled (Lua 4.0 bytecode) and this build has no bytecode \
             decompiler, so no script text is written"
        )),
    }

    match map_source(location, original) {
        Some(source) => {
            let files = source.files()?;
            if files.is_empty() {
                notes.push(format!("{} holds no map", source.label()));
            } else {
                let (written, current, record, failures) = fill_family(
                    location,
                    MAPS_DIR,
                    &files,
                    &previous.maps,
                    dry,
                    cancelled,
                    progress,
                );
                report.maps = written;
                report.maps_current = current;
                report.failed += failures.len();
                report.failures.extend(failures);
                manifest.maps = Family {
                    source: source.label(),
                    files: record,
                };
            }
        }
        None => notes.push(
            "no map source: the original has no `map\\` folder and the install has no map.ofpak"
                .to_string(),
        ),
    }

    if dry {
        // A dry run counts what a real run would write, the record included (a deleted record is
        // written again even when every output is current).
        report.would_write = report.scripts + report.maps + usize::from(!manifest.current(&root));
    } else if manifest.save(&root)? {
        report.record_written = true;
    }
    report.note = (!notes.is_empty()).then(|| notes.join("; "));
    Ok(report)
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

    fn shard() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|root| root.join("modding").join("Original Scripts").is_dir())
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("setup-resources-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Every file below `root` with its size and write time: the only-changed proof.
    fn snapshot(root: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(meta) = entry.metadata() {
                    out.push((
                        path.strip_prefix(root)
                            .unwrap_or(&path)
                            .to_string_lossy()
                            .replace('\\', "/"),
                        meta.len(),
                        meta.modified().unwrap(),
                    ));
                }
            }
        }
        out.sort();
        out
    }

    /// The first `.lua` under `root`, by its relative name.
    fn first_lua(root: &Path) -> Option<(String, PathBuf)> {
        files_below(root)
            .into_iter()
            .find(|(rel, _)| rel.to_ascii_lowercase().ends_with(".lua"))
    }

    /// A fixture original install built from the shard: one real campaign script, one real object
    /// script and two real maps, at the paths the retail install keeps them. Returns the two
    /// scripts' names below `modding\Original Scripts`.
    fn fixture(root: &Path, shard: &Path) -> (String, String) {
        let text = shard.join(TEXT_SOURCE);
        let (campaign, campaign_path) = first_lua(&text.join("script").join("p63"))
            .expect("the shard carries campaign scripts");
        let (object, object_path) =
            first_lua(&text.join("object")).expect("the shard carries object scripts");
        for (relative, source) in [
            (format!("script/p63/{campaign}"), &campaign_path),
            (format!("object/{object}"), &object_path),
        ] {
            let target = root
                .join(TEXT_SOURCE.replace('/', std::path::MAIN_SEPARATOR_STR))
                .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::copy(source, &target).unwrap();
        }
        for name in ["campaign/000_Greyfell.map", "campaign/001_liannon.map"] {
            let target = root
                .join("map")
                .join(name.replace('/', std::path::MAIN_SEPARATOR_STR));
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::copy(shard.join("map").join(name), &target).unwrap();
        }
        (format!("script/p63/{campaign}"), format!("object/{object}"))
    }

    #[test]
    fn the_text_and_the_maps_are_filled_once_and_a_second_run_writes_nothing() {
        let Some(shard) = shard() else {
            eprintln!("skipping: SPELLFORCE_INSTALL is not set");
            return;
        };
        let original = scratch("original");
        let (campaign, object) = fixture(&original, &shard);
        let location = scratch("install");
        let no_stop = || false;
        let no_progress = |_: usize, _: usize| {};

        // Run 0 (dry, an empty install): the plan of the first run, and nothing on disk.
        let planned = fill(&original, &location, true, &no_stop, &no_progress).unwrap();
        assert_eq!(
            (planned.scripts, planned.maps, planned.would_write),
            (2, 2, 5),
            "two scripts, two maps and the record"
        );
        assert!(snapshot(&location).is_empty(), "a dry run writes nothing");

        // Run 1: the text tree and the maps into `resources\`.
        let first = fill(&original, &location, false, &no_stop, &no_progress).unwrap();
        assert_eq!(first.failed, 0, "{:?}", first.failures);
        assert_eq!((first.scripts, first.maps), (2, 2));
        assert!(first.record_written);
        assert_eq!(
            first.text_source.as_deref(),
            Some(original.join(TEXT_SOURCE).as_path())
        );
        let scripts = location.join(RESOURCES_DIR).join(SCRIPTS_DIR);
        assert!(scripts
            .join(campaign.replace('/', std::path::MAIN_SEPARATOR_STR))
            .is_file());
        assert!(scripts
            .join(object.replace('/', std::path::MAIN_SEPARATOR_STR))
            .is_file());
        let maps = location.join(RESOURCES_DIR).join(MAPS_DIR).join("campaign");
        assert!(maps.join("000_Greyfell.map").is_file());
        assert!(location.join(RESOURCES_DIR).join(RECORD).is_file());
        let before = snapshot(&location);

        // Run 2 (dry): everything is current, nothing would be written.
        let dry = fill(&original, &location, true, &no_stop, &no_progress).unwrap();
        assert_eq!((dry.scripts, dry.maps, dry.would_write), (0, 0, 0));
        assert_eq!((dry.scripts_current, dry.maps_current), (2, 2));
        assert_eq!(snapshot(&location), before, "a dry run writes nothing");

        // Run 2 (real): the same counts and still not a byte written.
        let again = fill(&original, &location, false, &no_stop, &no_progress).unwrap();
        assert_eq!((again.scripts, again.maps), (0, 0));
        assert!(!again.record_written);
        assert_eq!(snapshot(&location), before, "a second run writes nothing");

        // A changed source is the one file made again, and the record follows it.
        let changed = original
            .join(TEXT_SOURCE)
            .join(campaign.replace('/', std::path::MAIN_SEPARATOR_STR));
        let mut text = std::fs::read(&changed).unwrap();
        text.extend_from_slice(b"\n-- changed\n");
        std::fs::write(&changed, text.clone()).unwrap();
        let third = fill(&original, &location, false, &no_stop, &no_progress).unwrap();
        assert_eq!((third.scripts, third.maps), (1, 0));
        assert!(third.record_written);
        let after = snapshot(&location);
        // The changed script's output carries the new bytes, and every other file - the record
        // aside, which lists the new hash - was not touched.
        let changed_output = format!("{RESOURCES_DIR}/{SCRIPTS_DIR}/{campaign}");
        let record_name = format!("{RESOURCES_DIR}/{RECORD}");
        let output = after
            .iter()
            .find(|(name, _, _)| *name == changed_output)
            .expect("the changed script's output is there");
        assert_eq!(output.1, text.len() as u64, "the new bytes are on disk");
        let untouched = |snapshot: &Vec<(String, u64, std::time::SystemTime)>| {
            snapshot
                .iter()
                .filter(|(name, _, _)| name != &changed_output && name != &record_name)
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(untouched(&after), untouched(&before));
        let _ = std::fs::remove_dir_all(&original);
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn an_install_without_the_modding_kit_says_why_there_is_no_script_text() {
        let Some(shard) = shard() else {
            eprintln!("skipping: SPELLFORCE_INSTALL is not set");
            return;
        };
        // The maps are there, the readable text is not: the paks hold bytecode only.
        let original = scratch("no-text");
        let target = original.join("map").join("campaign");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::copy(
            shard.join("map/campaign/000_Greyfell.map"),
            target.join("000_Greyfell.map"),
        )
        .unwrap();
        let location = scratch("no-text-install");
        let report = fill(&original, &location, false, &|| false, &|_, _| {}).unwrap();
        assert_eq!((report.scripts, report.maps), (0, 1));
        assert!(report.text_source.is_none());
        let note = report.note.unwrap_or_default();
        assert!(
            note.contains("no bytecode decompiler"),
            "the note names the missing tool: {note}"
        );
        assert!(
            std::fs::read_to_string(location.join(RESOURCES_DIR).join(RECORD))
                .unwrap()
                .contains("000_Greyfell"),
            "the record names the map that was written"
        );
        let _ = std::fs::remove_dir_all(&original);
        let _ = std::fs::remove_dir_all(&location);
    }
}

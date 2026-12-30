// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's settings store, its autosave snapshots and the Settings tab (UX-03).
//!
//! # The tab
//!
//! [`panel`] draws the Settings tab (the rail's last item): its pages (Project, Editor, Autosave,
//! Startup, Recent projects), the search field and every setting: game and mod folder, interface
//! scale, language, keyboard shortcuts, autosave and its snapshots, startup behaviour and the
//! recent list. It returns the one action it asked for ([`Action`]) and whether a setting changed;
//! the shell carries the action out and writes the store, so this module never touches the
//! window, the game folder or a project itself.
//!
//! # One store
//!
//! [`EditorSettings`] is the one file the editor keeps between runs
//! (`%APPDATA%\OpenForce\editor-settings.json`, [`settings_path`]): the game folder, the interface
//! scale, the language texts are read in, autosave, the recent-project list, the session (what was
//! open and where the camera stood), the remembered Settings page and an empty `keys` table the
//! shortcut lane fills. A file from
//! before this lane (only `game_folder`) reads unchanged: every field has a default and the loaded
//! values are clamped ([`EditorSettings::sanitised`]), so a hand-edited or hostile file can neither
//! crash the editor nor make it allocate without bound.
//!
//! # Autosave snapshots
//!
//! A snapshot is a copy of the **files the editor writes** into the mod folder, under
//! `<mod>/.autosave/<stamp>/`: the project file, the mod manifest, and the text files under
//! `data/`, `script/`, `map/`, `object/` and `ui/`. Imported pictures, models, sounds and videos
//! are inputs, not edits, and are left out, so a snapshot stays small and quick. The package walk
//! already skips every name that starts with `.` (`package::export`), so `.autosave/` can never
//! reach an export; a test pins that.
//!
//! `keep` snapshots are kept, newest first; older ones are removed when a new snapshot is written.
//! [`restore_snapshot`] copies a snapshot's files back into the mod folder, overwriting what is
//! there and deleting nothing (a file made after the snapshot stays until the modder removes it).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ui::commands;
use crate::ui::icons::Icon;
use crate::ui::shortcuts::Bindings;
use crate::ui::style::{self, EMBER_FORGE};
use crate::ui::widgets::{self, BadgeTone, ButtonKind};

/// The file name the settings live in, under the user's application data folder.
pub const SETTINGS_FILE: &str = "editor-settings.json";
/// The folder of autosave snapshots inside the mod folder. Its leading dot keeps it out of a
/// package (the export walk skips every hidden name).
pub const AUTOSAVE_DIR: &str = ".autosave";
/// The metadata file every snapshot folder carries.
pub const SNAPSHOT_META: &str = "snapshot.json";
/// The most recent projects kept.
pub const RECENT_LIMIT: usize = 12;
/// The most files a snapshot may copy.
pub const SNAPSHOT_MAX_FILES: usize = 4096;
/// The largest total a snapshot may copy. A mod's text files are kilobytes; this is generous and
/// still bounded.
pub const SNAPSHOT_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// The shortest and longest autosave interval, minutes.
pub const AUTOSAVE_MIN_MINUTES: u32 = 1;
pub const AUTOSAVE_MAX_MINUTES: u32 = 60;
/// The most snapshots an autosave may keep.
pub const AUTOSAVE_MAX_KEEP: usize = 50;
/// The interface scale's range (80 % to 200 %).
pub const SCALE_MIN: f32 = 0.8;
pub const SCALE_MAX: f32 = 2.0;
/// The text files a snapshot copies, by extension.
const SNAPSHOT_TEXT_EXTENSIONS: [&str; 6] = ["json", "lua", "map", "txt", "md", "sfedit"];
/// The mod folders a snapshot copies.
const SNAPSHOT_DIRS: [&str; 5] = ["data", "script", "map", "object", "ui"];
/// The deepest folder a snapshot walk descends into.
const SNAPSHOT_MAX_DEPTH: usize = 8;

/// Where the editor keeps its settings: `OpenForce\editor-settings.json` under the user's
/// application data folder (`%APPDATA%`, or `~/.config` where that is not set). `None` when
/// neither exists.
///
/// `OPENFORCE_EDITOR_SETTINGS` names another file: a scripted capture run rebinds keys or starts a
/// session without editing the person's own settings.
pub fn settings_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("OPENFORCE_EDITOR_SETTINGS").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let base = std::env::var_os("APPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("OpenForce").join(SETTINGS_FILE))
}

/// The autosave policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Autosave {
    /// Whether snapshots are written while the modder works.
    pub enabled: bool,
    /// How often, in minutes.
    pub minutes: u32,
    /// How many snapshots to keep.
    pub keep: usize,
}

impl Default for Autosave {
    fn default() -> Self {
        Self {
            enabled: true,
            minutes: 2,
            keep: 10,
        }
    }
}

impl Autosave {
    /// The interval as a duration, from the clamped minute count.
    pub fn interval(self) -> std::time::Duration {
        let minutes = self
            .minutes
            .clamp(AUTOSAVE_MIN_MINUTES, AUTOSAVE_MAX_MINUTES);
        std::time::Duration::from_secs(u64::from(minutes) * 60)
    }

    /// The policy with every value inside its bounds.
    fn clamped(mut self) -> Self {
        self.minutes = self
            .minutes
            .clamp(AUTOSAVE_MIN_MINUTES, AUTOSAVE_MAX_MINUTES);
        self.keep = self.keep.clamp(1, AUTOSAVE_MAX_KEEP);
        self
    }
}

/// One project the editor opened, newest first in [`EditorSettings::recent`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentProject {
    /// The project file.
    pub path: PathBuf,
    /// The display name at the time it was opened.
    pub name: String,
    /// When it was opened, seconds since the Unix epoch.
    pub opened: u64,
}

/// Where the camera stood on the session's map.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraView {
    pub target: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
}

/// What was open when the editor last closed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// The project file.
    pub project: Option<PathBuf>,
    /// The tab's stable id (`map`, `data`, `campaign`, …).
    pub tab: Option<String>,
    /// The open map's file.
    pub map: Option<PathBuf>,
    /// The camera on that map.
    pub camera: Option<CameraView>,
}

/// The editor's settings, as the file holds them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    /// The SpellForce folder the user chose (`None` until they did).
    pub game_folder: Option<PathBuf>,
    /// The interface scale, 0.8 to 2.0.
    pub ui_scale: f32,
    /// The language game texts are read in (the text table's language index; 1 is English, the
    /// game's own).
    pub language: u8,
    /// The autosave policy.
    pub autosave: Autosave,
    /// The projects opened last, newest first.
    pub recent: Vec<RecentProject>,
    /// What was open when the editor last closed.
    pub session: Session,
    /// Whether a start reopens the session.
    pub restore_session: bool,
    /// Check mod's "Works in the original?" switch (`crate::original`).
    pub original_check: bool,
    /// Keyboard bindings, `action id -> key`; `None` is a key the user cleared. The shortcut
    /// registry ([`crate::ui::shortcuts::Bindings`]) owns the rules; this store only keeps them.
    pub keys: BTreeMap<String, Option<String>>,
    /// The Settings page last shown (`project`, `editor`, `autosave`, `startup`, `recent`).
    pub settings_page: String,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            game_folder: None,
            ui_scale: 1.0,
            language: crate::dbedit::model::DEFAULT_LANGUAGE,
            autosave: Autosave::default(),
            recent: Vec::new(),
            session: Session::default(),
            restore_session: true,
            original_check: false,
            keys: BTreeMap::new(),
            settings_page: SettingsPage::Project.id().to_string(),
        }
    }
}

impl EditorSettings {
    /// Read the settings from `path`; a missing or unreadable file gives the defaults (the
    /// settings are a convenience, never a reason to refuse to start). Everything read is
    /// clamped and capped.
    pub fn load_from(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<EditorSettings>(&bytes).ok())
            .unwrap_or_default()
            .sanitised()
    }

    /// Write the settings to `path` through a temporary file beside it, creating its folder.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not create the settings folder: {e}"))?;
        }
        let text = serde_json::to_string_pretty(&self.clone().sanitised())
            .map_err(|e| format!("could not write the settings: {e}"))?;
        let mut tmp_name = path.as_os_str().to_os_string();
        tmp_name.push(".tmp");
        let tmp = PathBuf::from(tmp_name);
        std::fs::write(&tmp, text).map_err(|e| format!("could not save the settings: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("could not move the settings into place: {e}")
        })
    }

    /// The settings with every value inside its bounds: a scale that is not a finite number or
    /// lies outside 80–200 % is clamped, the autosave values are clamped, the recent list is
    /// deduplicated and capped, and every text is shortened and stripped of control characters.
    pub fn sanitised(mut self) -> Self {
        self.ui_scale = if self.ui_scale.is_finite() {
            self.ui_scale.clamp(SCALE_MIN, SCALE_MAX)
        } else {
            1.0
        };
        self.autosave = self.autosave.clamped();
        let mut recent: Vec<RecentProject> = Vec::new();
        for mut entry in self.recent.drain(..) {
            entry.name = clean_text(&entry.name, 200);
            if entry.path.as_os_str().is_empty() || recent.len() >= RECENT_LIMIT {
                continue;
            }
            if recent.iter().any(|seen| seen.path == entry.path) {
                continue;
            }
            recent.push(entry);
        }
        self.recent = recent;
        if let Some(tab) = self.session.tab.as_mut() {
            *tab = clean_text(tab, 64);
        }
        self.settings_page = clean_text(&self.settings_page, 32);
        if SettingsPage::from_id(&self.settings_page).is_none() {
            self.settings_page = SettingsPage::Project.id().to_string();
        }
        self.keys = self
            .keys
            .into_iter()
            .filter(|(key, value)| {
                !key.is_empty()
                    && value
                        .as_deref()
                        .is_none_or(|chord| !chord.trim().is_empty())
            })
            .take(128)
            .map(|(key, value)| {
                (
                    clean_text(&key, 64),
                    value.map(|chord| clean_text(&chord, 64)),
                )
            })
            .collect();
        self
    }

    /// Put `path` at the top of the recent list (once: a second open moves it up).
    pub fn add_recent(&mut self, path: &Path, name: &str, now: u64) {
        self.recent.retain(|entry| entry.path != path);
        self.recent.insert(
            0,
            RecentProject {
                path: path.to_path_buf(),
                name: clean_text(name, 200),
                opened: now,
            },
        );
        self.recent.truncate(RECENT_LIMIT);
    }
}

/// A text field shortened to `max` bytes at a character boundary, without control characters.
fn clean_text(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max));
    for ch in text.chars() {
        if ch.is_control() {
            continue;
        }
        if out.len() + ch.len_utf8() > max {
            break;
        }
        out.push(ch);
    }
    out
}

/// Seconds since the Unix epoch, `0` when the clock is before it.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// The date and time a stamp stands for, `YYYY-MM-DD HH:MM` (UTC, like the stamp itself).
pub fn stamp_label(secs: u64) -> String {
    let (year, month, day, hour, minute, _) = civil(secs);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// `now` in words: "just now", "5 min ago", "3 h ago", "yesterday", "4 days ago".
pub fn when_label(opened: u64, now: u64) -> String {
    let age = now.saturating_sub(opened);
    match age {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", age / 60),
        3600..=86_399 => format!("{} h ago", age / 3600),
        86_400..=172_799 => "yesterday".to_string(),
        _ => format!("{} days ago", age / 86_400),
    }
}

/// A snapshot folder's name for `now`: `YYYYMMDD-HHMMSS` in UTC, sortable as text.
fn stamp_name(secs: u64) -> String {
    let (year, month, day, hour, minute, second) = civil(secs);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

/// The civil UTC date of a Unix time: (year, month 1–12, day, hour, minute, second).
fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    // Howard Hinnant's civil_from_days, shifted to the Unix epoch.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { y + 1 } else { y };
    (year, month, day, rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// What a snapshot folder holds, from its metadata file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotMeta {
    /// When it was written, seconds since the Unix epoch.
    pub created: u64,
    /// The project's display name at the time.
    pub project: String,
    /// How many files it holds.
    pub files: usize,
    /// Their total size, bytes.
    pub bytes: u64,
}

/// One autosave snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// The snapshot's own folder (`<mod>/.autosave/<stamp>`).
    pub dir: PathBuf,
    /// Its folder name (the stamp).
    pub name: String,
    /// What it holds.
    pub meta: SnapshotMeta,
}

/// The snapshots in `mod_dir`'s `.autosave`, newest first. A folder without a readable metadata
/// file is skipped: this module writes every snapshot, so anything else is not ours.
pub fn snapshots(mod_dir: &Path) -> Vec<Snapshot> {
    let root = mod_dir.join(AUTOSAVE_DIR);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        let Ok(bytes) = std::fs::read(path.join(SNAPSHOT_META)) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<SnapshotMeta>(&bytes) else {
            continue;
        };
        out.push(Snapshot {
            dir: path,
            name,
            meta,
        });
    }
    out.sort_by(|a, b| {
        b.meta
            .created
            .cmp(&a.meta.created)
            .then_with(|| b.name.cmp(&a.name))
    });
    out
}

/// One file a snapshot copies: its `/`-separated path inside the mod folder and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapFile {
    pub rel: String,
    pub path: PathBuf,
    pub bytes: u64,
}

/// The files [`write_snapshot`] copies, bounded. The project file and the mod manifest sit at the
/// top; `data/`, `script/`, `map/`, `object/` and `ui/` are walked. Hidden names, temporary files
/// and packages are left out, and so is every other extension (pictures, models, sounds).
///
/// The walk is the editor's own view of the folder ([`crate::staged`]), not the disk: a file an
/// editor staged for the one Save is listed with the bytes it will have, and a file staged for
/// removal is left out. A snapshot therefore holds the work the Save would write, which is what
/// the autosave timer exists for (B1, EDITOR-SHELL-10).
pub fn snapshot_files(mod_dir: &Path) -> Result<Vec<SnapFile>, String> {
    let mut out = Vec::new();
    if !mod_dir.is_dir() && crate::staged::read_dir(mod_dir).is_empty() {
        return Err(format!("cannot list {}: not a folder", mod_dir.display()));
    }
    for path in crate::staged::read_dir(mod_dir) {
        let name = file_name(&path);
        if name.is_empty() || name.starts_with('.') || name.chars().any(char::is_control) {
            continue;
        }
        if crate::staged::is_file(&path) {
            if snapshot_extension(&name) {
                out.push(snap_file(&path, name)?);
            }
        } else if SNAPSHOT_DIRS.contains(&name.as_str()) && crate::staged::is_dir(&path) {
            collect_snapshot_files(&path, &name, 0, &mut out)?;
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    bound_snapshot(&out)?;
    Ok(out)
}

/// A path's last name, or an empty string.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// One file's entry: the bytes the editor sees (what waits for Save first, then the disk).
fn snap_file(path: &Path, rel: String) -> Result<SnapFile, String> {
    let bytes = crate::staged::read(path).ok_or_else(|| format!("cannot read {rel}"))?;
    Ok(SnapFile {
        rel,
        path: path.to_path_buf(),
        bytes: bytes.len() as u64,
    })
}

/// Whether a file has one of the text extensions a snapshot copies.
fn snapshot_extension(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            SNAPSHOT_TEXT_EXTENSIONS
                .iter()
                .any(|allowed| extension.eq_ignore_ascii_case(allowed))
        })
}

/// Walk one of the mod's text folders into `out`, as the editor sees it.
fn collect_snapshot_files(
    dir: &Path,
    prefix: &str,
    depth: usize,
    out: &mut Vec<SnapFile>,
) -> Result<(), String> {
    if depth > SNAPSHOT_MAX_DEPTH {
        return Err(format!(
            "the folder nests deeper than {SNAPSHOT_MAX_DEPTH} levels at {}",
            dir.display()
        ));
    }
    let entries = crate::staged::read_dir(dir);
    if entries.is_empty() && !dir.is_dir() {
        return Err(format!("cannot list {}: not a folder", dir.display()));
    }
    for path in entries {
        let name = file_name(&path);
        if name.is_empty() || name.starts_with('.') || name.chars().any(char::is_control) {
            continue;
        }
        let rel = format!("{prefix}/{name}");
        if crate::staged::is_file(&path) {
            if snapshot_extension(&name) {
                out.push(snap_file(&path, rel)?);
            }
        } else if crate::staged::is_dir(&path) {
            collect_snapshot_files(&path, &rel, depth + 1, out)?;
        }
    }
    Ok(())
}

/// Refuse a snapshot that is past the caps instead of copying without bound.
fn bound_snapshot(files: &[SnapFile]) -> Result<(), String> {
    if files.len() > SNAPSHOT_MAX_FILES {
        return Err(format!(
            "the mod has {} text files, more than the {SNAPSHOT_MAX_FILES} a snapshot copies",
            files.len()
        ));
    }
    let total: u64 = files.iter().map(|file| file.bytes).sum();
    if total > SNAPSHOT_MAX_BYTES {
        return Err(format!(
            "the mod's text files hold {total} bytes, more than the {SNAPSHOT_MAX_BYTES} a \
             snapshot copies"
        ));
    }
    Ok(())
}

/// Write one snapshot of `mod_dir` and prune the oldest past `keep`. Returns what it wrote.
///
/// The bytes are the editor's ([`crate::staged::read`]): the snapshot of a project with staged
/// work holds that work, not the last Save.
pub fn write_snapshot(
    mod_dir: &Path,
    project_name: &str,
    now: u64,
    keep: usize,
) -> Result<Snapshot, String> {
    let files = snapshot_files(mod_dir)?;
    if files.is_empty() {
        return Err("nothing to snapshot yet: the project writes its files on Save".to_string());
    }
    let root = mod_dir.join(AUTOSAVE_DIR);
    std::fs::create_dir_all(&root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;
    let dir = unique_snapshot_dir(&root, now);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let mut written = 0usize;
    let mut bytes = 0u64;
    for file in &files {
        let content = match crate::staged::read(&file.path) {
            Some(content) => content,
            None => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("cannot read {}", file.rel));
            }
        };
        let target = dir.join(file.rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = target.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("cannot create {}: {e}", parent.display()));
            }
        }
        match std::fs::write(&target, &content) {
            Ok(()) => {
                written += 1;
                bytes = bytes.saturating_add(content.len() as u64);
            }
            Err(e) => {
                // A half-written snapshot is removed rather than left looking restorable.
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("cannot copy {}: {e}", file.rel));
            }
        }
    }
    let meta = SnapshotMeta {
        created: now,
        project: clean_text(project_name, 200),
        files: written,
        bytes,
    };
    let text = serde_json::to_string_pretty(&meta)
        .map_err(|e| format!("cannot write the snapshot's metadata: {e}"))?;
    if let Err(e) = std::fs::write(dir.join(SNAPSHOT_META), text) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("cannot write the snapshot's metadata: {e}"));
    }
    let snapshot = Snapshot {
        name: dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        dir,
        meta,
    };
    prune_snapshots(mod_dir, keep.max(1));
    Ok(snapshot)
}

/// A snapshot folder for `now` that does not exist yet (`-2`, `-3`, … within one second).
fn unique_snapshot_dir(root: &Path, now: u64) -> PathBuf {
    let stamp = stamp_name(now);
    let first = root.join(&stamp);
    if !first.exists() {
        return first;
    }
    for n in 2..100u32 {
        let candidate = root.join(format!("{stamp}-{n}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    root.join(format!("{stamp}-{}", std::process::id()))
}

/// Remove all but the newest `keep` snapshots.
pub fn prune_snapshots(mod_dir: &Path, keep: usize) {
    for snapshot in snapshots(mod_dir).into_iter().skip(keep.max(1)) {
        let _ = std::fs::remove_dir_all(&snapshot.dir);
    }
}

/// Copy a snapshot's files back into `mod_dir`, overwriting what is there. Returns how many files
/// were restored. The snapshot must be one of `mod_dir`'s own (its folder inside `.autosave`),
/// and nothing is written outside the mod folder.
pub fn restore_snapshot(snapshot: &Snapshot, mod_dir: &Path) -> Result<usize, String> {
    let root = mod_dir.join(AUTOSAVE_DIR);
    let parent = snapshot.dir.parent().unwrap_or(Path::new(""));
    if parent != root {
        return Err(format!(
            "{} is not a snapshot of {}",
            snapshot.dir.display(),
            mod_dir.display()
        ));
    }
    let mut restored = 0usize;
    restore_into(&snapshot.dir, &snapshot.dir, mod_dir, &mut restored)?;
    Ok(restored)
}

/// Walk one snapshot folder and copy every file but its metadata into `mod_dir`.
fn restore_into(
    dir: &Path,
    root: &Path,
    mod_dir: &Path,
    restored: &mut usize,
) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == SNAPSHOT_META {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .map_err(|_| format!("{} leaves the snapshot", path.display()))?;
        // The walk only ever builds names below the snapshot, but refuse a path that would leave
        // the mod folder anyway.
        if rel
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err(format!("{} is not a plain path", rel.display()));
        }
        if file_type.is_dir() {
            restore_into(&path, root, mod_dir, restored)?;
        } else if file_type.is_file() {
            let target = mod_dir.join(rel);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            std::fs::copy(&path, &target)
                .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
            *restored += 1;
        }
    }
    Ok(())
}

/// One page of the Settings tab; the last page shown is remembered in the settings file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsPage {
    #[default]
    Project,
    Editor,
    Autosave,
    Startup,
    Recent,
}

impl SettingsPage {
    /// Every page, left to right.
    pub const ALL: [SettingsPage; 5] = [
        SettingsPage::Project,
        SettingsPage::Editor,
        SettingsPage::Autosave,
        SettingsPage::Startup,
        SettingsPage::Recent,
    ];

    /// The page's word.
    pub fn title(self) -> &'static str {
        match self {
            SettingsPage::Project => "Project",
            SettingsPage::Editor => "Editor",
            SettingsPage::Autosave => "Autosave",
            SettingsPage::Startup => "Startup",
            SettingsPage::Recent => "Recent projects",
        }
    }

    /// A stable id for the settings file, script steps and logs.
    pub fn id(self) -> &'static str {
        match self {
            SettingsPage::Project => "project",
            SettingsPage::Editor => "editor",
            SettingsPage::Autosave => "autosave",
            SettingsPage::Startup => "startup",
            SettingsPage::Recent => "recent",
        }
    }

    /// The page a word names (`project`, `Editor`, `recent projects`, …), case-insensitively.
    pub fn from_id(name: &str) -> Option<SettingsPage> {
        let name = name.trim().to_ascii_lowercase();
        SettingsPage::ALL.into_iter().find(|page| {
            page.id() == name
                || page.title().to_ascii_lowercase() == name
                || (page == &SettingsPage::Recent && name == "recent")
        })
    }
}

/// What the Settings tab asked for this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// The user pressed Change beside the game folder: the shell opens the folder dialog.
    ChooseGameFolder,
    NewProject,
    OpenProject,
    /// Save the project under another path (Save as…).
    SaveAs,
    /// Show the start page now.
    ShowStartPage,
    /// Write an autosave snapshot now.
    AutosaveNow,
    /// Restore this snapshot.
    RestoreSnapshot(PathBuf),
    /// Empty the recent-project list.
    ClearRecent,
    /// Start a rebind for this command: the shortcut overlay waits for the next key.
    Rebind(&'static str),
    /// Give this command its default key back.
    ResetKey(&'static str),
    /// Every command back to its default key.
    ResetKeys,
}

/// The Settings tab's own state (page, search and what it has expanded).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabState {
    /// The page on show (remembered across tab switches and runs).
    pub page: SettingsPage,
    /// The settings search; empty shows the selected page, a query filters every page.
    pub search: String,
    /// A Find command asked to focus the search field (EDAUD-29).
    pub focus_search: bool,
    /// Whether the snapshot list is open.
    pub snapshots_open: bool,
    /// Whether the keyboard-shortcut list is open.
    pub keys_open: bool,
}

/// What the Settings tab draws against.
#[derive(Clone, Copy, Debug)]
pub struct TabView<'a> {
    /// The installation this run reads.
    pub install: Option<&'a Path>,
    /// The project's folder, once the project was saved.
    pub project_dir: Option<&'a Path>,
    /// The project file.
    pub project_file: Option<&'a Path>,
    /// The autosave snapshots of the project's folder, newest first.
    pub snapshots: &'a [Snapshot],
    /// A line about the last snapshot or restore, shown under the list.
    pub note: Option<&'a str>,
    /// Whether a game folder has been chosen and reads as an install.
    pub install_reads: bool,
    /// The key bindings the shortcut section lists and rebinds (UX-05).
    pub bindings: &'a Bindings,
}

/// What the Settings tab did: the one action it asked for and whether a setting changed.
#[derive(Clone, Debug, Default)]
pub struct Response {
    pub action: Option<Action>,
    pub changed: bool,
}

/// A search query against some words: the shared rule (`widgets::search_matches`).
fn query_matches(query: &str, text: &str) -> bool {
    crate::ui::widgets::search_matches(query, text)
}

/// Keywords the search reads for each section: enough for a query naming a setting to show the
/// section that holds it, even when it is not the page on show.
const KEYS_PROJECT: &str = "Project game folder installation mod folder open project save as \
                            spellforce game folder";
const KEYS_EDITOR: &str = "Editor interface scale language keyboard shortcuts keys rebind reset \
                           text table";
const KEYS_AUTOSAVE: &str = "Autosave snapshots autosave every minutes keep restore now \
                             .autosave folder";
const KEYS_STARTUP: &str = "Startup reopen restore session start page new project show start page";
const KEYS_RECENT: &str = "Recent projects recent clear list missing opened";
const KEYS_SAVED: &str = "Saved in settings file editor-settings.json application data";

/// Draw the Settings tab: its pages (Project, Editor, Autosave, Startup, Recent projects), the
/// search field and every setting. Returns the one action it asked for and whether a setting
/// changed; the shell carries the action out and writes the store.
pub fn panel(
    ui: &mut egui::Ui,
    settings: &mut EditorSettings,
    settings_file: Option<&Path>,
    state: &mut TabState,
    view: &TabView<'_>,
) -> Response {
    let mut response = Response::default();
    let mut changed = false;
    let mut action = None;

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Settings")
                .strong()
                .size(style::HEADING),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let search = widgets::search_field(ui, &mut state.search, "Search settings");
            if state.focus_search {
                search.request_focus();
                state.focus_search = false;
            }
        });
    });
    let query = state.search.clone();
    let searching = !query.trim().is_empty();
    if !searching {
        let mut page = state.page;
        let items: Vec<widgets::TabItem<SettingsPage>> = SettingsPage::ALL
            .into_iter()
            .map(|page| widgets::TabItem {
                value: page,
                label: page.title(),
                icon: None,
                tooltip: Some("Show this Settings page"),
                count: None,
            })
            .collect();
        widgets::tabs(ui, &mut page, &items);
        state.page = page;
    }
    ui.separator();

    egui::ScrollArea::vertical()
        .id_salt("settings-tab-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if (searching || state.page == SettingsPage::Project)
                && section(ui, &query, "Project", KEYS_PROJECT)
            {
                row(ui, &query, "Game folder", "The SpellForce installation every section reads", "game folder installation change", |ui| {
                    let text = match view.install {
                        Some(path) => path.display().to_string(),
                        None => "No game folder yet".to_string(),
                    };
                    ui.label(
                        egui::RichText::new(text).color(if view.install_reads {
                            EMBER_FORGE.text
                        } else {
                            EMBER_FORGE.warn
                        }),
                    );
                    if widgets::button(
                        ui,
                        ButtonKind::Default,
                        Some(Icon::Folder),
                        "Change",
                        true,
                        "Choose the folder SpellForce is installed in",
                    )
                    .clicked()
                    {
                        action = Some(Action::ChooseGameFolder);
                    }
                });
                if let Some(install) = view.install {
                    row(ui, &query, "Installation", "", "installation layout pak base", |ui| {
                        ui.label(egui::RichText::new(install_kind(install)).small().color(EMBER_FORGE.dim));
                        if view.install_reads {
                            widgets::badge(ui, BadgeTone::Ok, "reads");
                        } else {
                            widgets::badge(ui, BadgeTone::Error, "no GameData.cff");
                        }
                    });
                }
                row(ui, &query, "Mod folder", "The folder of the open project; every edit is written there", "mod folder open project save as", |ui| {
                    let (text, hint) = match view.project_dir {
                        Some(dir) => (dir.display().to_string(), "The project's folder"),
                        None => (
                            "No project open".to_string(),
                            "Save the project first: its folder is the mod",
                        ),
                    };
                    ui.vertical(|ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(text).small())
                                .truncate()
                                .sense(egui::Sense::hover()),
                        )
                        .on_hover_text(hint);
                        ui.horizontal(|ui| {
                            if widgets::button(
                                ui,
                                ButtonKind::Ghost,
                                Some(Icon::Folder),
                                "Open project…",
                                true,
                                "Open a project you saved earlier",
                            )
                            .clicked()
                            {
                                action = Some(Action::OpenProject);
                            }
                            if widgets::button(
                                ui,
                                ButtonKind::Ghost,
                                Some(Icon::Save),
                                "Save as…",
                                view.project_file.is_some(),
                                if view.project_file.is_some() {
                                    "Write the project under another name or folder"
                                } else {
                                    "Save the project once first"
                                },
                            )
                            .clicked()
                            {
                                action = Some(Action::SaveAs);
                            }
                        });
                    });
                });
            }

            if (searching || state.page == SettingsPage::Editor)
                && section(ui, &query, "Editor", KEYS_EDITOR)
            {
                row(ui, &query, "Interface scale", "Makes every control and text larger or smaller", "interface scale zoom reset 100%", |ui| {
                    let mut percent = (settings.ui_scale * 100.0).round();
                    let slider = ui.add(
                        egui::Slider::new(&mut percent, (SCALE_MIN * 100.0)..=(SCALE_MAX * 100.0))
                            .suffix(" %")
                            .integer(),
                    );
                    if slider.changed() {
                        settings.ui_scale = (percent / 100.0).clamp(SCALE_MIN, SCALE_MAX);
                        changed = true;
                    }
                    if ui
                        .small_button("Reset")
                        .on_hover_text("Back to 100 %")
                        .clicked()
                        && (settings.ui_scale - 1.0).abs() > 1e-4
                    {
                        settings.ui_scale = 1.0;
                        changed = true;
                    }
                });
                row(ui, &query, "Language", "The language names, texts and quests are read in", "language text table english german", |ui| {
                    let current = settings.language;
                    egui::ComboBox::from_id_salt("settings-language")
                        .selected_text(crate::ui::language_name(usize::from(current)))
                        .show_ui(ui, |ui| {
                            for language in 0..=4u8 {
                                if ui
                                    .selectable_label(
                                        language == current,
                                        crate::ui::language_name(usize::from(language)),
                                    )
                                    .clicked()
                                    && language != current
                                {
                                    settings.language = language;
                                    changed = true;
                                }
                            }
                        });
                    ui.label(
                        egui::RichText::new("the text table's language")
                            .small()
                            .color(EMBER_FORGE.mute),
                    );
                });

                let show_keys = !searching
                    || query_matches(
                        &query,
                        "Keyboard shortcuts keys rebind reset shortcut",
                    );
                if show_keys {
                    ui.add_space(style::SPACE_2);
                    egui::CollapsingHeader::new("Keyboard shortcuts")
                        .id_salt("settings-keys")
                        .default_open(state.keys_open || searching)
                        .open(if state.keys_open || searching {
                            Some(true)
                        } else {
                            None
                        })
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(
                                    "Every command and the key it answers to. Change waits for the key \
                                     you press; Esc cancels. The same map is the F1 overlay.",
                                )
                                .small()
                                .color(EMBER_FORGE.mute),
                            );
                            for group in commands::Group::ALL {
                                let matches: Vec<&commands::Command> = commands::of_group(group)
                                    .filter(|command| {
                                        let chord = view
                                            .bindings
                                            .chord_text(command.id)
                                            .unwrap_or_else(|| "—".to_string());
                                        query_matches(
                                            &query,
                                            &format!(
                                                "{} {} {} {} {}",
                                                command.label,
                                                command.id,
                                                command.keywords,
                                                group.title(),
                                                chord
                                            ),
                                        )
                                    })
                                    .collect();
                                if matches.is_empty() {
                                    continue;
                                }
                                ui.add_space(style::SPACE_1);
                                ui.label(
                                    egui::RichText::new(group.title().to_uppercase())
                                        .size(10.0)
                                        .color(EMBER_FORGE.mute),
                                );
                                for command in matches {
                                    let chord = view
                                        .bindings
                                        .chord_text(command.id)
                                        .unwrap_or_else(|| "—".to_string());
                                    ui.horizontal(|ui| {
                                        let (rect, _) = ui.allocate_exact_size(
                                            egui::vec2(300.0, style::ROW),
                                            egui::Sense::hover(),
                                        );
                                        let mut label_ui =
                                            ui.new_child(egui::UiBuilder::new().max_rect(rect));
                                        label_ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(command.label)
                                                    .color(EMBER_FORGE.text),
                                            )
                                            .truncate(),
                                        );
                                        ui.label(
                                            egui::RichText::new(chord)
                                                .monospace()
                                                .small()
                                                .color(if view.bindings.is_rebound(command.id) {
                                                    EMBER_FORGE.accent
                                                } else {
                                                    EMBER_FORGE.dim
                                                }),
                                        );
                                        if widgets::button(
                                            ui,
                                            ButtonKind::Ghost,
                                            None,
                                            "Change",
                                            true,
                                            "Press the new key for this command (Esc cancels)",
                                        )
                                        .clicked()
                                        {
                                            action = Some(Action::Rebind(command.id));
                                        }
                                        if widgets::button(
                                            ui,
                                            ButtonKind::Ghost,
                                            None,
                                            "Reset",
                                            view.bindings.is_rebound(command.id),
                                            if view.bindings.is_rebound(command.id) {
                                                "Give this command its default key back"
                                            } else {
                                                "This command already has its default key"
                                            },
                                        )
                                        .clicked()
                                        {
                                            action = Some(Action::ResetKey(command.id));
                                        }
                                    });
                                }
                            }
                            ui.add_space(style::SPACE_1);
                            if widgets::button(
                                ui,
                                ButtonKind::Ghost,
                                Some(Icon::Undo),
                                "Reset all keys",
                                !view.bindings.overrides().is_empty(),
                                "Give every command its default key back",
                            )
                            .clicked()
                            {
                                action = Some(Action::ResetKeys);
                            }
                        });
                }
            }

            if (searching || state.page == SettingsPage::Autosave)
                && section(ui, &query, "Autosave", KEYS_AUTOSAVE)
            {
                row(ui, &query, "Snapshots", "A copy of the project and its text files in the mod's .autosave folder; never part of a package", "snapshots autosave on off write snapshot", |ui| {
                    let mut enabled = settings.autosave.enabled;
                    if widgets::toggle(ui, &mut enabled, "Write a snapshot while you work").changed() {
                        settings.autosave.enabled = enabled;
                        changed = true;
                    }
                    ui.label(egui::RichText::new(if enabled { "on" } else { "off" }).small().color(
                        if enabled { EMBER_FORGE.ok } else { EMBER_FORGE.mute },
                    ));
                });
                row(ui, &query, "Every", "How often a snapshot is written", "every minutes keep last autosave interval", |ui| {
                    let mut minutes = settings.autosave.minutes;
                    let drag = ui.add(
                        egui::DragValue::new(&mut minutes)
                            .range(AUTOSAVE_MIN_MINUTES..=AUTOSAVE_MAX_MINUTES)
                            .suffix(" min"),
                    );
                    if drag.changed() {
                        settings.autosave.minutes = minutes;
                        changed = true;
                    }
                    ui.label(egui::RichText::new("keep the last").small().color(EMBER_FORGE.mute));
                    let mut keep = settings.autosave.keep;
                    let drag = ui.add(
                        egui::DragValue::new(&mut keep).range(1..=AUTOSAVE_MAX_KEEP),
                    );
                    if drag.changed() {
                        settings.autosave.keep = keep;
                        changed = true;
                    }
                });
                row(ui, &query, "Now", "", "autosave now write snapshot restore snapshot list", |ui| {
                    if widgets::button(
                        ui,
                        ButtonKind::Default,
                        Some(Icon::Save),
                        "Autosave now",
                        view.project_dir.is_some(),
                        if view.project_dir.is_some() {
                            "Write a snapshot of the project and its text files now"
                        } else {
                            "Save the project first: a snapshot needs its folder"
                        },
                    )
                    .clicked()
                    {
                        action = Some(Action::AutosaveNow);
                    }
                    let open_list = state.snapshots_open;
                    let label = format!("{} snapshot{}",  view.snapshots.len(),  crate::ui::widgets::plural_suffix(view.snapshots.len()));
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        Some(Icon::Clock),
                        &label,
                        !view.snapshots.is_empty(),
                        if view.snapshots.is_empty() {
                            "No snapshot yet: one is written while you work, or press Autosave now"
                        } else {
                            "Show the snapshots you can restore"
                        },
                    )
                    .clicked()
                    {
                        state.snapshots_open = !open_list;
                    }
                });
                if state.snapshots_open {
                    snapshot_list(ui, view, &mut action);
                }
                if let Some(note) = view.note {
                    ui.label(egui::RichText::new(note).small().color(EMBER_FORGE.dim));
                }
            }

            if (searching || state.page == SettingsPage::Startup)
                && section(ui, &query, "Startup", KEYS_STARTUP)
            {
                row(ui, &query, "Reopen", "Put you back where you left off: the project, its map and the camera", "reopen restore session startup last project map camera", |ui| {
                    let mut restore = settings.restore_session;
                    if widgets::toggle(ui, &mut restore, "Reopen the last project and map at start").changed() {
                        settings.restore_session = restore;
                        changed = true;
                    }
                    ui.label(
                        egui::RichText::new(if restore { "the last project, map and camera" } else { "the start page" })
                            .small()
                            .color(EMBER_FORGE.mute),
                    );
                });
                row(ui, &query, "Start page", "", "show start page new project recent templates", |ui| {
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        Some(Icon::Home),
                        "Show the start page",
                        true,
                        "Open the start page now: recent projects, templates and the game folder",
                    )
                    .clicked()
                    {
                        action = Some(Action::ShowStartPage);
                    }
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        Some(Icon::Plus),
                        "New project…",
                        true,
                        "Start a mod project with a name and a folder",
                    )
                    .clicked()
                    {
                        action = Some(Action::NewProject);
                    }
                });
            }

            if (searching || state.page == SettingsPage::Recent)
                && section(ui, &query, "Recent projects", KEYS_RECENT)
            {
                let entries: Vec<&RecentProject> = settings
                    .recent
                    .iter()
                    .filter(|entry| {
                        !searching
                            || query_matches(
                                &query,
                                &format!(
                                    "{} {} recent projects recent",
                                    entry.name,
                                    entry.path.display()
                                ),
                            )
                    })
                    .collect();
                if entries.is_empty() {
                    ui.label(
                        egui::RichText::new(if searching && !settings.recent.is_empty() {
                            "No recent project matches."
                        } else {
                            "None yet: a project is listed here once it is opened or created."
                        })
                        .small()
                        .color(EMBER_FORGE.mute),
                    );
                } else {
                    for entry in entries {
                        let missing = !entry.path.is_file();
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(entry.name.as_str())
                                    .color(if missing { EMBER_FORGE.mute } else { EMBER_FORGE.text }),
                            );
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(entry.path.display().to_string())
                                        .small()
                                        .color(EMBER_FORGE.mute),
                                )
                                .truncate(),
                            );
                            if missing {
                                widgets::badge(ui, BadgeTone::Warn, "missing");
                            }
                        });
                    }
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        Some(Icon::Trash),
                        "Clear the list",
                        true,
                        "Forget which projects you opened; the files stay where they are",
                    )
                    .clicked()
                    {
                        action = Some(Action::ClearRecent);
                    }
                }
            }

            if !searching || query_matches(&query, KEYS_SAVED) {
                ui.add_space(style::SPACE_2);
                ui.separator();
                match settings_file {
                    Some(path) => {
                        ui.label(
                            egui::RichText::new(format!("Saved in {}", path.display()))
                                .small()
                                .color(EMBER_FORGE.mute),
                        );
                    }
                    None => {
                        ui.label(
                            egui::RichText::new(
                                "This machine has no place for settings: they last for this run only.",
                            )
                            .small()
                            .color(EMBER_FORGE.warn),
                        );
                    }
                }
            }
        });

    response.action = action;
    response.changed = changed;
    response
}

/// The snapshot list under the autosave rows.
fn snapshot_list(ui: &mut egui::Ui, view: &TabView<'_>, action: &mut Option<Action>) {
    ui.add_space(style::SPACE_1);
    if view.snapshots.is_empty() {
        ui.label(
            egui::RichText::new("No snapshot yet.")
                .small()
                .color(EMBER_FORGE.mute),
        );
        return;
    }
    let now = now_secs();
    for snapshot in view.snapshots {
        ui.horizontal(|ui| {
            ui.label(Icon::Clock.rich(style::ICON_SMALL, EMBER_FORGE.dim));
            ui.label(egui::RichText::new(stamp_label(snapshot.meta.created)).strong());
            ui.label(
                egui::RichText::new(format!(
                    "{} · {} file{} · {}",
                    when_label(snapshot.meta.created, now),
                    snapshot.meta.files,
                    crate::ui::widgets::plural_suffix(snapshot.meta.files),
                    bytes_label(snapshot.meta.bytes)
                ))
                .small()
                .color(EMBER_FORGE.mute),
            );
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                None,
                "Restore",
                true,
                "Copy this snapshot's files back into the mod folder; files made after it stay",
            )
            .clicked()
            {
                *action = Some(Action::RestoreSnapshot(snapshot.dir.clone()));
            }
        });
    }
}

/// A byte count in words: `12 KB`, `3.4 MB`.
fn bytes_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", bytes / 1024)
    } else {
        format!("{bytes} B")
    }
}

/// How an installation's files are laid out: the original tree or the setup's packed layout.
pub fn install_kind(folder: &Path) -> &'static str {
    if folder.join(sf_install::PAK_DIR).is_dir() {
        "the original's file tree (pak)"
    } else if folder.join(sf_install::BASE_PACK).is_file() {
        "a packed install (base.ofpak)"
    } else {
        "not an installation"
    }
}

/// A section caption and its divider, when the search query names this section. Returns whether
/// the section is shown.
fn section(ui: &mut egui::Ui, query: &str, title: &str, keywords: &str) -> bool {
    if !query_matches(query, &format!("{title} {keywords}")) {
        return false;
    }
    ui.add_space(style::SPACE_3);
    ui.label(egui::RichText::new(title).strong().size(style::HEADING));
    ui.separator();
    true
}

/// One labelled row: the label column, the value cell (the caller's widgets) and a hover.
/// Rows the search query does not name are skipped, closure and all.
fn row(
    ui: &mut egui::Ui,
    query: &str,
    label: &str,
    hint: &str,
    keywords: &str,
    body: impl FnOnce(&mut egui::Ui),
) {
    if !query_matches(query, &format!("{label} {hint} {keywords}")) {
        return;
    }
    ui.horizontal(|ui| {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(140.0, style::ROW), egui::Sense::hover());
        let mut label_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        label_ui
            .add(egui::Label::new(egui::RichText::new(label).color(EMBER_FORGE.dim)).truncate());
        if !hint.is_empty() {
            let _ = response.on_hover_text(hint);
        }
        body(ui);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn the_settings_file_lives_under_the_application_data_folder() {
        if let Some(path) = settings_path() {
            assert!(path.ends_with(SETTINGS_FILE), "{}", path.display());
        }
    }

    #[test]
    fn settings_round_trip_and_an_old_file_reads_with_defaults() {
        let dir = scratch("roundtrip");
        let path = dir.join(SETTINGS_FILE);
        // A file from before UX-03: only the game folder.
        std::fs::write(&path, br#"{"game_folder":"C:\\Games\\SpellForce"}"#).expect("write");
        let settings = EditorSettings::load_from(&path);
        assert_eq!(
            settings.game_folder,
            Some(PathBuf::from("C:\\Games\\SpellForce"))
        );
        assert_eq!(settings.ui_scale, 1.0);
        assert_eq!(settings.language, crate::dbedit::model::DEFAULT_LANGUAGE);
        assert!(settings.autosave.enabled);
        assert!(settings.restore_session);
        assert!(settings.recent.is_empty());

        let mut changed = settings.clone();
        changed.ui_scale = 1.25;
        changed.language = 2;
        changed.add_recent(Path::new("C:\\mods\\demo.sfedit"), "Demo", 100);
        changed.save_to(&path).expect("save");
        assert_eq!(EditorSettings::load_from(&path), changed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_file_gives_the_defaults_and_out_of_range_values_are_clamped() {
        let dir = scratch("broken");
        let path = dir.join(SETTINGS_FILE);
        std::fs::write(&path, b"{ not json").expect("write");
        assert_eq!(EditorSettings::load_from(&path), EditorSettings::default());
        std::fs::write(
            &path,
            br#"{"ui_scale": 12.0, "autosave": {"enabled": true, "minutes": 0, "keep": 999}}"#,
        )
        .expect("write");
        let settings = EditorSettings::load_from(&path);
        assert_eq!(settings.ui_scale, SCALE_MAX);
        assert_eq!(settings.autosave.minutes, AUTOSAVE_MIN_MINUTES);
        assert_eq!(settings.autosave.keep, AUTOSAVE_MAX_KEEP);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_recent_list_moves_an_entry_up_and_stops_at_the_cap() {
        let mut settings = EditorSettings::default();
        for i in 0..(RECENT_LIMIT + 4) {
            let path = PathBuf::from(format!("C:\\mods\\mod-{i}.sfedit"));
            settings.add_recent(&path, &format!("Mod {i}"), u64::from(i as u32));
        }
        assert_eq!(settings.recent.len(), RECENT_LIMIT);
        assert_eq!(settings.recent[0].name, format!("Mod {}", RECENT_LIMIT + 3));
        let again = settings.recent[3].path.clone();
        settings.add_recent(&again, "Moved up", 99);
        assert_eq!(settings.recent.len(), RECENT_LIMIT);
        assert_eq!(settings.recent[0].path, again);
        assert_eq!(settings.recent[0].name, "Moved up");
    }

    #[test]
    fn key_overrides_round_trip_and_a_cleared_key_stays() {
        // UX-05's overrides live in this one store: a rebind and a cleared key both survive.
        let dir = scratch("keys");
        let path = dir.join(SETTINGS_FILE);
        let mut settings = EditorSettings::default();
        settings
            .keys
            .insert("project.save".to_string(), Some("F6".to_string()));
        settings.keys.insert("project.play".to_string(), None);
        settings.save_to(&path).expect("save");
        let back = EditorSettings::load_from(&path);
        assert_eq!(back.keys.get("project.save"), Some(&Some("F6".to_string())));
        assert_eq!(back.keys.get("project.play"), Some(&None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_time_is_named_in_words() {
        assert_eq!(when_label(100, 100), "just now");
        assert_eq!(when_label(100, 160), "1 min ago");
        assert_eq!(when_label(100, 100 + 7200), "2 h ago");
        assert_eq!(when_label(100, 100 + 86_400), "yesterday");
        assert_eq!(when_label(100, 100 + 4 * 86_400), "4 days ago");
        assert_eq!(stamp_label(0), "1970-01-01 00:00");
        assert_eq!(stamp_name(0), "19700101-000000");
        assert_eq!(stamp_name(1_700_000_000), "20231114-221320");
    }

    /// A mod folder with the files a save writes: project, manifest, data, a map and an import.
    /// `name` keeps two tests that run side by side in different folders.
    fn sample_mod(name: &str) -> PathBuf {
        let dir = scratch(name);
        std::fs::write(dir.join("demo.sfedit"), b"{}").expect("project");
        std::fs::write(dir.join("sfmod.json"), b"{}").expect("manifest");
        std::fs::create_dir_all(dir.join("data")).expect("data");
        std::fs::write(dir.join("data").join("2024.json"), b"[]").expect("overlay");
        std::fs::create_dir_all(dir.join("map")).expect("map");
        std::fs::write(dir.join("map").join("a.map"), b"M").expect("map file");
        std::fs::create_dir_all(dir.join("texture")).expect("texture");
        std::fs::write(dir.join("texture").join("a.dds"), b"binary").expect("texture");
        std::fs::create_dir_all(dir.join("dist")).expect("dist");
        std::fs::write(dir.join("dist").join("x.json"), b"[]").expect("dist file");
        dir
    }

    #[test]
    fn a_snapshot_copies_the_editor_files_only() {
        let dir = sample_mod("snapshot-copy");
        let files = snapshot_files(&dir).expect("list");
        let rels: Vec<&str> = files.iter().map(|file| file.rel.as_str()).collect();
        assert_eq!(
            rels,
            ["data/2024.json", "demo.sfedit", "map/a.map", "sfmod.json"]
        );
        let snapshot = write_snapshot(&dir, "Demo", 1_700_000_000, 10).expect("snapshot");
        assert_eq!(snapshot.meta.files, 4);
        assert_eq!(snapshot.name, "20231114-221320");
        assert!(snapshot.dir.join("data").join("2024.json").is_file());
        assert!(!snapshot.dir.join("texture").exists());
        assert!(!snapshot.dir.join("dist").exists());
        assert!(snapshot.dir.join(SNAPSHOT_META).is_file());
        let listed = snapshots(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].meta, snapshot.meta);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_snapshot_holds_the_staged_edit() {
        // B1: the autosave timer fires on staged work, so the snapshot must hold that work, not
        // the last Save's files.
        let dir = sample_mod("snapshot-staged");
        crate::staged::set_root(Some(dir.clone()));
        crate::staged::discard();
        // A file the editor changed but has not saved: the disk keeps the old text.
        crate::staged::write(&dir.join("data/2024.json"), b"[1, 2]").expect("stage the overlay");
        // And a file that does not exist on the disk at all yet.
        crate::staged::write(&dir.join("script/p1/n1.lua"), b"function f() end")
            .expect("stage the script");
        let files = snapshot_files(&dir).expect("list");
        assert!(
            files.iter().any(|file| file.rel == "script/p1/n1.lua"),
            "a staged file is listed: {files:?}"
        );
        let snapshot = write_snapshot(&dir, "Demo", 1_700_000_100, 10).expect("snapshot");
        assert_eq!(
            std::fs::read(snapshot.dir.join("data/2024.json")).expect("overlay"),
            b"[1, 2]",
            "the staged overlay is in the snapshot"
        );
        assert_eq!(
            std::fs::read(snapshot.dir.join("script/p1/n1.lua")).expect("script"),
            b"function f() end",
            "a staged file the disk does not have yet is in the snapshot too"
        );
        assert_eq!(
            std::fs::read(dir.join("data/2024.json")).expect("disk"),
            b"[]",
            "the snapshot did not save anything"
        );
        // A file staged for removal is left out: the snapshot is the state the Save writes.
        crate::staged::remove(&dir.join("map/a.map")).expect("stage the removal");
        let after = write_snapshot(&dir, "Demo", 1_700_000_200, 10).expect("snapshot");
        assert!(
            !after.dir.join("map/a.map").exists(),
            "a removal is held too"
        );
        crate::staged::discard();
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn older_snapshots_are_pruned_and_a_restore_writes_the_files_back() {
        let dir = sample_mod("snapshot-prune");
        for now in 1_700_000_000..1_700_000_005u64 {
            // One change per snapshot, so each has different content.
            std::fs::write(dir.join("data").join("2024.json"), format!("[{now}]"))
                .expect("overlay");
            write_snapshot(&dir, "Demo", now, 3).expect("snapshot");
        }
        let listed = snapshots(&dir);
        assert_eq!(listed.len(), 3, "only the newest three stay");
        assert_eq!(listed[0].meta.created, 1_700_000_004);
        let oldest = listed[2].clone();
        // Change the file and restore the oldest snapshot over it.
        std::fs::write(dir.join("data").join("2024.json"), b"[99]").expect("change");
        let restored = restore_snapshot(&oldest, &dir).expect("restore");
        assert_eq!(restored, 4);
        assert_eq!(
            std::fs::read(dir.join("data").join("2024.json")).expect("read"),
            b"[1700000002]"
        );
        // Nothing appears in the snapshot folder twice, and the meta file is not restored.
        assert!(!dir.join(SNAPSHOT_META).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_snapshot_outside_the_mod_folder_is_refused() {
        let dir = sample_mod("snapshot-outside-mod");
        let other = scratch("outside");
        let snapshot = Snapshot {
            dir: other.clone(),
            name: "x".to_string(),
            meta: SnapshotMeta {
                created: 0,
                project: String::new(),
                files: 0,
                bytes: 0,
            },
        };
        assert!(restore_snapshot(&snapshot, &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn the_install_layout_is_named() {
        let dir = scratch("layout");
        assert_eq!(install_kind(&dir), "not an installation");
        std::fs::create_dir_all(dir.join(sf_install::PAK_DIR)).expect("pak");
        assert!(install_kind(&dir).contains("pak"));
        let packed = scratch("layout-packed");
        std::fs::write(packed.join(sf_install::BASE_PACK), b"x").expect("base");
        assert!(install_kind(&packed).contains("base.ofpak"));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&packed);
    }

    #[test]
    fn the_panel_draws_and_asks_for_nothing_without_a_click() {
        let ctx = egui::Context::default();
        let mut settings = EditorSettings::default();
        let mut state = TabState::default();
        let bindings = Bindings::new();
        let view = TabView {
            install: None,
            project_dir: None,
            project_file: None,
            snapshots: &[],
            note: None,
            install_reads: false,
            bindings: &bindings,
        };
        let mut response = Response::default();
        for page in SettingsPage::ALL {
            state.page = page;
            let mut out = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 900.0),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    style::apply(ctx);
                    ctx.root_ui(|ui| {
                        response = panel(ui, &mut settings, None, &mut state, &view);
                    });
                },
            );
            out.textures_delta.clear();
            assert!(!out.shapes.is_empty(), "{} draws", page.title());
        }
        assert_eq!(response.action, None);
        assert!(!response.changed);
    }

    #[test]
    fn a_settings_page_round_trips_and_an_unknown_one_falls_back() {
        for page in SettingsPage::ALL {
            assert_eq!(SettingsPage::from_id(page.id()), Some(page));
            assert_eq!(SettingsPage::from_id(page.title()), Some(page));
        }
        assert_eq!(SettingsPage::from_id("recent"), Some(SettingsPage::Recent));
        assert_eq!(SettingsPage::from_id("nonsense"), None);
        let settings = EditorSettings {
            settings_page: "autosave".to_string(),
            ..EditorSettings::default()
        };
        let dir = scratch("page");
        let path = dir.join(SETTINGS_FILE);
        settings.save_to(&path).expect("save");
        let back = EditorSettings::load_from(&path);
        assert_eq!(back.settings_page, "autosave");
        let junk = EditorSettings {
            settings_page: "nonsense".to_string(),
            ..EditorSettings::default()
        };
        assert_eq!(junk.sanitised().settings_page, "project");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_search_matches_words_case_insensitively() {
        assert!(query_matches("", "anything"));
        assert!(query_matches("language", "The LANGUAGE you read"));
        assert!(query_matches("interface scale", "Interface scale slider"));
        assert!(!query_matches("interface", "Autosave snapshots"));
        assert!(!query_matches("scale zoom", "Interface scale"));
    }
}

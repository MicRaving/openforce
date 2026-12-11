// SPDX-License-Identifier: GPL-3.0-or-later
//! What a run of the setup wrote, so the next run only converts what changed.
//!
//! The converters keep their own per-folder manifests (`textures/manifest.json`,
//! `models_hd/manifest.json`) with a source hash and a tool version per file; this manifest is
//! the **setup's** own record, one level up:
//!
//! * the install it converted and a fingerprint of that install (name, size and time of the
//!   paks and the database) - a Steam update changes the fingerprint;
//! * per stage, the converter's tool version and the settings it ran with (the upscale factor,
//!   the model categories);
//! * **the outputs of that stage**, relative to the game folder.
//!
//! The output list is what makes an update a *reorganisation* and not just a skip: when a newer
//! setup (or a different setting) produces a smaller set - a texture the new tool no longer
//! writes, a model that left the game, an upscale the player turned off - every recorded output
//! that is no longer produced is **removed**, and only files this manifest recorded are ever
//! removed (never a player's own file, never anything outside the game folder).
//!
//! The file lives at `<gamedata>/openforce-setup.json`.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sf_core::error::{Error, ErrorKind, R};

/// The setup's own version, stamped on every run.
pub const SETUP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The manifest's file name in the game folder.
pub const MANIFEST_NAME: &str = "openforce-setup.json";
/// The manifest format this code writes and understands.
pub const FORMAT: u32 = 1;

/// The top-level folders a stage's recorded outputs may live in: exactly what the setup converts
/// and seals into a pack. A record naming anything else (`data/`, `script/`, `save/`, `mods/`,
/// `base.ofpak`, `openforce.cfg`, a player's own file) never removes it, however damaged the
/// record is.
pub const OUTPUT_FOLDERS: [&str; 7] = [
    "textures",
    "textures_hd",
    "models_hd",
    "faces",
    "audio",
    "map",
    "videos",
];

/// One stage's record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageRecord {
    /// The converter's tool version (`texfmt-6 ...`, `sf-meshhd x.y`, `ffmpeg ...`).
    #[serde(default)]
    pub tool: String,
    /// The settings the stage ran with, in words (`hd_upscale 4`, `building+figure`).
    #[serde(default)]
    pub settings: String,
    /// The output files, relative to the game folder, `/`-separated.
    #[serde(default)]
    pub outputs: Vec<String>,
    /// Where the **per-source hashes** of this stage live. The converters keep their own manifest
    /// (a source-hash and tool version per file, which is what makes them incremental); the
    /// setup's record points at it instead of duplicating 8,700 entries.
    #[serde(default)]
    pub sources: String,
}

/// The setup's manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub format: u32,
    #[serde(default)]
    pub setup_version: String,
    /// The install the outputs were converted from.
    #[serde(default)]
    pub install: String,
    /// [`install_fingerprint`] at the time of the last run.
    #[serde(default)]
    pub install_fingerprint: String,
    /// One record per stage (`textures`, `textures_hd`, `models_hd`, `audio`).
    #[serde(default)]
    pub stages: BTreeMap<String, StageRecord>,
    /// The window's asset choices (`crate::sources::Selection`): kept in this file so a run's
    /// own save does not drop them.
    #[serde(default)]
    pub choices: serde_json::Value,
    /// The video codec the videos stage wrote (`av1` for a round-50 install, `h264` since the
    /// owner's 2026-11-24 ruling). Empty when no video stage ran; the player and the stage read
    /// the pairs themselves, so an older manifest's missing field changes nothing.
    #[serde(default)]
    pub video_codec: String,
    /// The mods that ship inside the setup and were already offered to this install (listed
    /// switched on by a run, or added from the Mods page): a run does not add one back after the
    /// player removed it (`crate::included`).
    #[serde(default)]
    pub included_offered: Vec<String>,
    /// Per stage, the signature of the plan it was last run for ([`crate::job::Plan`]): a stage
    /// whose signature is unchanged and whose recorded outputs are all served is up to date and
    /// is not run again. Written only by a run that finished cleanly; an interrupted run clears
    /// it, so the next run redoes its stages.
    #[serde(default)]
    pub stage_plan: BTreeMap<String, String>,
}

impl Manifest {
    /// Read `<root>/openforce-setup.json`; a missing or unreadable file reads as "nothing yet".
    pub fn load(root: &Path) -> Manifest {
        let path = root.join(MANIFEST_NAME);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Manifest::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// Write the manifest beside the outputs, through a temporary file so an interrupted write
    /// cannot leave half a manifest (the readers then see the previous one).
    pub fn save(&self, root: &Path) -> R<()> {
        std::fs::create_dir_all(root).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("create {}", root.display()))
                .context(e.to_string())
        })?;
        let path = root.join(MANIFEST_NAME);
        let temp = root.join(format!("{MANIFEST_NAME}.tmp"));
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| Error::new(ErrorKind::Internal).context(e.to_string()))?;
        // A run that changed nothing leaves the record as it is: the owner's rule is that a
        // re-run touches only what is stale, and the record is the evidence of the last one.
        if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
            return Ok(());
        }
        std::fs::write(&temp, text).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("write {}", temp.display()))
                .context(e.to_string())
        })?;
        std::fs::rename(&temp, &path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("rename {}", path.display()))
                .context(e.to_string())
        })
    }

    /// Record this manifest only when it differs from the one the folder already holds. A no-op
    /// setup run must not replace `openforce-setup.json` merely because every stage reported.
    pub fn save_if_changed(&self, root: &Path) -> R<bool> {
        if Manifest::load(root) == *self {
            return Ok(false);
        }
        self.save(root)?;
        Ok(true)
    }

    /// Record what a stage produced, removing the outputs an earlier run of that stage wrote
    /// and this one did not. Returns how many files were removed.
    ///
    /// `outputs` are relative to `root`; anything that is not a plain relative path is refused
    /// (a manifest from a corrupt file can never reach outside the game folder), and so is
    /// anything outside [`OUTPUT_FOLDERS`] - the folders the setup converts. A damaged or
    /// hand-edited record can therefore never remove `data/`, `script/`, `save/`, `mods/`, an
    /// `.ofpak`, the settings or a player's own file. `sources` names the converter's own
    /// manifest, which keeps the per-source hashes.
    pub fn record(
        &mut self,
        root: &Path,
        stage: &str,
        tool: &str,
        settings: &str,
        sources: &str,
        outputs: Vec<String>,
    ) -> usize {
        let previous = self.stages.remove(stage).unwrap_or_default();
        let kept: std::collections::BTreeSet<&String> = outputs.iter().collect();
        let mut removed = 0usize;
        for old in &previous.outputs {
            if kept.contains(old) {
                continue;
            }
            if let Some(path) = recorded_output(root, old) {
                if std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
                // The folder a removed output lived in goes too when it is empty.
                let _ = path.parent().map(std::fs::remove_dir);
            }
        }
        self.stages.insert(
            stage.to_string(),
            StageRecord {
                tool: tool.to_string(),
                settings: settings.to_string(),
                outputs,
                sources: sources.to_string(),
            },
        );
        removed
    }

    /// The stage's record, when a run wrote it.
    pub fn stage(&self, name: &str) -> Option<&StageRecord> {
        self.stages.get(name)
    }

    /// The signature the stage was last run for (`None`: never, or an interrupted run cleared
    /// it).
    pub fn plan_signature(&self, stage: &str) -> Option<&str> {
        self.stage_plan.get(stage).map(String::as_str)
    }

    /// Whether every output the stage recorded is still served at `root`: a loose file, or an
    /// entry of its folder's pack (a packed install keeps the outputs in `<folder>.ofpak`). A
    /// stage with no record, or one whose output is gone, is not current.
    pub fn stage_outputs_present(&self, root: &Path, stage: &str) -> bool {
        let Some(record) = self.stage(stage) else {
            return false;
        };
        let mut packs: BTreeMap<String, Option<sf_pack::Archive>> = BTreeMap::new();
        for relative in &record.outputs {
            let Some(path) = safe_join(root, relative) else {
                return false;
            };
            if path.is_file() {
                continue;
            }
            let folder = relative.split('/').next().unwrap_or_default();
            let pack = packs.entry(folder.to_string()).or_insert_with(|| {
                sf_pack::Archive::open(root.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION)))
                    .ok()
            });
            if !pack
                .as_ref()
                .is_some_and(|archive| archive.contains(relative))
            {
                return false;
            }
        }
        true
    }
}

/// `root/relative` when `relative` is a plain relative path that stays inside `root`.
fn safe_join(root: &Path, relative: &str) -> Option<PathBuf> {
    if relative.is_empty() || relative.starts_with('/') || relative.contains('\\') && !cfg!(windows)
    {
        return None;
    }
    let path = Path::new(relative);
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return None;
    }
    Some(root.join(path))
}

/// [`safe_join`], and only inside a folder the setup converts ([`OUTPUT_FOLDERS`]): the path a
/// stage's stale output may be removed at.
fn recorded_output(root: &Path, relative: &str) -> Option<PathBuf> {
    let folder = relative.split('/').next()?;
    if !OUTPUT_FOLDERS.contains(&folder) {
        return None;
    }
    safe_join(root, relative)
}

/// The relative, `/`-separated names of the files under `dir` with one of `extensions`
/// (lower-case, without the dot). Sorted, and empty when the folder does not exist.
pub fn outputs_in(dir: &Path, relative_to: &Path, extensions: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    walk(dir, relative_to, extensions, &mut out, 0);
    out.sort();
    out.dedup();
    out
}

fn walk(dir: &Path, relative_to: &Path, extensions: &[&str], out: &mut Vec<String>, depth: u32) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, relative_to, extensions, out, depth + 1);
            continue;
        }
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        // An empty list takes every file (a stage whose outputs' formats are the converter's).
        if !extensions.is_empty() && !extensions.iter().any(|e| *e == extension) {
            continue;
        }
        let Ok(relative) = path.strip_prefix(relative_to) else {
            continue;
        };
        let name = relative
            .components()
            .filter_map(|c| match c {
                Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if !name.is_empty() {
            out.push(name);
        }
    }
}

/// A fingerprint of the install a conversion read: the names, sizes and write times of its paks
/// and its database. A Steam update (or a new add-on) changes it, which is what tells the setup
/// an update run is worth doing; it is cheap (no file is read).
pub fn install_fingerprint(install: &Path) -> String {
    let mut lines: Vec<String> = Vec::new();
    for folder in ["pak", "data"] {
        let dir = install.join(folder);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            lines.push(format!(
                "{folder}/{}:{}:{modified}",
                entry.file_name().to_string_lossy(),
                meta.len()
            ));
        }
    }
    lines.sort();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for line in lines {
        for byte in line.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// Record the chosen install and game folder in the game's settings file (the keys the game
/// reads at boot, `sf_install::CONFIG_INSTALL_KEY` / `CONFIG_GAMEDATA_KEY`), keeping every other
/// line of the file - the player's options, comments and all.
pub fn record_in_settings(config: &Path, install: &Path, gamedata: &Path) -> std::io::Result<()> {
    let existing = std::fs::read_to_string(config).unwrap_or_default();
    let text = set_settings_value(
        &existing,
        &[
            (sf_install::CONFIG_INSTALL_KEY, install),
            (sf_install::CONFIG_GAMEDATA_KEY, gamedata),
        ],
    );
    if let Some(parent) = config.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(config, text)
}

/// [`record_in_settings`]' text transform: set each `key` to its value, replacing an existing
/// line (any spacing, any case of the key) or appending one, and leaving everything else intact.
pub fn set_settings_value(text: &str, values: &[(&str, &Path)]) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for (key, value) in values {
        let rendered = format!("{key} = \"{}\"", value.display());
        let mut replaced = false;
        for line in &mut lines {
            let trimmed = line.trim();
            if trimmed.starts_with('#') {
                continue;
            }
            let Some((name, _)) = trimmed.split_once('=') else {
                continue;
            };
            if name.trim().eq_ignore_ascii_case(key) {
                *line = rendered.clone();
                replaced = true;
                break;
            }
        }
        if !replaced {
            lines.push(rendered);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    // A file that was empty starts with the settings header, as the game's own writer does.
    if text.trim().is_empty() {
        out = format!(
            "# OpenForce settings (written by the setup programme; the game's options dialog edits this file)\n{out}"
        );
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-setup-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_manifest_round_trips_through_its_file() {
        let root = temp("manifest");
        let mut manifest = Manifest {
            format: FORMAT,
            setup_version: SETUP_VERSION.to_string(),
            install: "C:/Games/SpellForce".to_string(),
            install_fingerprint: "abc".to_string(),
            ..Manifest::default()
        };
        manifest.record(
            &root,
            "textures",
            "texfmt-6",
            "all",
            "textures/manifest.json",
            vec!["textures/a.ktx2".to_string()],
        );
        manifest.save(&root).unwrap();
        let read = Manifest::load(&root);
        assert_eq!(read, manifest);
        assert_eq!(
            read.stage("textures").map(|s| s.tool.as_str()),
            Some("texfmt-6")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unchanged_setup_record_is_not_rewritten() {
        let root = temp("unchanged-record");
        let mut manifest = Manifest {
            format: FORMAT,
            setup_version: SETUP_VERSION.to_string(),
            ..Manifest::default()
        };
        manifest.record(
            &root,
            "faces",
            "fit/1",
            "convert+insert speakers",
            "faces/manifest.json",
            vec!["faces/heads/a.glb".to_string()],
        );
        assert!(manifest.save_if_changed(&root).unwrap());
        let path = root.join(MANIFEST_NAME);
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(10);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(!manifest.save_if_changed(&root).unwrap());
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), old);
        manifest.setup_version = "a newer setup".to_string();
        assert!(manifest.save_if_changed(&root).unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_update_removes_outputs_this_run_no_longer_produces() {
        let root = temp("prune");
        std::fs::create_dir_all(root.join("textures")).unwrap();
        for name in ["keep.ktx2", "stale.ktx2"] {
            std::fs::write(root.join("textures").join(name), b"x").unwrap();
        }
        let mut manifest = Manifest::default();
        manifest.record(
            &root,
            "textures",
            "texfmt-5",
            "all",
            "",
            vec![
                "textures/keep.ktx2".to_string(),
                "textures/stale.ktx2".to_string(),
            ],
        );
        let removed = manifest.record(
            &root,
            "textures",
            "texfmt-6",
            "all",
            "",
            vec!["textures/keep.ktx2".to_string()],
        );
        assert_eq!(removed, 1);
        assert!(root.join("textures/keep.ktx2").is_file());
        assert!(!root.join("textures/stale.ktx2").exists());
        // A file the manifest never recorded is never removed.
        std::fs::write(root.join("textures/player.ktx2"), b"mine").unwrap();
        manifest.record(&root, "textures", "texfmt-6", "all", "", Vec::new());
        assert!(root.join("textures/player.ktx2").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_recorded_output_can_never_leave_the_game_folder() {
        let root = temp("escape");
        let outside = root
            .parent()
            .unwrap()
            .join("openforce-setup-escape-target.txt");
        std::fs::write(&outside, b"keep me").unwrap();
        let mut manifest = Manifest::default();
        manifest.stages.insert(
            "textures".to_string(),
            StageRecord {
                outputs: vec![
                    "../openforce-setup-escape-target.txt".to_string(),
                    "C:/absolute.txt".to_string(),
                ],
                ..StageRecord::default()
            },
        );
        manifest.record(&root, "textures", "t", "s", "", Vec::new());
        assert!(outside.is_file());
        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_record_folders_are_the_folders_the_pack_stage_seals() {
        assert_eq!(OUTPUT_FOLDERS.as_slice(), crate::pack::folders());
    }

    /// The release rule (2026-11-25): the setup may remove a stage's stale output and nothing
    /// else. A damaged or hand-edited record naming the database, the scripts, a save, a pack,
    /// the settings or a player's own file removes none of them.
    #[test]
    fn a_damaged_record_can_delete_nothing_outside_the_converted_folders() {
        let root = temp("damaged");
        let keep = [
            "data/GameData.cff",
            "script/sndtracks.lua",
            "save/slot1.sav",
            "mods/mod.json",
            "modding/my.7z",
            "base.ofpak",
            "videos.ofpak",
            "textures_hd.ofpak",
            "openforce.cfg",
            "openforce-setup.json",
            "backup.7z",
            "39540_install.vdf",
        ];
        for name in keep {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"keep me").unwrap();
        }
        // A stale output inside a converted folder *is* removed (the stage's own file).
        std::fs::create_dir_all(root.join("textures")).unwrap();
        std::fs::write(root.join("textures/stale.ktx2"), b"x").unwrap();
        let mut manifest = Manifest::default();
        manifest.stages.insert(
            "textures".to_string(),
            StageRecord {
                outputs: keep
                    .iter()
                    .map(|name| (*name).to_string())
                    .chain(std::iter::once("textures/stale.ktx2".to_string()))
                    .collect(),
                ..StageRecord::default()
            },
        );
        let removed = manifest.record(&root, "textures", "t", "s", "", Vec::new());
        assert_eq!(removed, 1, "only the converted folder's stale output");
        assert!(!root.join("textures/stale.ktx2").exists());
        for name in keep {
            assert!(
                root.join(name).is_file(),
                "{name} must never be removed by a record"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_output_scan_is_relative_and_filtered() {
        let root = temp("scan");
        std::fs::create_dir_all(root.join("textures/sub")).unwrap();
        std::fs::write(root.join("textures/a.ktx2"), b"x").unwrap();
        std::fs::write(root.join("textures/sub/b.ktx2"), b"x").unwrap();
        std::fs::write(root.join("textures/manifest.json"), b"{}").unwrap();
        assert_eq!(
            outputs_in(&root.join("textures"), &root, &["ktx2"]),
            vec![
                "textures/a.ktx2".to_string(),
                "textures/sub/b.ktx2".to_string()
            ]
        );
    }

    #[test]
    fn the_fingerprint_follows_the_paks() {
        let root = temp("fingerprint");
        std::fs::create_dir_all(root.join("pak")).unwrap();
        std::fs::write(root.join("pak/sf0.pak"), b"one").unwrap();
        let first = install_fingerprint(&root);
        std::fs::write(root.join("pak/sf0.pak"), b"another size").unwrap();
        assert_ne!(first, install_fingerprint(&root));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stage_is_current_only_while_every_recorded_output_is_served() {
        let root = temp("outputs");
        std::fs::create_dir_all(root.join("textures")).unwrap();
        std::fs::write(root.join("textures/a.ktx2"), b"x").unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new("textures_hd/b.ktx2", vec![1u8; 4]));
        std::fs::write(root.join("textures_hd.ofpak"), writer.finish().unwrap()).unwrap();
        let mut manifest = Manifest::default();
        manifest.stages.insert(
            "textures".to_string(),
            StageRecord {
                outputs: vec![
                    "textures/a.ktx2".to_string(),
                    "textures_hd/b.ktx2".to_string(),
                ],
                ..StageRecord::default()
            },
        );
        assert!(manifest.stage_outputs_present(&root, "textures"));
        assert!(
            !manifest.stage_outputs_present(&root, "faces"),
            "no record, nothing current"
        );
        std::fs::remove_file(root.join("textures/a.ktx2")).unwrap();
        assert!(!manifest.stage_outputs_present(&root, "textures"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_settings_file_keeps_the_players_lines() {
        let text =
            "# mine\nGraphic.HdTextures = 0\nGame.Install = \"C:/old\"\nSound.VolumeMusic = 30\n";
        let out = set_settings_value(
            text,
            &[
                (sf_install::CONFIG_INSTALL_KEY, Path::new("C:/new")),
                (sf_install::CONFIG_GAMEDATA_KEY, Path::new("C:/data")),
            ],
        );
        assert!(out.contains("Graphic.HdTextures = 0"));
        assert!(out.contains("Sound.VolumeMusic = 30"));
        assert!(out.contains("Game.Install = \"C:/new\""));
        assert!(out.contains("Game.Gamedata = \"C:/data\""));
        assert!(!out.contains("C:/old"));
        // A second run replaces rather than appends.
        let again = set_settings_value(
            &out,
            &[(sf_install::CONFIG_INSTALL_KEY, Path::new("C:/third"))],
        );
        assert_eq!(again.matches("Game.Install").count(), 1);
        assert!(again.contains("C:/third"));
    }
}

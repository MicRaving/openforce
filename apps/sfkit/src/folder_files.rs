// SPDX-License-Identifier: GPL-3.0-or-later
//! One converted folder as its converter sees it: the loose folder, with the folder's pack
//! (`<game folder>/<folder>.ofpak`) behind it.
//!
//! The installer seals `textures/`, `textures_hd/`, `models_hd/`, `faces/` and `audio/` into one
//! `.ofpak` each and removes the loose files (`docs/spec/ASSETS-04-PACK.md`). A later run must
//! still know what is current, so the pack carries the converters' own records
//! (`<folder>/manifest.json`) and every output it holds: [`FolderFiles`] reads a record and tests
//! an output **through the pack** when the loose folder has neither. Without it a re-run read an
//! empty record and remade every file (the owner's ofpak-only install, 2026-11-24: 2,360 textures
//! re-converted and 4,666 HD sources re-upscaled).
//!
//! A loose file wins over the pack's entry of the same name: a stage that has just written one
//! reads the fresher copy, exactly as the game's own [`Sources`](sf_assets::gamedata::Sources)
//! do.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sf_pack::{Archive, PACK_EXTENSION};

/// The setup's own stage record (`openforce-setup.json`), asked **per output**: what a converter
/// stage falls back to when its own record has no entry for a file.
///
/// This is the one currency rule of every stage here (`docs/spec/ASSETS-04-PACK.md`,
/// `ASSETS-04-PACK-11`): the folder's own record decides per output, and only an output it has no
/// entry for is current when the stage record names that exact file (same tool, same settings,
/// same install). Never all-or-nothing: a record that exists but names part of the folder must
/// not throw the stand-in away for the rest - a folder that wrote an **empty** record once made
/// the next run upscale all 4,666 HD sources again (the owner, 2026-11-25).
#[derive(Clone, Copy, Debug)]
pub struct StandIn<'a> {
    trusted: &'a BTreeSet<String>,
}

impl<'a> StandIn<'a> {
    /// The stand-in from the stage's trusted list (empty when the record cannot be trusted).
    pub fn new(trusted: &'a BTreeSet<String>) -> StandIn<'a> {
        StandIn { trusted }
    }

    /// Whether nothing can stand in (no record, or one of another tool, setting or install).
    pub fn is_empty(&self) -> bool {
        self.trusted.is_empty()
    }

    /// Whether the stage record names `relative` (below the game folder:
    /// `textures_hd/grass.ktx2`, `faces/heads/x.glb`).
    pub fn names(&self, relative: &str) -> bool {
        self.trusted.contains(relative)
    }
}

/// The files of `<root>/<folder>`, loose and in the folder's pack.
#[derive(Clone, Debug, Default)]
pub struct FolderFiles {
    /// `<root>/<folder>`: where a converter writes its outputs and its record.
    dir: PathBuf,
    /// The pack's entry prefix (`"<folder>/"`).
    prefix: String,
    /// `<root>/<folder>.ofpak`, opened once; `None` when the folder is not packed.
    pack: Option<Archive>,
}

impl FolderFiles {
    /// The folder's files at `root`: the loose folder and its pack.
    pub fn open(root: &Path, folder: &str) -> FolderFiles {
        let pack = Archive::open(root.join(format!("{folder}.{PACK_EXTENSION}"))).ok();
        FolderFiles {
            dir: root.join(folder),
            prefix: format!("{folder}/"),
            pack,
        }
    }

    /// The loose folder `dir` alone (an output folder a caller redirected: no pack is behind it).
    pub fn loose(dir: &Path) -> FolderFiles {
        FolderFiles {
            dir: dir.to_path_buf(),
            prefix: String::new(),
            pack: None,
        }
    }

    /// The loose folder (`<root>/<folder>`).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether the folder is sealed in a pack.
    pub fn packed(&self) -> bool {
        self.pack.is_some()
    }

    /// Whether `relative` (a `/`-separated path below the folder) is there: the loose file, or
    /// the pack's entry.
    pub fn present(&self, relative: &str) -> bool {
        if self.dir.join(relative).is_file() {
            return true;
        }
        self.pack
            .as_ref()
            .is_some_and(|pack| pack.contains(&format!("{}{relative}", self.prefix)))
    }

    /// The bytes of `relative`: the loose file first (the fresher copy), the pack's entry second.
    pub fn read(&self, relative: &str) -> Option<Vec<u8>> {
        if let Ok(bytes) = std::fs::read(self.dir.join(relative)) {
            return Some(bytes);
        }
        self.pack
            .as_ref()?
            .read(&format!("{}{relative}", self.prefix))
            .ok()
    }

    /// Whether the loose folder has any file at all (a stage that wrote something this run).
    pub fn has_loose(&self) -> bool {
        std::fs::read_dir(&self.dir)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false)
    }

    /// Every file the folder serves, `/`-separated below the folder and sorted: the loose files and
    /// the pack's entries. A stage's own record lists these, so a record written on a packed
    /// install names the pack's content too and stands in for the next run
    /// (`docs/spec/ASSETS-04-PACK.md`, `ASSETS-04-PACK-8`).
    pub fn names(&self) -> Vec<String> {
        let mut out: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        loose_names(&self.dir, "", &mut out, 0);
        if let Some(pack) = &self.pack {
            for entry in pack.entries() {
                let Some(name) = entry.name.strip_prefix(self.prefix.as_str()) else {
                    continue;
                };
                if !name.is_empty() {
                    out.insert(name.to_string());
                }
            }
        }
        out.into_iter().collect()
    }
}

/// The files under `dir`, `/`-separated relative to it, into `out`; a folder deeper than eight
/// levels (a converted folder is flat or one level deep) is not followed.
fn loose_names(dir: &Path, prefix: &str, out: &mut std::collections::BTreeSet<String>, depth: u32) {
    if depth > 8 {
        return;
    }
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            loose_names(&entry.path(), &format!("{name}/"), out, depth + 1);
        } else {
            out.insert(name);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sfkit-folder-files-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_packed_record_and_output_are_found_and_a_loose_file_wins() {
        let root = scratch("packed");
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "textures/manifest.json",
            br#"{"version":1,"entries":{}}"#.to_vec(),
        ));
        writer.add(sf_pack::EntryInput::new(
            "textures/a.ktx2",
            b"ktx2".to_vec(),
        ));
        std::fs::write(root.join("textures.ofpak"), writer.finish().unwrap()).unwrap();

        let files = FolderFiles::open(&root, "textures");
        assert!(files.packed());
        assert_eq!(
            files.read("manifest.json").as_deref(),
            Some(br#"{"version":1,"entries":{}}"#.as_slice())
        );
        assert!(files.present("a.ktx2"));
        assert!(!files.present("b.ktx2"));
        assert!(!files.has_loose());

        // A loose file is the fresher copy.
        std::fs::create_dir_all(root.join("textures")).unwrap();
        std::fs::write(root.join("textures/a.ktx2"), b"fresh").unwrap();
        assert_eq!(files.read("a.ktx2").as_deref(), Some(b"fresh".as_slice()));
        assert!(files.has_loose());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_without_a_pack_is_the_loose_folder_alone() {
        let root = scratch("loose");
        std::fs::create_dir_all(root.join("faces")).unwrap();
        std::fs::write(root.join("faces/manifest.json"), b"{}").unwrap();
        let files = FolderFiles::open(&root, "faces");
        assert!(!files.packed());
        assert_eq!(
            files.read("manifest.json").as_deref(),
            Some(b"{}".as_slice())
        );
        assert!(files.present("manifest.json"));
        assert!(!files.present("heads/x.glb"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

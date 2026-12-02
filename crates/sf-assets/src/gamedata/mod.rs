// SPDX-License-Identifier: GPL-3.0-or-later
//! The curated game folder: where OpenForce keeps what it converted from the player's install
//! (`target/briefs/ASSETS-r41.md`, "The curated game folder").
//!
//! One folder holds everything OpenForce converts — `textures/`, `textures_hd/`, `models_hd/`,
//! `faces/`, `scripts55/` and a `manifest.json` — written once by an explicit conversion step,
//! never on every start. The install itself is never modified.
//!
//! # The lookup, with fallback
//!
//! An asset is looked up as **(the HD folder if the HD setting is on and the file exists) → the
//! converted folder → the original install path**. Missing curated data must never break the
//! game: [`GamedataDir::hd_model_if`] returns `None` for any of "setting off", "no curated
//! folder", "no HD file", and the caller then loads the shipped asset exactly as before. This
//! module owns the folder and the HD-mesh half of that rule; the renderer resolves the shipped
//! `.msb` through `sf-render`'s `Art` as it always has.
//!
//! # The root
//!
//! `OPENFORCE_GAMEDATA` when it is set and non-empty, else a shard that holds converted folders
//! (`SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS`, the owner's 2026-11-25 rule: a test routine works
//! in its shard), else `%LOCALAPPDATA%\OpenForce\gamedata` - unless
//! [`sf_install::NO_PER_USER_GAMEDATA_ENV`] keeps the launch on the install's own converted data
//! (the checkout's `start.bat`, owner 2026-11-28), which makes a missing conversion "no curated
//! folder" rather than another install's cache. A test reads
//! [`GamedataDir::resolve_shard`], which stops before the per-user cache and so skips instead of
//! depending on the machine. The app's settings file may also name a folder (a `gamedata_dir`
//! entry); the caller passes that root to [`GamedataDir::at`] rather than this module reading the
//! settings file.

//! # The archive
//!
//! The folder may also be one archive (`<root>/openforce.ofpak`, `docs/spec/ASSETS-04-PACK.md`,
//! built by `sfkit pack.build`). [`GamedataDir::sources`] opens it and puts it in front of the
//! loose folder, so a lookup reads the archive first and falls back to a loose file; a folder
//! without an archive behaves exactly as before.

pub mod patch;
pub mod prune;
pub mod source;

use std::path::{Path, PathBuf};

pub use source::{
    archive_first, base_pack_names, base_pack_path, layers, layers_generation,
    mount_archive_folder, mount_folder_pack, mount_install_base, mount_install_unpatched,
    mount_root_pack, patch_packs, set_layers, videos_pack_path, ArchiveSource, BaseMount,
    FileSource, LooseFolder, Sources, ARCHIVE_ENV, ARCHIVE_NAME, BASE_PACK, FOLDER_PACKS,
    PATCH_DIR, VIDEOS_PACK,
};

/// The environment variable that overrides the curated folder.
pub const GAMEDATA_ENV: &str = "OPENFORCE_GAMEDATA";

/// The words a test or a tool prints when [`GamedataDir::resolve_shard`] found no folder: the two
/// ways to give it one (the rule of the owner's 2026-11-25 row, "test routines must work in their
/// shards").
pub const SHARD_HINT: &str =
    "name one with OPENFORCE_GAMEDATA, or put a conversion in the shard of SPELLFORCE_INSTALL / \
     SPELLFORCE_CORPUS";

/// The curated game folder and its known sub-folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GamedataDir {
    root: PathBuf,
}

impl GamedataDir {
    /// The curated folder at `root` (whether or not it exists yet).
    pub fn at(root: impl Into<PathBuf>) -> GamedataDir {
        GamedataDir { root: root.into() }
    }

    /// The curated folder from the environment: `OPENFORCE_GAMEDATA`, else a shard that holds
    /// converted folders (a lane's or a test's `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS`), else
    /// `%LOCALAPPDATA%\OpenForce\gamedata` unless the launch keeps off that cache. `None` when
    /// none applies.
    ///
    /// The shard step is the owner's 2026-11-25 rule ("test routines must work in their shards"):
    /// a run that was given a shard reads its conversion from that shard, exactly as the game's
    /// own boot pointer does (`sf_install::gamedata`: environment, settings, exe, install, and the
    /// per-user cache only last). A shard without converted folders changes nothing. The per-user
    /// step is skipped when the launch names no other folder and
    /// [`sf_install::NO_PER_USER_GAMEDATA_ENV`] is set (the checkout's `start.bat`, owner
    /// 2026-11-28): the launch reads only the install's own converted data.
    pub fn resolve() -> Option<GamedataDir> {
        if let Some(dir) = std::env::var_os(GAMEDATA_ENV).filter(|v| !v.is_empty()) {
            return Some(GamedataDir::at(dir));
        }
        if let Some(dir) = shard_gamedata() {
            return Some(dir);
        }
        if sf_install::no_per_user_gamedata() {
            return None;
        }
        let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
        Some(GamedataDir::at(
            PathBuf::from(local).join("OpenForce").join("gamedata"),
        ))
    }

    /// The curated folder a **test routine** or a tool may read: `OPENFORCE_GAMEDATA`, else the
    /// shard that holds a conversion. Never the player's per-user cache: a test that read it would
    /// pass or fail by whose box runs it (owner row 2026-11-25). `None` means "skip", with
    /// [`SHARD_HINT`] as the reason.
    pub fn resolve_shard() -> Option<GamedataDir> {
        if let Some(dir) = std::env::var_os(GAMEDATA_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| holds_conversion(p))
        {
            return Some(GamedataDir::at(dir));
        }
        shard_gamedata()
    }

    /// The folder's root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<root>/models_hd` — the subdivided models (`ASSETS-03`), same relative names as the
    /// source mesh.
    pub fn models_hd_dir(&self) -> PathBuf {
        self.root.join("models_hd")
    }

    /// `<root>/textures_hd` — the upscaled textures (the upscale lane), `.ktx2`.
    pub fn textures_hd_dir(&self) -> PathBuf {
        self.root.join("textures_hd")
    }

    /// `<root>/openforce.ofpak` — the folder packed into one archive (ASSETS-04-PACK). Absent
    /// until `sfkit pack.build` writes it; every lookup then reads the loose folder.
    pub fn archive_path(&self) -> PathBuf {
        self.root.join(ARCHIVE_NAME)
    }

    /// Whether the folder holds an archive: `openforce.ofpak` or any `<folder>.ofpak`.
    pub fn has_archive(&self) -> bool {
        self.archive_path().is_file() || !self.folder_packs().is_empty()
    }

    /// `<root>/<folder>.ofpak` - one folder packed by the installer (`openforce-setup`, option
    /// "Pack data folders"); its entry names start with the folder (`textures_hd/grass.ktx2`).
    pub fn folder_pack_path(&self, folder: &str) -> PathBuf {
        self.root
            .join(format!("{folder}.{}", sf_pack::PACK_EXTENSION))
    }

    /// The folder packs that exist, as `(folder, path)` in [`FOLDER_PACKS`] order.
    pub fn folder_packs(&self) -> Vec<(&'static str, PathBuf)> {
        FOLDER_PACKS
            .iter()
            .map(|folder| (*folder, self.folder_pack_path(folder)))
            .filter(|(_, path)| path.is_file())
            .collect()
    }

    /// The folder's sources in lookup order: the archive (when there is one), then the loose
    /// folder.
    pub fn sources(&self) -> Sources {
        Sources::for_dir(self)
    }

    /// `<root>/manifest.json`. No converter writes it: each keeps its own manifest in its own
    /// folder (`models_hd/manifest.json`, `textures/manifest.json`, `faces/manifest.json`), so
    /// one writer owns each file. Nothing reads or writes this path any more.
    pub fn manifest_path(&self) -> PathBuf {
        self.root.join("manifest.json")
    }

    /// The HD model for `stem` in the curated folder, if one exists.
    ///
    /// The file is `models_hd/<stem>.glb`. Windows paths are case-insensitive, so when the exact
    /// name is absent the folder is scanned once for a case-insensitive match — a bounded,
    /// read-only lookup that never guesses at a name the converter did not write.
    pub fn hd_model(&self, stem: &str) -> Option<PathBuf> {
        let dir = self.models_hd_dir();
        let exact = dir.join(format!("{stem}.glb"));
        if exact.is_file() {
            return Some(exact);
        }
        let wanted = format!("{stem}.glb").to_ascii_lowercase();
        let entries = std::fs::read_dir(&dir).ok()?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy().to_ascii_lowercase();
            if name == wanted {
                return Some(entry.path());
            }
        }
        None
    }

    /// The HD model to draw, honouring the `hd_models` setting: `None` when the setting is off or
    /// no HD file exists, which is exactly "fall back to the shipped mesh".
    pub fn hd_model_if(&self, hd_on: bool, stem: &str) -> Option<PathBuf> {
        if !hd_on {
            return None;
        }
        self.hd_model(stem)
    }

    /// The HD model's bytes for `stem`, from the folder's sources (the archive first): the
    /// reader that replaces the file probe of [`GamedataDir::hd_model`] when an archive is
    /// present. `None` when no source holds `models_hd/<stem>.glb`.
    pub fn hd_model_bytes(&self, sources: &Sources, stem: &str) -> Option<Vec<u8>> {
        let name = format!("models_hd/{}.glb", stem.to_ascii_lowercase());
        sources.read(&name)
    }
}

/// The shard a lane or a test was given, when it holds a conversion: `SPELLFORCE_INSTALL`, then
/// `SPELLFORCE_CORPUS`, at its root or in its `gamedata` subfolder (the two layouts the setup's
/// output arrives in, `sf_install::gamedata_candidates`).
fn shard_gamedata() -> Option<GamedataDir> {
    for var in [sf_install::INSTALL_ENV, sf_install::CORPUS_ENV] {
        let Some(root) = std::env::var_os(var)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            continue;
        };
        for candidate in [root.clone(), root.join("gamedata")] {
            if holds_conversion(&candidate) {
                return Some(GamedataDir::at(candidate));
            }
        }
    }
    None
}

/// Whether `dir` holds the setup's converted output, loose (`sf_install::holds_converted`) or
/// packed (`textures_hd.ofpak` and the like, or the folder's whole archive).
fn holds_conversion(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    if sf_install::holds_converted(dir) {
        return true;
    }
    const FOLDERS: [&str; 5] = ["textures", "textures_hd", "models_hd", "faces", "audio"];
    FOLDERS
        .iter()
        .any(|f| dir.join(f).is_dir() || dir.join(format!("{f}.ofpak")).is_file())
        || dir.join(ARCHIVE_NAME).is_file()
}

#[cfg(test)]
mod tests {
    // A test may unwrap: it builds its own folders and a failed write is a failed test.
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn the_subfolders_are_named_as_the_brief_says() {
        let dir = GamedataDir::at(r"C:\x\OpenForce\gamedata");
        assert!(dir.models_hd_dir().ends_with("models_hd"));
        assert!(dir.textures_hd_dir().ends_with("textures_hd"));
        assert!(dir.manifest_path().ends_with("manifest.json"));
    }

    #[test]
    fn the_setting_off_is_the_plain_fallback() {
        let dir = GamedataDir::at(r"C:\does\not\exist");
        assert!(dir.hd_model_if(false, "building_human_house").is_none());
        // On, but no curated file: still the shipped asset.
        assert!(dir.hd_model_if(true, "building_human_house").is_none());
    }

    #[test]
    fn a_case_insensitive_name_is_found() {
        let root = std::env::temp_dir().join(format!("of-hdmesh-gamedata-{}", std::process::id()));
        let models = root.join("models_hd");
        if std::fs::create_dir_all(&models).is_ok() {
            let file = models.join("Building_Human_House.glb");
            if std::fs::write(&file, b"glTF").is_ok() {
                let dir = GamedataDir::at(&root);
                // Windows is case-insensitive, so both the exact and the upper-case name resolve
                // to the one file the converter wrote.
                let found = dir.hd_model("building_human_house");
                assert!(found.as_deref().is_some_and(std::path::Path::is_file));
                assert!(dir.hd_model("BUILDING_HUMAN_HOUSE").is_some());
            }
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// The owner's 2026-11-25 rule: a run given a shard reads its conversion from the shard, not
    /// from the player's per-user cache. The shard wins in either layout (root or `gamedata/`)
    /// and whether its folders are loose or packed; a shard without a conversion changes nothing.
    #[test]
    fn a_shard_with_a_conversion_wins_over_the_per_user_cache() {
        // The test owns the two variables for its span; restore what was there afterwards.
        struct Env(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for Env {
            fn drop(&mut self) {
                for (name, value) in &self.0 {
                    match value {
                        Some(v) => std::env::set_var(name, v),
                        None => std::env::remove_var(name),
                    }
                }
            }
        }
        let saved = Env(vec![
            (
                sf_install::INSTALL_ENV,
                std::env::var_os(sf_install::INSTALL_ENV),
            ),
            (
                sf_install::CORPUS_ENV,
                std::env::var_os(sf_install::CORPUS_ENV),
            ),
            (GAMEDATA_ENV, std::env::var_os(GAMEDATA_ENV)),
            (
                sf_install::NO_PER_USER_GAMEDATA_ENV,
                std::env::var_os(sf_install::NO_PER_USER_GAMEDATA_ENV),
            ),
        ]);
        std::env::remove_var(GAMEDATA_ENV);
        std::env::remove_var(sf_install::NO_PER_USER_GAMEDATA_ENV);
        std::env::remove_var(sf_install::CORPUS_ENV);

        let root = std::env::temp_dir().join(format!("of-shard-gamedata-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let shard = root.join("shard");
        // A shard with no conversion is not a curated folder: the per-user cache (or nothing)
        // answers, as before.
        std::fs::create_dir_all(&shard).unwrap();
        std::env::set_var(sf_install::INSTALL_ENV, &shard);
        assert!(shard_gamedata().is_none());

        // The flat layout: the setup's folders at the shard's root, loose or as `.ofpak`s.
        std::fs::create_dir_all(shard.join("models_hd")).unwrap();
        assert_eq!(shard_gamedata(), Some(GamedataDir::at(&shard)));
        assert_eq!(GamedataDir::resolve(), Some(GamedataDir::at(&shard)));
        std::fs::remove_dir_all(shard.join("models_hd")).unwrap();
        std::fs::write(shard.join("textures_hd.ofpak"), b"OFPAK").unwrap();
        assert_eq!(shard_gamedata(), Some(GamedataDir::at(&shard)));
        std::fs::remove_file(shard.join("textures_hd.ofpak")).unwrap();
        std::fs::write(shard.join(ARCHIVE_NAME), b"OFPAK").unwrap();
        assert_eq!(shard_gamedata(), Some(GamedataDir::at(&shard)));
        let _ = std::fs::remove_dir_all(&shard);

        // The older layout: `<shard>/gamedata`.
        let inside = root.join("corpus/gamedata");
        std::fs::create_dir_all(inside.join("faces")).unwrap();
        std::env::remove_var(sf_install::INSTALL_ENV);
        std::env::set_var(sf_install::CORPUS_ENV, root.join("corpus"));
        assert_eq!(shard_gamedata(), Some(GamedataDir::at(&inside)));
        // The environment's own folder is still first (named outright, no filter), and a named
        // folder that holds a conversion is what `resolve_shard` reports for a test.
        let named = root.join("named");
        std::fs::create_dir_all(named.join("models_hd")).unwrap();
        std::env::set_var(GAMEDATA_ENV, &named);
        assert_eq!(GamedataDir::resolve_shard(), Some(GamedataDir::at(&named)));
        assert_eq!(GamedataDir::resolve(), Some(GamedataDir::at(&named)));

        // A launcher that keeps off the per-user cache: with no shard and no folder named, the
        // lookup answers nothing instead of `%LOCALAPPDATA%\OpenForce\gamedata` (the checkout's
        // `start.bat`, owner 2026-11-28).
        std::env::remove_var(sf_install::CORPUS_ENV);
        std::env::remove_var(GAMEDATA_ENV);
        std::env::set_var(sf_install::NO_PER_USER_GAMEDATA_ENV, "1");
        assert_eq!(GamedataDir::resolve(), None);

        drop(saved);
        let _ = std::fs::remove_dir_all(&root);
    }
}

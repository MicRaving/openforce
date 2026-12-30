// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the editor's game files are: the same search, the same mount order and the same
//! curated-folder pointer the game uses.
//!
//! Since release 0.1.6 an OpenForce installation holds `.ofpak` archives only: `base.ofpak` (the
//! original's PAK entries), `textures/textures_hd/models_hd/faces/audio/map/videos.ofpak` (the
//! converted folders), `patches/*.ofpak` and `mods/*.ofpak`, beside the loose `data/` and
//! `script/` trees. There is no `pak/` folder and no loose converted folder
//! (`docs/spec/ASSETS-04-PACK.md`). Every reader that looked for `<install>/pak` or
//! `<install>/<folder>/...` therefore found nothing on a player's install.
//!
//! This module is the editor's one door to those files:
//!
//! * [`locate`] is `sf_install`'s shipped search (the environment, the folder beside the exe, the
//!   settings file, the installers' registry keys, the Steam libraries), with the editor's own
//!   remembered folder as the last candidate. `sf_install::is_install` accepts both layouts
//!   (`pak/` or `base.ofpak`);
//! * [`point_at_gamedata`] points `OPENFORCE_GAMEDATA` at the folder the setup converted into
//!   (the install root in the 0.1.6 layout), so the renderer's curated textures and HD models,
//!   the faces and the converted audio resolve - the editor otherwise read the per-user cache,
//!   which a player's install does not fill;
//! * [`base_mount`] mounts the install's base data with the game's own
//!   [`sf_assets::gamedata::mount_install_base`]: `base.ofpak`, then a loose `pak/` folder (a
//!   re-extracted archive wins), then `patches/*.ofpak`;
//! * [`InstallArt`] is the one [`sf_ui::assets::AssetSource`] the editor's UI-art readers use: the
//!   run's mods, then the install's loose files, then the corpus, then the base mount - the read
//!   order of the game's own UI art (`apps/openforce/src/shell/ui_art.rs`).

use std::path::{Component, Path, PathBuf};

use sf_io::vfs::Vfs;

/// The editor's remembered game folder, after the same complete check the first-run line uses.
/// `settings` is the editor's remembered-folder file; that folder is the last candidate.
fn remembered_folder_at(settings: Option<&Path>, remembered: Option<&Path>) -> Option<PathBuf> {
    remembered
        .filter(|folder| crate::ui::first_run::is_game_folder(folder))
        .map(Path::to_path_buf)
        .or_else(|| {
            settings
                .and_then(|path| crate::ui::settings::EditorSettings::load_from(path).game_folder)
                .filter(|folder| crate::ui::first_run::is_game_folder(folder))
        })
}

/// The installation this run reads from (its root), or `None` when none is installed: the
/// environment, the folder beside the exe, the settings file, the installers' registry keys and
/// the Steam libraries (`sf_install::locate`), then the editor's own remembered folder.
#[cfg(not(test))]
pub fn locate(remembered: Option<&Path>) -> Option<PathBuf> {
    let search = sf_install::Search {
        flag: None,
        env: std::env::var_os(sf_install::INSTALL_ENV)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
        exe_dir: sf_install::exe_dir(),
        config: sf_install::default_config_path(),
        steam: true,
        registry: true,
    };
    if let Some(found) = sf_install::locate(&search) {
        return Some(found.root);
    }
    remembered_folder_at(crate::ui::settings::settings_path().as_deref(), remembered)
}

/// Resolve the curated folder without pinning a fallback while no install is known.
fn gamedata_for_install(install: Option<&Path>) -> Option<PathBuf> {
    let install = install?;
    if std::env::var_os(sf_install::GAMEDATA_ENV).is_some_and(|value| !value.is_empty()) {
        return None;
    }
    let config = sf_install::default_config_path();
    sf_install::gamedata(
        Some(install),
        sf_install::exe_dir().as_deref(),
        config.as_deref(),
    )
}

/// Point `OPENFORCE_GAMEDATA` at the folder the setup converted into - the install root in the
/// 0.1.6 layout - so every `GamedataDir::resolve` (the renderer's curated textures, the HD
/// models, the faces, the converted audio, the folder packs) reads what the setup wrote. A
/// variable the caller already set is left alone. With no install there is no art to open yet,
/// so the fallback cache is not pinned: the first-run choice can still point at its own packs.
pub fn point_at_gamedata(install: Option<&Path>) {
    if let Some(dir) = gamedata_for_install(install) {
        std::env::set_var(sf_install::GAMEDATA_ENV, &dir);
        // The HD-model loader reads the folder once and keeps it: point it at the same place.
        sf_render::hd_models::set_gamedata_dir(sf_assets::GamedataDir::at(&dir));
        eprintln!("editor: curated game folder: {}", dir.display());
    }
}

/// Where the install's `data/` is read - `GameData.cff` and the editor's tables. An install made
/// by a current setup leaves `data/` in the original and records it (SETUP-01-1); the rule is
/// `sf_install::game_dir`, the one the game and the setup share, so an editor started from that
/// install reads the same database.
pub fn data_dir(install: &Path) -> PathBuf {
    sf_install::game_files(install).data()
}

/// The game's own settings (`openforce.cfg`): the options screen's keys, which say whether the
/// HD textures and the subdivided models are wanted. A missing or unreadable file is the
/// defaults, never an error.
pub fn game_settings() -> sf_ui::Settings {
    match sf_install::default_config_path() {
        Some(path) => match std::fs::read_to_string(&path) {
            Ok(text) => sf_ui::Settings::from_text(&text),
            Err(_) => sf_ui::Settings::from_text(""),
        },
        None => sf_ui::Settings::from_text(""),
    }
}

/// Hand the game's `hd_textures` / `hd_models` settings to the renderer (the same calls the game
/// makes in `shell::settings`): the editor then previews what the player sees.
pub fn apply_graphics(art: Option<&sf_render::Art>) -> sf_ui::options_levels::Graphics {
    let settings = game_settings();
    let graphics = sf_ui::options_levels::Graphics::of(&settings);
    sf_render::hd_models::set_hd_models(graphics.hd_models);
    if let Some(art) = art {
        art.set_hd_textures(graphics.hd_textures);
    }
    // One line, once: the settings the previews use and whether the folder has the converted
    // art at all (the game logs the same facts when HD models are on without a folder).
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let folder = sf_render::hd_models::gamedata_dir();
        let has_models = folder.as_ref().is_some_and(|d| {
            d.root().join("models_hd").is_dir() || d.folder_pack_path("models_hd").is_file()
        });
        eprintln!(
            "editor: graphics: hd_textures={} hd_models={} curated folder={} models_hd={}",
            graphics.hd_textures,
            graphics.hd_models,
            folder
                .as_ref()
                .map(|d| d.root().display().to_string())
                .unwrap_or_else(|| "none".to_string()),
            if has_models { "yes" } else { "no" }
        );
    });
    graphics
}

/// Open the install's art with the game's HD settings applied: the shipped meshes and textures
/// from `base.ofpak` (or `pak/`), the upscaled textures from `textures_hd.ofpak` and the
/// subdivided models from `models_hd.ofpak` when the game's settings ask for them.
pub fn open_art(install: &Path, db: &sf_data::Database) -> sf_render::R<sf_render::Art> {
    let art = sf_render::Art::open(install, db)?;
    apply_graphics(Some(&art));
    Ok(art)
}

/// The install's art on its own, with no map open: the New map dialog's ground names and
/// swatches come from it (EDNAV-1). `None` without an install or when it does not open.
pub fn install_art() -> Option<std::rc::Rc<sf_render::Art>> {
    let install = std::path::PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    let cff = install.join("data").join("GameData.cff");
    let db = sf_data::Database::load(&cff).ok()?;
    open_art(&install, &db).ok().map(std::rc::Rc::new)
}

/// Mount the install's base data into `vfs` with the game's own rule (`base.ofpak`, a loose
/// `pak/` folder over it, `patches/*.ofpak` over both). Returns whether anything was mounted; a
/// failure is logged and an empty mount is left, never a panic.
pub fn base_mount_into(vfs: &mut Vfs, install: &Path) -> bool {
    match sf_assets::gamedata::mount_install_base(vfs, install, "") {
        Ok(mounted) => mounted.packed || mounted.paks > 0 || mounted.patches > 0,
        Err(e) => {
            eprintln!(
                "editor: cannot mount the base data of {}: {e}",
                install.display()
            );
            false
        }
    }
}

/// The loose corpus the ladder runs use (`SPELLFORCE_CORPUS`), when it exists.
fn corpus_root() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|root| root.is_dir())
}

/// The folder the setup fills with the install's readable Lua text and map files
/// (`docs/spec/SETUP-01-INSTALL.md` SETUP-01-17): the owner-approved exception to the
/// archives-only layout, because the editor reads a script and a map by path.
pub const RESOURCES: &str = "resources";
/// The Lua text tree inside [`RESOURCES`]: it mirrors the modding kit's `Original Scripts`
/// (`script\` and `object\`), which is the shape every reader here already expects.
pub const RESOURCES_SCRIPTS: &str = "scripts";
/// The original map files inside [`RESOURCES`] (`map\<path>`).
pub const RESOURCES_MAP: &str = "map";

/// The install's readable Lua text root: `<install>\resources\scripts` (the setup's copy) when it
/// holds a `script\` tree, else the modding kit's `modding\Original Scripts` when the install
/// keeps it. Both hold the same `script\` and `object\` trees, so a reader that wants
/// `<root>/script/...` works with either.
pub fn lua_text_root(install: &Path) -> Option<PathBuf> {
    let resources = install.join(RESOURCES).join(RESOURCES_SCRIPTS);
    if resources.join("script").is_dir() {
        return Some(resources);
    }
    let official = install.join("modding").join("Original Scripts");
    official.join("script").is_dir().then_some(official)
}

/// The root the setup's resources folder is read as for maps (`<install>\resources`, whose
/// `map\` holds the original map files), when it has one. It is used as a map source root, the
/// same shape as the install's own root (`<root>\map\<path>`).
pub fn map_resources_root(install: &Path) -> Option<PathBuf> {
    let root = install.join(RESOURCES);
    root.join(RESOURCES_MAP).is_dir().then_some(root)
}

/// The parts of a virtual path that may reach the disk. Empty, parent, rooted and prefixed
/// components are refused rather than silently rewritten: on Windows a drive prefix would
/// replace the root passed to `PathBuf::push`.
fn safe_parts(path: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    let drive_prefix = |part: &str| {
        let mut chars = part.chars();
        matches!(chars.next(), Some(ch) if ch.is_ascii_alphabetic()) && chars.next() == Some(':')
    };
    let safe = parts.iter().all(|part| {
        !part.is_empty()
            && *part != "."
            && *part != ".."
            && !drive_prefix(part)
            && Path::new(part)
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
    });
    safe.then_some(parts)
}

/// One install's files as the editor reads them, in the game's order: the run's mods, the
/// install's loose files, the unpacked corpus, then the base mount (`base.ofpak`, `pak/`,
/// `patches/`). The UI-art readers (`sf_ui::assets::AssetLoader`) take this as their
/// [`sf_ui::assets::AssetSource`].
#[derive(Debug)]
pub struct InstallArt {
    /// The project's mod folder, read first (a mod's UI art shadows the install's).
    mod_dir: Option<PathBuf>,
    /// The enabled installed mods, in the game's load order, after the project and before the
    /// install's loose files (`apps/openforce/src/shell/ui_art.rs`).
    mods: Vfs,
    /// The loose folders read after the mods: the install, then the corpus.
    dirs: Vec<PathBuf>,
    /// `base.ofpak` + a loose `pak/` + `patches/`.
    vfs: Vfs,
}

impl InstallArt {
    /// The art of `install` with `mod_dir` over it. A missing install leaves an empty base mount
    /// (the loose folders still read), never an error.
    pub fn open(install: &Path, mod_dir: Option<&Path>) -> InstallArt {
        let override_root = std::env::var_os("OPENFORCE_MODS_ROOT")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self::open_with_mods_root(install, mod_dir, override_root.as_deref())
    }

    /// The testable seam behind [`Self::open`]: `None` reads the install's own `mods/`, while
    /// `Some(root)` reads that exact root. No process environment is consulted here, so parallel
    /// tests cannot leak `OPENFORCE_MODS_ROOT` into one another.
    fn open_with_mods_root(
        install: &Path,
        mod_dir: Option<&Path>,
        mods_root: Option<&Path>,
    ) -> InstallArt {
        let mut vfs = Vfs::new();
        base_mount_into(&mut vfs, install);
        let mut mods = Vfs::new();
        let root = mods_root
            .map(Path::to_path_buf)
            .unwrap_or_else(|| install.to_path_buf());
        let set = sf_mod::ModSet::resolve(&root);
        for note in set.mount(&mut mods) {
            eprintln!("editor: UI mods: {note}");
        }
        let mut dirs = vec![install.to_path_buf()];
        if let Some(corpus) = corpus_root() {
            if corpus != install && !dirs.contains(&corpus) {
                dirs.push(corpus);
            }
        }
        InstallArt {
            mod_dir: mod_dir.map(Path::to_path_buf),
            mods,
            dirs,
            vfs,
        }
    }

    /// The bytes of `path` as the game reads them: the project mod, the enabled mods, the loose
    /// folders, then the base mount.
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        safe_parts(path)?;
        self.read_mod(path)
            .or_else(|| self.read_mods(path))
            .or_else(|| self.read_shipped(path))
    }

    /// The bytes of the **shipped** file: both mod layers are skipped. This is what a replacement
    /// is compared against when it is replaced again.
    pub fn read_shipped(&self, path: &str) -> Option<Vec<u8>> {
        safe_parts(path)?;
        self.read_dirs(path).or_else(|| self.read_mount(path))
    }

    /// The bytes from the base mount alone (`base.ofpak`, `pak/`, `patches/`): a caller that
    /// wants exactly what the base game ships.
    pub fn read_mount(&self, path: &str) -> Option<Vec<u8>> {
        let parts = safe_parts(path)?;
        self.vfs.read_virtual(&parts.join("/")).ok()
    }

    fn read_mod(&self, path: &str) -> Option<Vec<u8>> {
        safe_parts(path)?;
        // A mod copied over from Windows may spell a sheet in mixed case; the artist's own new
        // files are exact. `casefs` tries the exact path first.
        sf_io::casefs::read(self.mod_dir.as_deref()?, path)
    }

    fn read_mods(&self, path: &str) -> Option<Vec<u8>> {
        let parts = safe_parts(path)?;
        self.mods.read_virtual(&parts.join("/")).ok()
    }

    fn read_dirs(&self, path: &str) -> Option<Vec<u8>> {
        safe_parts(path)?;
        self.dirs
            .iter()
            .find_map(|root| sf_io::casefs::read(root, path))
    }
}

impl sf_ui::assets::AssetSource for InstallArt {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        InstallArt::read(self, path)
    }
}

/// The bytes of one install file through the base mount alone (`base.ofpak` / `pak/` /
/// `patches/`), with a loose install file winning: what a one-off read (the engine's job table,
/// a map script's library) needs without holding a mount.
pub fn read_base(install: &Path, name: &str) -> Option<Vec<u8>> {
    let parts = safe_parts(name)?;
    let relative: PathBuf = parts.iter().collect();
    // A loose install file wins; the install may spell it in mixed case (`script/P63/...`).
    if let Some(bytes) = sf_io::casefs::read(install, &relative.to_string_lossy()) {
        return Some(bytes);
    }
    let mut vfs = Vfs::new();
    base_mount_into(&mut vfs, install);
    vfs.read_virtual(&parts.join("/")).ok()
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use sf_pack::{EntryInput, PackWriter};

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("editor-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The 0.1.6 layout: `base.ofpak` + loose `data/`, no `pak/`, no loose `texture/`.
    fn packed_install(root: &Path) {
        let mut pack = PackWriter::new();
        pack.add(EntryInput::new(
            "texture/ui_frame.tga",
            b"the base pack's frame".to_vec(),
        ));
        pack.add(EntryInput::new(
            "sound/speech/fixturevoice001.mp3",
            b"the base pack's voice".to_vec(),
        ));
        // The engine's job table lives only in the paks on a retail install.
        pack.add(EntryInput::new("data/jobdata.des", b"a job table".to_vec()));
        std::fs::write(
            root.join(sf_install::BASE_PACK),
            pack.finish().expect("pack"),
        )
        .unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data/GameData.cff"), b"cff").unwrap();
    }

    #[test]
    fn a_packed_install_is_an_install_and_an_old_one_too() {
        let root = scratch("marker");
        assert!(!sf_install::is_install(&root));
        packed_install(&root);
        assert!(sf_install::is_install(&root), "base.ofpak is the marker");
        std::fs::remove_file(root.join(sf_install::BASE_PACK)).unwrap();
        std::fs::create_dir_all(root.join("pak")).unwrap();
        assert!(sf_install::is_install(&root), "pak/ is the old marker");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_base_mount_serves_a_pack_with_no_pak_folder_and_a_loose_file_wins() {
        let root = scratch("base");
        packed_install(&root);
        assert!(!root.join("pak").exists());
        let art = InstallArt::open_with_mods_root(&root, None, None);
        assert_eq!(
            art.read_mount("texture/ui_frame.tga").as_deref(),
            Some(&b"the base pack's frame"[..]),
            "base.ofpak is mounted and serves the UI art"
        );
        assert_eq!(
            art.read("texture/ui_frame.tga").as_deref(),
            Some(&b"the base pack's frame"[..])
        );
        // A loose install file wins over the pack's entry of the same name.
        std::fs::create_dir_all(root.join("texture")).unwrap();
        std::fs::write(root.join("texture/ui_frame.tga"), b"loose").unwrap();
        let art = InstallArt::open_with_mods_root(&root, None, None);
        assert_eq!(
            art.read("texture/ui_frame.tga").as_deref(),
            Some(&b"loose"[..])
        );
        assert_eq!(
            art.read_shipped("texture/ui_frame.tga").as_deref(),
            Some(&b"loose"[..])
        );
        // A mod's file wins over both, and `read_shipped` skips it.
        let mod_dir = root.join("mods/mine");
        std::fs::create_dir_all(mod_dir.join("texture")).unwrap();
        std::fs::write(mod_dir.join("texture/ui_frame.tga"), b"mod").unwrap();
        let art = InstallArt::open_with_mods_root(&root, Some(&mod_dir), None);
        assert_eq!(
            art.read("texture/ui_frame.tga").as_deref(),
            Some(&b"mod"[..])
        );
        assert_eq!(
            art.read_shipped("texture/ui_frame.tga").as_deref(),
            Some(&b"loose"[..])
        );
        // A path that leaves the tree reads nothing, even when the stripped name exists at the
        // root. Drive prefixes and doubled separators are refused rather than normalised.
        std::fs::write(root.join("outside.tga"), b"outside").unwrap();
        for path in [
            "../outside.tga",
            "texture/../ui_frame.tga",
            "/outside.tga",
            "C:/outside.tga",
            "C:outside.tga",
            "texture//ui_frame.tga",
            "",
        ] {
            assert!(art.read(path).is_none(), "unsafe path {path:?}");
            assert!(art.read_mount(path).is_none(), "unsafe mount path {path:?}");
        }
        assert!(read_base(&root, "../outside.tga").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_remembered_install_needs_both_the_marker_and_the_database() {
        let root = scratch("remembered");
        let install = root.join("incomplete");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(install.join(sf_install::BASE_PACK), b"marker").unwrap();
        let settings = root.join("editor-settings.json");
        std::fs::write(
            &settings,
            serde_json::to_vec(&serde_json::json!({ "game_folder": install.clone() })).unwrap(),
        )
        .unwrap();
        assert!(sf_install::is_install(&install));
        assert!(remembered_folder_at(Some(&settings), None).is_none());
        assert!(remembered_folder_at(None, Some(&install)).is_none());

        std::fs::create_dir_all(install.join("data")).unwrap();
        std::fs::write(install.join("data").join("GameData.cff"), b"cff").unwrap();
        assert_eq!(
            remembered_folder_at(Some(&settings), None),
            Some(install.clone())
        );
        assert_eq!(remembered_folder_at(None, Some(&install)), Some(install));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_install_does_not_pin_the_fallback_curated_folder() {
        let _env = env_lock();
        let root = scratch("gamedata-first-run");
        let previous_gamedata = std::env::var_os(sf_install::GAMEDATA_ENV);
        let previous_local = std::env::var_os("LOCALAPPDATA");
        let previous_config = std::env::var_os("OPENFORCE_CONFIG");
        let local = root.join("local");
        std::fs::create_dir_all(local.join("OpenForce").join("gamedata")).unwrap();
        std::env::set_var("LOCALAPPDATA", &local);
        std::env::set_var("OPENFORCE_CONFIG", root.join("missing.cfg"));
        std::env::remove_var(sf_install::GAMEDATA_ENV);

        // A stale per-user cache exists, but without an install it must not become a process-wide
        // override before the first-run line chooses the real packed install.
        assert!(gamedata_for_install(None).is_none());
        assert!(std::env::var_os(sf_install::GAMEDATA_ENV).is_none());

        let install = root.join("install");
        std::fs::create_dir_all(install.join("textures")).unwrap();
        assert_eq!(gamedata_for_install(Some(&install)), Some(install.clone()));
        assert!(std::env::var_os(sf_install::GAMEDATA_ENV).is_none());

        match previous_gamedata {
            Some(value) => std::env::set_var(sf_install::GAMEDATA_ENV, value),
            None => std::env::remove_var(sf_install::GAMEDATA_ENV),
        }
        match previous_local {
            Some(value) => std::env::set_var("LOCALAPPDATA", value),
            None => std::env::remove_var("LOCALAPPDATA"),
        }
        match previous_config {
            Some(value) => std::env::set_var("OPENFORCE_CONFIG", value),
            None => std::env::remove_var("OPENFORCE_CONFIG"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn enabled_installed_mods_precede_loose_install_art() {
        let root = scratch("installed-ui-mods");
        packed_install(&root);
        std::fs::create_dir_all(root.join("texture")).unwrap();
        std::fs::write(root.join("texture/ui_frame.tga"), b"loose").unwrap();
        // The installed mod's folder, the release layout the loader reads: the mod one folder
        // deeper than `mods/` (the group folder), its manifest declaring the list entry's id.
        let installed = root.join("mods/mine/skin");
        std::fs::create_dir_all(installed.join("texture")).unwrap();
        std::fs::write(installed.join("texture/ui_frame.tga"), b"installed").unwrap();
        std::fs::write(
            installed.join("sfmod.json"),
            br#"{ "id": "mine", "version": "1.0", "name": "Mine" }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("mods.json"),
            br#"{ "mods": [ { "id": "mine", "path": "mods/mine/skin" } ] }"#,
        )
        .unwrap();

        let art = InstallArt::open_with_mods_root(&root, None, Some(&root));
        assert_eq!(
            art.read("texture/ui_frame.tga").as_deref(),
            Some(&b"installed"[..])
        );
        assert_eq!(
            art.read_shipped("texture/ui_frame.tga").as_deref(),
            Some(&b"loose"[..])
        );

        // The project being edited is still the highest layer.
        let project = root.join("project");
        std::fs::create_dir_all(project.join("texture")).unwrap();
        std::fs::write(project.join("texture/ui_frame.tga"), b"project").unwrap();
        assert_eq!(
            InstallArt::open_with_mods_root(&root, Some(&project), Some(&root))
                .read("texture/ui_frame.tga")
                .as_deref(),
            Some(&b"project"[..])
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The release 0.1.6 layout, read through the editor's real readers: a map only in
    /// `map.ofpak`, the job table and the speech only in `base.ofpak`, the converted voice only
    /// in `audio.ofpak`, the UI art in `base.ofpak`, and the readable scripts in the loose
    /// official tree. This is the editor-side counterpart of
    /// `crates/sf-assets/tests/packed_layout.rs`.
    #[test]
    fn every_editor_reader_finds_a_packed_install_alone() {
        let _env = env_lock();
        let root = scratch("readers");
        packed_install(&root);
        // A map only the install's `map.ofpak` holds.
        let mut maps = PackWriter::new();
        maps.add(EntryInput::new(
            "map/campaign/000_greyfell.map",
            b"the packed map".to_vec(),
        ));
        std::fs::write(root.join("map.ofpak"), maps.finish().unwrap()).unwrap();
        // The converted voice: an `.opus` twin, mounted where the loose `audio/` was.
        let mut audio = PackWriter::new();
        audio.add(EntryInput::new(
            "audio/sound/speech/fixturevoice001.opus",
            b"the converted voice".repeat(40),
        ));
        std::fs::write(root.join("audio.ofpak"), audio.finish().unwrap()).unwrap();
        // The loose trees a 0.1.6 install keeps: `data/`, `script/`, `modding/`.
        std::fs::create_dir_all(root.join("script")).unwrap();
        std::fs::write(root.join("script/loose.lua"), b"print('loose')").unwrap();
        let official = root.join("modding").join("Original Scripts").join("script");
        std::fs::create_dir_all(official.join("p63")).unwrap();
        std::fs::write(official.join("p63/cutscene.lua"), b"print('official')").unwrap();
        // The original's own tree is not there: no `pak/`, no loose `texture/`, not one folder.
        assert!(!root.join("pak").exists());
        assert!(!root.join("texture").exists());
        assert!(sf_install::is_install(&root));

        // The map: `platform` finds it in the pack (the dialog's path), and reads it.
        let asked = root.join("map/campaign/000_Greyfell.map");
        let found =
            crate::platform::resolve_map_file(&asked, &root).expect("map.ofpak serves the map");
        assert_eq!(std::fs::read(&found).unwrap(), b"the packed map");

        // The job table comes through the base mount (`read_base`).
        assert_eq!(
            read_base(&root, "data/jobdata.des").as_deref(),
            Some(&b"a job table"[..])
        );

        // The UI art: `InstallArt` (the editor's AssetSource) reads the base pack.
        let art = InstallArt::open_with_mods_root(&root, None, None);
        assert_eq!(
            art.read("texture/ui_frame.tga").as_deref(),
            Some(&b"the base pack's frame"[..])
        );

        // The speech: the converted `.opus` in `audio.ofpak` wins over the base pack's MP3, and
        // without it the MP3 in `base.ofpak` is served. Point the curated folder at the fixture
        // so a gamedata of this machine cannot decide the answer.
        let previous = std::env::var_os(sf_install::GAMEDATA_ENV);
        std::env::set_var(sf_install::GAMEDATA_ENV, &root);
        let lookup = crate::cinematic::audio::Source::open(&root, None);
        let (name, bytes) = lookup
            .find(3107, "fixturevoice001")
            .expect("the converted voice is found");
        assert_eq!(name, "sound/speech/fixturevoice001.mp3");
        assert_eq!(bytes, b"the converted voice".repeat(40));
        assert!(lookup.exists("sound/speech/fixturevoice001.mp3"));
        assert!(lookup
            .speech_files()
            .iter()
            .any(|f| f == "sound/speech/fixturevoice001.mp3"));
        std::fs::remove_file(root.join("audio.ofpak")).unwrap();
        let lookup = crate::cinematic::audio::Source::open(&root, None);
        let (_, bytes) = lookup
            .find(3107, "fixturevoice001")
            .expect("the base pack's mp3 is found");
        assert_eq!(bytes, b"the base pack's voice");
        match previous {
            Some(value) => std::env::set_var(sf_install::GAMEDATA_ENV, value),
            None => std::env::remove_var(sf_install::GAMEDATA_ENV),
        }

        // The readable scripts: the loose tree and the official text tree are listed; the
        // cutscene scripts are read from the official tree when the install keeps none loose.
        assert_eq!(
            crate::cinematic::parse::lua_root(&root),
            root.join("modding").join("Original Scripts")
        );
        let sources = crate::script::sources::Sources {
            mod_root: None,
            base_root: Some(root.join("script")),
            extra: Vec::new(),
            official_root: Some(official.clone()),
            install_root: Some(root.clone()),
        };
        let labels: Vec<String> = sources.list().into_iter().map(|file| file.label).collect();
        assert!(labels.iter().any(|l| l == "loose.lua"), "{labels:?}");
        assert!(
            labels.iter().any(|l| l.ends_with("cutscene.lua")),
            "{labels:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The setup's `resources\` folder (SETUP-01-17) is the editor's script text and map source on
    /// a packed install: the text root and the map root answer for it, the script list shows its
    /// `script\` files under the mod's own names and its `object\` files too, and a map is read
    /// from `resources\map` with no `map/` folder and no `map.ofpak`.
    #[test]
    fn a_resources_folder_is_the_script_text_and_a_map() {
        let root = scratch("resources");
        packed_install(&root);
        let text = root.join(RESOURCES).join(RESOURCES_SCRIPTS);
        std::fs::create_dir_all(text.join("script").join("p63")).unwrap();
        std::fs::write(text.join("script/p63/n2865.lua"), b"-- the campaign's text").unwrap();
        std::fs::create_dir_all(text.join("object")).unwrap();
        std::fs::write(
            text.join("object/object_effect_init.lua"),
            b"-- the effect library",
        )
        .unwrap();
        let maps = root.join(RESOURCES).join(RESOURCES_MAP).join("campaign");
        std::fs::create_dir_all(&maps).unwrap();
        std::fs::write(maps.join("000_Greyfell.map"), b"the original map").unwrap();
        assert!(!root.join("map").exists());
        assert!(!root.join("map.ofpak").exists());

        assert_eq!(lua_text_root(&root), Some(text.clone()));
        assert_eq!(map_resources_root(&root), Some(root.join(RESOURCES)));
        // Every reader's own resolver goes through it, so the cinematic editor and the campaign
        // view read the resources text without knowing about the folder.
        assert_eq!(crate::cinematic::parse::lua_root(&root), text);

        // The map by name: the roots list the resources folder first, and the map is served.
        let roots = crate::platform::search_roots(&root);
        assert_eq!(roots.first(), Some(&root.join(RESOURCES)));
        let found = crate::platform::resolve_map_file(
            &std::env::temp_dir().join("setup12-nowhere/map/campaign/000_Greyfell.map"),
            &root,
        );
        assert_eq!(
            found.and_then(|p| std::fs::read(p).ok()).as_deref(),
            Some(&b"the original map"[..])
        );

        // The script list: `script\p63\n2865.lua` under the name the mod would carry, and the
        // `object\` script beside it - both read-only install scripts.
        let sources = crate::script::sources::Sources {
            mod_root: None,
            base_root: None,
            extra: Vec::new(),
            official_root: lua_text_root(&root),
            install_root: Some(root.clone()),
        };
        let labels: Vec<String> = sources
            .list()
            .into_iter()
            .map(|f| f.label.replace('\\', "/"))
            .collect();
        assert!(
            labels.iter().any(|l| l == "p63/n2865.lua"),
            "the campaign text is listed under the mod's name: {labels:?}"
        );
        assert!(
            labels.iter().any(|l| l == "object/object_effect_init.lua"),
            "the object scripts are listed too: {labels:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_one_off_base_read_finds_the_pack_and_a_loose_file() {
        let root = scratch("read");
        packed_install(&root);
        assert_eq!(
            read_base(&root, "sound/speech/fixturevoice001.mp3").as_deref(),
            Some(&b"the base pack's voice"[..])
        );
        assert!(read_base(&root, "sound/speech/fixturevoice001.mp3").is_some());
        assert!(read_base(&root, "sound/speech/none.mp3").is_none());
        std::fs::write(root.join("data/jobdata.des"), b"loose").unwrap();
        assert_eq!(
            read_base(&root, "data/jobdata.des").as_deref(),
            Some(&b"loose"[..])
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

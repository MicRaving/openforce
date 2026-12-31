// SPDX-License-Identifier: GPL-3.0-or-later
//! Where OpenForce's own files are: the player's SpellForce installation and the curated game
//! folder the setup programme converts into.
//!
//! # Why this is a crate and not two functions in the app
//!
//! Both shipped programs need the same answer: the game (`spellforce`, a drop-in exe inside a
//! Steam `SpellForce Platinum` folder) and the setup programme (`openforce-setup`, which must
//! offer the installs it can find). The rule is one order of lookups, stated once here, so the
//! installer's list and the game's own lookup cannot drift apart - an install the installer
//! offers is exactly one the game starts from.
//!
//! # The install (`docs/DECISIONS.md` D15)
//!
//! In order, first hit wins:
//!
//! 1. `--install DIR` - the player said so.
//! 2. `SPELLFORCE_INSTALL` - the development override (the corpus lanes' fixtures, `AGENTS.md`).
//! 3. **the game folder `sf1` beside the exe** ([`game_home`]), then the exe's own folder and its
//!    parent, and each of those with a `gamefiles_shard` child: the older layout and the drop-in
//!    case, where the exe was copied next to `SpellForce.exe`. A named folder that is an OpenForce
//!    folder stands for its `sf1` ([`install_in`]).
//! 4. the config file's `Game.Install` value (the file the options dialog writes).
//! 5. the installers' registry keys (Windows): `JoWood\SpellForce Platinum`,
//!    `JoWooD\Spellforce - Diamond Edition` - the keys the shipped `39540_install.vdf` writes.
//! 6. Steam: the library folders of every Steam root (registry, the usual folders, the Flatpak
//!    Steam), and inside each library the `steamapps` manifest of the game.
//! 7. the usual GOG and retail folders ([`common_installs`], Windows): a child named `*SpellForce*`
//!    of `GOG Galaxy\Games`, `GOG Games`, `JoWooD`, `THQ Nordic` or `Nordic Games` under a
//!    Program Files folder or the system drive, when it holds `pak/`. Nothing reads GOG's own
//!    registry keys: a GOG game kept anywhere else is found by 3-4 (copy the exe in, or set
//!    `Game.Install`) or by `--install`.
//!
//! "Is an install" is the tree with a `pak/` folder - the same test the game's map loader and
//! `sf_io::vfs` have always used.
//!
//! # The Steam app id
//!
//! The id is **read from the install itself**, not hard-coded: the installer script Steam
//! shipped with the game is named `<appid>_install.vdf` (`39540_install.vdf` in the Platinum
//! Edition), and a re-released build may carry `steam_appid.txt`. A library manifest
//! (`steamapps/appmanifest_<id>.acf`) then names the folder in `steamapps/common`.
//!
//! # The curated game folder (`docs/spec/ASSETS-02-CURATED.md`)
//!
//! The setup programme writes `textures/`, `textures_hd/`, `models_hd/`, `faces/` and
//! `scripts55/` into one folder; this crate decides where that folder is:
//!
//! 1. `OPENFORCE_GAMEDATA` (a modder's or a lane's own folder),
//! 2. the config file's `Game.Gamedata` value,
//! 3. `<exe dir>/sf1` (the game folder, [`game_home`]), `<exe dir>` itself when it holds the converted folders ([`holds_converted`]: the setup
//!    writes them at the install root), then `<exe dir>/gamedata` (installs made before),
//! 4. `<install>` itself (converted folders), then `<install>/gamedata` - the same, next to the
//!    game the player picked,
//! 5. `%LOCALAPPDATA%\OpenForce\gamedata` (else `$XDG_DATA_HOME`/`~/.local/share` +
//!    `OpenForce/gamedata`) - the per-user cache `docs/DECISIONS.md` D15 names. A launch that
//!    must never read another install's conversion sets [`NO_PER_USER_GAMEDATA_ENV`]: the
//!    lookup then ends at the install's own converted data (the checkout's `start.bat`, owner
//!    2026-11-28).
//!
//! A lookup takes the first of 1-5 that **exists**; [`gamedata_root`] answers the folder a
//! conversion should write to (the first of 1-4, else the player's cache, whether or not it
//! exists yet).
//!
//! # The settings file and the portable copy
//!
//! The game's own settings (`openforce.cfg`, the options dialog's `Section.Key = value` file) live
//! **in the game folder beside the exe** ([`state_dir`]): a copy of the game that carries its folder carries
//! its settings too. `OPENFORCE_CONFIG` still names another file and wins. A player upgrading from
//! the older layout keeps the file in `Documents\OpenForce`; [`settings_file`] reports that file as
//! an adoption source once, so the game can copy it beside the exe ([`adopt_settings`]) and the
//! player never loses a setting.
//!
//! A copy is **portable** when a `saves` folder sits beside the exe ([`portable_saves`]): the game
//! then keeps its saves and its saved characters in that folder instead of the per-user
//! `Documents` tree. The setup programme creates the folder and writes the settings file with
//! `Game.SaveDir` pointing at it ([`ensure_portable_config`]); the game does the same at boot when
//! it finds the folder but no file (a copy unpacked from a zip, say), so either way the record is
//! there.
//!
//! # `data/` and `script/` read from the original (`SETUP-01-1`)
//!
//! The install does not copy the original's `data/` and `script/` trees (the owner counted 10,687
//! files and 0.18 GB on their installation; the setup's own line prints the measured number of
//! every install): the setup records the original installation in its own record
//! (`<game folder>/openforce-setup.json`, its `install` field) and the install reads those two
//! folders from there. One rule, [`game_dir`], answers where a folder is read:
//!
//! 1. the install's own `<install>/<name>` when it is a readable folder - an install made by an
//!    older setup keeps its copy, and a copy is what a run falls back to;
//! 2. else the recorded original's `<original>/<name>` when that is readable;
//! 3. else the install's own folder, missing, so the caller's existing error names the place.
//!
//! [`shares`] is the same rule read from the setup's side: the copy stage may leave `<name>` out
//! exactly when [`game_dir`] would answer the original. A source that is gone or unreadable
//! keeps the copy (the fallback). The game asks for the answer through [`game_files`].

mod home;
pub use home::{
    finish_move, game_home, install_in, move_into_game_folder, needs_move, programs_dir,
    GAME_FOLDER, MOVE_FILE,
};

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The environment variable that names the install (the development override).
pub const INSTALL_ENV: &str = "SPELLFORCE_INSTALL";
/// The environment variable that names the unpacked corpus (the development tree).
pub const CORPUS_ENV: &str = "SPELLFORCE_CORPUS";
/// The environment variable that names the curated game folder.
pub const GAMEDATA_ENV: &str = "OPENFORCE_GAMEDATA";
/// The environment variable that keeps a launch off the player's per-user curated folder: set to
/// a non-empty value, [`gamedata_candidates`] stops at the install's own converted data, so the
/// lookup answers from the environment, the settings file, the exe and the install only and never
/// from `%LOCALAPPDATA%\OpenForce\gamedata`. The checkout's `start.bat` sets it (owner
/// 2026-11-28): a development launch plays the data the install it names carries, never a
/// conversion another install left in the player's profile.
pub const NO_PER_USER_GAMEDATA_ENV: &str = "OPENFORCE_NO_PER_USER_GAMEDATA";
/// The install's marker folder: a tree with `pak/` is an installation.
pub const PAK_DIR: &str = "pak";
/// The base pack a packed install carries instead of `pak/` (the original's PAK entries in one
/// `.ofpak`, `sf_assets::gamedata::BASE_PACK`). A tree with it is an installation too.
pub const BASE_PACK: &str = "base.ofpak";
/// The settings file the game writes: beside the exe, or wherever `OPENFORCE_CONFIG` says.
pub const CONFIG_FILE: &str = "openforce.cfg";
/// Where the install is recorded in the settings file.
pub const CONFIG_INSTALL_KEY: &str = "Game.Install";
/// The folder that makes a copy portable when it sits beside the exe: the game's saves and saved
/// characters live there instead of the per-user `Documents` tree.
pub const SAVES_DIR: &str = "saves";
/// Where the save folder is recorded in the settings file (an empty value or no key means "the
/// default", which is the portable `saves` folder when the copy has one, else `Documents`).
pub const CONFIG_SAVE_DIR_KEY: &str = "Game.SaveDir";
/// The environment variable that turns the system-wide lookups off: set to `1`, the search
/// reads neither the installers' registry keys nor the Steam libraries, so only the folders the
/// player named and the exe's own folder count (a portable copy; the setup's self-contained check).
pub const LOCAL_ONLY_ENV: &str = "OPENFORCE_LOCAL_INSTALL_ONLY";
/// Where the curated game folder is recorded in the settings file.
pub const CONFIG_GAMEDATA_KEY: &str = "Game.Gamedata";
/// The curated game folder's own name.
pub const GAMEDATA_DIR: &str = "gamedata";

/// The setup programme's own record in the game folder (`apps/openforce-setup/src/manifest.rs`):
/// it names the original installation the install was converted from (`install`).
pub const SETUP_RECORD: &str = "openforce-setup.json";
/// The top-level folders an install reads from the original installation instead of copying
/// (`SETUP-01-1`): the database and the official scripts. Everything else the game reads at run
/// time - `map/`, `map.ofpak`, `base.ofpak`, the converted packs, the settings, the saves and the
/// editor's `resources/` - stays in the install.
pub const SHARED_DIRS: [&str; 2] = ["data", "script"];

/// The file name a program has on this platform. The Windows build appends `.exe`; the Unix
/// builds do not (`/app/bin/openforce`, `target/release/openforce-setup` in the Flatpak and the
/// development tree). `stem` is the name without a suffix (`openforce`, `openforce-setup`).
pub fn program_file(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_string()
    }
}

/// Whether the file `name` is the program `stem`: the platform's own spelling, or the Windows
/// one (an install folder copied over from Windows keeps its `.exe` names; the setup accepts it
/// and the copy renames what it ships).
pub fn is_program_file(name: &str, stem: &str) -> bool {
    name.eq_ignore_ascii_case(&program_file(stem))
        || name.eq_ignore_ascii_case(&format!("{stem}.exe"))
}

/// Whether `dir` is an installation of the game: the original tree (`pak/`) or a packed install
/// (`base.ofpak` - the setup's layout, which holds no `pak/` folder at all).
pub fn is_install(dir: &Path) -> bool {
    dir.join(PAK_DIR).is_dir() || dir.join(BASE_PACK).is_file()
}

// --- the folders an install reads from the original ------------------------------------------

/// Whether `dir` is a folder whose entries can be listed: the test both the game's answer and
/// the setup's decision use, so "the original is gone or unreadable" means one thing.
fn readable_dir(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok()
}

/// The original installation the setup's record in `install` names. The record sits in the game
/// folder the setup wrote - `<install>` in the 0.1.6 layout, `<install>/gamedata` before it - and
/// the first record that is there is the install's own and is believed, so a record that belongs
/// to another install is never consulted. The path is returned even when that folder is gone:
/// [`game_dir`] reads only folders that are there, and the caller can then say *why* a folder is
/// missing (the original the record names is gone) instead of only that it is.
pub fn recorded_original(install: &Path) -> Option<PathBuf> {
    for record in [
        install.join(SETUP_RECORD),
        install.join(GAMEDATA_DIR).join(SETUP_RECORD),
    ] {
        if !record.is_file() {
            continue;
        }
        return record_install(&record).map(PathBuf::from);
    }
    None
}

/// The `install` field of one setup record. A record is written by the setup programme and read
/// as data: a damaged or hand-edited file answers `None` rather than a guessed path.
fn record_install(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("install")?
        .as_str()
        .map(str::to_string)
        .filter(|named| !named.trim().is_empty())
}

/// The folder an install reads `name` from (`SETUP-01-1`): its own `<install>/<name>` when that
/// is a readable folder (an older install's copy wins, and a copy is the fallback), else the
/// recorded original's `<original>/<name>` when that is readable, else the install's own folder
/// (missing, so the caller's error names it).
pub fn game_dir(install: &Path, original: Option<&Path>, name: &str) -> PathBuf {
    let local = install.join(name);
    if readable_dir(&local) {
        return local;
    }
    match original {
        Some(original) if readable_dir(&original.join(name)) => original.join(name),
        _ => local,
    }
}

/// Whether the copy stage may leave `name` out of the install because the game reads it from
/// `original` - exactly the case [`game_dir`] answers the original. A source that is gone or
/// unreadable answers `false`, so the setup copies it (the fallback).
pub fn shares(install: &Path, original: &Path, name: &str) -> bool {
    !readable_dir(&install.join(name)) && readable_dir(&original.join(name))
}

/// The game files of one run: the install root and, for each of [`SHARED_DIRS`], where it is
/// read from. Built once at boot ([`game_files`]), so every reader - the database, the scripts,
/// the art over the database - asks the same rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameFiles {
    install: PathBuf,
    original: Option<PathBuf>,
}

impl GameFiles {
    /// The install root (the tree with `base.ofpak` or `pak/`).
    pub fn install(&self) -> &Path {
        &self.install
    }

    /// The original installation the setup's record names. It may be gone by now: [`dir`] reads
    /// only a folder that is there, so a caller can tell "no record" from "the record's folder
    /// has vanished" ([`GameFiles::original`] is `Some` in both the readable and the gone case).
    pub fn original(&self) -> Option<&Path> {
        self.original.as_deref()
    }

    /// Where `name` is read from ([`game_dir`]).
    pub fn dir(&self, name: &str) -> PathBuf {
        game_dir(&self.install, self.original.as_deref(), name)
    }

    /// The folder `GameData.cff` and the other tables live in.
    pub fn data(&self) -> PathBuf {
        self.dir("data")
    }

    /// The folder the official scripts live in.
    pub fn script(&self) -> PathBuf {
        self.dir("script")
    }

    /// Whether `name` is read from the original (the record exists and the install keeps no copy).
    pub fn reads_original(&self, name: &str) -> bool {
        self.original
            .as_deref()
            .is_some_and(|original| self.dir(name) == original.join(name))
    }
}

/// The game files of an install: [`recorded_original`] and the [`game_dir`] rule.
pub fn game_files(install: &Path) -> GameFiles {
    game_files_from(install, recorded_original(install).as_deref())
}

/// [`game_files`] with the recorded original handed in (the testable form).
pub fn game_files_from(install: &Path, original: Option<&Path>) -> GameFiles {
    GameFiles {
        install: install.to_path_buf(),
        original: original.map(Path::to_path_buf),
    }
}

/// How an install was found (the report and the installer's list show it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `--install DIR`.
    Flag,
    /// `SPELLFORCE_INSTALL`.
    Env,
    /// The exe's own folder (or its parent, or their `gamefiles_shard` child).
    BesideExe,
    /// The settings file's `Game.Install`.
    Config,
    /// An installer's registry key.
    Registry,
    /// A Steam library's manifest.
    Steam,
    /// A usual retail/GOG folder (`GOG Galaxy\Games\...`, `GOG Games\...`, `JoWooD\...`): a child
    /// whose name says SpellForce and that holds `pak/` ([`common_installs`]).
    Common,
    /// A caller's own fallback (the map's ancestors, a test's fixture).
    Given,
}

impl Source {
    /// The source in words, for a log line or the installer's list.
    pub fn label(self) -> &'static str {
        match self {
            Source::Flag => "--install",
            Source::Env => INSTALL_ENV,
            Source::BesideExe => "beside the exe",
            Source::Config => "the settings file",
            Source::Registry => "the registry",
            Source::Steam => "Steam",
            Source::Common => "a usual GOG/retail folder",
            Source::Given => "given",
        }
    }
}

/// An install and how it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The installation's root (the tree with `pak/`).
    pub root: PathBuf,
    /// How it was found.
    pub source: Source,
}

impl Found {
    /// The install the found folder stands for ([`install_in`]).
    fn resolved(self) -> Found {
        Found {
            root: install_in(&self.root),
            ..self
        }
    }
}

/// What [`locate`] may look at. `Default` looks everywhere a shipped game does.
#[derive(Clone, Debug, Default)]
pub struct Search {
    /// `--install DIR`.
    pub flag: Option<PathBuf>,
    /// `SPELLFORCE_INSTALL`'s value (the caller reads the environment, so a test can).
    pub env: Option<PathBuf>,
    /// The folder the exe lives in (`None`: [`exe_dir`]).
    pub exe_dir: Option<PathBuf>,
    /// The settings file to read `Game.Install` from (`None`: none is read).
    pub config: Option<PathBuf>,
    /// Whether to search the Steam libraries.
    pub steam: bool,
    /// Whether to read the installers' registry keys (Windows only; ignored elsewhere).
    pub registry: bool,
}

impl Search {
    /// The shipped game's own search: everything, from the running exe.
    pub fn shipped() -> Search {
        Search {
            // The player's own file, unless the caller says otherwise or names another.
            config: default_config_path(),
            steam: true,
            registry: true,
            ..Search::default()
        }
    }

    /// The search for a named configuration file (the options dialog's `--config`).
    pub fn with_config(path: impl Into<PathBuf>) -> Search {
        Search {
            config: Some(path.into()),
            ..Search::shipped()
        }
    }
}

/// The installed exe's folder, when the platform names one.
pub fn exe_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.parent().map(Path::to_path_buf)
}

// --- packaged copies (Flatpak, macOS bundle) -------------------------------------------------

/// Whether `dir` is the program folder of a package that must not be written into: the Flatpak's
/// `/app/bin` (read-only) or a macOS bundle's `<name>.app/Contents/MacOS` (writing there breaks
/// the signature, and a quarantined bundle is read-only). Such a copy keeps its settings, logs and
/// conversion in the player's per-user folders (`SETUP-01-21`).
pub fn is_package_dir(dir: &Path) -> bool {
    if dir == Path::new("/app/bin") {
        return true;
    }
    let named = |p: Option<&Path>, name: &str| p.and_then(Path::file_name) == Some(name.as_ref());
    let contents = dir.parent();
    named(Some(dir), "MacOS")
        && named(contents, "Contents")
        && contents
            .and_then(Path::parent)
            .and_then(Path::extension)
            .is_some_and(|ext| ext == "app")
}

/// The folder the files a copy writes for itself (settings, saves, logs, updates) belong in: the
/// game folder of the exe's own folder ([`game_home`]), or the per-user data folder for a package
/// ([`is_package_dir`]). One answer for the game, the setup and the editor, which are separate
/// bundles on macOS.
pub fn state_dir(exe_dir: &Path) -> PathBuf {
    if is_package_dir(exe_dir) {
        per_user_data_dir()
    } else {
        game_home(exe_dir)
    }
}

/// The install location a setup with its exe in `exe_dir` offers when the player named none: its
/// own folder; for a package, the folder of the conversion the per-user settings file records,
/// else the per-user game folder.
pub fn default_location(exe_dir: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = exe_dir?;
    if !is_package_dir(exe_dir) {
        return Some(exe_dir.to_path_buf());
    }
    Some(
        config_value(&config_file_beside(&state_dir(exe_dir)), CONFIG_INSTALL_KEY)
            .map(PathBuf::from)
            .filter(|dir| dir.join(SETUP_RECORD).is_file())
            .unwrap_or_else(per_user_gamedata),
    )
}

/// The environment variable that names the settings file (the game's and the setup's override).
pub const CONFIG_ENV: &str = "OPENFORCE_CONFIG";

/// Where a per-user settings file of the older layout lives:
/// `%USERPROFILE%\Documents\OpenForce\openforce.cfg` (`$HOME/Documents/...` elsewhere). `None`
/// without a home folder.
pub fn legacy_config_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))?;
    Some(
        PathBuf::from(home)
            .join("Documents")
            .join("OpenForce")
            .join(CONFIG_FILE),
    )
}

/// `dir/openforce.cfg`: the settings file a copy with its exe in `dir` keeps.
pub fn config_file_beside(dir: &Path) -> PathBuf {
    dir.join(CONFIG_FILE)
}

/// `dir/saves`: the folder that makes a copy with its exe in `dir` portable.
pub fn saves_dir_beside(dir: &Path) -> PathBuf {
    dir.join(SAVES_DIR)
}

/// Where this run's settings file is, and whether a per-user file has to be adopted first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsFile {
    /// The file to read and write.
    Local(PathBuf),
    /// No file beside the exe yet, but the older layout has one: copy `legacy` to `local` once
    /// ([`adopt_settings`]) and use `local` from then on.
    Adopt { local: PathBuf, legacy: PathBuf },
    /// No exe folder to write beside (`exe_dir` absent): the per-user file.
    PerUser(PathBuf),
}

impl SettingsFile {
    /// The file this run reads (and writes, unless [`SettingsFile::Adopt`] reports otherwise).
    pub fn path(&self) -> &Path {
        match self {
            SettingsFile::Local(path) | SettingsFile::PerUser(path) => path,
            SettingsFile::Adopt { legacy, .. } => legacy,
        }
    }
}

/// Where the settings file is for an exe in `exe_dir`, with `override_path` (`--config` or
/// `OPENFORCE_CONFIG`) winning over everything:
///
/// 1. `override_path`.
/// 2. `<exe dir>\openforce.cfg`, when it exists.
/// 3. the per-user file of the older layout (`Documents\OpenForce\openforce.cfg`), to be adopted
///    beside the exe.
/// 4. `<exe dir>\openforce.cfg` (written there when the player accepts settings).
///
/// Without an exe folder (an embedded or test caller) the per-user file is the answer.
pub fn settings_file(exe_dir: Option<&Path>, override_path: Option<&Path>) -> Option<SettingsFile> {
    let legacy = legacy_config_path();
    let home = exe_dir.map(state_dir);
    settings_file_in(home.as_deref(), override_path, legacy.as_deref())
}

/// [`settings_file`] with the older layout's file named by the caller (the testable form).
pub fn settings_file_in(
    exe_dir: Option<&Path>,
    override_path: Option<&Path>,
    legacy: Option<&Path>,
) -> Option<SettingsFile> {
    if let Some(path) = override_path {
        return Some(SettingsFile::Local(path.to_path_buf()));
    }
    match exe_dir {
        Some(dir) => {
            let local = config_file_beside(dir);
            if local.is_file() {
                Some(SettingsFile::Local(local))
            } else if let Some(legacy) = legacy.filter(|p| p.is_file()) {
                Some(SettingsFile::Adopt {
                    local,
                    legacy: legacy.to_path_buf(),
                })
            } else {
                Some(SettingsFile::Local(local))
            }
        }
        None => legacy.map(|p| SettingsFile::PerUser(p.to_path_buf())),
    }
}

/// Copy the older layout's settings file to `local` (creating its folder), so the copy owns its
/// settings from now on. The caller keeps reading `legacy` when this fails (a read-only game
/// folder): a setting is never lost to a failed copy.
pub fn adopt_settings(local: &Path, legacy: &Path) -> std::io::Result<PathBuf> {
    if let Some(dir) = local.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::copy(legacy, local)?;
    Ok(local.to_path_buf())
}

/// The portable saves folder of a copy whose exe stands in `exe_dir`: `Some` only when the copy
/// has one (`<exe dir>\saves` is a folder). No folder means the usual per-user location.
pub fn portable_saves(exe_dir: Option<&Path>) -> Option<PathBuf> {
    let dir = saves_dir_beside(exe_dir?);
    dir.is_dir().then_some(dir)
}

/// The portable folder a copy's own settings file records (`Game.SaveDir` naming `<exe>\saves`),
/// whether or not the folder exists yet: the setup programme writes the record before the game's
/// first start ([`ensure_portable_config`]), and the game makes the folder then. A `Game.SaveDir`
/// naming any other folder is a player's choice, not what makes a copy portable.
pub fn recorded_portable_saves(exe_dir: &Path, config: &Path) -> Option<PathBuf> {
    let recorded = PathBuf::from(config_value(config, CONFIG_SAVE_DIR_KEY)?);
    let wanted = saves_dir_beside(exe_dir);
    same_path(&recorded, &wanted).then_some(wanted)
}

/// Whether two paths name the same place (absolute where the platform can say; case-insensitive
/// on Windows), for a folder that need not exist yet.
fn same_path(a: &Path, b: &Path) -> bool {
    let absolute = |p: &Path| {
        std::path::absolute(p)
            .or_else(|_| p.canonicalize())
            .unwrap_or_else(|_| p.to_path_buf())
    };
    let (a, b) = (absolute(a), absolute(b));
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

/// Write a portable copy's settings file and save folder if the copy has none yet: `saves` is
/// created and `openforce.cfg` is written beside `exe_dir` with `Game.SaveDir` naming it. The
/// setup programme calls this at install time; the game calls it at boot, so a copy unpacked
/// without one still records where its saves go. An existing file is never touched (`Ok(None)`).
pub fn ensure_portable_config(exe_dir: &Path) -> std::io::Result<Option<PathBuf>> {
    let local = config_file_beside(exe_dir);
    if local.is_file() {
        return Ok(None);
    }
    let saves = saves_dir_beside(exe_dir);
    std::fs::create_dir_all(&saves)?;
    if let Some(dir) = local.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = format!(
        "# OpenForce settings - this copy keeps everything in its own folder.\n\
         # The options dialog writes this file; the keys are documented in docs/CONFIG-REFERENCE.md.\n\
         {CONFIG_SAVE_DIR_KEY} = \"{}\"\n",
        saves.display()
    );
    std::fs::write(&local, text)?;
    Ok(Some(local))
}

/// The player's settings file: `OPENFORCE_CONFIG` when set (the same override the game's settings
/// and the setup honour, so the install and game-folder lookups read the file they write), else
/// the file this run uses ([`settings_file`]: beside the exe, adopting the older per-user file
/// when that is the only one). `None` only when neither an exe folder nor a home folder exists.
pub fn default_config_path() -> Option<PathBuf> {
    let env = std::env::var_os(CONFIG_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    settings_file(exe_dir().as_deref(), env.as_deref()).map(|found| found.path().to_path_buf())
}

/// Every install candidate in the order [`locate`] tries them, with its source. Duplicates are
/// kept out (the same folder found twice is listed once, with the first source).
pub fn candidates(search: &Search) -> Vec<Found> {
    candidates_in(search, false)
}

/// Whether [`LOCAL_ONLY_ENV`] is set to `1`.
pub fn local_only() -> bool {
    std::env::var_os(LOCAL_ONLY_ENV).is_some_and(|v| v == "1")
}

/// The candidates; `local` stops before the system-wide lookups (registry, Steam), which are
/// also skipped when [`LOCAL_ONLY_ENV`] says so.
fn candidates_in(search: &Search, local: bool) -> Vec<Found> {
    let search = &Search {
        registry: search.registry && !local && !local_only(),
        steam: search.steam && !local && !local_only(),
        ..search.clone()
    };
    let mut out: Vec<Found> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    fn push(
        out: &mut Vec<Found>,
        seen: &mut std::collections::BTreeSet<String>,
        root: PathBuf,
        source: Source,
    ) {
        let key = normalise(&root);
        if seen.insert(key) {
            out.push(Found { root, source });
        }
    }

    if let Some(root) = &search.flag {
        push(&mut out, &mut seen, root.clone(), Source::Flag);
    }
    if let Some(root) = &search.env {
        push(&mut out, &mut seen, root.clone(), Source::Env);
    }
    if let Some(dir) = search.exe_dir.clone().or_else(exe_dir) {
        for root in beside_exe(&dir) {
            push(&mut out, &mut seen, root, Source::BesideExe);
        }
    }
    let config = search.config.clone().filter(|p| p.is_file());
    if let Some(path) = &config {
        if let Some(root) = config_value(path, CONFIG_INSTALL_KEY) {
            push(&mut out, &mut seen, PathBuf::from(root), Source::Config);
        }
    }
    if search.registry {
        for root in registry_installs() {
            push(&mut out, &mut seen, root, Source::Registry);
        }
    }
    if search.steam {
        let roots = steam_roots();
        let libraries = steam_libraries(&roots);
        // The app id comes from an install the search already found, else from the user's own
        // library manifests (a manifest names the game's folder, not its id).
        let app_id = out
            .iter()
            .find_map(|found| steam_app_id(&found.root))
            // A library manifest names the game's folder, not its id. The exact name is tried
            // first: another SpellForce game can sit beside the Platinum Edition.
            .or_else(|| {
                libraries
                    .iter()
                    .find_map(|l| manifest_app_id(l, "spellforce platinum"))
            })
            .or_else(|| {
                libraries
                    .iter()
                    .find_map(|l| manifest_app_id(l, "spellforce"))
            });
        for root in steam_installs(&libraries, app_id) {
            push(&mut out, &mut seen, root, Source::Steam);
        }
    }
    // The installers' own footprints on disk (the same switch as the registry: a self-contained
    // copy reads neither). This is where a GOG or a retail install is found when the exe was not
    // copied into it.
    if search.registry {
        for root in common_installs() {
            push(&mut out, &mut seen, root, Source::Common);
        }
    }
    out
}

/// The publisher folders a GOG or retail installer puts the game under, below a Program Files
/// folder or the system drive's root: GOG Galaxy's library, GOG's older default, and the
/// publishers of the retail editions. Only their children that say SpellForce are looked at.
const COMMON_PUBLISHER_DIRS: &[&str] = &[
    "GOG Galaxy\\Games",
    "GOG Games",
    "JoWooD",
    "JoWood",
    "THQ Nordic",
    "Nordic Games",
];

/// The roots [`COMMON_PUBLISHER_DIRS`] hang off on this machine (Program Files, both views, and
/// the system drive).
fn common_bases() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles(x86)", "ProgramFiles", "ProgramW6432"] {
        if let Some(dir) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            out.push(PathBuf::from(dir));
        }
    }
    if let Some(drive) = std::env::var_os("SystemDrive").filter(|v| !v.is_empty()) {
        // `Path::join` on `C:` gives `C:Steam`, a drive-relative path: join the drive root.
        let drive = drive.to_string_lossy();
        out.push(PathBuf::from(format!("{}\\", drive.trim_end_matches('\\'))));
    }
    out
}

/// The installs in the usual GOG/retail folders: the children of each publisher folder under
/// `bases` whose name contains `spellforce` and that are an install. Pure over the folders, so a
/// fixture can stand for a machine.
pub fn common_installs_in(bases: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for base in bases {
        for publisher in COMMON_PUBLISHER_DIRS {
            // The table writes nested folders with `\`; join them part by part so the path is a
            // nested one on every platform (a `\` is an ordinary name character off Windows).
            let dir = publisher
                .split('\\')
                .fold(base.clone(), |dir, part| dir.join(part));
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            let mut found: Vec<PathBuf> = entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .contains("spellforce")
                })
                .map(|entry| entry.path())
                .filter(|path| is_install(path))
                .collect();
            // A directory listing's order is the file system's: sort so the answer is stable.
            found.sort();
            out.extend(found);
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|p| seen.insert(normalise(p)));
    out
}

/// [`common_installs_in`] on this machine's Program Files folders and system drive. Empty off
/// Windows.
pub fn common_installs() -> Vec<PathBuf> {
    if cfg!(windows) {
        common_installs_in(&common_bases())
    } else {
        Vec::new()
    }
}

/// The first install [`candidates`] lists that really is one. The registry and the Steam
/// libraries are read only when no folder before them (the flag, the environment, the exe's own
/// folder, the settings file) is an install, so a self-contained copy never looks at the original.
pub fn locate(search: &Search) -> Option<Found> {
    let first = |list: Vec<Found>| {
        list.into_iter()
            .map(Found::resolved)
            .find(|found| is_install(&found.root))
    };
    first(candidates_in(search, true)).or_else(|| first(candidates(search)))
}

/// The install candidates that exist, in search order - the installer's list.
pub fn installs(search: &Search) -> Vec<Found> {
    candidates(search)
        .into_iter()
        .map(Found::resolved)
        .filter(|found| is_install(&found.root))
        .collect()
}

/// The folders that can hold the install when the exe stands in it: the exe's folder, its
/// `gamefiles_shard` child, the parent folder, and the parent's `gamefiles_shard` child.
fn beside_exe(dir: &Path) -> Vec<PathBuf> {
    // The game folder of an OpenForce folder comes first ([`GAME_FOLDER`]).
    let mut out = vec![dir.join(GAME_FOLDER), dir.to_path_buf()];
    out.push(dir.join("gamefiles_shard"));
    if let Some(parent) = dir.parent() {
        out.push(parent.to_path_buf());
        out.push(parent.join("gamefiles_shard"));
    }
    out
}

/// A path's identity for duplicate removal: absolute where the platform can say, lower case on
/// Windows (its file names are case-insensitive).
fn normalise(path: &Path) -> String {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = abs.to_string_lossy().replace('/', "\\");
    if cfg!(windows) {
        text.to_ascii_lowercase()
    } else {
        text
    }
}

// --- the settings file ---------------------------------------------------------------------

/// The text value of `key` (`Section.Key = "value"`) in the settings file at `path`. The
/// format is `sf_ui::Settings`' own: one `Name = value` per line, `#` starts a comment, a
/// quoted value is text. `None` when the file or the key is absent.
pub fn config_value(path: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    config_value_in(&text, key)
}

/// [`config_value`] over text (the parser, without a file).
pub fn config_value_in(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case(key) {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

// --- the update setting ---------------------------------------------------------------------

/// The settings key the launcher writes and the game reads: program updates install by
/// themselves after OpenForce quits (`Update.InstallAutomatically`, default on).
pub const AUTOMATIC_KEY: &str = "Update.InstallAutomatically";

/// Whether program updates install by themselves for the install in `install`: the setting in
/// the install's own `openforce.cfg`, on unless the line says `0`, `false`, `no` or `off`.
///
/// One reader for both sides: the launcher writes the line (and its checkbox shows it), and the
/// game's banner says what happens on quit (`SETUP-01-18-3`, `SETUP-01-18-4`). The file is the
/// one beside the programmes, because that is the copy the setup window's notice and the game
/// share; a per-user file of the older layout is not the updater's setting.
pub fn automatic_updates(install: &Path) -> bool {
    config_value(&config_file_beside(install), AUTOMATIC_KEY)
        .map(|text| {
            !matches!(
                text.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        })
        .unwrap_or(true)
}

// --- the curated game folder ---------------------------------------------------------------

/// The curated folder candidates in lookup order (whether or not they exist): the environment,
/// the settings file, the exe's folder, the install, then the player's per-user cache - unless
/// [`NO_PER_USER_GAMEDATA_ENV`] keeps the lookup on the install's own data.
pub fn gamedata_candidates(
    install: Option<&Path>,
    exe: Option<&Path>,
    config: Option<&Path>,
) -> Vec<PathBuf> {
    gamedata_candidates_with(install, exe, config, !no_per_user_gamedata())
}

/// Whether this launch must stay off the player's per-user curated folder
/// ([`NO_PER_USER_GAMEDATA_ENV`]).
pub fn no_per_user_gamedata() -> bool {
    std::env::var_os(NO_PER_USER_GAMEDATA_ENV).is_some_and(|v| !v.is_empty())
}

/// [`gamedata_candidates`] with the per-user cache named explicitly: the pure form a test reads,
/// so the environment is read once, in [`gamedata_candidates`].
fn gamedata_candidates_with(
    install: Option<&Path>,
    exe: Option<&Path>,
    config: Option<&Path>,
    per_user: bool,
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Some(env) = std::env::var_os(GAMEDATA_ENV).filter(|v| !v.is_empty()) {
        out.push(PathBuf::from(env));
    }
    if let Some(value) = config.and_then(|p| config_value(p, CONFIG_GAMEDATA_KEY)) {
        out.push(home::converted_in(Path::new(&value)));
    }
    // The setup writes the converted folders straight into the game folder (the exe's `sf1`, or
    // the exe's own folder in the older layout); the oldest layout's `gamedata` subfolder is still
    // accepted after it.
    let game = exe.map(|dir| dir.join(GAME_FOLDER));
    if let Some(dir) = game.filter(|dir| holds_converted(dir)) {
        out.push(dir);
    }
    for root in [exe, install].into_iter().flatten() {
        if holds_converted(root) {
            out.push(root.to_path_buf());
        }
        out.push(root.join(GAMEDATA_DIR));
    }
    if per_user {
        out.push(per_user_gamedata());
    }
    out
}

/// Whether `dir` itself holds the setup's converted output: the setup manifest or one of the
/// folders only the conversion makes (the original ships `texture/`, never `textures/`).
pub fn holds_converted(dir: &Path) -> bool {
    dir.join("openforce-setup.json").is_file()
        || ["textures", "textures_hd", "models_hd"]
            .iter()
            .any(|name| dir.join(name).is_dir())
}

/// The first curated folder that exists, in [`gamedata_candidates`] order.
pub fn gamedata(
    install: Option<&Path>,
    exe: Option<&Path>,
    config: Option<&Path>,
) -> Option<PathBuf> {
    gamedata_candidates(install, exe, config)
        .into_iter()
        .find(|p| p.is_dir())
}

/// The folder a conversion writes to: `OPENFORCE_GAMEDATA`, else the settings file's
/// `Game.Gamedata`, else the player's per-user cache (D15) - whether or not it exists yet. That
/// is what the setup programme offers in its path field; a folder beside the exe or the install
/// is a choice the player makes (and [`gamedata`] then finds it).
pub fn gamedata_root(config: Option<&Path>) -> PathBuf {
    if let Some(env) = std::env::var_os(GAMEDATA_ENV).filter(|v| !v.is_empty()) {
        return PathBuf::from(env);
    }
    if let Some(value) = config.and_then(|p| config_value(p, CONFIG_GAMEDATA_KEY)) {
        return home::converted_in(Path::new(&value));
    }
    per_user_gamedata()
}

/// The player's per-user cache: `%LOCALAPPDATA%\OpenForce\gamedata` on Windows,
/// `$XDG_DATA_HOME/OpenForce/gamedata` (`~/.local/share/...`) elsewhere.
pub fn per_user_gamedata() -> PathBuf {
    per_user_data_dir().join(GAMEDATA_DIR)
}

/// The player's per-user data folder: `%LOCALAPPDATA%\OpenForce` on Windows,
/// `$XDG_DATA_HOME/OpenForce` (`~/.local/share/OpenForce`) elsewhere. The curated game folder and
/// the tuning file live under it, and it is where the game log falls back to when the openforce
/// folder beside the exe cannot be written ([`logs_dir`]).
pub fn per_user_data_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(local).join("OpenForce");
    }
    if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(data).join("OpenForce");
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".local").join("share").join("OpenForce")
}

/// The environment variable that names the folder of the game logs (a lane's or a test's own;
/// the game always writes there when it is set).
pub const LOG_DIR_ENV: &str = "OPENFORCE_LOG_DIR";
/// The game logs' folder name.
pub const LOGS_DIR: &str = "logs";

/// Where the game's log and crash files go ([`logs_dir_in`] with this machine's environment).
///
/// **The openforce folder** - `sf1\logs` beside `openforce.exe` ([`game_home`]) - is the
/// default, as the original writes its `Log.txt` into its own data folder (`ROBUST-01-01`, owner
/// row 2026-11-25: "game logs should be saved to the openforce folder, not local appdata").
/// `OPENFORCE_LOG_DIR` names one outright and is never probed. The per-user
/// `%LOCALAPPDATA%\OpenForce\logs` is only the fallback, used when the openforce folder cannot be
/// written (a copy under `Program Files` without the rights, a read-only medium); [`writable_dir`]
/// answers that with a created probe file, so a read-only `/logs` is told apart from a missing one.
pub fn logs_dir(exe_dir: Option<&Path>) -> PathBuf {
    let env = std::env::var_os(LOG_DIR_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let user = per_user_data_dir();
    // A package's own folder is never written into, even where it happens to be writable.
    let home = exe_dir.filter(|dir| !is_package_dir(dir)).map(game_home);
    let exe_dir = home.as_deref();
    let preferred = logs_dir_in(exe_dir, env.as_deref(), &user);
    let writable = env.is_none() && preferred != user.join(LOGS_DIR) && writable_dir(&preferred);
    logs_dir_with(exe_dir, env.as_deref(), &user, writable)
}

/// [`logs_dir`]'s decision with the writability answer handed in (the tests' seam): a named folder
/// (`env`) and the per-user folder always stand; the exe's folder stands when `writable`, else the
/// per-user folder is the fallback.
pub fn logs_dir_with(
    exe_dir: Option<&Path>,
    env: Option<&Path>,
    user: &Path,
    writable: bool,
) -> PathBuf {
    let preferred = logs_dir_in(exe_dir, env, user);
    let per_user = user.join(LOGS_DIR);
    if env.is_some() || preferred == per_user || writable {
        preferred
    } else {
        per_user
    }
}

/// Whether `dir` can take a new file: it is created when missing, then a probe file is written
/// and removed (an existing read-only folder answers `false`, a missing parent that cannot be
/// made answers `false` too).
pub fn writable_dir(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".openforce-write-{}.tmp", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// The folder of the game logs: `env` (`OPENFORCE_LOG_DIR`) when given; else `<exe dir>\logs` -
/// the openforce folder the copy runs from; else `logs` in the per-user data folder `user`. Pure:
/// the writability fallback around it is [`logs_dir`]'s probe.
pub fn logs_dir_in(exe_dir: Option<&Path>, env: Option<&Path>, user: &Path) -> PathBuf {
    if let Some(dir) = env {
        return dir.to_path_buf();
    }
    if let Some(exe) = exe_dir {
        return exe.join(LOGS_DIR);
    }
    user.join(LOGS_DIR)
}

// --- Steam ---------------------------------------------------------------------------------

/// The text after a VDF key on one line: `"path"    "D:\\Games\\Steam"` -> the unescaped value.
/// The reader accepts tabs, spaces or an `=`, because Valve has shipped all three separators.
fn vdf_value(line: &str, key: &str) -> Option<String> {
    let line = line.trim();
    let rest = line.strip_prefix('"')?.strip_prefix(key)?;
    let rest = rest.strip_prefix('"')?;
    let rest = rest.trim_start().strip_prefix(['\t', ' ']).unwrap_or(rest);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('"')?.strip_suffix('"')?;
    Some(unescape_vdf(rest))
}

/// `\\` -> `\`, `\"` -> `"`; every other escaped character stands for itself.
fn unescape_vdf(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// Every value a VDF file gives `key` (a `libraryfolders.vdf` has one `path` per library, in
/// any VDF nesting).
pub fn vdf_values(text: &str, key: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| vdf_value(line, key))
        .collect()
}

/// A `libraryfolders.vdf`'s library paths.
pub fn library_folders(text: &str) -> Vec<PathBuf> {
    vdf_values(text, "path")
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

/// The Steam roots the platform knows: the Windows registry's `SteamPath`, the usual folders of
/// all three systems, and the Flatpak Steam's data folder. Duplicates removed, in that order.
pub fn steam_roots() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |path: PathBuf| {
        let key = normalise(&path);
        if !out.iter().any(|p| normalise(p) == key) {
            out.push(path);
        }
    };
    for path in registry_steam_roots() {
        push(path);
    }
    if cfg!(windows) {
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(dir) = std::env::var_os(var).filter(|v| !v.is_empty()) {
                push(PathBuf::from(dir).join("Steam"));
            }
        }
        if let Some(drive) = std::env::var_os("SystemDrive").filter(|v| !v.is_empty()) {
            // `Path::join` on `C:` gives `C:Steam`, a drive-relative path: join the drive root.
            let drive = drive.to_string_lossy();
            push(PathBuf::from(format!(
                "{}\\Steam",
                drive.trim_end_matches('\\')
            )));
        }
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let home = PathBuf::from(home);
        push(home.join(".steam").join("steam"));
        push(home.join(".local").join("share").join("Steam"));
        push(
            home.join("Library")
                .join("Application Support")
                .join("Steam"),
        );
        push(
            home.join(".var")
                .join("app")
                .join("com.valvesoftware.Steam")
                .join("data")
                .join("Steam"),
        );
    }
    out
}

/// The library folders of `roots`: each root itself when it has `steamapps/`, and every `path`
/// its `steamapps/libraryfolders.vdf` names.
pub fn steam_libraries(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |path: PathBuf| {
        if path.join("steamapps").is_dir() {
            let key = normalise(&path);
            if !out.iter().any(|p| normalise(p) == key) {
                out.push(path);
            }
        }
    };
    for root in roots {
        push(root.clone());
        let vdf = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(&vdf) {
            for path in library_folders(&text) {
                push(path);
            }
        }
    }
    out
}

/// The install folders in `libraries`: the `installdir` of `steamapps/appmanifest_<id>.acf`
/// when `app_id` is known, else every `steamapps/common/*` folder that looks like the game.
pub fn steam_installs(libraries: &[PathBuf], app_id: Option<u32>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for library in libraries {
        let apps = library.join("steamapps");
        if let Some(id) = app_id {
            let manifest = apps.join(format!("appmanifest_{id}.acf"));
            if let Some(dir) = std::fs::read_to_string(&manifest)
                .ok()
                .as_deref()
                .and_then(installdir)
            {
                out.push(apps.join("common").join(dir));
            }
        }
        // A manifest whose id we did not know: the install directory names the game.
        let Ok(entries) = std::fs::read_dir(&apps) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("appmanifest_") || !name.ends_with(".acf") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            if let Some(dir) = installdir(&text) {
                // The game this programme supports is the **Platinum Edition**: another SpellForce
                // title (Conquest of Eo, for one) sits in the same library and must not be offered
                // as a candidate. An id the caller already knows is accepted as it is.
                if dir.to_ascii_lowercase().contains("spellforce platinum")
                    || app_id.is_some_and(|id| {
                        name.trim_start_matches("appmanifest_")
                            .trim_end_matches(".acf")
                            == id.to_string()
                    })
                {
                    out.push(apps.join("common").join(dir));
                }
            }
        }
        if app_id.is_none() {
            if let Ok(entries) = std::fs::read_dir(apps.join("common")) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if is_install(&path) {
                        out.push(path);
                    }
                }
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|p| seen.insert(normalise(p)));
    out
}

/// An `appmanifest_*.acf`'s `installdir` value.
pub fn installdir(text: &str) -> Option<String> {
    vdf_values(text, "installdir").into_iter().next()
}

/// The app id an `appmanifest_*.acf` file's name carries.
pub fn manifest_app_id_file(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    let rest = name.strip_prefix("appmanifest_")?.strip_suffix(".acf")?;
    rest.parse().ok()
}

/// The manifest in `library` whose `installdir` contains `needle` (case-insensitive), and its
/// app id.
pub fn manifest_app_id(library: &Path, needle: &str) -> Option<u32> {
    let apps = library.join("steamapps");
    let entries = std::fs::read_dir(&apps).ok()?;
    let needle = needle.to_ascii_lowercase();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(id) = manifest_app_id_file(&path) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if installdir(&text).is_some_and(|dir| dir.to_ascii_lowercase().contains(&needle)) {
            return Some(id);
        }
    }
    None
}

/// The Steam app id an install carries in its own files: the installer script Steam shipped is
/// `<appid>_install.vdf`, and a re-release may carry `steam_appid.txt`. `None` when the install
/// carries neither - the caller then finds the library by folder name.
pub fn steam_app_id(install: &Path) -> Option<u32> {
    let appid_txt = install.join("steam_appid.txt");
    if let Ok(text) = std::fs::read_to_string(&appid_txt) {
        if let Some(id) = text
            .trim()
            .lines()
            .next()
            .and_then(|l| l.trim().parse().ok())
        {
            return Some(id);
        }
    }
    let entries = std::fs::read_dir(install).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy().to_ascii_lowercase();
        if let Some(stem) = name.strip_suffix("_install.vdf") {
            if let Ok(id) = stem.parse() {
                return Some(id);
            }
        }
    }
    None
}

// --- the registry --------------------------------------------------------------------------

/// The install folders the registry names: Steam's own roots, and the game's install keys that
/// the shipped `39540_install.vdf` writes. Empty off Windows, and where nothing is recorded.
pub fn registry_installs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for value in registry_values(INSTALL_KEYS, true) {
        let root = PathBuf::from(value.trim_end_matches(['\\', '/']));
        // The same key is read from both registry views and both hives.
        if !out.iter().any(|known| normalise(known) == normalise(&root)) {
            out.push(root);
        }
    }
    out
}

/// The install keys and the value that names the install root. The first four are the retail and
/// Diamond install scripts' own (the shipped `GameData/gamefiles_shard/39540_install.vdf`: the
/// value ends in a backslash). The last two are GOG's: GOG Galaxy and the offline installer keep
/// every game at `SOFTWARE\GOG.com\Games\<product id>` with the folder in `path` (the pattern GOG's
/// own tools and the community relocators read; `WOW6432Node` is the 32-bit view every GOG game is
/// written to on a 64-bit system). SpellForce Platinum's product id is 1207658719 (the GOG
/// catalogue's page for it); a GOG install in another folder is found by this key, by the
/// usual-folder search (`common_installs`) or by `--install`.
const INSTALL_KEYS: &[(&str, &str)] = &[
    ("Software\\JoWood\\SpellForce Platinum", "Install"),
    (
        "Software\\WOW6432Node\\JoWood\\SpellForce Platinum",
        "Install",
    ),
    (
        "Software\\JoWooD\\Spellforce - Diamond Edition",
        "InstallPath",
    ),
    (
        "Software\\WOW6432Node\\JoWooD\\Spellforce - Diamond Edition",
        "InstallPath",
    ),
    ("Software\\GOG.com\\Games\\1207658719", "path"),
    ("Software\\WOW6432Node\\GOG.com\\Games\\1207658719", "path"),
];

/// Steam's own installation roots from the registry (`SteamPath` in the user key, `InstallPath`
/// in the machine key, both views of it).
fn registry_steam_roots() -> Vec<PathBuf> {
    registry_values(
        &[
            ("Software\\Valve\\Steam", "SteamPath"),
            ("Software\\WOW6432Node\\Valve\\Steam", "SteamPath"),
            ("Software\\Valve\\Steam", "InstallPath"),
            ("Software\\WOW6432Node\\Valve\\Steam", "InstallPath"),
        ],
        true,
    )
    .into_iter()
    .map(PathBuf::from)
    .collect()
}

/// Read string values from both the user's and the machine's registry, trying each 32- and
/// 64-bit view (an old installer writes the 32-bit view on a 64-bit system). Off Windows this is
/// always empty.
#[cfg(windows)]
fn registry_values(keys: &[(&str, &str)], _machine_too: bool) -> Vec<String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY,
        RRF_SUBKEY_WOW6464KEY,
    };

    fn wide(text: &str) -> Vec<u16> {
        OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    let mut out = Vec::new();
    for (subkey, value) in keys {
        let (subkey, value) = (wide(subkey), wide(value));
        for hkey in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for view in [RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY] {
                let mut buffer = [0u16; 1024];
                let mut bytes = u32::try_from(buffer.len() * 2).unwrap_or(2048);
                // SAFETY: the key and value names are NUL-terminated, the buffer is ours and its
                // byte length is passed in `bytes`; RegGetValueW writes at most that many bytes.
                let status = unsafe {
                    RegGetValueW(
                        hkey,
                        subkey.as_ptr(),
                        value.as_ptr(),
                        RRF_RT_REG_SZ | view,
                        std::ptr::null_mut(),
                        buffer.as_mut_ptr().cast(),
                        &mut bytes,
                    )
                };
                if status != 0 {
                    continue;
                }
                let len = (bytes as usize / 2).saturating_sub(1).min(buffer.len());
                let text = String::from_utf16_lossy(buffer.get(..len).unwrap_or(&[]));
                if !text.trim().is_empty() {
                    out.push(text);
                }
            }
        }
    }
    out
}

#[cfg(not(windows))]
fn registry_values(_keys: &[(&str, &str)], _machine_too: bool) -> Vec<String> {
    Vec::new()
}

// --- the update marker -----------------------------------------------------------------------

/// The folder the updater writes under the game folder: `updates/`.
pub const UPDATES_DIR: &str = "updates";
/// The marker a background check leaves when a newer release exists
/// (`<game folder>/updates/pending.json`). The game (the banner) and the launcher (the Play
/// screen, the apply) both read this one file.
pub const PENDING_FILE: &str = "pending.json";
/// The record of the last check (`<install>/updates/checked.json`, written by whichever program
/// asked the feed), so an install's starts ask at most once per [`CHECK_PERIOD_SECS`]. It is keyed
/// on the **install** - the folder the programmes are in - and not on the marker's folder: an
/// install whose converted game folder is elsewhere (the old `<install>\gamedata` layout, the
/// per-user cache) has one record for both programs, while the marker stays where the game reads
/// it (`SETUP-01-18-2`).
pub const CHECK_FILE: &str = "checked.json";
/// How often a start asks for the latest release.
pub const CHECK_PERIOD_SECS: u64 = 12 * 60 * 60;

/// A setup stage a release lists as changed. The launcher shows it with its size and downloads
/// none of them by itself (owner 2026-11-28: stage downloads are manual only).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageAsset {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: u64,
    /// Empty when the release names the stage but ships no file for it (a stage the setup
    /// re-runs from the original installation).
    #[serde(default)]
    pub url: String,
}

/// The pending update a check found, as both programs read it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpdate {
    /// The marker's own format (1).
    #[serde(default)]
    pub format: u32,
    /// The release tag (`v0.2.0`).
    #[serde(default)]
    pub tag: String,
    /// The program zip's file name (`openforce-v0.2.0-windows-x86_64.zip`).
    #[serde(default)]
    pub asset: String,
    /// The program zip's download URL.
    #[serde(default)]
    pub url: String,
    /// The size the release lists for the zip.
    #[serde(default)]
    pub size: u64,
    /// The zip's SHA-256, lower-case hex, from the release's `SHA256SUMS`.
    #[serde(default)]
    pub sha256: String,
    /// The `SHA256SUMS` download URL, read again at the apply.
    #[serde(default)]
    pub sums_url: String,
    /// The release feed the marker came from (the apply re-reads it).
    #[serde(default)]
    pub feed: String,
    /// When the check ran, Unix seconds.
    #[serde(default)]
    pub checked_at: u64,
    /// The setup stages the release lists as changed; none is ever downloaded by itself.
    #[serde(default)]
    pub stages: Vec<StageAsset>,
    /// The last apply's failure. The marker stays (the launcher shows it and offers a retry).
    #[serde(default)]
    pub error: String,
}

/// The record of the last check.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastCheck {
    /// Unix seconds.
    #[serde(default)]
    pub at: u64,
    /// The tag the feed named (empty on a failed or unreadable check).
    #[serde(default)]
    pub tag: String,
}

/// The marker format [`PendingUpdate::format`] holds.
pub const PENDING_FORMAT: u32 = 1;

/// The updater's folder under `root` (`<root>/updates`).
pub fn updates_dir(root: &Path) -> PathBuf {
    root.join(UPDATES_DIR)
}

/// `<root>/updates/pending.json`.
pub fn pending_path(root: &Path) -> PathBuf {
    updates_dir(root).join(PENDING_FILE)
}

/// `<install>/updates/checked.json`: the 12 h record, which belongs to the install (`install` is
/// the folder the programmes are in, not the marker's folder).
pub fn check_path(install: &Path) -> PathBuf {
    updates_dir(install).join(CHECK_FILE)
}

/// Write a JSON document through a temporary file, so a reader never sees half a file.
fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let Some(dir) = path.parent() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "no parent folder",
        ));
    };
    std::fs::create_dir_all(dir)?;
    // The writer's own temporary name: the game's check and the launcher's may run at once.
    let temp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path)
}

/// The pending marker in `root`, when it is readable and names a tag.
pub fn read_pending(root: &Path) -> Option<PendingUpdate> {
    let text = std::fs::read_to_string(pending_path(root)).ok()?;
    let pending: PendingUpdate = serde_json::from_str(&text).ok()?;
    (!pending.tag.trim().is_empty()).then_some(pending)
}

/// Write the pending marker.
pub fn write_pending(root: &Path, pending: &PendingUpdate) -> std::io::Result<()> {
    let mut pending = pending.clone();
    pending.format = PENDING_FORMAT;
    write_json(&pending_path(root), &pending)
}

/// Remove the pending marker (an applied update, or a release that is no longer newer).
pub fn remove_pending(root: &Path) {
    let _ = std::fs::remove_file(pending_path(root));
}

/// The 12 h record of the install in `install` (the folder its programmes are in).
pub fn read_last_check(install: &Path) -> Option<LastCheck> {
    let text = std::fs::read_to_string(check_path(install)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Record a check of the install in `install` (the attempt, whether it found anything or failed).
pub fn write_last_check(install: &Path, at: u64, tag: &str) -> std::io::Result<()> {
    write_json(
        &check_path(install),
        &LastCheck {
            at,
            tag: tag.to_string(),
        },
    )
}

/// Whether a start of the install in `install` may ask the feed: no readable record, or the last
/// attempt is older than `period`. `install` is the folder the programmes are in (the game passes
/// its exe's folder, the launcher its install folder), never the marker's folder. A record from
/// the future (a clock that moved back) counts as due, so a player is never locked out of updates
/// by a wrong clock.
pub fn check_due_in(install: &Path, now: u64, period: u64) -> bool {
    match read_last_check(install) {
        None => true,
        Some(last) => {
            last.at == 0
                || last.at > now.saturating_add(300)
                || now >= last.at.saturating_add(period)
        }
    }
}

/// [`check_due_in`] with [`CHECK_PERIOD_SECS`].
pub fn check_due(install: &Path, now: u64) -> bool {
    check_due_in(install, now, CHECK_PERIOD_SECS)
}

/// Unix seconds now (0 when the clock is before the epoch; a marker is still readable).
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The folders a reader looks in for the marker, in order: the game-data folder (where the setup
/// writes, `OPENFORCE_GAMEDATA` in the game), then the exe's own folder. Both are the install root
/// in the current layout; an older install's converted folder may be elsewhere.
pub fn pending_roots(gamedata: Option<&Path>, exe: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for root in [gamedata, exe].into_iter().flatten() {
        if !out.iter().any(|seen| seen == root) {
            out.push(root.to_path_buf());
        }
    }
    out
}

/// The marker and the folder it was read from, the first of [`pending_roots`] that holds one.
pub fn find_pending(
    gamedata: Option<&Path>,
    exe: Option<&Path>,
) -> Option<(PathBuf, PendingUpdate)> {
    pending_roots(gamedata, exe)
        .into_iter()
        .find_map(|root| read_pending(&root).map(|pending| (root, pending)))
}

#[cfg(test)]
mod tests;

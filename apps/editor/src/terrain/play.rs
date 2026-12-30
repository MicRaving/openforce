// SPDX-License-Identifier: GPL-3.0-or-later
//! Play-in-game: launch the game on the saved map, and kill the instance the editor launched
//! before.
//!
//! # What it launches
//!
//! The game binary the editor was built beside (`openforce.exe`/`spellforce.exe` in the same
//! directory as the editor, or `target/<profile>/` above it), with the game's own start-map
//! command, which runs the full game on a map without its menus:
//!
//! ```text
//! openforce --start-map <saved map> [--install <install>]
//! ```
//!
//! `--start-map` is the game's own map start (`apps/openforce/src/shell/loading.rs`,
//! `Shell::start_full_game`): the loading screen, the world, the map's Lua scripts bound to the
//! script API, the HUD and the in-game menu - the same start a campaign or free-game start runs,
//! with the default avatar. The map is loaded by path, so the map the editor saved is the map the
//! game loads - no override, no copy into the install. The install is passed when the editor knows
//! one (`SPELLFORCE_INSTALL`), because the saved map lives in the project folder, not beside the
//! install's `gamefiles_shard`.
//!
//! (`openforce play --map` remains the developer's minimal live view: no script host, no HUD.)
//!
//! # The mod the project is
//!
//! A project's folder **is** its mod folder (`docs/MODS.md` §3a: `sfmod.json`, `data/`, `script/`,
//! `texture/`). When the editor knows that folder ([`Play::set_mod_folder`]), a launch writes a
//! scratch mount root — `<temp>/openforce-play-mounts/<mod id>/mods.json` naming the folder by
//! absolute path — and starts the game with **`OPENFORCE_MODS_ROOT`** pointing at it. The game
//! reads that root for its mod set (`sf_mod::runtime::mods_root`), so Play shows the project's
//! database overlays and assets, not only its saved map.
//!
//! # One instance
//!
//! The editor keeps the child it started. A second Play kills the first (and waits for it), so a
//! modeller never has two games reading the same map and never has to hunt for a stray window.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// The game programs the editor looks for beside itself, by stem, in order.
pub const GAME_STEMS: [&str; 2] = ["openforce", "spellforce"];
/// When set, the launched game's own messages (its stderr) are written into this file, so a
/// scripted run can show that the game loaded the map (`play.report`); unset, they are dropped.
pub const PLAY_LOG_ENV: &str = "OPENFORCE_EDITOR_PLAY_LOG";
/// The line of the game's messages that says a map loaded: how many figures stood on it and where
/// the hero starts (the full game's `loaded <map>: N figures placed, hero is figure H`; the
/// developer's `play --map` prints `N figures placed from the map` too).
pub const LOADED_MARK: &str = "figures placed";
/// The folder under the temp directory that holds a launch's scratch mount root.
pub const MOUNT_ROOT_DIR: &str = "openforce-play-mounts";
/// The file the game reads its enabled mods from (`docs/MODS.md` §3a).
pub const MODS_FILE: &str = "mods.json";

/// How a launch went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    /// The game binary.
    pub exe: PathBuf,
    /// The map it was given.
    pub map: PathBuf,
    /// The child's process id, for the log.
    pub pid: u32,
}

/// How a launch of the game itself (its campaign or free-game menu) went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellLaunch {
    /// The game binary.
    pub exe: PathBuf,
    /// The child's process id, for the log.
    pub pid: u32,
}

/// The game the editor launches, and the instance it started.
#[derive(Default)]
pub struct Play {
    child: Option<Child>,
    /// The last launch, for the panel.
    pub last: Option<Launch>,
    /// The last failure, for the panel.
    pub error: Option<String>,
    /// The project's mod folder, when the editor has a project (`set_mod_folder`).
    mod_folder: Option<PathBuf>,
}

impl Play {
    /// The game's file name on this platform (`.exe` on Windows only), by stem.
    pub fn game_programs() -> Vec<String> {
        GAME_STEMS
            .iter()
            .map(|stem| sf_install::program_file(stem))
            .collect()
    }

    /// The game binary: beside the editor, else the build directory above it.
    pub fn game_exe() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        for name in Self::game_programs() {
            let beside = dir.join(name);
            if beside.is_file() {
                return Some(beside);
            }
        }
        // `target/<profile>/editor` -> `target/<profile>/openforce` is the same
        // directory; a `debug`/`release` editor launched from `target/` finds the game above.
        let mut up = dir.to_path_buf();
        for _ in 0..2 {
            up = up.parent()?.to_path_buf();
            for name in Self::game_programs() {
                let candidate = up.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    /// Name the project's mod folder: the folder a launch loads the game from besides the map.
    /// `None` (a project without a folder yet) plays the plain install.
    ///
    /// The shell sets it from the project's folder before every launch.
    pub fn set_mod_folder(&mut self, folder: Option<PathBuf>) {
        self.mod_folder = folder;
    }

    /// The mod folder a launch would load, for the panel.
    pub fn mod_folder(&self) -> Option<&Path> {
        self.mod_folder.as_deref()
    }

    /// The id a mod folder loads under, from its `sfmod.json` (else its name, when that is a
    /// plain mod id — the editor's project validation keeps ids plain, `project.rs`).
    pub fn mod_id(folder: &Path) -> Option<String> {
        match sf_mod::ModManifest::load(folder) {
            Ok(Some(manifest)) => Some(manifest.id),
            Ok(None) => folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| sf_mod::is_plain_id(n)),
            Err(_) => None,
        }
    }

    /// Write the scratch mount root a launch points the game at: a `mods.json` naming `mod_dir`
    /// by absolute path (`docs/MODS.md` §3a's format), one folder per id under the temp
    /// directory. The game reads it through `OPENFORCE_MODS_ROOT`.
    pub fn mount_root_for(mod_dir: &Path) -> Result<PathBuf, String> {
        // Absolute without canonicalising: on Windows `canonicalize` returns the `\\?\` form,
        // which is not a path a mod list should name.
        let folder = if mod_dir.is_absolute() {
            mod_dir.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|e| format!("no working directory: {e}"))?
                .join(mod_dir)
        };
        if !folder.is_dir() {
            return Err(format!("{}: not a folder", mod_dir.display()));
        }
        let id = Self::mod_id(&folder).ok_or_else(|| {
            format!(
                "{}: no sfmod.json and no plain folder name, so the game cannot load it as a mod",
                mod_dir.display()
            )
        })?;
        let root = std::env::temp_dir().join(MOUNT_ROOT_DIR).join(&id);
        std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
        let path = folder.to_string_lossy().replace('\\', "/");
        let text = format!(
            "{{\n  \"mods\": [\n    {{ \"id\": \"{}\", \"path\": \"{}\" }}\n  ]\n}}\n",
            json_escape(&id),
            json_escape(&path)
        );
        let file = root.join(MODS_FILE);
        std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(root)
    }

    /// The launched game's line that says the map loaded, from the log a scripted run asked for
    /// ([`PLAY_LOG_ENV`]); empty while there is none.
    pub fn report() -> String {
        let Some(path) = std::env::var_os(PLAY_LOG_ENV).filter(|v| !v.is_empty()) else {
            return String::new();
        };
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| {
                text.lines()
                    .find(|line| line.contains(LOADED_MARK))
                    .map(str::to_string)
            })
            .unwrap_or_default()
    }

    /// Whether a launched game is still running (and reaps it when it has exited).
    pub fn running(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return false;
        };
        match child.try_wait() {
            Ok(Some(_)) => {
                self.child = None;
                false
            }
            Ok(None) => true,
            Err(_) => {
                self.child = None;
                false
            }
        }
    }

    /// Kill the instance the editor launched, if any, and wait for it.
    pub fn kill(&mut self) -> bool {
        let Some(mut child) = self.child.take() else {
            return false;
        };
        let _ = child.kill();
        let _ = child.wait();
        true
    }

    /// Launch the game on `map`, killing the previous instance first. With a mod folder set
    /// ([`Play::set_mod_folder`]) the game starts with `OPENFORCE_MODS_ROOT` at the scratch mount
    /// root that names it, so the project's database and assets are what it loads.
    pub fn launch(&mut self, map: &Path, install: Option<&Path>) -> Result<Launch, String> {
        if !map.is_file() {
            return Err(format!("{}: no such map (save it first)", map.display()));
        }
        let exe = Self::game_exe().ok_or_else(|| {
            format!(
                "no game binary beside the editor (looked for {})",
                Self::game_programs().join(", ")
            )
        })?;
        // The mount root is written before the first process starts: a broken folder is refused
        // here, never played as the plain install by accident.
        let mount_root = match self.mod_folder() {
            Some(folder) => Some(Self::mount_root_for(folder)?),
            None => None,
        };
        self.kill();
        let mut command = Command::new(&exe);
        command
            .arg("--start-map")
            .arg(map)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log_target());
        if let Some(install) = install {
            command.arg("--install").arg(install);
        }
        if let Some(root) = &mount_root {
            command.env("OPENFORCE_MODS_ROOT", root);
        }
        // The project's playback reads its own settings file, never the player's (`%APPDATA%` is
        // read-only for the editor's launches, AGENTS.md's settings rule).
        command.arg("--config").arg(Self::config_for(&exe));
        let child = command
            .spawn()
            .map_err(|e| format!("{}: {e}", exe.display()))?;
        let launch = Launch {
            exe,
            map: map.to_path_buf(),
            pid: child.id(),
        };
        self.child = Some(child);
        self.last = Some(launch.clone());
        self.error = None;
        Ok(launch)
    }

    /// Launch the game itself, at its campaign or free-game menu (UX-22): no map on the command
    /// line, the project's mod mounted. The player picks the game in the menu.
    pub fn launch_shell(&mut self, install: Option<&Path>) -> Result<ShellLaunch, String> {
        let exe = Self::game_exe().ok_or_else(|| {
            format!(
                "no game binary beside the editor (looked for {})",
                Self::game_programs().join(", ")
            )
        })?;
        let mount_root = match self.mod_folder() {
            Some(folder) => Some(Self::mount_root_for(folder)?),
            None => None,
        };
        self.kill();
        let mut command = Command::new(&exe);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(install) = install {
            command.arg("--install").arg(install);
        }
        if let Some(root) = &mount_root {
            command.env("OPENFORCE_MODS_ROOT", root);
        }
        let child = command
            .spawn()
            .map_err(|e| format!("{}: {e}", exe.display()))?;
        let launch = ShellLaunch {
            exe,
            pid: child.id(),
        };
        self.child = Some(child);
        self.error = None;
        Ok(launch)
    }

    /// The command line a launch of the game itself would run, for the log and the tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn shell_command_line(install: Option<&Path>, mount_root: Option<&Path>) -> String {
        let mut line = String::new();
        if let Some(root) = mount_root {
            line.push_str(&format!("OPENFORCE_MODS_ROOT={} ", root.display()));
        }
        line.push_str("openforce");
        if let Some(install) = install {
            line.push_str(&format!(" --install {}", install.display()));
        }
        line
    }

    /// Launch the game's free game on a map stem (`--freegame STEM`, EDT-04's "try on a skirmish
    /// map"): the free game starts on that map with the ready-made hero, so the faction the
    /// editor wrote into the map's seat is in play. With a mod folder set the project is mounted
    /// (`OPENFORCE_MODS_ROOT`), which is also the folder the free-game list reads the mod's
    /// `map/lanfreegame` from.
    pub fn launch_free_game(
        &mut self,
        stem: &str,
        install: Option<&Path>,
    ) -> Result<Launch, String> {
        let exe = Self::game_exe().ok_or_else(|| {
            format!(
                "no game binary beside the editor (looked for {})",
                Self::game_programs().join(", ")
            )
        })?;
        let mount_root = match self.mod_folder() {
            Some(folder) => Some(Self::mount_root_for(folder)?),
            None => None,
        };
        self.kill();
        let mut command = Command::new(&exe);
        command
            .arg("--freegame")
            .arg(stem)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(install) = install {
            command.arg("--install").arg(install);
        }
        if let Some(root) = &mount_root {
            command.env("OPENFORCE_MODS_ROOT", root);
        }
        command.arg("--config").arg(Self::config_for(&exe));
        let child = command
            .spawn()
            .map_err(|e| format!("{}: {e}", exe.display()))?;
        // The launch's own map is the mod's copy: name it for the panel, the game finds it in its
        // free-game list by the stem.
        let map = self
            .mod_folder()
            .map(|folder| folder.join("map/lanfreegame").join(format!("{stem}.map")))
            .unwrap_or_else(|| PathBuf::from(stem));
        let launch = Launch {
            exe,
            map,
            pid: child.id(),
        };
        self.child = Some(child);
        self.last = Some(launch.clone());
        self.error = None;
        Ok(launch)
    }

    /// The settings file an editor launch reads and writes: beside the mount root under the temp
    /// folder, never the player's own (`%APPDATA%\OpenForce`).
    pub fn config_for(exe: &Path) -> PathBuf {
        let stem = exe
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "openforce".to_string());
        let dir = std::env::temp_dir()
            .join(MOUNT_ROOT_DIR)
            .join(format!("{stem}-editor"));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("openforce.cfg")
    }

    /// The command line a launch would run, for the log and the tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn command_line(map: &Path, install: Option<&Path>, mount_root: Option<&Path>) -> String {
        let mut line = String::new();
        if let Some(root) = mount_root {
            line.push_str(&format!("OPENFORCE_MODS_ROOT={} ", root.display()));
        }
        line.push_str(&format!("--start-map {}", map.display()));
        if let Some(install) = install {
            line.push_str(&format!(" --install {}", install.display()));
        }
        line
    }
}

/// Where a launched game's messages go: the file a scripted run named, else nowhere.
fn log_target() -> Stdio {
    std::env::var_os(PLAY_LOG_ENV)
        .filter(|v| !v.is_empty())
        .and_then(|path| std::fs::File::create(path).ok())
        .map_or_else(Stdio::null, Stdio::from)
}

/// Quote a string for the `mods.json` a launch writes (the id is a plain name; the path is a
/// Windows path already turned into forward slashes).
fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

impl Drop for Play {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_names_the_map_and_the_install() {
        let line = Play::command_line(Path::new("out/my.map"), Some(Path::new("inst")), None);
        assert_eq!(line, "--start-map out/my.map --install inst");
        let line = Play::command_line(Path::new("out/my.map"), None, None);
        assert_eq!(line, "--start-map out/my.map");
        let line = Play::command_line(
            Path::new("out/my.map"),
            None,
            Some(Path::new("C:/tmp/openforce-play-mounts/demo")),
        );
        assert_eq!(
            line,
            "OPENFORCE_MODS_ROOT=C:/tmp/openforce-play-mounts/demo --start-map out/my.map"
        );
        // The mark a launch reports is the full game's loaded line (and the developer's view's).
        assert!("spellforce: loaded map: 3 figures placed, hero is figure 7".contains(LOADED_MARK));
        assert!(
            "spellforce: 3 figures placed from the map; hero is figure 7".contains(LOADED_MARK)
        );
        // UX-22: the campaign/free-game launch names no map, only the install and the mount.
        assert_eq!(
            Play::shell_command_line(Some(Path::new("inst")), None),
            "openforce --install inst"
        );
        assert_eq!(
            Play::shell_command_line(None, Some(Path::new("C:/tmp/mods/demo"))),
            "OPENFORCE_MODS_ROOT=C:/tmp/mods/demo openforce"
        );
    }

    /// A mod folder becomes a scratch mount root whose `mods.json` names it by absolute path —
    /// the file the game reads when `OPENFORCE_MODS_ROOT` points at it (`docs/MODS.md` §3a).
    #[test]
    fn a_mod_folder_becomes_a_mount_root_naming_it() {
        let dir = std::env::temp_dir().join(format!("openforce-play-mod-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("sfmod.json"),
            br#"{ "id": "demo_mod", "version": "1.0" }"#,
        )
        .unwrap();
        let root = Play::mount_root_for(&dir).unwrap();
        assert_eq!(
            root,
            std::env::temp_dir().join(MOUNT_ROOT_DIR).join("demo_mod")
        );
        let text = std::fs::read_to_string(root.join(MODS_FILE)).unwrap();
        assert!(text.contains("\"id\": \"demo_mod\""), "{text}");
        assert!(text.contains("demo_mod"), "{text}");
        // The path is absolute and uses forward slashes (JSON-safe on Windows).
        assert!(!text.contains("\\\\"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A folder with no manifest still loads under its own name when that name is a plain mod
    /// id; one that is not is refused rather than silently played.
    #[test]
    fn a_folder_without_a_manifest_uses_its_plain_name() {
        let base =
            std::env::temp_dir().join(format!("openforce-play-noman-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let plain = base.join("plain_mod");
        std::fs::create_dir_all(&plain).unwrap();
        let root = Play::mount_root_for(&plain).unwrap();
        assert_eq!(root.file_name().and_then(|n| n.to_str()), Some("plain_mod"));
        let spaced = base.join("spaced mod");
        std::fs::create_dir_all(&spaced).unwrap();
        let e = Play::mount_root_for(&spaced).expect_err("a name with a space is refused");
        assert!(e.contains("sfmod.json"), "{e}");
        let _ = std::fs::remove_dir_all(&base);
        // Only this test's own root: the shared parent is in use by tests running beside it.
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_map_is_refused_before_anything_starts() {
        let mut play = Play::default();
        let e = play
            .launch(Path::new("no/such/map.map"), None)
            .expect_err("a missing map is refused");
        assert!(e.contains("no such map"), "{e}");
        assert!(!play.running());
        assert_eq!(play.mod_folder(), None);
    }
}

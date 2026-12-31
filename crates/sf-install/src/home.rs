// SPDX-License-Identifier: GPL-3.0-or-later
//! The OpenForce folder and the game's own folder inside it (`SETUP-01-25`, owner 2026-12-30).
//!
//! The OpenForce folder keeps the programs and the licence texts. Everything only SpellForce 1
//! uses - the packs, the settings file, saves, mods, languages, logs, updates, the setup's
//! records - lives in `sf1\` below it ([`GAME_FOLDER`]). [`game_home`] answers where that is and
//! [`programs_dir`] goes back up; every lookup of this crate goes through the first.
//!
//! Installs made before keep everything beside the programs. They go on working as they are;
//! [`move_into_game_folder`] (the setup, with no program of the install running) moves them. Each
//! entry is one rename on the same volume, so nothing is copied and nothing is half written. A
//! failed rename puts every earlier one back. A list of the entries waits in [`MOVE_FILE`] while
//! the move runs: after a crash the next program that starts finishes it ([`finish_move`]).

use std::io::{Error, ErrorKind};
use std::path::{Component, Path, PathBuf};

use crate::{
    config_value, holds_converted, is_install, is_package_dir, program_file, BASE_PACK,
    CONFIG_FILE, CONFIG_GAMEDATA_KEY, CONFIG_INSTALL_KEY, CONFIG_SAVE_DIR_KEY, GAMEDATA_DIR,
    PAK_DIR, SAVES_DIR, SETUP_RECORD,
};

/// The folder of the OpenForce folder that holds everything only SpellForce 1 uses.
pub const GAME_FOLDER: &str = "sf1";
/// The list of a move that has not finished, beside the programs.
pub const MOVE_FILE: &str = "openforce-move.txt";

/// What an older install keeps beside the programs and the move takes along, besides every
/// `.ofpak` pack and its `.pack-info.json`. Anything else in the folder is not OpenForce's and
/// stays where it is.
const MOVED: &[&str] = &[
    // The setup's records first: with them in place the new folder is an install.
    SETUP_RECORD,
    "openforce-setup-timings.json",
    CONFIG_FILE,
    SAVES_DIR,
    "save",
    "mods.json",
    "mods",
    "modpacks",
    "mod-build",
    ".repo",
    "workshop.json",
    "workshop-titles.json",
    "languages",
    "logs",
    "dumps",
    "updates",
    "resources",
    "data",
    "script",
    "scripts55",
    "map",
    "texture",
    "textures",
    "textures_hd",
    "models_hd",
    "models_hd_extreme",
    "faces",
    "audio",
    "audio_extra",
    "sound",
    "videos",
    "patches",
    "hd-assets",
    "tools",
    "sfsf",
    GAMEDATA_DIR,
    ".work",
];

/// Whether `name` is an entry the move takes along.
fn is_moved(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    // SpellForce 2's packs belong to its own folder.
    let pack = (lower.ends_with(".ofpak") || lower.ends_with(".pack-info.json"))
        && !lower.starts_with("sf2")
        && !lower.starts_with("openforce-dragon");
    pack || MOVED.iter().any(|m| m.eq_ignore_ascii_case(name))
}

/// Whether the original game itself lives in `root` (OpenForce was put into its folder): its files
/// are not ours to move.
fn is_original(root: &Path) -> bool {
    root.join(PAK_DIR).is_dir() || root.join("SpellForce.exe").is_file()
}

/// Whether one of the programs stands in `dir`.
fn holds_program(dir: &Path) -> bool {
    ["openforce", "openforce-setup", "openforce-editor"]
        .iter()
        .any(|stem| dir.join(program_file(stem)).is_file())
}

/// Whether `dir` is itself a game folder of an OpenForce folder, and not an OpenForce folder that
/// happens to be called `sf1`.
fn is_game_folder(dir: &Path) -> bool {
    dir.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(GAME_FOLDER))
        && !holds_program(dir)
        && dir.parent().is_some_and(|up| {
            holds_program(up) || is_install(dir) || dir.join(SETUP_RECORD).is_file()
        })
}

/// Whether `root` holds an install of the older layout (its files beside the programs).
fn holds_older_layout(root: &Path) -> bool {
    [SETUP_RECORD, BASE_PACK, CONFIG_FILE]
        .iter()
        .any(|name| root.join(name).is_file())
        || [SAVES_DIR, GAMEDATA_DIR]
            .iter()
            .any(|name| root.join(name).is_dir())
        || is_original(root)
}

/// Where the game's own files are for the OpenForce folder `root`: `root\sf1`, or `root` itself
/// for an install of the older layout that was not moved. A game folder answers itself, so the
/// rule may be applied twice. The answer need not exist yet (a new install).
pub fn game_home(root: &Path) -> PathBuf {
    let home = root.join(GAME_FOLDER);
    // An empty or foreign `sf1` never hides an install that stands beside the programs.
    if home.is_dir() && (holds_older_layout(&home) || !holds_older_layout(root)) {
        return home;
    }
    if root.as_os_str().is_empty() || is_game_folder(root) || holds_older_layout(root) {
        return root.to_path_buf();
    }
    home
}

/// Where the programs are for the game folder `home`: the folder above `sf1`, or `home` itself in
/// the older layout.
pub fn programs_dir(home: &Path) -> PathBuf {
    let inside = home
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(GAME_FOLDER))
        && !holds_program(home);
    match home.parent() {
        Some(up) if inside && !up.as_os_str().is_empty() => up.to_path_buf(),
        _ => home.to_path_buf(),
    }
}

/// The install a folder stands for: the folder itself, or the game folder inside it (a player who
/// names the OpenForce folder, a path recorded before the move).
pub fn install_in(dir: &Path) -> PathBuf {
    let home = dir.join(GAME_FOLDER);
    if !is_install(dir) && is_install(&home) {
        home
    } else {
        dir.to_path_buf()
    }
}

/// The same for a converted folder ([`holds_converted`]).
pub(crate) fn converted_in(dir: &Path) -> PathBuf {
    let home = dir.join(GAME_FOLDER);
    if !holds_converted(dir) && holds_converted(&home) {
        home
    } else {
        dir.to_path_buf()
    }
}

/// Whether something is at `path` already: a file, or a folder with entries.
fn holds_entries(path: &Path) -> bool {
    path.exists() && std::fs::read_dir(path).map_or(true, |mut entries| entries.next().is_some())
}

/// Whether [`move_into_game_folder`] has something to do in `root`: an install of the older
/// layout made by the setup, no game folder yet, not the original's own folder, not a package.
pub fn needs_move(root: &Path) -> bool {
    !is_package_dir(root)
        && !holds_entries(&root.join(GAME_FOLDER))
        && !is_game_folder(root)
        && !is_original(root)
        && (root.join(SETUP_RECORD).is_file() || root.join(BASE_PACK).is_file())
}

/// Move an install of the older layout into `root\sf1`; answers the entries moved (none when
/// there is nothing to do). The caller makes sure no program of the install runs. On an error
/// everything is back where it was.
pub fn move_into_game_folder(root: &Path) -> std::io::Result<Vec<String>> {
    if !needs_move(root) {
        return Ok(Vec::new());
    }
    let mut names: Vec<String> = std::fs::read_dir(root)?
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_moved(name))
        .collect();
    // The records first, the rest in the table's order, then the packs by name.
    names.sort_by_key(|name| {
        let at = MOVED.iter().position(|m| m.eq_ignore_ascii_case(name));
        (at.unwrap_or(MOVED.len()), name.clone())
    });
    let list = root.join(MOVE_FILE);
    std::fs::write(&list, names.join("\n") + "\n")?;
    let home = root.join(GAME_FOLDER);
    if let Err(e) = std::fs::create_dir_all(&home) {
        let _ = std::fs::remove_file(&list);
        return Err(e);
    }
    let mut done: Vec<&String> = Vec::new();
    for name in &names {
        if let Err(e) = std::fs::rename(root.join(name), home.join(name)) {
            let mut back = true;
            for moved in done.iter().rev() {
                back &= std::fs::rename(home.join(moved), root.join(moved)).is_ok();
            }
            // The list stays when an entry could not go back: the next start finishes the move.
            if back {
                let _ = std::fs::remove_dir(&home);
                let _ = std::fs::remove_file(&list);
            }
            return Err(Error::new(e.kind(), format!("{name}: {e}")));
        }
        done.push(name);
    }
    rewrite_settings(root, &names)?;
    std::fs::remove_file(&list)?;
    Ok(names)
}

/// Finish a move that a crash or a power cut interrupted. Every program calls this before it looks
/// for its files; without a list it costs one look-up. `true` when a move was finished.
pub fn finish_move(root: &Path) -> std::io::Result<bool> {
    let list = root.join(MOVE_FILE);
    let text = match std::fs::read_to_string(&list) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let home = root.join(GAME_FOLDER);
    std::fs::create_dir_all(&home)?;
    // Only plain names the move itself could have written: a damaged list reaches nothing else.
    let names: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|name| is_moved(name))
        .filter(|name| {
            let mut parts = Path::new(name).components();
            matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
        })
        .map(str::to_string)
        .collect();
    for name in &names {
        let (from, to) = (root.join(name), home.join(name));
        if from.exists() && !to.exists() {
            std::fs::rename(&from, &to)
                .map_err(|e| Error::new(e.kind(), format!("{name}: {e}")))?;
        }
    }
    rewrite_settings(root, &names)?;
    std::fs::remove_file(&list)?;
    Ok(true)
}

/// The settings that name a folder of this install follow it: the install itself, the converted
/// folder and the save folder. A folder that did not move, or one elsewhere, stays as written.
fn rewrite_settings(root: &Path, moved: &[String]) -> std::io::Result<()> {
    let path = root.join(GAME_FOLDER).join(CONFIG_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let mut out = text.clone();
    for key in [CONFIG_INSTALL_KEY, CONFIG_GAMEDATA_KEY, CONFIG_SAVE_DIR_KEY] {
        let Some(value) = config_value(&path, key) else {
            continue;
        };
        let Some(target) = moved_path(root, Path::new(&value), moved) else {
            continue;
        };
        out = out
            .split_inclusive('\n')
            .map(|line| match line.split_once('=') {
                Some((name, _)) if name.trim().eq_ignore_ascii_case(key) => {
                    let end = line.trim_start_matches(|c| c != '\r' && c != '\n');
                    format!("{key} = \"{}\"{end}", target.display())
                }
                _ => line.to_string(),
            })
            .collect();
    }
    if out == text {
        return Ok(());
    }
    // Through a temporary file, so the player's settings are never half written.
    let temp = path.with_extension("cfg.tmp");
    std::fs::write(&temp, out)?;
    std::fs::rename(&temp, &path)
}

/// Where `value` is after the move, when it named `root` or an entry of `root` that moved.
fn moved_path(root: &Path, value: &Path, moved: &[String]) -> Option<PathBuf> {
    let text = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| {
                let part = c.as_os_str().to_string_lossy().into_owned();
                if cfg!(windows) {
                    part.to_lowercase()
                } else {
                    part
                }
            })
            .collect()
    };
    let (base, named) = (text(root), text(value));
    let rest = named.strip_prefix(base.as_slice())?;
    if let Some(first) = rest.first() {
        if !moved.iter().any(|name| name.eq_ignore_ascii_case(first)) {
            return None;
        }
    }
    let mut out = root.join(GAME_FOLDER);
    out.extend(value.components().skip(base.len()));
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("sf-home-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        fn put(&self, rel: &str, text: &str) -> &Folder {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            self
        }

        fn read(&self, rel: &str) -> String {
            std::fs::read_to_string(self.0.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
        }

        fn has(&self, rel: &str) -> bool {
            self.0.join(rel).exists()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// An install of the older layout as a player has it, with things that are not OpenForce's.
    fn older(name: &str) -> Folder {
        let f = Folder::new(name);
        let root = f.0.clone();
        f.put(&program_file("openforce"), "game")
            .put(&program_file("openforce-setup"), "setup")
            .put("LICENSE.txt", "licence")
            .put("base.ofpak", "base")
            .put("textures_hd.ofpak", "hd")
            .put("faces.pack-info.json", "{}")
            .put("openforce-setup.json", "{\"install\":\"C:/Games/SF\"}")
            .put("mods.json", "{\"mods\":[]}")
            .put("mods/mine/sfmod.json", "{}")
            .put(".repo/state.json", "{}")
            .put("saves/Hero~1.sav", "save")
            .put("save/old.sav", "old save")
            .put("languages/ger.ofpak", "ger")
            .put("sf2/base.ofpak", "sf2")
            .put("sf2-extra.ofpak", "sf2 pack")
            .put("holiday.jpg", "photo")
            .put("My things/notes.txt", "notes");
        f.put(
            "openforce.cfg",
            &format!(
                "# mine\r\nGame.Install = \"{0}\"\r\nGame.SaveDir = \"{1}\"\r\nGame.Gamedata = \"E:\\Elsewhere\"\r\nSound.Music = 0\r\n",
                root.display(),
                root.join("saves").display()
            ),
        );
        f
    }

    fn assert_moved(f: &Folder) {
        assert_eq!(f.read("sf1/saves/Hero~1.sav"), "save");
        assert_eq!(f.read("sf1/save/old.sav"), "old save");
        assert_eq!(f.read("sf1/base.ofpak"), "base");
        assert_eq!(f.read("sf1/textures_hd.ofpak"), "hd");
        for rel in [
            "sf1/faces.pack-info.json",
            "sf1/openforce-setup.json",
            "sf1/mods.json",
            "sf1/mods/mine/sfmod.json",
            "sf1/.repo/state.json",
            "sf1/languages/ger.ofpak",
        ] {
            assert!(f.has(rel), "{rel}");
        }
        // The programs, SpellForce 2 and what is not OpenForce's stay.
        assert_eq!(f.read(&program_file("openforce")), "game");
        assert_eq!(f.read("sf2/base.ofpak"), "sf2");
        for rel in [
            "LICENSE.txt",
            "sf2-extra.ofpak",
            "holiday.jpg",
            "My things/notes.txt",
        ] {
            assert!(f.has(rel), "{rel}");
        }
        for rel in ["saves", "base.ofpak", "openforce.cfg", "mods", MOVE_FILE] {
            assert!(!f.has(rel), "{rel} is left behind");
        }
        let cfg = f.read("sf1/openforce.cfg");
        let home = f.0.join("sf1");
        assert_eq!(
            cfg,
            format!(
                "# mine\r\nGame.Install = \"{0}\"\r\nGame.SaveDir = \"{1}\"\r\nGame.Gamedata = \"E:\\Elsewhere\"\r\nSound.Music = 0\r\n",
                home.display(),
                home.join("saves").display()
            )
        );
        assert_eq!(game_home(&f.0), home);
        assert_eq!(game_home(&home), home, "the rule may be applied twice");
        assert_eq!(programs_dir(&home), f.0);
        assert!(!needs_move(&f.0));
    }

    #[test]
    fn an_older_install_moves_into_the_game_folder() {
        let f = older("move");
        assert_eq!(game_home(&f.0), f.0, "it plays as it is until it is moved");
        assert_eq!(programs_dir(&f.0), f.0);
        assert!(needs_move(&f.0));
        assert!(!move_into_game_folder(&f.0).unwrap().is_empty());
        assert_moved(&f);
        assert!(move_into_game_folder(&f.0).unwrap().is_empty(), "once");
        assert!(!finish_move(&f.0).unwrap());
    }

    #[test]
    fn a_move_cut_off_half_way_is_finished_by_the_next_start() {
        // Cut off after each number of entries, before and after the settings were written.
        for cut in 0..12 {
            let f = older(&format!("cut{cut}"));
            let names: Vec<String> = std::fs::read_dir(&f.0)
                .unwrap()
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| is_moved(n))
                .collect();
            std::fs::write(f.0.join(MOVE_FILE), names.join("\n")).unwrap();
            if cut > 0 {
                std::fs::create_dir(f.0.join("sf1")).unwrap();
            }
            for name in names.iter().take(cut) {
                std::fs::rename(f.0.join(name), f.0.join("sf1").join(name)).unwrap();
            }
            assert!(finish_move(&f.0).unwrap());
            assert_moved(&f);
        }
    }

    /// A file another program holds open cannot be renamed on Windows: all or nothing.
    #[cfg(windows)]
    #[test]
    fn a_move_that_fails_puts_everything_back() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = older("locked");
        let before = f.read("openforce.cfg");
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(f.0.join("textures_hd.ofpak"))
            .unwrap();
        let error = move_into_game_folder(&f.0).unwrap_err();
        assert!(error.to_string().contains("textures_hd.ofpak"), "{error}");
        assert!(!f.has("sf1") && !f.has(MOVE_FILE));
        assert_eq!(f.read("saves/Hero~1.sav"), "save");
        assert_eq!(f.read("openforce.cfg"), before);
        assert_eq!(game_home(&f.0), f.0);
        drop(held);
        move_into_game_folder(&f.0).unwrap();
        assert_moved(&f);
    }

    #[test]
    fn a_damaged_list_moves_nothing_that_is_not_ours() {
        let f = Folder::new("damaged");
        f.put("holiday.jpg", "photo")
            .put("saves/a.sav", "a")
            .put(MOVE_FILE, "holiday.jpg\n..\\outside\n../saves\nsaves\n\n");
        assert!(finish_move(&f.0).unwrap());
        assert_eq!(f.read("holiday.jpg"), "photo");
        assert_eq!(f.read("sf1/saves/a.sav"), "a");
    }

    #[test]
    fn the_originals_own_folder_is_never_moved() {
        let f = older("original");
        f.put("pak/sf1.pak", "pak").put("data/GameData.cff", "cff");
        assert!(!needs_move(&f.0));
        assert!(move_into_game_folder(&f.0).unwrap().is_empty());
        assert_eq!(game_home(&f.0), f.0);
        assert!(f.has("data/GameData.cff") && f.has("saves/Hero~1.sav"));
    }

    #[test]
    fn a_new_folder_gets_the_new_layout_and_a_recorded_path_finds_it() {
        let f = Folder::new("fresh");
        let home = f.0.join("sf1");
        assert_eq!(game_home(&f.0), home);
        assert_eq!(programs_dir(&home), f.0);
        f.put("sf1/base.ofpak", "base")
            .put("sf1/openforce-setup.json", "{}");
        assert_eq!(install_in(&f.0), home);
        assert_eq!(install_in(&home), home);
        assert_eq!(converted_in(&f.0), home);
        assert_eq!(game_home(&home), home);
    }

    #[test]
    fn an_empty_game_folder_hides_no_older_install() {
        let f = older("empty");
        std::fs::create_dir(f.0.join("sf1")).unwrap();
        assert_eq!(game_home(&f.0), f.0);
        assert!(needs_move(&f.0));
        move_into_game_folder(&f.0).unwrap();
        assert_moved(&f);
    }

    #[test]
    fn a_folder_called_sf1_can_hold_the_programs_too() {
        let f = Folder::new("named");
        f.put(&format!("sf1/{}", program_file("openforce")), "game");
        let root = f.0.join("sf1");
        assert_eq!(game_home(&root), root.join("sf1"));
        assert_eq!(programs_dir(&root), root);
    }
}

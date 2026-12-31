// SPDX-License-Identifier: GPL-3.0-or-later
//! The lookup rules, on fixtures: the order, the validation, the VDF and settings readers.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;

use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A fresh folder under the system's temporary directory, removed when the value is dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("sf-install-{}-{name}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// Make `dir` an installation (a `pak/` child).
    fn install(&self, relative: &str) -> PathBuf {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.join(PAK_DIR)).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_marker_folder_decides_what_an_install_is() {
    let temp = TempDir::new("marker");
    let install = temp.install("Game");
    assert!(is_install(&install));
    assert!(!is_install(temp.path()));
    // The setup's packed layout has no `pak/` folder: `base.ofpak` is the installation marker.
    let packed = temp.path().join("Packed");
    std::fs::create_dir_all(&packed).unwrap();
    std::fs::write(packed.join(BASE_PACK), b"OFPACK\0\x01").unwrap();
    assert!(is_install(&packed));
}

/// SETUP-01-18-3/-4: the automatic-update setting is one reader for the launcher and the game:
/// the line in the install's own `openforce.cfg`, on unless the value says off, and a file that
/// does not exist is the default (on).
#[test]
fn the_automatic_update_setting_is_read_off_the_install() {
    let temp = TempDir::new("automatic");
    let install = temp.install("Game");
    assert!(
        automatic_updates(&install),
        "no settings file: on by default"
    );
    let config = config_file_beside(&install);
    for (written, expected) in [
        ("1", true),
        ("0", false),
        ("false", false),
        ("No", false),
        ("off", false),
        ("yes", true),
    ] {
        std::fs::write(
            &config,
            format!("# mine\nGraphic.Hdr = 0\n{AUTOMATIC_KEY} = {written}\n"),
        )
        .unwrap();
        assert_eq!(
            automatic_updates(&install),
            expected,
            "{AUTOMATIC_KEY} = {written}"
        );
    }
    // Another install's file says nothing about this one.
    let other = temp.install("Other");
    std::fs::write(config_file_beside(&other), format!("{AUTOMATIC_KEY} = 0\n")).unwrap();
    assert!(
        automatic_updates(&install),
        "the other install's file is not read"
    );
}

/// SETUP-01-18-2: the 12 h record belongs to the install, so the game (which reads the marker
/// from the game-data folder) and the launcher (which starts in the install folder) share it.
/// A record under the marker's folder is not the gate.
#[test]
fn the_check_record_is_per_install_not_per_marker_folder() {
    let temp = TempDir::new("check-install");
    let install = temp.install("Game");
    let gamedata = install.join(GAMEDATA_DIR);
    std::fs::create_dir_all(&gamedata).unwrap();
    write_last_check(&install, 1_000, "v0.2.0").unwrap();
    assert!(!check_due(&install, 1_000 + 11 * 3600), "inside the 12 h");
    assert!(
        check_due(&gamedata, 1_000 + 11 * 3600),
        "the marker's folder has no record"
    );
    assert!(
        check_due(&install, 1_000 + 12 * 3600),
        "due after the period"
    );
}

/// SETUP-01-1: `data/` and `script/` are read from the original the setup's record names, the
/// install's own copy wins, and a recorded folder that is gone falls back to the copy. The
/// setup's side ([`shares`]) must answer the original exactly when [`game_dir`] does - one rule,
/// two callers.
#[test]
fn the_install_reads_data_and_script_from_the_recorded_original() {
    let temp = TempDir::new("shared");
    let install = temp.install("OpenForce");
    let original = temp.install("SpellForce Platinum");
    std::fs::create_dir_all(original.join("data")).unwrap();
    std::fs::create_dir_all(original.join("script").join("p63")).unwrap();
    std::fs::write(original.join("data/GameData.cff"), b"cff").unwrap();
    std::fs::write(original.join("script/p63/n2865.lua"), b"x = 1").unwrap();
    // The setup's record sits in the game folder (the install root in the 0.1.6 layout).
    let record = format!(
        r#"{{"format":1,"setup_version":"test","install":"{}","stages":{{}}}}"#,
        original.display().to_string().replace('\\', "\\\\")
    );
    std::fs::write(install.join(SETUP_RECORD), record).unwrap();

    assert_eq!(
        recorded_original(&install).as_deref(),
        Some(original.as_path())
    );
    let files = game_files(&install);
    assert_eq!(files.data(), original.join("data"));
    assert_eq!(files.script(), original.join("script"));
    assert!(files.reads_original("data"));
    assert!(files.reads_original("script"));
    // The copy stage's answer is the same rule: both folders may stay out of the copy.
    for name in SHARED_DIRS {
        assert!(shares(&install, &original, name), "{name}");
        assert_eq!(
            game_dir(&install, Some(&original), name),
            original.join(name),
            "{name}"
        );
    }

    // The install's own copy wins over the original (an older install keeps its files).
    std::fs::create_dir_all(install.join("data")).unwrap();
    std::fs::write(install.join("data/GameData.cff"), b"copy").unwrap();
    let files = game_files(&install);
    assert_eq!(files.data(), install.join("data"));
    assert_eq!(files.script(), original.join("script"));
    assert!(files.reads_original("script"));
    // A folder the install keeps is copied (refreshed), never shared.
    assert!(!shares(&install, &original, "data"));
    assert!(shares(&install, &original, "script"));

    // The recorded original is gone: the record still names it (so the game can say why), but the
    // game falls back to the install's own folder - never a shared path that does not exist.
    std::fs::remove_dir_all(&original).unwrap();
    assert_eq!(recorded_original(&install), Some(original.clone()));
    let files = game_files(&install);
    assert_eq!(files.original(), Some(original.as_path()));
    assert_eq!(files.data(), install.join("data"));
    assert_eq!(files.script(), install.join("script"));
    assert!(!files.reads_original("data"));
    assert!(!files.reads_original("script"));
    assert!(!shares(&install, &install, "script"));
    assert_eq!(
        game_dir(&install, Some(&original), "script"),
        install.join("script")
    );

    // A record that names nothing, or is damaged, answers nothing (never a guessed folder).
    std::fs::write(install.join(SETUP_RECORD), br#"{"format":1,"stages":{}}"#).unwrap();
    assert_eq!(recorded_original(&install), None);
    std::fs::write(install.join(SETUP_RECORD), b"{not json").unwrap();
    assert_eq!(recorded_original(&install), None);
    // The old layout keeps its record in `<install>/gamedata`.
    let legacy = temp.install("Old");
    std::fs::create_dir_all(legacy.join(GAMEDATA_DIR)).unwrap();
    std::fs::write(
        legacy.join(GAMEDATA_DIR).join(SETUP_RECORD),
        format!(
            r#"{{"install":"{}"}}"#,
            temp.install("LegacyOriginal")
                .display()
                .to_string()
                .replace('\\', "\\\\")
        ),
    )
    .unwrap();
    assert_eq!(
        recorded_original(&legacy),
        Some(temp.path().join("LegacyOriginal"))
    );
}

#[test]
fn the_vdf_reader_takes_the_escaped_path_valves_writes() {
    let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files \\\\(x86)\\\\Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t}\n}\n";
    assert_eq!(
        vdf_values(vdf, "path"),
        vec![
            r"C:\Program Files \(x86)\Steam".to_string(),
            r"D:\SteamLibrary".to_string()
        ]
    );
    assert_eq!(library_folders(vdf).len(), 2);
    // A key that is not there yields nothing (never a guess).
    assert!(vdf_values(vdf, "contentid").is_empty());
}

#[test]
fn an_app_manifest_names_the_folder_and_the_id_comes_from_the_file_name() {
    let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"39540\"\n\t\"name\"\t\t\"SpellForce - Platinum Edition\"\n\t\"installdir\"\t\t\"SpellForce Platinum\"\n}\n";
    assert_eq!(installdir(acf).as_deref(), Some("SpellForce Platinum"));
    assert_eq!(
        manifest_app_id_file(Path::new("C:/x/appmanifest_39540.acf")),
        Some(39540)
    );
    assert_eq!(
        manifest_app_id_file(Path::new("C:/x/appmanifest_39540.acf.bak")),
        None
    );
}

#[test]
fn the_app_id_is_read_from_the_installs_own_files() {
    let temp = TempDir::new("appid");
    let install = temp.install("SpellForce Platinum");
    // The installer script Steam shipped: `<appid>_install.vdf`.
    std::fs::write(
        install.join("39540_install.vdf"),
        "\"Installscript\"\n{\n}\n",
    )
    .unwrap();
    assert_eq!(steam_app_id(&install), Some(39540));

    let other = temp.install("Other");
    std::fs::write(other.join("steam_appid.txt"), "1234\n").unwrap();
    assert_eq!(steam_app_id(&other), Some(1234));

    let bare = temp.install("Bare");
    assert_eq!(steam_app_id(&bare), None);
}

#[test]
fn the_settings_file_is_read_the_way_the_options_dialog_writes_it() {
    let text =
        "# OpenForce settings\nGame.Install = \"D:\\Games\\SpellForce\"\nGraphic.HdTextures = 1\n";
    assert_eq!(
        config_value_in(text, CONFIG_INSTALL_KEY),
        Some(r"D:\Games\SpellForce".to_string())
    );
    assert_eq!(
        config_value_in(text, "game.install").as_deref(),
        Some(r"D:\Games\SpellForce")
    );
    assert_eq!(config_value_in(text, CONFIG_GAMEDATA_KEY), None);
    assert_eq!(
        config_value_in("Game.Install =\n", CONFIG_INSTALL_KEY),
        None
    );
}

#[test]
fn the_game_folder_then_the_exe_folder_then_its_parent_and_each_shard_child() {
    let temp = TempDir::new("beside");
    let dir = temp.0.join("SpellForce Platinum");
    std::fs::create_dir_all(&dir).unwrap();
    let list = beside_exe(&dir);
    // The game folder inside it wins over files left beside the programs (SETUP-01-25).
    assert_eq!(list.first(), Some(&dir.join(GAME_FOLDER)));
    assert_eq!(list.get(1), Some(&dir));
    assert_eq!(list.get(2), Some(&dir.join("gamefiles_shard")));
    assert_eq!(list.get(3), Some(&temp.0));
    assert_eq!(list.get(4), Some(&temp.path().join("gamefiles_shard")));
}

#[test]
fn the_local_pass_never_lists_the_registry_or_steam() {
    let temp = TempDir::new("local");
    let beside = temp.install("OpenForce");
    let search = Search {
        flag: None,
        env: Some(temp.path().join("missing")),
        exe_dir: Some(beside.clone()),
        config: None,
        steam: true,
        registry: true,
    };
    let local = candidates_in(&search, true);
    assert!(local
        .iter()
        .all(|f| f.source != Source::Registry && f.source != Source::Steam));
    // A copy that holds its own install is found beside its exe, before any system lookup.
    let found = locate(&search).unwrap();
    assert_eq!((found.root, found.source), (beside, Source::BesideExe));
}

#[test]
fn the_search_order_is_flag_then_env_then_the_exe_then_the_settings_file() {
    let temp = TempDir::new("order");
    let flag = temp.install("Flagged");
    let env = temp.install("Environment");
    let beside = temp.install("SpellForce Platinum");
    let configured = temp.install("Configured");
    let config = temp.path().join(CONFIG_FILE);
    std::fs::write(
        &config,
        format!("Game.Install = \"{}\"\n", configured.display()),
    )
    .unwrap();

    let search = Search {
        flag: Some(flag.clone()),
        env: Some(env.clone()),
        exe_dir: Some(beside.clone()),
        config: Some(config.clone()),
        steam: false,
        registry: false,
    };
    let found = locate(&search).unwrap();
    assert_eq!(found.root, flag);
    assert_eq!(found.source, Source::Flag);

    let search = Search {
        flag: None,
        ..search.clone()
    };
    assert_eq!(locate(&search).unwrap().source, Source::Env);

    let search = Search {
        env: None,
        ..search
    };
    let found = locate(&search).unwrap();
    assert_eq!(found.root, beside);
    assert_eq!(found.source, Source::BesideExe);

    // The exe's folder without a `pak/`: the settings file answers next.
    let search = Search {
        exe_dir: Some(temp.path().to_path_buf()),
        ..search
    };
    let found = locate(&search).unwrap();
    assert_eq!(found.root, configured);
    assert_eq!(found.source, Source::Config);

    // Nothing found: `None`, never a guessed path.
    let search = Search {
        config: None,
        ..search
    };
    assert!(locate(&search).is_none());
}

#[test]
fn the_platinum_manifest_is_preferred_over_another_spellforce_game() {
    let temp = TempDir::new("steam");
    let library = temp.path().join("Library");
    let apps = library.join("steamapps");
    std::fs::create_dir_all(&apps).unwrap();
    let manifest = |id: u32, dir: &str| {
        std::fs::write(
            apps.join(format!("appmanifest_{id}.acf")),
            format!("\"AppState\"\n{{\n\t\"installdir\"\t\t\"{dir}\"\n}}\n"),
        )
        .unwrap();
    };
    manifest(1581770, "SpellForce Conquest of Eo");
    manifest(39540, "SpellForce Platinum Edition");
    // The exact name finds the Platinum Edition even when the other game sits beside it.
    assert_eq!(
        manifest_app_id(&library, "spellforce platinum"),
        Some(39540)
    );
    let installs = steam_installs(std::slice::from_ref(&library), Some(39540));
    assert!(installs.contains(&apps.join("common").join("SpellForce Platinum Edition")));
    assert!(!installs.iter().any(|p| p
        .file_name()
        .is_some_and(|n| n == "SpellForce Conquest of Eo")));
}

#[test]
fn a_candidate_that_is_not_an_install_is_skipped_not_used() {
    let temp = TempDir::new("skip");
    let not_one = temp.0.join("NotAGame");
    std::fs::create_dir_all(&not_one).unwrap();
    let real = temp.install("Real");
    let search = Search {
        flag: Some(not_one),
        env: Some(real.clone()),
        exe_dir: Some(temp.path().to_path_buf()),
        config: None,
        steam: false,
        registry: false,
    };
    assert_eq!(locate(&search).unwrap().root, real);
}

#[test]
fn the_settings_file_lives_beside_the_exe_and_adopts_the_older_one() {
    let temp = TempDir::new("settings");
    let exe = temp.path().join("OpenForce");
    std::fs::create_dir_all(&exe).unwrap();
    let legacy = temp
        .path()
        .join("Documents")
        .join("OpenForce")
        .join(CONFIG_FILE);
    let local = config_file_beside(&exe);
    // No file beside the exe and none in the older layout: the file the copy will write.
    assert_eq!(
        settings_file_in(Some(&exe), None, Some(&legacy)),
        Some(SettingsFile::Local(local.clone()))
    );
    // Only the older layout has one: it is adopted beside the exe (read once).
    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    std::fs::write(&legacy, "Graphic.HdTextures = 1\n").unwrap();
    assert_eq!(
        settings_file_in(Some(&exe), None, Some(&legacy)),
        Some(SettingsFile::Adopt {
            local: local.clone(),
            legacy: legacy.clone()
        })
    );
    // The copy beside the exe wins over the older layout.
    std::fs::write(&local, "Graphic.HdTextures = 0\n").unwrap();
    assert_eq!(
        settings_file_in(Some(&exe), None, Some(&legacy)),
        Some(SettingsFile::Local(local.clone()))
    );
    // `--config` / `OPENFORCE_CONFIG` wins over both.
    let named = temp.path().join("named.cfg");
    assert_eq!(
        settings_file_in(Some(&exe), Some(&named), Some(&legacy)),
        Some(SettingsFile::Local(named.clone()))
    );
    // No exe folder: the older layout's file, read and written where it is.
    assert_eq!(
        settings_file_in(None, None, Some(&legacy)),
        Some(SettingsFile::PerUser(legacy.clone()))
    );
    assert_eq!(settings_file_in(None, None, None), None);
}

#[test]
fn the_adoption_copies_the_file_and_leaves_the_original() {
    let temp = TempDir::new("adopt");
    let legacy = temp.path().join("Documents").join(CONFIG_FILE);
    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    std::fs::write(&legacy, "Sound.Music = 0\n").unwrap();
    let exe = temp.path().join("Portable");
    let local = config_file_beside(&exe);
    let adopted = adopt_settings(&local, &legacy).unwrap();
    assert_eq!(adopted, local);
    assert_eq!(
        std::fs::read_to_string(&local).unwrap(),
        "Sound.Music = 0\n"
    );
    assert!(legacy.is_file(), "the older file stays where it was");
}

#[test]
fn a_saves_folder_beside_the_exe_makes_the_copy_portable() {
    let temp = TempDir::new("portable");
    let exe = temp.path().join("OpenForce");
    std::fs::create_dir_all(&exe).unwrap();
    // No folder: the usual per-user location.
    assert_eq!(portable_saves(Some(&exe)), None);
    assert_eq!(portable_saves(None), None);
    std::fs::create_dir_all(saves_dir_beside(&exe)).unwrap();
    assert_eq!(portable_saves(Some(&exe)), Some(saves_dir_beside(&exe)));
}

/// The setup records the portable pair before the game starts: a settings file beside the exe
/// naming `<exe>\saves` as `Game.SaveDir` is enough, and a player's other folder is not.
#[test]
fn a_recorded_save_folder_makes_the_copy_portable() {
    let temp = TempDir::new("recorded");
    let exe = temp.path().join("OpenForce");
    std::fs::create_dir_all(&exe).unwrap();
    let config = config_file_beside(&exe);
    let saves = saves_dir_beside(&exe);
    // No record: not portable.
    std::fs::write(&config, "Graphic.HdTextures = 1\n").unwrap();
    assert_eq!(recorded_portable_saves(&exe, &config), None);
    // The copy's own folder is recorded (the setup's write).
    std::fs::write(
        &config,
        format!("{CONFIG_SAVE_DIR_KEY} = \"{}\"\n", saves.display()),
    )
    .unwrap();
    assert_eq!(recorded_portable_saves(&exe, &config), Some(saves));
    // A folder elsewhere is the player's choice, not the portable layout.
    let elsewhere = temp.path().join("MySaves");
    std::fs::write(
        &config,
        format!("{CONFIG_SAVE_DIR_KEY} = \"{}\"\n", elsewhere.display()),
    )
    .unwrap();
    assert_eq!(recorded_portable_saves(&exe, &config), None);
    // No file at all: nothing recorded.
    assert_eq!(
        recorded_portable_saves(&exe, &temp.path().join("absent.cfg")),
        None
    );
}

#[test]
fn the_portable_file_names_the_save_folder_and_is_never_overwritten() {
    let temp = TempDir::new("portablefile");
    let exe = temp.path().join("OpenForce");
    std::fs::create_dir_all(&exe).unwrap();
    let written = ensure_portable_config(&exe)
        .expect("the file is written")
        .expect("the first call writes it");
    assert_eq!(written, config_file_beside(&exe));
    let saves = saves_dir_beside(&exe);
    assert!(saves.is_dir(), "the save folder is made");
    let text = std::fs::read_to_string(&written).unwrap();
    assert_eq!(
        config_value_in(&text, CONFIG_SAVE_DIR_KEY).as_deref(),
        Some(saves.to_string_lossy().as_ref())
    );
    // A second call leaves the player's file alone.
    assert!(ensure_portable_config(&exe).unwrap().is_none());
    std::fs::write(&written, "Graphic.HdTextures = 1\n").unwrap();
    assert!(ensure_portable_config(&exe).unwrap().is_none());
    assert_eq!(
        std::fs::read_to_string(&written).unwrap(),
        "Graphic.HdTextures = 1\n"
    );
}

#[test]
fn the_curated_folder_order_ends_at_the_per_user_cache() {
    let temp = TempDir::new("gamedata");
    let install = temp.install("Game");
    let beside = temp.0.join("Portable");
    let portable = beside.join(GAMEDATA_DIR);
    std::fs::create_dir_all(&portable).unwrap();
    let config = temp.path().join(CONFIG_FILE);
    let named = temp.0.join("Named");
    std::fs::create_dir_all(&named).unwrap();
    std::fs::write(
        &config,
        format!("Game.Gamedata = \"{}\"\n", named.display()),
    )
    .unwrap();

    let candidates = gamedata_candidates(Some(&install), Some(&beside), Some(&config));
    // The environment is a development override; without it the settings file is first.
    let first_after_env = if std::env::var_os(GAMEDATA_ENV)
        .filter(|v| !v.is_empty())
        .is_some()
    {
        candidates.get(1).cloned()
    } else {
        candidates.first().cloned()
    };
    assert_eq!(first_after_env, Some(named.clone()));
    assert!(candidates.contains(&portable));
    assert!(candidates.contains(&install.join(GAMEDATA_DIR)));
    assert_eq!(candidates.last(), Some(&per_user_gamedata()));

    // `gamedata` takes the first that exists: the settings file's own folder does.
    assert_eq!(
        gamedata(Some(&install), Some(&beside), Some(&config)),
        Some(named.clone())
    );
    // With no folder named, the portable one beside the exe is found before the install's.
    let plain = temp.path().join("plain.cfg");
    std::fs::write(&plain, "Graphic.HdTextures = 1\n").unwrap();
    assert_eq!(
        gamedata(Some(&install), Some(&beside), Some(&plain)),
        Some(portable)
    );
    // The new layout: converted folders at the exe's own root win over its `gamedata` subfolder.
    let flat = temp.0.join("Flat");
    std::fs::create_dir_all(flat.join("textures_hd")).unwrap();
    std::fs::create_dir_all(flat.join(GAMEDATA_DIR)).unwrap();
    assert!(holds_converted(&flat));
    assert!(!holds_converted(&install));
    let cands = gamedata_candidates(None, Some(&flat), None);
    let at = |p: &Path| cands.iter().position(|c| c == p);
    assert!(at(&flat).unwrap() < at(&flat.join(GAMEDATA_DIR)).unwrap());
    assert_eq!(
        gamedata(None, Some(&flat), Some(&plain)),
        Some(flat.clone())
    );
    // A root without converted folders is not a candidate (an old install keeps `gamedata`).
    assert!(!gamedata_candidates(Some(&install), None, None).contains(&install));
    // The folder a conversion writes to is the player's cache unless a file names one; the
    // fixture's settings file names `Named`.
    assert_eq!(gamedata_root(Some(&config)), named);
}

#[test]
fn a_launch_can_stop_the_lookup_before_the_per_user_cache() {
    // Owner 2026-11-28: `start.bat` plays only the install's own converted data, never the
    // per-user folder another install's setup wrote.
    let temp = TempDir::new("nouser");
    let install = temp.install("Game");
    std::fs::create_dir_all(install.join(GAMEDATA_DIR)).unwrap();
    let named = temp.0.join("Named");
    std::fs::create_dir_all(&named).unwrap();
    let config = temp.path().join("launch.cfg");
    std::fs::write(
        &config,
        format!("Game.Gamedata = \"{}\"\n", named.display()),
    )
    .unwrap();

    // The player's route keeps the cache as its last candidate.
    let all = gamedata_candidates_with(Some(&install), None, Some(&config), true);
    assert_eq!(all.last(), Some(&per_user_gamedata()));
    // The launcher's route ends at the install's own converted data.
    let local = gamedata_candidates_with(Some(&install), None, Some(&config), false);
    assert!(!local.contains(&per_user_gamedata()));
    assert_eq!(local.last(), Some(&install.join(GAMEDATA_DIR)));
    // With no folder named, the last candidate is still the install's - never the cache.
    let plain = temp.path().join("plain.cfg");
    std::fs::write(&plain, "Graphic.HdTextures = 1\n").unwrap();
    let local_plain = gamedata_candidates_with(Some(&install), None, Some(&plain), false);
    assert_eq!(local_plain.last(), Some(&install.join(GAMEDATA_DIR)));
    assert!(!local_plain.contains(&per_user_gamedata()));
}

#[test]
fn a_gog_or_retail_folder_is_found_by_its_publisher_folder_and_its_name() {
    let temp = TempDir::new("common");
    let base = temp.path().join("Program Files (x86)");
    // GOG Galaxy's library and the retail publisher folder, each with a SpellForce install.
    let gog = temp.install("Program Files (x86)/GOG Galaxy/Games/SpellForce Platinum Edition");
    let retail = temp.install("Program Files (x86)/JoWooD/Spellforce - Diamond Edition");
    // Not SpellForce, and a SpellForce folder with no `pak/`: neither is an install to offer.
    temp.install("Program Files (x86)/GOG Galaxy/Games/Other Game");
    std::fs::create_dir_all(base.join("JoWooD/SpellForce Empty")).unwrap();
    let found = common_installs_in(std::slice::from_ref(&base));
    assert_eq!(found, vec![gog.clone(), retail.clone()]);
    // A base that has none of the folders gives nothing (never a guess).
    assert!(common_installs_in(&[temp.path().join("nowhere")]).is_empty());
    // The same base twice lists each install once.
    assert_eq!(common_installs_in(&[base.clone(), base]).len(), 2);
    assert_eq!(Source::Common.label(), "a usual GOG/retail folder");
}

#[test]
fn a_gog_install_is_in_the_registry_keys_the_reader_tries() {
    // FEATURE-014: GOG's own key is `SOFTWARE\GOG.com\Games\<product id>` with the folder in
    // `path` (both registry views; the reader adds the hives). SpellForce Platinum's product id
    // is 1207658719. The read itself cannot be tested without a GOG install on the machine; the
    // keys it would read can.
    assert!(INSTALL_KEYS.contains(&("Software\\GOG.com\\Games\\1207658719", "path")));
    assert!(INSTALL_KEYS.contains(&("Software\\WOW6432Node\\GOG.com\\Games\\1207658719", "path")));
    // The retail keys stay (a Diamond install is not a GOG one).
    assert!(INSTALL_KEYS.contains(&("Software\\JoWood\\SpellForce Platinum", "Install")));
}

#[test]
fn the_log_folder_is_the_variable_then_the_exe_folder_then_the_per_user_folder() {
    let temp = TempDir::new("logs");
    let user = temp.path().join("user");
    let plain = temp.path().join("Plain");
    std::fs::create_dir_all(&plain).unwrap();
    let portable = temp.path().join("Portable");
    std::fs::create_dir_all(portable.join(SAVES_DIR)).unwrap();
    let named = temp.path().join("named");
    // The openforce folder - the exe's own - wins: portable copy or not (owner row 2026-11-25).
    assert_eq!(logs_dir_in(Some(&plain), None, &user), plain.join(LOGS_DIR));
    assert_eq!(
        logs_dir_in(Some(&portable), None, &user),
        portable.join(LOGS_DIR)
    );
    // A run that knows no exe folder (and no variable) uses the per-user folder.
    assert_eq!(logs_dir_in(None, None, &user), user.join(LOGS_DIR));
    // A named folder (the variable) is taken as given, never probed.
    assert_eq!(logs_dir_in(Some(&portable), Some(&named), &user), named);
    // The per-user folder is the one the curated game folder lives under.
    assert_eq!(per_user_gamedata(), per_user_data_dir().join(GAMEDATA_DIR));
}

/// The fallback of ROBUST-01-01: the openforce folder when it can be written, the per-user folder
/// when it cannot. `logs_dir_in` stays pure; [`logs_dir`] is the one that probes.
#[test]
fn a_read_only_openforce_folder_falls_back_to_the_per_user_log_folder() {
    let temp = TempDir::new("logs-fallback");
    let user = temp.path().join("user");
    // An exe "folder" that is a plain file: `<file>\logs` can never be made.
    let blocked = temp.path().join("not-a-folder");
    std::fs::write(&blocked, b"x").unwrap();
    assert!(!writable_dir(&blocked.join(LOGS_DIR)));
    let chosen = logs_dir_with(
        Some(&blocked),
        None,
        &user,
        writable_dir(&blocked.join(LOGS_DIR)),
    );
    assert_eq!(chosen, user.join(LOGS_DIR));
    // A real folder is written at once, probe file and all (nothing is left behind).
    let open = temp.path().join("OpenForce");
    std::fs::create_dir_all(&open).unwrap();
    let chosen = logs_dir_with(Some(&open), None, &user, writable_dir(&open.join(LOGS_DIR)));
    assert_eq!(chosen, open.join(LOGS_DIR));
    assert!(open.join(LOGS_DIR).is_dir());
    let leftovers: Vec<_> = std::fs::read_dir(open.join(LOGS_DIR))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(leftovers.is_empty(), "the probe file stays: {leftovers:?}");
    // A named folder is used even when it cannot be written (the player asked for it).
    let named = temp.path().join("named");
    let chosen = logs_dir_with(
        Some(&blocked),
        Some(&named),
        &user,
        writable_dir(&blocked.join(LOGS_DIR)),
    );
    assert_eq!(chosen, named);
}

/// The program names are the platform's: `.exe` on Windows, the bare stem elsewhere; the Windows
/// spelling is still recognised so an install folder copied across is read.
#[test]
fn program_names_follow_the_platform_and_still_accept_windows_spelling() {
    let openforce = program_file("openforce");
    if cfg!(windows) {
        assert_eq!(openforce, "openforce.exe");
    } else {
        assert_eq!(openforce, "openforce");
    }
    assert!(is_program_file(&openforce, "openforce"));
    assert!(is_program_file("OPENFORCE.EXE", "openforce"));
    assert!(is_program_file("openforce-setup.exe", "openforce-setup"));
    assert!(!is_program_file("openforce.txt", "openforce"));
    assert!(!is_program_file("openforce-editor.exe", "openforce"));
}

/// SETUP-01-21: the Flatpak's and a macOS bundle's program folders are packages; a
/// package keeps its settings per user, so separate bundles read one file, and its setup offers the
/// per-user game folder, never a folder inside the package.
#[test]
fn a_packaged_copy_keeps_its_state_per_user() {
    let game = Path::new("/Applications/OpenForce.app/Contents/MacOS");
    let setup = Path::new("/Applications/OpenForce Setup.app/Contents/MacOS");
    for dir in [game, setup, Path::new("/app/bin")] {
        assert!(is_package_dir(dir), "{}", dir.display());
        assert_eq!(state_dir(dir), per_user_data_dir());
    }
    for dir in [
        "/usr/bin",
        "/home/p/OpenForce",
        "/x/Contents/MacOS",
        "/x.app/MacOS",
    ] {
        assert!(!is_package_dir(Path::new(dir)), "{dir}");
        assert_eq!(state_dir(Path::new(dir)), game_home(Path::new(dir)));
        assert_eq!(
            default_location(Some(Path::new(dir))),
            Some(PathBuf::from(dir))
        );
    }
    let named = Path::new("/elsewhere/openforce.cfg");
    assert_eq!(
        settings_file(Some(game), Some(named)),
        Some(SettingsFile::Local(named.to_path_buf()))
    );
    let own = settings_file(Some(game), None);
    assert_eq!(own, settings_file(Some(setup), None));
    let local = config_file_beside(&per_user_data_dir());
    assert!(matches!(
        own,
        Some(SettingsFile::Local(path) | SettingsFile::Adopt { local: path, .. }) if path == local
    ));
    // The machine's own record decides between the two answers; neither is inside the package.
    let offered = default_location(Some(setup)).expect("a package offers a folder");
    assert!(!offered.starts_with(setup), "{}", offered.display());
}

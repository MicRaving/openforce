// SPDX-License-Identifier: GPL-3.0-or-later
//! The shell tests: the creation screen capture and the prologue skip.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;

/// The install the corpus tests read, when one is configured (`SPELLFORCE_INSTALL` with its
/// `pak/` folder).
fn install() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.join("pak").is_dir())
}

/// The hero the creation screen made in these tests (U12's Gareth): a heavy fighter with the
/// sheet 40/40/25/25/25/25/25, the head and sex given.
pub(crate) fn created_hero(
    name: &str,
    head: u16,
    archetype: sf_game::avatar::Archetype,
) -> sf_game::avatar::AvatarChoice {
    let mut choice = sf_game::avatar::AvatarChoice {
        name: name.to_string(),
        female: false,
        head,
        stats: [0; 7],
        ..sf_game::avatar::AvatarChoice::default()
    };
    choice.set_archetype(archetype);
    for (stat, value) in [
        (sf_game::avatar::Stat::Strength, 40),
        (sf_game::avatar::Stat::Stamina, 40),
        (sf_game::avatar::Stat::Dexterity, 25),
        (sf_game::avatar::Stat::Agility, 25),
        (sf_game::avatar::Stat::Intelligence, 25),
        (sf_game::avatar::Stat::Wisdom, 25),
        (sf_game::avatar::Stat::Charisma, 25),
    ] {
        if let Some(slot) = choice.stats.get_mut(stat as usize) {
            *slot = value;
        }
    }
    choice
}

/// A shell that never boots: enough options for the pure start-flow rules (the map path, the
/// save folder) to answer.
pub(crate) fn bare_shell(save_dir: Option<PathBuf>) -> Shell {
    Shell::new(ShellOptions {
        start_map: None,
        install: PathBuf::from("nowhere"),
        campaign_dir: None,
        corpus: None,
        map: None,
        audio: AudioMode::Off,
        mp: Default::default(),
        join_lan: None,
        border_scroll: false,
        config: Some(PathBuf::from("no-such-openforce-settings.cfg")),
        tuning: TuningSource::None,
        art: false,
        autostart: false,
        tutorial: false,
        talk: None,
        hero_at: None,
        hero_spells: None,
        run_dir: None,
        load: None,
        save_dir,
        save_sources: None,
        save_at: None,
        reload: false,
        no_scripts: true,
        loot: false,
        feedback: false,
        xp: false,
        rts: false,
        cast: false,
        effects: false,
        stress: false,
        quests: false,
        hud_shots: Vec::new(),
        charwin: None,
        shot: false,
        cutscene: false,
        cloak: false,
    })
}

/// A shell with Greyfell running, no window and no scripts: the world the crash and focus tests
/// stand on (ROBUST-01-05, -06).
pub(crate) fn running_shell(install: &Path, save_dir: Option<PathBuf>) -> Shell {
    let mut shell = bare_shell(save_dir);
    shell.game_type = GameType::OrderOfDawn;
    shell.options.install = install.to_path_buf();
    shell.options.map = Some(
        install
            .join("map")
            .join("campaign")
            .join("000_Greyfell.map"),
    );
    shell.boot = Some(Boot {
        catalogs: crate::play::Catalogs::load(Some(install)).unwrap(),
        strings: UiStrings::default(),
        addons: AddOns::detect(install),
    });
    shell.start_loading();
    shell.load_game().expect("Greyfell builds");
    shell
}

/// SAV-10: a custom campaign is named in the mod list the save records (`campaign:<folder>`, the
/// session identity beside the config's own mods). Back at the menu the list is the install's
/// again - the campaign's name is session state, not a mod of the install - so the next free game
/// does not carry it.
#[test]
fn the_campaign_mark_leaves_the_mod_list_at_the_menu() {
    let mut shell = bare_shell(None);
    shell.tuning_mods = vec!["campaign:mycampaign".to_string(), "balance".to_string()];
    shell.leave_variant();
    assert!(
        shell.tuning_mods.is_empty(),
        "the mark is session state and this install has no mods: {:?}",
        shell.tuning_mods
    );
}

/// DOC-05: the shell asks the enabled mods for the map's loading-screen mesh, by the map's stem
/// (SFSF's `sfsf/screens.json` rule, `sf_mod::screens::lookup`). A mod root with the entry answers
/// for its map and for nothing else; no `screens.json` answers nothing.
#[test]
fn a_mods_loading_screen_follows_the_maps_stem() {
    let root = std::env::temp_dir().join(format!("mods25-screen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mods = root.join("mod");
    std::fs::create_dir_all(mods.join("sfsf")).unwrap();
    std::fs::write(
        mods.join("sfmod.json"),
        br#"{ "id": "screen", "name": "Screen", "version": "1.0" }"#,
    )
    .unwrap();
    std::fs::write(
        mods.join("sfsf/screens.json"),
        br#"{ "000_Greyfell": "greyfell_mod.msb" }"#,
    )
    .unwrap();
    std::fs::write(
        root.join("mods.json"),
        r#"{ "mods": [ { "id": "screen", "path": "mod" } ] }"#,
    )
    .unwrap();
    let mut shell = bare_shell(None);
    shell.options.install = root.clone();
    shell.options.map = Some(root.join("map/campaign/000_Greyfell.map"));
    assert_eq!(
        shell.mod_loading_screen().as_deref(),
        Some("greyfell_mod.msb"),
        "the map's entry is the screen"
    );
    shell.options.map = Some(root.join("map/campaign/001_Liannon.map"));
    assert_eq!(
        shell.mod_loading_screen(),
        None,
        "another map keeps the picture"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A new load drops the previous map's in-flight scene wait (PERF-01-SCENE-47). A third
/// consecutive map change used to find `awaiting_scene` still true (the map just left was still
/// uploading its scene), so `loading_step` gated its worker off and the world was never built:
/// the scenario sat on `map.stem == none` until its 240 s budget ran out.
#[test]
fn a_new_load_drops_the_previous_scene_wait() {
    let mut shell = bare_shell(None);
    shell.awaiting_scene = true;
    shell.scene_handed_for_wait = true;
    shell.start_loading();
    assert!(
        !shell.awaiting_scene,
        "the new load waits for its own scene"
    );
    assert!(!shell.scene_handed_for_wait);
    assert_eq!(shell.phase(), Phase::Loading);
}

/// Only the scene the shell handed while it waited ends the wait: a report for a scene it left
/// behind (the empty scene of a map change, a hand-over still in flight for the map just left)
/// must not enter the game with no world (PERF-01-SCENE-47).
#[test]
fn a_stale_scene_report_does_not_enter_the_game() {
    let mut shell = bare_shell(None);
    shell.awaiting_scene = true;
    LiveApp::scene_uploaded(&mut shell, 0);
    assert!(shell.awaiting_scene, "nothing was handed: the wait stands");
    assert_ne!(shell.phase(), Phase::InGame);
}

/// A picture the warm worker drew for the pre-game screen is installed only while the shell still
/// shows the main menu (perf-r48). A click that left it (the save/load panel, a load) has given
/// `self.saveload` to that screen; installing the returned pre-game list over it would make the
/// other screen draw the wrong list, so the lend is dropped instead.
#[test]
fn a_returned_pregame_picture_is_installed_only_on_the_main_menu() {
    let mut shell = bare_shell(None);
    shell.phase = Phase::MainMenu;
    assert!(shell.pregame_picture_wanted());
    for phase in [
        Phase::SaveLoad,
        Phase::PreGame,
        Phase::Loading,
        Phase::InGame,
    ] {
        shell.phase = phase;
        assert!(!shell.pregame_picture_wanted(), "{phase:?}");
    }
}

/// A new text language ends the warm worker: it took the strings of the language it started in,
/// so it would go on building the campaign and creation screens in the old one (final UI pass: a
/// German menu opened "New Character" and "ABILITIES").
#[test]
fn a_text_language_change_restarts_the_screen_warmer() {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        return;
    };
    let mut shell = Shell::new(ShellOptions {
        start_map: None,
        install,
        campaign_dir: None,
        corpus: Some(corpus),
        map: None,
        audio: AudioMode::Off,
        mp: Default::default(),
        join_lan: None,
        border_scroll: false,
        config: Some(PathBuf::from("no-such-openforce-settings.cfg")),
        tuning: TuningSource::None,
        art: false,
        autostart: false,
        tutorial: false,
        talk: None,
        hero_at: None,
        hero_spells: None,
        run_dir: None,
        load: None,
        save_dir: None,
        save_sources: None,
        save_at: None,
        reload: false,
        no_scripts: true,
        loot: false,
        feedback: false,
        xp: false,
        rts: false,
        cast: false,
        effects: false,
        stress: false,
        quests: false,
        hud_shots: Vec::new(),
        charwin: None,
        shot: false,
        cutscene: false,
        cloak: false,
    });
    shell.boot().unwrap();
    shell.warmer = Some(super::warm::Warmer::idle());
    shell.refresh_text_language();
    assert!(
        shell.warmer.is_none(),
        "the worker that holds the old language's strings is gone"
    );
}

/// Exit (tag 7) asks the window to close (UI-01-14). A scenario cannot click it — the closing
/// capture never arrives — so the wiring is pinned here.
#[test]
fn menu_quit_asks_to_close() {
    let mut shell = bare_shell(None);
    shell.menu_action(MenuAction::Quit);
    assert!(shell.exit);
    assert_eq!(shell.phase(), Phase::Quit);
}

/// The start flow's table (PLAY-01-01): the slot number everywhere, the free game outside it.
#[test]
fn the_game_type_selects_the_start_flow() {
    use GameType::{BreathOfWinter, FreeGame, OrderOfDawn, ShadowOfThePhoenix};
    let table = [
        (
            OrderOfDawn,
            Some(0u8),
            0u8,
            Some("intro"),
            Some("extro"),
            None,
            Some("sk_all"),
        ),
        (
            BreathOfWinter,
            Some(1),
            1,
            Some("intro2"),
            Some("extro2"),
            Some("campaign2"),
            Some("sk_all_addoncampaign"),
        ),
        (
            ShadowOfThePhoenix,
            Some(2),
            2,
            Some("intro3"),
            Some("extro3"),
            Some("campaign3"),
            None,
        ),
        (FreeGame, None, 0, None, None, None, None),
    ];
    for (kind, slot, loading, intro, extro, folder, kit) in table {
        assert_eq!(kind.campaign_slot(), slot, "{kind:?}");
        assert_eq!(kind.loading_index(), loading, "{kind:?}");
        assert_eq!(kind.intro_stem(), intro, "{kind:?}");
        assert_eq!(kind.extro_stem(), extro, "{kind:?}");
        assert_eq!(kind.save_subdir(), folder, "{kind:?}");
        assert_eq!(kind.kit_stem(), kit, "{kind:?}");
    }
    // The side items (PLAY-01-09): the Phoenix Stone and the Shadow Blade, slot 2 only.
    assert_eq!(ShadowOfThePhoenix.side_item(false), Some(2814));
    assert_eq!(ShadowOfThePhoenix.side_item(true), Some(3764));
    assert_eq!(OrderOfDawn.side_item(false), None);
    // The template name builder (PLAY-01-09, PLAY-01-23): the school's row **on the create
    // panel** + 1 (not the ability id), the side's suffix. The templates' own builds say which
    // number is which school: 01 black magic (Int 94), 02 light+white, 03 light combat,
    // 04 heavy combat, 05 ranged, 06 white+mental, 07 light+elemental.
    for (school, number) in [(7, 1), (4, 2), (1, 3), (2, 4), (3, 5), (6, 6), (5, 7)] {
        assert_eq!(
            ShadowOfThePhoenix.sotp_template_stem(school, sf_ui::Side::PhoenixGem),
            Some(format!("pdc3_{number:02}p")),
            "school {school} is the panel's row {number}"
        );
        assert_eq!(
            ShadowOfThePhoenix.sotp_template_stem(school, sf_ui::Side::ShadowBlade),
            Some(format!("pdc3_{number:02}s")),
            "school {school} is the panel's row {number}"
        );
    }
    assert_eq!(
        OrderOfDawn.sotp_template_stem(7, sf_ui::Side::PhoenixGem),
        None
    );
}

/// The start map of each slot (`initFirstMap`, PLAY-01-06/-09): Greyfell or the tutorial for
/// slot 0, P101 for slot 1, the side's map for slot 2; the free game has no map of its own.
#[test]
fn the_slot_picks_the_start_map() {
    for (kind, side, expected) in [
        (GameType::OrderOfDawn, false, GREYFELL),
        (
            GameType::BreathOfWinter,
            false,
            "map/campaign2/P101_Mirraw_Thur.map",
        ),
        (
            GameType::ShadowOfThePhoenix,
            false,
            "map/campaign3/P201_Blackwater_Coast.map",
        ),
        (
            GameType::ShadowOfThePhoenix,
            true,
            "map/campaign3/P202_City_Of_Souls.map",
        ),
    ] {
        let mut shell = bare_shell(None);
        shell.game_type = kind;
        shell.sotp_side = side;
        assert!(
            shell.map_path().ends_with(expected),
            "{kind:?}: {}",
            shell.map_path().display()
        );
    }
}

/// The game kind a map file starts as, from its folder: a free-game map is the free game, the
/// addon campaign folders their slots, anything else (the base campaign, a project's map) the
/// first campaign. `--start-map` takes it so a skirmish map starts as the free game does.
#[test]
fn the_map_folder_names_the_game_kind() {
    let kinds = [
        ("map/campaign/000_Greyfell.map", GameType::OrderOfDawn),
        (
            "map/campaign2/P101_Mirraw_Thur.map",
            GameType::BreathOfWinter,
        ),
        (
            "map/campaign3/P201_Blackwater_Coast.map",
            GameType::ShadowOfThePhoenix,
        ),
        ("map/lanfreegame/Coop_08_light.map", GameType::FreeGame),
        (
            "D:\\inst\\MAP\\LanFreeGame\\Coop_08_light.MAP",
            GameType::FreeGame,
        ),
        ("D:\\project\\maps\\my_map.map", GameType::OrderOfDawn),
    ];
    for (path, expected) in kinds {
        assert_eq!(
            GameType::from_map_path(std::path::Path::new(path)),
            expected,
            "{path}"
        );
    }
}

/// `--start-map` starts the full game's load on the map at once (`Shell::start_full_game`): the
/// phase is Loading with that map, the game kind from its folder, and the default avatar for a
/// campaign map - a free-game map takes the free game's ready-made hero instead. A missing map
/// is refused before anything starts.
#[test]
fn start_map_starts_the_full_games_load() {
    let base = std::env::temp_dir().join(format!("openforce-startmap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("map/campaign2")).unwrap();
    std::fs::create_dir_all(base.join("map/lanfreegame")).unwrap();
    let campaign = base.join("map/campaign2/P101_Mirraw_Thur.map");
    std::fs::write(&campaign, b"map").unwrap();
    let free = base.join("map/lanfreegame/Coop_08_light.map");
    std::fs::write(&free, b"map").unwrap();

    let mut shell = bare_shell(None);
    shell.start_full_game(&campaign).unwrap();
    assert_eq!(shell.phase(), Phase::Loading);
    assert_eq!(shell.game_type, GameType::BreathOfWinter);
    assert!(
        shell.avatar.is_some(),
        "a campaign map takes the default avatar"
    );
    assert_eq!(shell.options.map.as_deref(), Some(campaign.as_path()));

    let mut shell = bare_shell(None);
    shell.start_full_game(&free).unwrap();
    assert_eq!(shell.game_type, GameType::FreeGame);
    assert!(
        shell.avatar.is_none(),
        "a free-game map takes the free game's ready-made hero"
    );

    let mut shell = bare_shell(None);
    let e = shell
        .start_full_game(&base.join("no_such.map"))
        .expect_err("a missing map is refused");
    assert!(e.contains("no such map"), "{e}");
    assert_ne!(shell.phase(), Phase::Loading);
    let _ = std::fs::remove_dir_all(&base);
}

/// The save folder per game type (PLAY-01-11): `save\` for slot 0 and free game,
/// `save\campaign2\` and `save\campaign3\` for the addons, under the chosen root.
#[test]
fn the_save_folder_follows_the_game_type() {
    let root = std::env::temp_dir().join(format!("openforce-savedir-{}", std::process::id()));
    for (kind, expected) in [
        (GameType::OrderOfDawn, root.clone()),
        (GameType::FreeGame, root.clone()),
        (GameType::BreathOfWinter, root.join("campaign2")),
        (GameType::ShadowOfThePhoenix, root.join("campaign3")),
    ] {
        let mut shell = bare_shell(Some(root.clone()));
        shell.game_type = kind;
        assert_eq!(shell.save_dir().unwrap(), expected, "{kind:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The settings file names the save folder (`Game.SaveDir`, the portable copy's `saves`); a flag
/// or a test's own folder still wins. The file's value is used when nothing else names one.
#[test]
fn the_settings_file_names_the_save_folder() {
    let root = std::env::temp_dir().join(format!("openforce-cfgdir-{}", std::process::id()));
    let configured = root.join("saves");
    let _ = std::fs::remove_dir_all(&root);
    let mut shell = bare_shell(None);
    shell
        .settings
        .set_str("Game", "SaveDir", &configured.to_string_lossy());
    assert_eq!(shell.save_dir().unwrap(), configured);
    // The add-on's sub-folder still follows the game type under the configured root.
    shell.game_type = GameType::ShadowOfThePhoenix;
    assert_eq!(shell.save_dir().unwrap(), configured.join("campaign3"));
    // `--save-dir` (a test's or the player's own choice) wins over the file.
    let explicit = root.join("explicit");
    let mut shell = bare_shell(Some(explicit.clone()));
    shell
        .settings
        .set_str("Game", "SaveDir", &configured.to_string_lossy());
    assert_eq!(shell.save_dir().unwrap(), explicit);
    let _ = std::fs::remove_dir_all(&root);
}

/// The creation screen at two window sizes, in two states, as PNGs under `SF_CAPTURE_OUT`
/// (skipped without the install, the corpus and the output directory).
#[test]
fn the_creation_screen_is_captured_with_its_hero_preview() {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let (Some(install), Some(corpus), Some(out)) = (
        dir("SPELLFORCE_INSTALL"),
        dir("SPELLFORCE_CORPUS"),
        dir("SF_CAPTURE_OUT"),
    ) else {
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let mut shell = Shell::new(ShellOptions {
        start_map: None,
        install,
        campaign_dir: None,
        corpus: Some(corpus),
        map: None,
        audio: AudioMode::Off,
        mp: Default::default(),
        join_lan: None,
        border_scroll: false,
        config: Some(PathBuf::from("no-such-openforce-settings.cfg")),
        tuning: TuningSource::None,
        art: true,
        autostart: false,
        tutorial: false,
        talk: None,
        hero_at: None,
        hero_spells: None,
        run_dir: None,
        load: None,
        save_dir: None,
        save_sources: None,
        save_at: None,
        reload: false,
        no_scripts: true,
        loot: false,
        feedback: false,
        xp: false,
        rts: false,
        cast: false,
        effects: false,
        stress: false,
        quests: false,
        hud_shots: Vec::new(),
        charwin: None,
        shot: false,
        cutscene: false,
        cloak: false,
    });
    shell.boot().unwrap();
    let shoot = |shell: &mut Shell, name: &str| {
        for (w, h) in [(1920u32, 1080u32), (3440, 1440), (3840, 2160), (3838, 2122)] {
            let frame = shell.frame((w, h)).overlay.expect("the screen image");
            let path = out.join(format!("{name}_{w}x{h}.png"));
            sf_render::capture::write_png(&path, &frame).unwrap();
        }
    };
    // The main menu first (the caption face is compared with the original's capture).
    shoot(&mut shell, "menu");
    shell.open_creator().unwrap();
    {
        let ui = shell.creator.as_mut().unwrap();
        ui.screen.text('S');
    }
    shoot(&mut shell, "defaults");
    {
        let ui = shell.creator.as_mut().unwrap();
        let _ = ui.screen.act(sf_ui::CharAction::Archetype(
            sf_game::avatar::Archetype::BlackMage,
        ));
        let _ = ui.screen.act(sf_ui::CharAction::Female);
        // The head arrows exist while Face is chosen (UI-01-S3).
        let _ = ui.screen.act(sf_ui::CharAction::Face);
        let _ = ui.screen.act(sf_ui::CharAction::HeadNext);
        let _ = ui.screen.act(sf_ui::CharAction::HeadNext);
        let _ = ui.screen.act(sf_ui::CharAction::Body);
        let _ = ui.screen.act(sf_ui::CharAction::ToggleSkipPrologue);
    }
    shoot(&mut shell, "female_mage");
}

/// Accept with "Skip Prologue" unchecked starts the tutorial map and its hero; checked starts
/// Greyfell with the starter kit (UI-01-41).
#[test]
fn skip_prologue_chooses_the_start() {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        return;
    };
    for skip in [false, true] {
        let mut shell = Shell::new(ShellOptions {
            start_map: None,
            install: install.clone(),
            campaign_dir: None,
            corpus: Some(corpus.clone()),
            map: None,
            audio: AudioMode::Off,
            mp: Default::default(),
            join_lan: None,
            border_scroll: false,
            config: Some(PathBuf::from("no-such-openforce-settings.cfg")),
            tuning: TuningSource::None,
            art: false,
            autostart: false,
            tutorial: false,
            talk: None,
            hero_at: None,
            hero_spells: None,
            run_dir: None,
            load: None,
            save_dir: None,
            save_sources: None,
            save_at: None,
            reload: false,
            no_scripts: true,
            loot: false,
            feedback: false,
            xp: false,
            rts: false,
            cast: false,
            effects: false,
            stress: false,
            quests: false,
            hud_shots: Vec::new(),
            charwin: None,
            shot: false,
            cutscene: false,
            cloak: false,
        });
        shell.boot().unwrap();
        shell.open_creator().unwrap();
        let outcome = {
            let ui = shell.creator.as_mut().unwrap();
            if skip {
                let _ = ui.screen.act(sf_ui::CharAction::ToggleSkipPrologue);
            }
            for _ in 0..15 {
                let _ = ui
                    .screen
                    .act(sf_ui::CharAction::StatUp(sf_game::avatar::Stat::Wisdom));
                let _ = ui
                    .screen
                    .act(sf_ui::CharAction::StatUp(sf_game::avatar::Stat::Charisma));
            }
            ui.screen.act(sf_ui::CharAction::Accept)
        };
        shell.creation_outcome(outcome);
        assert_eq!(shell.tutorial, !skip);
        assert!(shell
            .map_path()
            .ends_with(if skip { GREYFELL } else { TUTORIAL }));
        shell.load_game().unwrap();
        let hero = shell.game().unwrap().hero();
        eprintln!("skip={skip}: hero figure {hero}");
    }
}

/// The free-game screen lists the 85 shipped maps; one seat as a computer player, Start builds
/// the map with that player running as the true AI player (AI-01-27), and its economy runs.
#[test]
fn the_free_game_screen_starts_a_map_with_a_true_ai_player() {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        return;
    };
    let mut shell = Shell::new(ShellOptions {
        start_map: None,
        install,
        campaign_dir: None,
        corpus: Some(corpus),
        map: None,
        audio: AudioMode::Off,
        mp: Default::default(),
        join_lan: None,
        border_scroll: false,
        config: Some(PathBuf::from("no-such-openforce-settings.cfg")),
        tuning: TuningSource::None,
        art: false,
        autostart: false,
        tutorial: false,
        talk: None,
        hero_at: None,
        hero_spells: None,
        run_dir: None,
        load: None,
        save_dir: None,
        save_sources: None,
        save_at: None,
        reload: false,
        no_scripts: true,
        loot: false,
        feedback: false,
        xp: false,
        rts: false,
        cast: false,
        effects: false,
        stress: false,
        quests: false,
        hud_shots: Vec::new(),
        charwin: None,
        shot: false,
        cutscene: false,
        cloak: false,
    });
    shell.boot().unwrap();
    // No character save anywhere: an empty save root and an empty set of import folders.
    let saves = std::env::temp_dir().join(format!("netui29-fg-{}", std::process::id()));
    shell.options.save_dir = Some(saves.clone());
    shell.options.save_sources = Some(Vec::new());
    shell.menu_action(MenuAction::FreeGame);
    // The hero comes first (UI-01-66): without a character save the creation screen opens,
    // no character load screen between (UI-01-327), then the free-game screen.
    assert_eq!(shell.phase(), Phase::CharCreate);
    shell.creation_outcome(Some(
        sf_ui::CharOutcome::Start(AvatarChoice::engine_start()),
    ));
    assert_eq!(shell.phase(), Phase::FreeGame);
    let panel = &mut shell.free_ui.as_mut().unwrap().panel;
    // The install has 85 maps, but MAP-01-15's list filter (0x0099D3E0) hides a map without a
    // start point (`test.map` has no chunk 0x35), as `sf-ui`'s panel test pins: 84 are listed.
    assert_eq!(panel.map_count(), 84);
    assert!(panel.maps().iter().all(|m| m.stem != "test"));
    assert!(panel.select_stem("Coop_17_light"));
    assert_eq!(panel.act(sf_ui::FreeGameAction::Accept), None);
    // Seat 0 is the human, seat 1 and 2 start closed: a coop map's computer seats are CLOSED by
    // default (owner decision 11-20, UI-01-66 round 4), so the player opens seat 1 first. The
    // level drop-down picks our Extreme (AI-02-05); the start-point drop-down moves the human to
    // seat 2 (its cell is the hero's start), which turns seat 0 into a second computer player.
    use sf_ui::freegame::Combo;
    assert_eq!(
        panel.slots(),
        &[
            sf_ui::SlotKind::Human,
            sf_ui::SlotKind::Closed,
            sf_ui::SlotKind::Closed
        ],
        "a coop map closes its computer seats"
    );
    panel.act(sf_ui::FreeGameAction::Pick(Combo::Seat(1), 0));
    assert_eq!(panel.slots().get(1), Some(&sf_ui::SlotKind::Computer));
    panel.act(sf_ui::FreeGameAction::Box(Combo::Difficulty));
    assert_eq!(panel.open_combo(), Some(Combo::Difficulty));
    panel.act(sf_ui::FreeGameAction::Pick(Combo::Difficulty, 3));
    assert_eq!(panel.difficulty(), 3);
    panel.act(sf_ui::FreeGameAction::Pick(Combo::Startpoint, 2));
    assert_eq!(panel.human_seat(), Some(2));
    // The seat the human left stays closed (the seat it took was closed); its own controller
    // drop-down opens it as a computer player.
    assert_eq!(panel.slots().first(), Some(&sf_ui::SlotKind::Closed));
    panel.act(sf_ui::FreeGameAction::Pick(Combo::Seat(0), 0));
    assert_eq!(panel.slots().first(), Some(&sf_ui::SlotKind::Computer));
    let shell_seats = panel.maps().get(panel.selected()).unwrap().seats.clone();
    let seat_cell = shell_seats.get(2).unwrap().cell;
    let Some(sf_ui::FreeGameEvent::Start(setup)) = panel.act(sf_ui::FreeGameAction::Start) else {
        panic!("Start gives the setup");
    };
    shell.start_free_game(setup);
    assert_eq!(shell.phase(), Phase::Loading);
    shell.load_game().unwrap();
    assert_eq!(shell.phase(), Phase::InGame);
    {
        let world = shell.game.as_deref().unwrap().world_ref();
        assert!(world.is_free_game());
        // The lobby's level 3 (Extreme) reaches the World as the engine's byte 2 (RACE-01-18).
        assert_eq!(world.difficulty, 2, "the free game's difficulty byte");
        // The computer player is an sf-ai seat (AI-02) at the lobby's level, which the world's
        // seat table keeps for the save.
        assert_eq!(world.computer_seats().get(&2).map(|s| s.level), Some(3));
        assert_eq!(
            world.computer_seats().len(),
            2,
            "seats 0 and 1 are computer players"
        );
        // Every computer seat plays its own race from a plan board of that race (r66): the
        // campaign kit holds human plans only, so a non-human seat had none (0 on the base).
        for (owner, seat) in world.computer_seats() {
            assert!(
                !world.building_plans(*owner, seat.race).is_empty(),
                "seat {owner} (race {}) has building plans",
                seat.race
            );
            assert!(
                !world.unit_plans(*owner, seat.race).is_empty(),
                "seat {owner} (race {}) has unit plans",
                seat.race
            );
            // Each seat's player is bound to its own start point (0x00599040 per player;
            // AI-02-29): a seat's avatar comes back at its own start, never at another's.
            assert!(
                world
                    .bind_points_of(*owner)
                    .iter()
                    .any(|p| p.cell() == seat.home),
                "seat {owner} is bound at its own start {:?}: {:?}",
                seat.home,
                world.bind_points_of(*owner)
            );
        }
        // The human starts on the seat the start-point drop-down chose.
        let hero = world
            .avatar_of(play::HERO_OWNER)
            .and_then(|i| world.figure(i));
        // (the loader puts the hero on the nearest free cell, so within two cells of the seat)
        let hero = hero.map(|f| (i32::from(f.cell.x), i32::from(f.cell.y)));
        let near = |cell: (u16, u16)| {
            hero.map_or(i32::MAX, |h| {
                (h.0 - i32::from(cell.0))
                    .abs()
                    .max((h.1 - i32::from(cell.1)).abs())
            })
        };
        assert!(near(seat_cell) <= 2, "the hero's start cell: {hero:?}");
        // The free-game player is bound to the seat's own start (`AppMenu::StartGame`
        // 0x00599040: with the free-game flag 0x00576530 set, the initial bind point is the
        // caller's start point, not the campaign's first chunk-0x1E `0x301`; AI-02-29). A death
        // with no stone claimed returns there, never across the map (pt-free3 F3-6/F3-7).
        let start = world.map_start.expect("the seat's start is the map start");
        assert_eq!(
            (i32::from(start.x), i32::from(start.y)),
            (i32::from(seat_cell.0), i32::from(seat_cell.1)),
            "the map start is the human seat's cell"
        );
        assert!(
            world
                .bind_points_of(play::HERO_OWNER)
                .iter()
                .any(|p| p.cell() == start),
            "the human is bound at its seat's start: {:?}",
            world.bind_points_of(play::HERO_OWNER)
        );
    }
    {
        let world = shell.game.as_deref().unwrap().world_ref();
        let seats = &shell_seats;
        let hero = world
            .avatar_of(play::HERO_OWNER)
            .and_then(|i| world.figure(i))
            .map(|f| (i32::from(f.cell.x), i32::from(f.cell.y)));
        let near = |cell: (u16, u16)| {
            hero.map_or(i32::MAX, |h| {
                (h.0 - i32::from(cell.0))
                    .abs()
                    .max((h.1 - i32::from(cell.1)).abs())
            })
        };
        assert!(
            near(seats.first().unwrap().cell) > 2 && near(seats.get(1).unwrap().cell) > 2,
            "the hero is not on another seat"
        );
        let computer = shell.game.as_deref().unwrap().computer().unwrap();
        assert_eq!(
            computer.seat(2).map(|s| s.setup.difficulty),
            Some(sf_ai::Difficulty::Extreme)
        );
        assert!(
            world.avatar_of(2).is_some(),
            "the computer player has its avatar"
        );
        // r67: a computer avatar stands on a walkable cell by its seat, never on the start
        // point itself (the bindstone's anchor, in no walk sector: it could never move).
        for owner in world.computer_seats().keys() {
            let avatar = world
                .avatar_of(*owner)
                .and_then(|i| world.figure(i))
                .unwrap();
            assert_ne!(
                world.grid.sector(avatar.cell),
                0,
                "seat {owner}'s avatar at {:?} can walk",
                avatar.cell
            );
        }
        assert!(world.avatar_of(play::HERO_OWNER).is_some());
        // r68: each computer seat plays its own hero of the lobby's list (pdm_01, pdm_02, ...),
        // built as the player's predefined avatar is - the template's head word and sex on the
        // figure, which the renderer dresses it with - and its avatar is named after it. On the
        // base the second seat drew `pdm_01p`, the first seat's hero again (same head, same
        // name), and no name reached the HUD ("Figure N").
        let boot = shell.boot.as_ref().unwrap();
        let names = super::freegame::computer_avatar_names(world, boot);
        assert_eq!(names.len(), 2, "both computer avatars are named: {names:?}");
        let mut heads = Vec::new();
        for (slot, name) in &names {
            let figure = world.figure(*slot).unwrap();
            assert_eq!(figure.job.task, sf_game::figure::KIND_AVATAR);
            assert!(!name.trim().is_empty() && !name.starts_with("Figure"));
            assert_ne!(figure.head, 0, "the template's head word is on the figure");
            heads.push(figure.head);
        }
        let distinct: std::collections::BTreeSet<&String> = names.values().collect();
        assert_eq!(distinct.len(), 2, "two different heroes: {names:?}");
        // pdm_01 (Nordmann: head 8, male) and pdm_02 (Adelssohn: head 5, male).
        heads.sort_unstable();
        assert_eq!(heads, [5, 8]);
    }
    // The game is on at the start. (r66: the computer players now play from a full plan board,
    // so within ten minutes they reach the lone level-1 test hero and the game may end; the
    // economy is checked at 6000 ticks, the outcome at 600.)
    for _ in 0..600 {
        shell.tick();
    }
    assert_eq!(shell.free_outcome(), None, "the game is still on");
    for _ in 0..5400 {
        shell.tick();
    }
    let world = shell.game.as_deref().unwrap().world_ref();
    let claimed = world.rts.monuments.values().any(|m| m.owner == 2);
    assert!(claimed, "the computer player claimed a monument");
    // Whatever the outcome, the next lines make it a loss of the human's side.
    shell.free_outcome = None;
    // The human's side is wiped out: the engine's defeat test (no living figure, no bindstone)
    // ends the game as lost.
    {
        let game = shell.game.as_deref_mut().unwrap();
        let world = game.world_for_script();
        let slots: Vec<u16> = world
            .figures()
            .filter(|(_, f)| f.owner == play::HERO_OWNER)
            .map(|(i, _)| i)
            .collect();
        for slot in slots {
            if let Some(f) = world.figure_mut(slot) {
                f.flags |= figure_flags::DEAD;
            }
        }
        let held: Vec<u16> = world
            .rts
            .monuments
            .iter()
            .filter(|(_, m)| m.owner == play::HERO_OWNER)
            .map(|(k, _)| *k)
            .collect();
        for k in held {
            if let Some(m) = world.rts.monuments.get_mut(&k) {
                m.owner = 0;
            }
        }
    }
    shell.tick();
    assert_eq!(shell.free_outcome(), Some(FreeOutcome::Lost));

    // A death with no stone claimed comes back at the seat's own start (the world's death pass
    // and placement), never across the map or in another seat's base (pt-free3 F3-7): the loader
    // bound the player there (AppMenu::StartGame 0x00599040's free-game branch, AI-02-29).
    let world = shell.game.as_deref_mut().unwrap().world_for_script();
    let start = world.map_start.expect("the map start");
    let avatar = world.avatar_of(play::HERO_OWNER).expect("the avatar");
    if let Some(f) = world.figure_mut(avatar) {
        f.flags &= !figure_flags::DEAD;
        f.stats.life.used = 0;
    }
    world.deal_damage(0, avatar, 0x7FFF);
    assert!(
        world.request_respawn(play::HERO_OWNER),
        "a dead free-game avatar may ask for its rebirth"
    );
    let mut planner = sf_game::GridPlanner;
    for _ in 0..4 {
        world.step(&mut planner);
    }
    // A bindstone on the start holds the avatar first (CAMPAIGN-01-16c), 1200 ticks at most.
    for _ in 0..1_200 {
        if world.avatar_waits_in(play::HERO_OWNER).is_none() {
            break;
        }
        world.step(&mut planner);
    }
    let cell = world.figure(avatar).expect("the avatar").cell;
    assert!(
        !world
            .figure(avatar)
            .is_some_and(|f| f.has_flag(figure_flags::DEAD)),
        "the avatar is alive again"
    );
    assert!(
        sf_game::buildings::engine_distance(cell, start) <= 10,
        "the rebirth is at the seat's start ({}, {}), not ({}, {})",
        start.x,
        start.y,
        cell.x,
        cell.y
    );
}

/// The tuning source picks the file it says (`--tuning`, `--no-tuning`; round 47).
#[test]
fn the_tuning_source_names_the_file_or_none() {
    let mut shell = bare_shell(None);
    shell.options.tuning = TuningSource::None;
    assert_eq!(shell.tuning_path(), None);
    shell.options.tuning = TuningSource::File(PathBuf::from("C:/OpenForce/tuning.conf"));
    assert_eq!(
        shell.tuning_path(),
        Some(PathBuf::from("C:/OpenForce/tuning.conf"))
    );
}

/// The game's own tuning in the save list's form: nothing for the shipped rules, the mods and the
/// rules hash otherwise (the list's mod-mismatch warning, `docs/MODS.md` 6.2).
#[test]
fn the_run_tuning_is_reported_only_when_it_differs_from_the_defaults() {
    let mut shell = bare_shell(None);
    assert_eq!(shell.my_tuning(), None);
    shell.tuning_mods = vec!["balance".to_string()];
    let tuning = shell.my_tuning().expect("the mod set");
    assert_eq!(tuning.mods, ["balance"]);
    assert_eq!(tuning.rules_hash, sf_game::Rules::default().hash());
    shell.tuning_mods.clear();
    shell.tuning_rules = sf_game::Rules {
        loot_reach: 12,
        ..sf_game::Rules::default()
    };
    let tuning = shell.my_tuning().expect("the changed rules");
    assert!(tuning.mods.is_empty());
    assert_eq!(tuning.rules_hash, shell.tuning_rules.hash());
}

/// The loading worker opens the art through its own shell, and the HD textures / HD models
/// switches it applies come from that shell's settings: a worker holding the shipped defaults
/// built the art HD-on while the window applied the player's HD-off (round 48, vis-quality: every
/// streamed texture's shape disagreed with its file and drew as a black placeholder).
#[test]
fn the_loading_worker_takes_the_players_hd_settings() {
    let options = bare_shell(None).options.clone();
    let off = sf_ui::Settings::from_text("Graphic.HdTextures=0\nGraphic.HDModels=0\n");
    let worker = Shell::load_worker(options.clone(), off);
    assert!(!hdtextures::enabled(worker.settings()));
    assert!(!hdmodels::enabled(worker.settings()));
    // The default player (no keys) keeps both on.
    let on = Shell::load_worker(options, sf_ui::Settings::from_text(""));
    assert!(hdtextures::enabled(on.settings()));
    assert!(hdmodels::enabled(on.settings()));
}

/// r70: the hero played last is kept in the settings (not in the game's files), a name the file
/// cannot hold or the unnamed default player is not kept, and deleting that hero clears it.
#[test]
fn the_last_avatar_is_remembered_and_forgotten_in_the_settings() {
    let mut shell = bare_shell(None);
    assert_eq!(shell.last_avatar(), None);
    shell.remember_avatar("Zork");
    assert_eq!(shell.last_avatar().as_deref(), Some("Zork"));
    assert_eq!(
        shell.settings.get_str("Game", "LastAvatar"),
        Some("Zork"),
        "the key is OpenForce's own setting"
    );
    shell.remember_avatar(crate::saves::DEFAULT_PLAYER);
    shell.remember_avatar("say \"hi\"");
    assert_eq!(shell.last_avatar().as_deref(), Some("Zork"));
    shell.forget_avatar("Somebody");
    assert_eq!(shell.last_avatar().as_deref(), Some("Zork"));
    shell.forget_avatar("zork");
    assert_eq!(shell.last_avatar(), None);
}

/// r70: Quickload looks at every campaign's folder and the free game's (the base folder), never at
/// the character saves, and takes the newest file.
#[test]
fn quickload_looks_in_every_campaign_folder_and_skips_the_character_saves() {
    let base =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/savemenu-r70/unit-quickload");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let make = |rel: &str, secs: u64| {
        let path = base.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"x").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
        path
    };
    let order = make("Hero~order.sav", 1_000);
    let winter = make("campaign2/Hero~winter.sav", 3_000);
    let phoenix = make("campaign3/Hero~phoenix.sav", 2_000);
    make("CHAR/Hero~char.sav", 9_000);
    let mut shell = bare_shell(Some(base.clone()));
    shell.options.save_sources = Some(Vec::new());
    let mut files = shell.quickload_files();
    files.sort();
    let mut want = vec![order, winter.clone(), phoenix];
    want.sort();
    assert_eq!(files, want, "three campaign folders, no CHAR file");
    assert_eq!(
        crate::saves::newest_save_file(&files, |_| true),
        Some(winter),
        "the newest save wins whatever its campaign"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// P4 (pt-sotp): the predefined panel's 3-D preview dressed the creation screen's default hero
/// for every pick, so the light, heavy and ranged heroes looked alike. Each template now has its
/// own figure (head, school, worn kit) and so its own preview key.
#[test]
fn the_predefined_heroes_preview_as_themselves() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.join("pak").is_dir())
    else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    for stems in [
        ["pdc3_01p", "pdc3_04p", "pdc3_08p"],
        ["pds_01", "pds_02", "pds_03"],
    ] {
        let keys: Vec<_> = stems
            .iter()
            .map(|stem| {
                creation::predefined_preview(&catalogs, stem)
                    .unwrap_or_else(|| panic!("{stem} has no preview"))
                    .0
            })
            .collect();
        let distinct: std::collections::BTreeSet<_> = keys.iter().collect();
        assert_eq!(
            distinct.len(),
            stems.len(),
            "the heroes {stems:?} share a preview: {keys:?}"
        );
    }
    // The side's suffix names the Shadow of the Phoenix's template.
    assert_eq!(
        creation::template_stem("pdc3_04", true, sf_ui::Side::ShadowBlade),
        "pdc3_04s"
    );
    assert_eq!(
        creation::template_stem("pds_02", false, sf_ui::Side::PhoenixGem),
        "pds_02"
    );
}

/// U12 / PLAY-01-17 (pt-tut4 W3): the prologue does **not** continue as a map change. The engine
/// ends it by starting the campaign again (`0x005855A0` -> `0x0059A730` -> `0x00575C70` +
/// `AppMenu::StartGame`), with the created avatar restored from the snapshot `0x00576040` took
/// before the prologue's template was applied. The shell does the same: the travel is dropped,
/// the campaign map becomes the map a new game starts on, and the created hero is the avatar.
/// Nothing of the prologue's own state is kept.
#[test]
fn the_prologue_ends_as_a_new_campaign_game() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let created = created_hero("Gareth", 2, sf_game::avatar::Archetype::HeavyFighter);
    let mut shell = bare_shell(None);
    shell.game_type = GameType::OrderOfDawn;
    shell.tutorial = true;
    shell.avatar = Some(created.clone());
    shell.prologue_avatar = Some(created.clone());
    shell.boot = Some(Boot {
        catalogs,
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    });
    shell.travel = Some(prologue_travel(&install));
    shell.prologue_hand_over();

    assert!(
        shell.travel.is_none(),
        "the prologue's map change is not a map change: the campaign starts anew"
    );
    assert_eq!(
        shell.options.map.as_deref(),
        Some(prologue_greyfell(&install).as_path()),
        "the campaign map is the map a new game starts on"
    );
    assert_eq!(
        shell.avatar.as_ref().map(|a| a.name.as_str()),
        Some("Gareth")
    );
    assert!(!shell.tutorial, "the prologue is over");
    assert!(
        shell.prologue_avatar.is_none(),
        "the hand-over happens once"
    );
}

/// W3 end to end: the campaign map arrives with the hero **as created**. The travel's carry holds
/// everything the prologue's avatar had (Tahira's figure at level 6 with her worn set, her spell
/// scroll, her purse, her experience, her skills, her bind points), and none of it may arrive:
/// the engine's hand-over restores the created avatar and starts a new campaign game, so the
/// arriving hero has his own sheet at level 1 with his archetype's kit and skills, the slot's
/// kit on the boards, no purse and no prologue bind point.
#[test]
fn nothing_of_the_prologue_arrives_on_the_campaign_map() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let tahira = catalogs
        .tutorial
        .as_ref()
        .expect("the install ships FT_Tutorial.des")
        .choice
        .clone();
    let created = created_hero(
        "Gareth",
        if tahira.head == 1 { 2 } else { 1 },
        sf_game::avatar::Archetype::HeavyFighter,
    );
    let mut shell = bare_shell(None);
    shell.game_type = GameType::OrderOfDawn;
    shell.tutorial = true;
    shell.avatar = Some(tahira.clone());
    shell.prologue_avatar = Some(created.clone());
    let boot_catalogs = catalogs.clone();
    shell.boot = Some(Boot {
        catalogs: boot_catalogs,
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    });
    shell.travel = Some(prologue_travel(&install));
    shell.start_loading();
    shell.load_game().expect("the campaign map builds");

    assert_eq!(shell.hero_name, "Gareth", "the created hero's name");
    let world = shell.game.as_ref().expect("a running game").world_ref();
    assert_eq!(world.platform, 63, "the campaign map is Greyfell");
    let hero = world.avatar().expect("the arrived avatar");
    let figure = world.figure(hero).expect("the avatar's figure");
    // His own figure, as the creation screen made it: sheet, head, sex, level 1.
    let created_figure = shell
        .boot
        .as_ref()
        .and_then(|b| b.catalogs.new_avatar(&created, figure.cell))
        .expect("the created hero builds");
    assert_eq!(figure.head, created.head);
    assert!(!figure.has_flag(sf_game::figure::figure_flags::FEMALE));
    assert_eq!(figure.level, 1, "a created hero starts at level 1");
    assert_eq!(
        figure
            .stats
            .get(sf_game::avatar::Stat::Strength.attribute())
            .base,
        created.stat(sf_game::avatar::Stat::Strength),
        "his own Strength, not the prologue's five spent points"
    );
    assert_eq!(
        figure.equipment, created_figure.equipment,
        "his archetype's kit, not Tahira's worn set"
    );
    // His school's ability slots, not Tahira's white/elemental magic.
    assert_eq!(
        world
            .xp
            .abilities(sf_game::avatar::HERO_OWNER)
            .map(|slots| slots.to_vec()),
        Some(created.ability_slots().to_vec())
    );
    // The prologue's experience, purse, bag and bind points are gone.
    assert!(
        world
            .xp
            .hero(sf_game::avatar::HERO_OWNER)
            .is_none_or(|p| p.level <= 1 && p.xp == 0),
        "no prologue experience arrives"
    );
    assert_eq!(world.loot.copper(sf_game::avatar::HERO_OWNER), 0);
    let bag: Vec<(u8, u16)> = world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .map(|b| b.entries.iter().map(|e| (e.page, e.item)).collect())
        .unwrap_or_default();
    let tahira_items: Vec<u16> = catalogs
        .tutorial
        .as_ref()
        .map(|t| t.kit.equipment.iter().map(|(_, i)| *i).collect())
        .unwrap_or_default();
    assert!(
        !bag.iter().any(|(_, item)| tahira_items.contains(item))
            || bag.iter().all(|(page, _)| *page != 0x09),
        "the prologue's own items are not in the bag: {bag:?}"
    );
    assert!(
        bag.iter().all(|(_, item)| *item != 1578),
        "the prologue's spell scroll did not arrive: {bag:?}"
    );
    assert!(
        !world
            .bind_points
            .iter()
            .any(|p| p.platform == TUTORIAL_PLATFORM),
        "the prologue's bind points did not arrive: {:?}",
        world.bind_points
    );
}

/// AUTO-DEF (owner 2026-11-24): in the **campaign** the app's default `AvatarAutoAttack` is 0
/// (off, O3-1), and the avatar still defends itself where it stands. The engine's idle battle
/// check does not know our setting: an adjacent enemy is answered (T-001: all seven of the hero's
/// own starts were against an adjacent enemy, COMBAT-01-33), one out of its blow's reach is not
/// walked after. Before AUTO-DEF a mode-0 figure returned from the whole check and stood still
/// while an orc beat it down. The map's own hostile creature is moved beside the avatar (Greyfell's
/// hostiles stand far off at its start); the map's Lua is off, as in the other loader fixtures, so
/// the campaign's intro does not move either figure.
#[test]
fn a_campaign_avatars_setting_off_still_answers_a_melee_attacker_in_reach() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let mut shell = bare_shell(None);
    shell.game_type = GameType::OrderOfDawn;
    shell.options.install = install.clone();
    shell.options.map = Some(prologue_greyfell(&install));
    shell.avatar = Some(created_hero(
        "Gareth",
        2,
        sf_game::avatar::Archetype::HeavyFighter,
    ));
    shell.boot = Some(Boot {
        catalogs,
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    });
    shell.start_loading();
    shell.load_game().expect("the campaign map builds");
    let owner = sf_game::avatar::HERO_OWNER;
    let (hero, from) = {
        let world = shell.game.as_deref().unwrap().world_ref();
        assert_eq!(
            world.auto_attack.avatar, 0,
            "the app's default setting is off (O3-1)"
        );
        let hero = world.avatar_of(owner).expect("the campaign's avatar");
        let from = world.figure(hero).expect("the avatar's figure").cell;
        (hero, from)
    };
    // The map's nearest hostile blow-fighter, moved beside the avatar.
    let hostile = {
        let world = shell.game.as_deref_mut().unwrap().world_for_script();
        let found = world
            .figures()
            .filter(|(_, f)| {
                !f.is_free()
                    && f.building == 0
                    && f.master == 0
                    && f.melee.max_range >= 1
                    && world.standing_of(owner, f) == sf_game::battle::Standing::Hostile
            })
            .min_by_key(|(i, f)| (sf_game::buildings::engine_distance(f.cell, from), *i))
            .map(|(i, f)| (i, f.cell, f.stats.life.current()));
        let Some((index, _, full)) = found else {
            println!("skip: the campaign map ships no hostile figure");
            return;
        };
        let beside = [
            (from.x + 1, from.y),
            (from.x.saturating_sub(1), from.y),
            (from.x, from.y + 1),
            (from.x, from.y.saturating_sub(1)),
        ]
        .into_iter()
        .map(|(x, y)| sf_game::Cell::new(x, y))
        .find(|c| world.grid.passable(*c))
        .expect("a free cell beside the avatar");
        if let Some(f) = world.figure_mut(index) {
            f.cell = beside;
            // A fighting figure's idle job (42): it takes its own battle check and swings, so the
            // avatar answers a blow and not merely an enemy standing there.
            f.job.id = sf_game::JobId::WARRIOR_NOTHING;
        }
        Some((index, full))
    };
    let Some((hostile, life)) = hostile else {
        return;
    };
    let mut jobs: Vec<u16> = Vec::new();
    let mut life_min = life;
    let mut moved = 0u16;
    for _ in 0..600 {
        shell.tick();
        let world = shell.game.as_deref().unwrap().world_ref();
        let Some(h) = world.figure(hero) else {
            break;
        };
        jobs.push(h.job.id.0);
        moved = moved.max(sf_game::buildings::engine_distance(from, h.cell));
        if let Some(e) = world.figure(hostile) {
            life_min = life_min.min(e.stats.life.current());
        }
    }
    println!(
        "campaign: jobs {jobs:?}, the avatar moved {moved} cells from {from:?}, the hostile's \
         life {life} -> {life_min}"
    );
    assert!(
        jobs.contains(&sf_game::JobId::HIT_TARGET.0),
        "the mode-0 campaign avatar answers the enemy in reach (job 40): {jobs:?}"
    );
    assert!(
        life_min < life,
        "the avatar's blow lands on the hostile: {life} -> {life_min}"
    );
    assert!(
        moved <= 1,
        "the avatar stays where it stands (moved {moved} cells from {from:?})"
    );
}

/// PLAY-01-17: the prologue-played and the prologue-skipped game start the campaign **alike** -
/// the same map, the same hero as created, the same kit, the same boards, purse and binds. The
/// hand-over is the start code, not a copy of state (`prologue_hand_over` drops the map change and
/// the campaign map is built as a new game's first map). Before, the prologue's avatar carried
/// Tahira's level, points, worn set and her whole player database into Greyfell (W3).
#[test]
fn a_prologue_game_and_a_skipped_prologue_start_the_campaign_alike() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let tahira = catalogs
        .tutorial
        .as_ref()
        .expect("the install ships FT_Tutorial.des")
        .choice
        .clone();
    let created = created_hero(
        "Gareth",
        if tahira.head == 1 { 2 } else { 1 },
        sf_game::avatar::Archetype::HeavyFighter,
    );
    let boot = || Boot {
        catalogs: catalogs.clone(),
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    };
    // The skipped prologue: the campaign map is the new game's first map.
    let mut skipped = bare_shell(None);
    skipped.game_type = GameType::OrderOfDawn;
    skipped.avatar = Some(created.clone());
    skipped.options.map = Some(prologue_greyfell(&install));
    skipped.boot = Some(boot());
    skipped.start_loading();
    skipped.load_game().expect("the skipped start's map builds");
    // The played prologue: the same start, reached through the hand-over.
    let mut played = bare_shell(None);
    played.game_type = GameType::OrderOfDawn;
    played.tutorial = true;
    played.avatar = Some(tahira.clone());
    played.prologue_avatar = Some(created.clone());
    played.boot = Some(boot());
    played.travel = Some(prologue_travel(&install));
    played.start_loading();
    played.load_game().expect("the hand-over's map builds");

    assert_eq!(
        player_fingerprint(&played),
        player_fingerprint(&skipped),
        "the two starts differ only in the prologue having happened"
    );
}

/// TUT-1 (PLAY-01-17): the cloaked map change - the default in the real game - starts its build
/// worker at the pan's first frame, so the prologue's hand-over must be decided **before** the
/// worker takes the travel, not later in `start_loading`. The order the cloak runs (`cloak_begin`:
/// gate, then `spawn_load`; the freeze: `start_loading`; then the install) builds the same
/// Greyfell as a skipped prologue; the order it had (worker first, hand-over after) built it from
/// Tahira's carry - her figure, plans and spellbook - under the created hero's name.
#[test]
fn the_cloaked_prologue_exit_hands_over_before_the_worker_builds() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let tahira = catalogs
        .tutorial
        .as_ref()
        .expect("the install ships FT_Tutorial.des")
        .choice
        .clone();
    let created = created_hero(
        "Gareth",
        if tahira.head == 1 { 2 } else { 1 },
        sf_game::avatar::Archetype::HeavyFighter,
    );
    let boot = || Boot {
        catalogs: catalogs.clone(),
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    };
    let prologue_shell = || {
        let mut shell = bare_shell(None);
        shell.game_type = GameType::OrderOfDawn;
        shell.tutorial = true;
        shell.avatar = Some(tahira.clone());
        shell.prologue_avatar = Some(created.clone());
        shell.boot = Some(boot());
        shell
    };
    let finish = |shell: &mut Shell| {
        let built = loop {
            if let Some(built) = shell.poll_load() {
                break built.expect("the campaign map builds");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        shell.finish_load(built);
    };
    // The skipped prologue: the reference start.
    let mut skipped = bare_shell(None);
    skipped.game_type = GameType::OrderOfDawn;
    skipped.avatar = Some(created.clone());
    skipped.options.map = Some(prologue_greyfell(&install));
    skipped.boot = Some(boot());
    skipped.start_loading();
    skipped.load_game().expect("the skipped start's map builds");
    let reference = player_fingerprint(&skipped);

    // The cloak's order: the gate, the worker, then the freeze's `start_loading`.
    let mut cloaked = prologue_shell();
    let travel = prologue_travel(&install);
    cloaked.travel = cloaked.prologue_gate(travel);
    assert!(cloaked.travel.is_none(), "the prologue's travel is dropped");
    cloaked.spawn_load();
    cloaked.start_loading();
    finish(&mut cloaked);
    assert_eq!(
        player_fingerprint(&cloaked),
        reference,
        "the cloaked exit starts the campaign as a skipped prologue does"
    );

    // The order it had: the worker took the travel first. Its build is the defect.
    let mut late = prologue_shell();
    late.travel = Some(prologue_travel(&install));
    late.spawn_load();
    late.start_loading();
    finish(&mut late);
    assert_ne!(
        player_fingerprint(&late),
        reference,
        "(control) a worker started before the hand-over builds from the prologue's carry"
    );
}

/// A map change off the prologue's map, carrying everything the prologue's avatar had: Tahira's
/// figure at level 6 with her worn set and five spent points, her spell scroll, 8487 copper, her
/// experience, her skills and her bind point on the prologue's platform.
fn prologue_travel(install: &Path) -> travel::Travel {
    let catalogs = crate::play::Catalogs::load(Some(install)).unwrap();
    let tahira = catalogs
        .tutorial
        .as_ref()
        .expect("the install ships FT_Tutorial.des")
        .choice
        .clone();
    let (mut figure, _) = catalogs
        .tutorial_avatar(sf_game::Cell::new(144, 196))
        .expect("the tutorial hero builds");
    figure.level = 6;
    figure
        .stats
        .get_mut(sf_game::avatar::Stat::Strength.attribute())
        .base += 5;
    let mut carry = sf_game::World::new(
        sf_game::MapGrid::flat(16),
        sf_game::JobTable::from_millis(&[]),
    );
    let mut carry = {
        carry
            .spawn_figure(0, sf_game::Cell::new(144, 196), sf_game::avatar::HERO_OWNER)
            .expect("a free figure slot");
        carry
            .take_player_carry(sf_game::avatar::HERO_OWNER)
            .unwrap()
    };
    carry.figure = figure;
    let mut bag = sf_game::loot::Inventory::default();
    bag.add(1578, 1, false);
    carry.inventory = Some(bag);
    carry.copper = 8487;
    carry.progress = Some(sf_game::experience::HeroProgress {
        level: 6,
        xp: 3225,
        stat_points: 0,
        ability_points: 2,
    });
    carry.abilities = Some(tahira.ability_slots().to_vec());
    carry.bind_points = vec![sf_game::BindPoint::at(
        TUTORIAL_PLATFORM,
        sf_game::Cell::new(183, 443),
    )];
    travel::Travel {
        map: prologue_greyfell(install),
        platform: 63,
        title: "Greyfell".to_string(),
        arrival: sf_game::Cell::new(69, 265),
        carry,
        script: None,
        dump: None,
        lost: Vec::new(),
    }
}

/// Greyfell's map file in the install (`map\campaign\000_Greyfell.map`).
fn prologue_greyfell(install: &Path) -> PathBuf {
    install
        .join("map")
        .join("campaign")
        .join("000_Greyfell.map")
}

/// Everything the player's start gives the hero, as one comparable string: the figure (head, sex,
/// level, the fourteen base words, life/mana, the worn slots), the ability slots, the spell bar,
/// the bag's rows, the purse and the bind points.
fn player_fingerprint(shell: &Shell) -> String {
    let world = shell.game.as_ref().expect("a running game").world_ref();
    let hero = world.avatar().expect("the avatar");
    let figure = world.figure(hero).expect("the avatar's figure");
    let words: Vec<u16> = sf_game::avatar::Stat::SCREEN
        .iter()
        .map(|s| figure.stats.get(s.attribute()).base)
        .collect();
    let mut bag: Vec<(u8, u16, u16)> = world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .map(|b| {
            b.entries
                .iter()
                .map(|e| (e.page, e.item, e.count))
                .collect()
        })
        .unwrap_or_default();
    bag.sort_unstable();
    format!(
        "name={} head={} female={} level={} cell={:?} words={words:?} life={:?} mana={:?} \
         worn={:?} abilities={:?} bar={:?} bag={bag:?} copper={} binds={:?}",
        shell.hero_name,
        figure.head,
        figure.has_flag(sf_game::figure::figure_flags::FEMALE),
        figure.level,
        figure.cell,
        (figure.stats.life.max(), figure.stats.life.current()),
        (figure.stats.mana.max(), figure.stats.mana.current()),
        figure.equipment,
        world.xp.abilities(sf_game::avatar::HERO_OWNER),
        world.spellbook(hero),
        world.loot.copper(sf_game::avatar::HERO_OWNER),
        world.bind_points,
    )
}

/// SAVE-01-T17 (save3): a session resumed from a save written on the prologue's map has no shell
/// choice of its own - `avatar` is empty - and the save carries the created hero; the hand-over
/// takes that hero and starts the campaign anew, exactly as the plain path does.
#[test]
fn a_prologue_restored_from_a_save_hands_over_without_a_shell_choice() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let created = created_hero("Gareth", 2, sf_game::avatar::Archetype::HeavyFighter);
    let mut shell = bare_shell(None);
    shell.game_type = GameType::OrderOfDawn;
    // A loaded game: no creation choice in the shell, only the save's record.
    shell.avatar = None;
    shell.tutorial = true;
    shell.prologue_avatar = Some(created.clone());
    shell.boot = Some(Boot {
        catalogs,
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    });
    shell.travel = Some(prologue_travel(&install));
    shell.prologue_hand_over();

    assert_eq!(
        shell.avatar.as_ref().map(|a| a.name.as_str()),
        Some("Gareth"),
        "the created hero the save carried is the campaign's avatar"
    );
    assert!(!shell.tutorial, "the prologue is over");
    assert!(shell.travel.is_none(), "the campaign starts anew");
}

/// PLAY-01-07/-08 (bowfix report (a), pt-bow2 B3): a Breath of Winter start holds the slot's
/// kit - `sk_all_addoncampaign.des`: the six races' building and unit plans and the six worker
/// creos - whether the hero was created or picked from the predefined panel. The template's own
/// `[Plans]` is the Shadow of the Phoenix's kit rule (slot 2) and the tutorial's.
#[test]
fn a_breath_of_winter_start_holds_the_add_on_kit() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let kit = catalogs
        .plan_kit_addon
        .clone()
        .expect("the install ships sk_all_addoncampaign.des");
    let created = created_hero("Aryn", 1, sf_game::avatar::Archetype::LightFighter);

    let map = install
        .join("map")
        .join("Campaign2")
        .join("P101_Mirraw_Thur.map");
    if !map.is_file() {
        return;
    }
    let mut shell = bare_shell(None);
    shell.game_type = GameType::BreathOfWinter;
    shell.avatar = Some(created);
    shell.options.map = Some(map);
    shell.boot = Some(Boot {
        catalogs,
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    });
    shell.start_loading();
    shell.load_game().expect("the add-on's first map builds");
    let bag = the_add_on_kits_pages(&shell, &kit);
    assert!(!bag.is_empty());
}

/// The same for a PREDEFINED add-on hero (`pds_02`): its template carries no `[Plans]`, so the
/// start used to take the (empty) template set and leave the board and the rune board empty.
#[test]
fn a_predefined_add_on_hero_starts_with_the_add_on_kit() {
    let Some(install) = install() else {
        return;
    };
    let kit = crate::play::Catalogs::load(Some(&install))
        .unwrap()
        .plan_kit_addon
        .clone()
        .expect("the install ships sk_all_addoncampaign.des");
    let Some(shell) = breath_of_winter_shell(&install) else {
        return;
    };
    the_add_on_kits_pages(&shell, &kit);
}

/// pt-bow2 B3 (lead addendum): a save holds exactly the inventory the hero has, and a load
/// re-grants exactly that - no starter kit on top of a held inventory. The quickload that grew
/// the bag from 1 item to 11 wrote the *Greyfell* slot kit into a Breath of Winter save; with the
/// add-on start's own kit in the bag the writer keeps the world's inventory (`fresh::kit_pages`'s
/// rule: a hero that holds an inventory keeps exactly what it holds).
#[test]
fn a_load_holds_exactly_the_inventory_the_save_holds() {
    let Some(install) = install() else {
        return;
    };
    let shell = breath_of_winter_shell(&install).expect("the add-on's first map builds");
    let kit = crate::play::Catalogs::load(Some(&install))
        .unwrap()
        .plan_kit_addon
        .clone()
        .expect("the install ships sk_all_addoncampaign.des");
    let before = the_hero_bag(&shell);
    assert!(!before.is_empty(), "the add-on start holds its kit");
    the_add_on_kits_pages(&shell, &kit);
    let game = shell.game.as_ref().expect("a running game");
    let bytes = shell
        .fresh_save_bytes_with_label(game, None, &[], "KIT")
        .expect("the save writes");
    let dir = std::env::temp_dir().join("openforce-createfix-kit");
    let path = crate::saves::write_save(&dir, "Hero~KIT.sav", &bytes).expect("written");

    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let mut loaded = bare_shell(Some(dir.clone()));
    loaded.options.install = install.clone();
    loaded.options.load = Some(path);
    loaded.boot = Some(Boot {
        catalogs,
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    });
    loaded.start_loading();
    loaded.load_game().expect("the save loads");
    let after = the_hero_bag(&loaded);
    let _ = std::fs::remove_dir_all(&dir);
    // The loaded bag is the add-on kit's (all six races), not the slot-0 kit the writer used to
    // add on top of a Breath of Winter save.
    the_add_on_kits_pages(&loaded, &kit);
    assert_eq!(
        before, after,
        "the load re-grants exactly the inventory the save holds"
    );
}

/// CAM-01-10: a save carries the camera's own block (chunk `0xFA1`) and a load puts the view back
/// where the player left it; a new game starts at the default view. The second save of the loaded
/// game is the loaded file byte for byte, because the camera has not moved: the source block is
/// kept untouched (a retail save's own camera bytes survive a resave).
#[test]
fn a_saved_camera_comes_back_after_a_load() {
    let Some(install) = install() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("openforce-camera-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut shell = running_shell(&install, Some(dir.clone()));
    let hero_cell = {
        let game = shell.game.as_ref().expect("a running game");
        let hero = game.world_ref().figure(game.hero()).expect("the avatar");
        hero.cell
    };
    let side = sf_render::std_camera::CELL_SIZE;
    // A new game starts at the default view: on the avatar's cell, north, zoom step 2 (CAM-01-02).
    let game = shell.game.as_ref().expect("a running game");
    assert_eq!(
        game.camera_save(),
        sf_gamesave::camera::CameraSave::Standard {
            target: [
                f32::from(hero_cell.x) * side,
                f32::from(hero_cell.y) * side,
                0.0
            ],
            yaw: 0.0,
            roll: 0.0,
            step: 2,
        },
        "a new game uses the default view"
    );
    // Look somewhere else: a target away from the avatar, a turned yaw and the far step.
    let view = sf_gamesave::camera::CameraSave::Standard {
        target: [123.5, 456.25, 0.0],
        yaw: 1.2,
        roll: 0.0,
        step: 3,
    };
    shell
        .game
        .as_mut()
        .expect("a running game")
        .restore_camera(&view);
    let (bytes, _warnings) = {
        let game = shell.game.as_ref().expect("a running game");
        shell.save_bytes(game, "CAMERA").expect("the save writes")
    };
    let path = crate::saves::write_save(&dir, "Grarg~CAMERA.sav", &bytes).expect("written");

    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let mut loaded = bare_shell(Some(dir.clone()));
    loaded.options.install = install.clone();
    loaded.options.load = Some(path);
    loaded.boot = Some(Boot {
        catalogs,
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    });
    loaded.start_loading();
    loaded.load_game().expect("the save loads");
    let loaded_game = loaded.game.as_ref().expect("a running game");
    assert_eq!(
        loaded_game.camera_save(),
        view,
        "the load restores the target, the yaw and the zoom step"
    );
    // A save of the loaded game, with the camera where the save left it: the edit path keeps the
    // camera block untouched (the label and time are the new save's, so the block is compared).
    let again = {
        let game = loaded.game.as_ref().expect("a running game");
        loaded
            .save_bytes(game, "CAMERA2")
            .expect("the loaded game saves")
            .0
    };
    let block = |bytes: &[u8]| -> Vec<u8> {
        let file = sf_save::SaveFile::parse(bytes).expect("a saved file");
        let dump = file.dump("000_Greyfell.sav").expect("the map dump");
        dump.chunk(sf_gamesave::camera::CHUNK, 0)
            .expect("the camera block")
            .payload
            .clone()
    };
    let saved_block = block(&bytes);
    assert_eq!(
        saved_block,
        view.encode(),
        "the fresh writer wrote the live view's block"
    );
    assert_eq!(
        block(&again),
        saved_block,
        "an untouched resave keeps the camera block"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The hero's bag as comparable rows (`page`, `item`, `count`), sorted.
fn the_hero_bag(shell: &Shell) -> Vec<(u8, u16, u16)> {
    let world = shell.game.as_ref().expect("a running game").world_ref();
    let mut rows: Vec<(u8, u16, u16)> = world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .map(|bag| {
            bag.entries
                .iter()
                .map(|e| (e.page, e.item, e.count))
                .collect()
        })
        .unwrap_or_default();
    rows.sort_unstable();
    rows
}

/// A Breath of Winter first map with the predefined heavy fighter (`pds_02`), loaded headless.
fn breath_of_winter_shell(install: &Path) -> Option<Shell> {
    let catalogs = crate::play::Catalogs::load(Some(install)).unwrap();
    let hero = catalogs.predefined.get("pds_02")?.clone();
    let map = install
        .join("map")
        .join("Campaign2")
        .join("P101_Mirraw_Thur.map");
    if !map.is_file() {
        return None;
    }
    let mut shell = bare_shell(None);
    shell.options.install = install.to_path_buf();
    shell.game_type = GameType::BreathOfWinter;
    shell.avatar = Some(hero.choice);
    shell.start_template = Some("pds_02".to_string());
    shell.options.map = Some(map);
    shell.boot = Some(Boot {
        catalogs,
        strings: UiStrings::default(),
        addons: AddOns::detect(install),
    });
    shell.start_loading();
    shell.load_game().ok()?;
    Some(shell)
}

/// Assert the running game's bag holds a page of each race's building and unit plans of the
/// add-on kit and the kit's worker creos; return the bag's entries.
fn the_add_on_kits_pages(shell: &Shell, kit: &sf_game::rts::PlanKit) -> Vec<(u8, u16)> {
    let world = shell.game.as_ref().expect("a running game").world_ref();
    let bag = world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .cloned()
        .unwrap_or_default();
    let held: Vec<(u8, u16)> = bag.entries.iter().map(|e| (e.page, e.item)).collect();
    let table = world.rts.catalog.as_ref().map(|c| &c.plans);
    for (race, items) in &kit.buildings {
        let page = sf_game::rts::plans::BUILDING_PLAN_PAGE
            + sf_game::rts::plans::KIT_RACE_PAGE
                .get(usize::from(*race))
                .copied()
                .unwrap_or(0);
        assert!(
            bag.entries.iter().any(|e| e.page == page),
            "the building plans of kit race {race} (page {page:#x}) are on the board; held: {held:?}"
        );
        // A kit row may name the plan's scroll: the board holds the board item of it.
        let board = items
            .iter()
            .map(|item| table.and_then(|t| t.board_item(*item)).unwrap_or(*item))
            .collect::<Vec<u16>>();
        assert!(
            board.iter().any(|item| bag
                .entries
                .iter()
                .any(|e| e.page == page && e.item == *item)),
            "a building plan of kit race {race} is held (the kit's {:?}, the board's {board:?}, \
             held: {held:?})",
            items
        );
    }
    for (race, _) in &kit.units {
        let page = sf_game::rts::plans::UNIT_PLAN_PAGE
            + sf_game::rts::plans::KIT_RACE_PAGE
                .get(usize::from(*race))
                .copied()
                .unwrap_or(0);
        assert!(
            bag.entries.iter().any(|e| e.page == page),
            "the unit plans of kit race {race} (page {page:#x}) are on the board"
        );
    }
    // And the kit's rune board: the six worker creos (HERO-01-02).
    let board = world
        .heroes
        .boards
        .get(&sf_game::avatar::HERO_OWNER)
        .copied();
    assert!(
        board.is_some_and(|b| b.workers.iter().all(|w| *w != 0)),
        "the six worker creos are on the rune board: {board:?}"
    );
    held
}

// ---------------------------------------------------------------------------------------------
// startkit-final: P3-1 (pt-sotp3) - a predefined hero starts with its template's whole character
// ---------------------------------------------------------------------------------------------

/// The first map of each campaign a predefined hero starts on (PLAY-01-06/-09).
fn campaign_first_map(install: &Path, game_type: GameType) -> PathBuf {
    match game_type {
        GameType::BreathOfWinter => install
            .join("map")
            .join("campaign2")
            .join("P101_Mirraw_Thur.map"),
        GameType::ShadowOfThePhoenix => install
            .join("map")
            .join("campaign3")
            .join("P201_Blackwater_Coast.map"),
        _ => prologue_greyfell(install),
    }
}

/// Every predefined hero a campaign panel offers, as `(stem, game type)`: the base campaigns'
/// `pds_01..03` (the same three buttons in both slots, PLAY-01-16) and the Shadow of the
/// Phoenix's twenty `pdc3_01p..pdc3_10s` (the side's suffix, PLAY-01-09). The level-1 `pdc_*`
/// family ships for the free game/co-op (`FREE_GAME_TEMPLATE` is that family); no campaign panel
/// offers it (PLAY-01-16).
fn predefined_cases(catalogs: &play::Catalogs) -> Vec<(String, GameType)> {
    let mut cases = Vec::new();
    for stem in ["pds_01", "pds_02", "pds_03"] {
        if catalogs.predefined.contains_key(stem) {
            cases.push((stem.to_string(), GameType::OrderOfDawn));
            cases.push((stem.to_string(), GameType::BreathOfWinter));
        }
    }
    for n in 1..=10 {
        for suffix in ['p', 's'] {
            let stem = format!("pdc3_{n:02}{suffix}");
            if catalogs.predefined.contains_key(&stem) {
                cases.push((stem, GameType::ShadowOfThePhoenix));
            }
        }
    }
    cases
}

/// The shell the predefined panel's Accept leaves (`creation_outcome`'s `StartPredefined`): the
/// template set as `start_template` (and as the SotP template of the side), the picked sheet as
/// the avatar, the campaign's first map - then the app's own start path builds it.
fn predefined_shell(
    install: &Path,
    catalogs: &play::Catalogs,
    stem: &str,
    game_type: GameType,
) -> Option<Shell> {
    let hero = catalogs.predefined.get(stem)?.clone();
    let map = campaign_first_map(install, game_type);
    if !map.is_file() {
        return None;
    }
    let sotp = game_type == GameType::ShadowOfThePhoenix;
    let mut shell = bare_shell(None);
    shell.options.install = install.to_path_buf();
    shell.game_type = game_type;
    shell.avatar = Some(hero.choice.clone());
    shell.start_template = Some(stem.to_string());
    shell.sotp_template = sotp.then(|| stem.to_string());
    shell.sotp_side = sotp && stem.ends_with('s');
    shell.options.map = Some(map);
    shell.boot = Some(Boot {
        catalogs: catalogs.clone(),
        strings: UiStrings::default(),
        addons: AddOns::detect(install),
    });
    shell.start_loading();
    shell.load_game().expect("the campaign's first map builds");
    Some(shell)
}

/// P3-1 (pt-sotp3): the predefined level-28 black mage `pdc3_01p` started Shadow of the Phoenix
/// with an EMPTY spell book and bar although the template carries 25 scrolls and 10 memorised
/// spells, and with the wrong purse although `[Character]` carries `Gold = 500`. The engine's
/// "Presetting Inventory" step (`0x0058FC90` -> the preset reader `0x0059F930`) reads the
/// **template's** `[Spells] [Spellbook]` into the book, `[Spells] [Memorized] [Hero0]` into the
/// memory/bar and `[Equipment]`/`[Creo]` into the worn set and the boards; its character loader
/// (`0x0059E820`) reads `[Character] Gold/Silver/Copper` into the hero block's words
/// `+0xA9`/`+0xA5`/`+0xA1`. Ours took the school's `sk_*.des` kit (`pdc3_01p`'s first
/// specialisation is school 1 spec 1, whose `sk_0101.des` has no `[Spells]` at all) and no purse.
/// Every predefined hero of the three campaigns is checked through the app's start path.
#[test]
fn a_predefined_hero_starts_with_the_character_its_template_describes() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let Some(spells) = catalogs.spells.as_ref() else {
        println!("skip: no GameData");
        return;
    };
    let Some(units) = catalogs.units.as_deref() else {
        println!("skip: no unit tables");
        return;
    };
    let rules = units.item_rules();
    let owner = sf_game::avatar::HERO_OWNER;
    let mut rows = Vec::new();
    for (stem, game_type) in predefined_cases(&catalogs) {
        let Some(hero) = catalogs.predefined.get(&stem).cloned() else {
            continue;
        };
        let Some(shell) = predefined_shell(&install, &catalogs, &stem, game_type) else {
            continue;
        };
        let (book, bar, copper, worn, runes, plans) = {
            let world = shell.game.as_ref().expect("a running game").world_ref();
            let avatar = world.avatar().expect("the predefined hero is the avatar");
            let figure = world.figure(avatar).expect("the avatar's figure");
            let board = world.heroes.board(owner);
            let board_catalog = world.heroes.catalog.clone();
            let want_runeboard: Vec<(sf_game::heroes::BoardSlot, u16)> =
                if game_type == GameType::ShadowOfThePhoenix {
                    // Slot 2 starts from the character's own template (PLAY-01-07/-09).
                    hero.kit.runeboard.clone()
                } else if game_type == GameType::BreathOfWinter {
                    catalogs.rune_kit_addon.clone()
                } else {
                    catalogs.rune_kit.clone()
                };
            let mut runes = Vec::new();
            for (slot, item) in &want_runeboard {
                let want = board_catalog
                    .as_ref()
                    .and_then(|c| c.board_item_of(*item))
                    .unwrap_or(*item);
                let held = match slot {
                    sf_game::heroes::BoardSlot::Hero(i) => {
                        board.heroes.get(usize::from(*i)).copied()
                    }
                    sf_game::heroes::BoardSlot::Worker(i) => {
                        board.workers.get(usize::from(*i)).copied()
                    }
                };
                runes.push((*slot, held, want));
            }
            let plans = if game_type == GameType::ShadowOfThePhoenix {
                hero.plans.clone()
            } else if game_type == GameType::BreathOfWinter {
                catalogs.plan_kit_addon.clone().unwrap_or_default()
            } else {
                catalogs.plan_kit.clone().unwrap_or_default()
            };
            (
                world.known_spell_items(owner),
                world.spellbook(avatar).to_vec(),
                world.loot.copper(owner),
                figure.equipment,
                runes,
                plans,
            )
        };
        let want_book: Vec<u16> = hero
            .kit
            .spellbook
            .iter()
            .map(|item| rules.changed(*item).unwrap_or(*item))
            .collect();
        let want_bar = hero.kit.bar_spells(spells);
        rows.push(format!(
            "{stem:>10} {game_type:?}: book {}/{} bar {}/{} copper {}/{} worn {} plans {}",
            book.len(),
            want_book.len(),
            bar.len(),
            want_bar.len(),
            copper,
            hero.wallet_copper,
            hero.kit.equipment.len(),
            plans.buildings.len() + plans.units.len()
        ));
        // The template's own `[Spells]`, then the combat arts its `[Ability<n>]` levels grant -
        // the start's sheet sync installs every level from 1 to the slot's level into the book
        // (SPELL-01-52; `pdm_01` carries heavy combat 11, so its book gains the four tier arts),
        // and the bar gains what fits beside the template's own memorised row.
        let mut want_book = want_book;
        let mut arts: Vec<u16> = Vec::new();
        for [school, _spec, level] in &hero.abilities {
            for reached in 1..=*level {
                let Some(art) = sf_game::spells::combat_art_item(*school, reached) else {
                    continue;
                };
                if want_book.contains(&art) || arts.contains(&art) {
                    continue;
                }
                want_book.push(art);
                arts.push(art);
            }
        }
        let mut want_bar = want_bar;
        let free = sf_game::spellmemory::MEMORY_SLOTS
            .saturating_sub(hero.kit.memorized.iter().filter(|item| **item != 0).count());
        for art in arts.iter().take(free) {
            if let Some(spell) = spells.spell_of_item(*art) {
                want_bar.push(spell);
            }
        }
        assert_eq!(
            book, want_book,
            "{stem} ({game_type:?}): the book is the template's [Spells][Spellbook] and the arts \
             its ability levels grant"
        );
        assert_eq!(
            bar, want_bar,
            "{stem} ({game_type:?}): the bar is the template's [Spells][Memorized][Hero0] and the \
             arts that fit its free memory cells"
        );
        // The template's `[Character] Gold/Silver/Copper` is the player's purse (the character
        // loader 0x0059E820 writes the three into the hero block's words +0xA9/+0xA5/+0xA1).
        assert_eq!(
            copper, hero.wallet_copper,
            "{stem} ({game_type:?}): the purse is the template's [Character] Gold/Silver/Copper"
        );
        // The worn set of `[Equipment] [Hero0]` (`DataN = slot, item`).
        for (slot, item) in &hero.kit.equipment {
            assert_eq!(
                worn.get(usize::from(*slot)),
                Some(item),
                "{stem} ({game_type:?}): slot {slot} wears the template's item {item}"
            );
        }
        // The rune board of `[Creo] [Runeboard]` (its board item, chunk 2013).
        for (slot, held, want) in &runes {
            assert_eq!(
                held,
                &Some(*want),
                "{stem} ({game_type:?}): rune {slot:?} is the template's"
            );
        }
        // The plan board's bag rows: the slot's kit for the base campaigns (PLAY-01-18), the
        // template's own six-race set for the Shadow of the Phoenix. And the SotP side item.
        {
            let world = shell.game.as_ref().expect("a running game").world_ref();
            let bag = world.loot.inventory(owner).cloned().unwrap_or_default();
            let held: Vec<(u8, u16)> = bag.entries.iter().map(|e| (e.page, e.item)).collect();
            let table = world.rts.catalog.as_ref().map(|c| &c.plans);
            for (race, items) in &plans.buildings {
                let page = sf_game::rts::plans::BUILDING_PLAN_PAGE
                    + sf_game::rts::plans::KIT_RACE_PAGE
                        .get(usize::from(*race))
                        .copied()
                        .unwrap_or(0);
                assert!(
                    bag.entries.iter().any(|e| e.page == page),
                    "{stem} ({game_type:?}): building plans of race {race} on page {page:#x}; \
                     held {held:?}"
                );
                let items: Vec<u16> = items
                    .iter()
                    .map(|item| table.and_then(|t| t.board_item(*item)).unwrap_or(*item))
                    .collect();
                assert!(
                    items.iter().any(|item| bag
                        .entries
                        .iter()
                        .any(|e| e.page == page && e.item == *item)),
                    "{stem} ({game_type:?}): a building plan of race {race} is held ({items:?}; \
                     held {held:?})"
                );
            }
            if game_type == GameType::ShadowOfThePhoenix {
                let side = game_type
                    .side_item(shell.sotp_side)
                    .expect("the side's item");
                assert!(
                    worn.contains(&side) || bag.entries.iter().any(|e| e.item == side),
                    "{stem} ({game_type:?}): the side item {side} is held (equipment {worn:?}, \
                     bag {held:?})"
                );
            }
        }
    }
    println!(
        "{} predefined starts (book/bar/copper held/wanted, worn, plans):",
        rows.len()
    );
    for row in &rows {
        println!("{row}");
    }
    assert!(!rows.is_empty(), "the install ships predefined heroes");
}

/// The other side of the same rule: a hero the player **creates** (no predefined template) starts
/// with its school's starter kit - `figure_template\starterkit\sk_<school><spec>.des`, the name
/// `initFirstMap` (0x00576040) builds - `[Spells]`: its scrolls in the book and its memorised
/// spell on the bar, and with the combat art the start's sheet sync installs for a combat school's
/// level 1 (SPELL-01-52). Every school and every specialisation the install ships a kit for.
#[test]
fn a_created_caster_starts_with_its_school_kits_spells() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let Some(spells) = catalogs.spells.as_ref() else {
        println!("skip: no GameData");
        return;
    };
    let Some(units) = catalogs.units.as_deref() else {
        println!("skip: no unit tables");
        return;
    };
    let rules = units.item_rules();
    let owner = sf_game::avatar::HERO_OWNER;
    let map = prologue_greyfell(&install);
    if !map.is_file() {
        return;
    }
    let mut rows = Vec::new();
    for archetype in sf_game::avatar::Archetype::ALL {
        for spec in 1..=archetype.specs() {
            let Some(kit) = catalogs.kits.get(&(archetype.school(), spec)).cloned() else {
                continue;
            };
            let mut choice = created_hero("Arya", 1, archetype);
            choice.spec = spec;
            let mut shell = bare_shell(None);
            shell.options.install = install.clone();
            shell.game_type = GameType::OrderOfDawn;
            shell.avatar = Some(choice);
            shell.options.map = Some(map.clone());
            shell.boot = Some(Boot {
                catalogs: catalogs.clone(),
                strings: UiStrings::default(),
                addons: AddOns::detect(&install),
            });
            shell.start_loading();
            shell.load_game().expect("Greyfell builds");
            let (book, bar) = {
                let world = shell.game.as_ref().expect("a running game").world_ref();
                let avatar = world.avatar().expect("the created hero is the avatar");
                (
                    world.known_spell_items(owner),
                    world.spellbook(avatar).to_vec(),
                )
            };
            let want_book: Vec<u16> = kit
                .spellbook
                .iter()
                .map(|item| rules.changed(*item).unwrap_or(*item))
                .collect();
            let want_bar = kit.bar_spells(spells);
            rows.push(format!(
                "school {:02} spec {spec}: book {}/{} bar {}/{}",
                archetype.school(),
                book.len(),
                want_book.len(),
                bar.len(),
                want_bar.len()
            ));
            // The kit's spells come first, then the combat art the start's sheet sync installs
            // for a combat school's level 1 (SPELL-01-52; the magic schools' kits carry their own
            // spells and install no art).
            let mut want_book = want_book;
            let mut want_bar = want_bar;
            if let Some(art) = sf_game::spells::combat_art_item(archetype.school(), 1) {
                want_book.push(art);
                if let Some(spell) = spells.spell_of_item(art) {
                    want_bar.push(spell);
                }
            }
            assert_eq!(
                book,
                want_book,
                "school {} spec {spec}: the book is sk_{:02}{spec:02}.des's [Spells][Spellbook] \
                 and the start's level-1 art",
                archetype.school(),
                archetype.school()
            );
            assert_eq!(
                bar,
                want_bar,
                "school {} spec {spec}: the bar is sk_{:02}{spec:02}.des's [Spells][Memorized] \
                 and the start's level-1 art",
                archetype.school(),
                archetype.school()
            );
        }
    }
    // The Shadow of the Phoenix's created hero is given its own level-28 template for its school
    // and the side (PLAY-01-09, `sotp_template_stem`): the template's `[Spells]` are the start's.
    let sotp_map = campaign_first_map(&install, GameType::ShadowOfThePhoenix);
    if sotp_map.is_file() {
        for archetype in sf_game::avatar::Archetype::ALL {
            let Some(stem) = GameType::ShadowOfThePhoenix
                .sotp_template_stem(archetype.school(), sf_ui::Side::PhoenixGem)
            else {
                continue;
            };
            let Some(template) = catalogs.predefined.get(&stem).cloned() else {
                continue;
            };
            let mut choice = created_hero("Arya", 1, archetype);
            choice.spec = 1;
            let mut shell = bare_shell(None);
            shell.options.install = install.clone();
            shell.game_type = GameType::ShadowOfThePhoenix;
            shell.avatar = Some(choice);
            shell.sotp_template = Some(stem.clone());
            shell.sotp_side = false;
            shell.options.map = Some(sotp_map.clone());
            shell.boot = Some(Boot {
                catalogs: catalogs.clone(),
                strings: UiStrings::default(),
                addons: AddOns::detect(&install),
            });
            shell.start_loading();
            shell.load_game().expect("P201 builds");
            let (book, bar) = {
                let world = shell.game.as_ref().expect("a running game").world_ref();
                let avatar = world.avatar().expect("the created hero is the avatar");
                (
                    world.known_spell_items(owner),
                    world.spellbook(avatar).to_vec(),
                )
            };
            let want_book: Vec<u16> = template
                .kit
                .spellbook
                .iter()
                .map(|item| rules.changed(*item).unwrap_or(*item))
                .collect();
            let want_bar = template.kit.bar_spells(spells);
            rows.push(format!(
                "SotP school {:02} ({stem}): book {}/{} bar {}/{}",
                archetype.school(),
                book.len(),
                want_book.len(),
                bar.len(),
                want_bar.len()
            ));
            // The template's own spells, then the combat arts its `[Ability<n>]` levels grant:
            // the start's sheet sync installs every level from 1 to the slot's level into the
            // book (SPELL-01-52; `pdc3_01p` carries light combat 3, so its book gains Berserk and
            // Blessing beside the 25 scrolls). The bar gains only what fits: the engine's sync
            // call passes the flag 0 and writes the book alone, and the memory row it fills is
            // ours (SPELL-01-26) - a template whose ten memory cells are full keeps its row.
            let mut want_book = want_book;
            let mut arts: Vec<u16> = Vec::new();
            for [school, _spec, level] in &template.abilities {
                for reached in 1..=*level {
                    let Some(art) = sf_game::spells::combat_art_item(*school, reached) else {
                        continue;
                    };
                    if want_book.contains(&art) || arts.contains(&art) {
                        continue;
                    }
                    want_book.push(art);
                    arts.push(art);
                }
            }
            let mut want_bar = want_bar;
            let free = sf_game::spellmemory::MEMORY_SLOTS.saturating_sub(
                template
                    .kit
                    .memorized
                    .iter()
                    .filter(|item| **item != 0)
                    .count(),
            );
            for art in arts.iter().take(free) {
                if let Some(spell) = spells.spell_of_item(*art) {
                    want_bar.push(spell);
                }
            }
            assert_eq!(
                book,
                want_book,
                "SotP school {} ({stem}): the book is the template's [Spells][Spellbook] and the \
                 arts its ability levels grant",
                archetype.school()
            );
            assert_eq!(
                bar,
                want_bar,
                "SotP school {} ({stem}): the bar is the template's [Spells][Memorized] and the \
                 arts that fit its free memory cells",
                archetype.school()
            );
        }
    }
    println!("{} created starters (book/bar, held/wanted):", rows.len());
    for row in &rows {
        println!("{row}");
    }
    assert!(!rows.is_empty(), "the install ships school kits");
}

// ---------------------------------------------------------------------------------------------
// herospell29: a new hero's level-1 combat arts are in its book from the start
// ---------------------------------------------------------------------------------------------

/// The owner's 0.2.2 report: a newly created hero learned its school's level-1 combat art only
/// when it reached level 2 - the start's character-sheet sync was missing, so only the level-up
/// ran it (SPELL-01-52). The engine sends message `0x1F46` when the session begins
/// (`CAppSession::Trigger` 0x005BB7E0 -> `0x005FA310`; dispatch 0x00630DA0 case `0x1F46` ->
/// 0x00628320 -> the sheet sync 0x00630340 -> the auto-learn 0x00624630), which installs the art
/// of **every ability level the hero has**, level 1 included. Through the app's own start path:
/// a fighter's book holds War Cry/Berserk/True Shot at level 1, and its bar shows it (the
/// memorise handler's own list 0x0062F070 refuses a drag of these arts, ITEM-01-12).
#[test]
fn a_new_fighter_starts_with_its_level_1_combat_art() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let Some(spells) = catalogs.spells.as_ref() else {
        println!("skip: no GameData");
        return;
    };
    let Some(units) = catalogs.units.as_deref() else {
        println!("skip: no unit tables");
        return;
    };
    let rules = units.item_rules();
    let owner = sf_game::avatar::HERO_OWNER;
    let map = prologue_greyfell(&install);
    if !map.is_file() {
        return;
    }
    // Every combat school's own level-1 art (engine table 0x00624630, SPELL-01-26).
    for (archetype, art) in [
        (sf_game::avatar::Archetype::LightFighter, 3211u16),
        (sf_game::avatar::Archetype::HeavyFighter, 3207),
        (sf_game::avatar::Archetype::RemoteFighter, 3215),
    ] {
        let kit = catalogs
            .kits
            .get(&(archetype.school(), 1))
            .cloned()
            .expect("the school's first kit");
        let mut shell = bare_shell(None);
        shell.options.install = install.clone();
        shell.game_type = GameType::OrderOfDawn;
        shell.avatar = Some(created_hero("Arya", 1, archetype));
        shell.options.map = Some(map.clone());
        shell.boot = Some(Boot {
            catalogs: catalogs.clone(),
            strings: UiStrings::default(),
            addons: AddOns::detect(&install),
        });
        shell.start_loading();
        shell.load_game().expect("Greyfell builds");
        let world = shell.game.as_ref().expect("a running game").world_ref();
        let avatar = world.avatar().expect("the created hero is the avatar");
        let book = world.known_spell_items(owner);
        let bar = world.spellbook(avatar).to_vec();
        // The book is the school kit's spells and the level-1 art the start's sync installs.
        let mut want: Vec<u16> = kit
            .spellbook
            .iter()
            .map(|item| rules.changed(*item).unwrap_or(*item))
            .collect();
        want.push(art);
        println!(
            "{archetype:?}: book {book:?} (want {want:?}), bar {bar:?}, level {}",
            world.figure(avatar).map_or(0, |f| f.level)
        );
        assert_eq!(world.figure(avatar).map(|f| f.level), Some(1), "level 1");
        assert!(
            book.contains(&art),
            "{archetype:?}: the level-1 art is known"
        );
        assert_eq!(book, want, "{archetype:?}: the kit's spells and the art");
        // The bar shows it: the sync writes the memory too, so the art is castable at once (the
        // sealed list would refuse a drag).
        let spell = spells.spell_of_item(art).expect("the art's spell");
        assert!(
            bar.contains(&spell),
            "{archetype:?}: the art {art} (spell {spell}) is on the bar {bar:?}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// startkit-final: P3-2 (pt-sotp3) - an imported hero's worn items arrive complete
// ---------------------------------------------------------------------------------------------

/// P3-2 (pt-sotp3): the playtester imported MicRaving (level 43, the owner's own character save)
/// into Shadow of the Phoenix and the body slot showed "item 7433" with no icon. This runs the
/// app's own import path (the char save found by name -> `import_carry` -> `start_loading`) and
/// checks that every worn record of the char save is on the paperdoll at its slot: nothing is
/// dropped by the import. The item itself is a developer body ("Fake chest phoenix"): its only
/// text row is language 0 (German) and chunk 2012 (`item_ui`, the icon meshes) has no row for it,
/// so the English UI has no name or icon to draw - the data's own limit, printed here.
#[test]
fn an_imported_hero_wears_every_item_its_char_save_names() {
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let mut bare = bare_shell(None);
    bare.options.install = install.clone();
    let dirs = bare.import_dirs();
    let Some(carry) = crate::saves::find_importable(&dirs, "MicRaving") else {
        println!(
            "skip: no MicRaving character save under {}",
            install.display()
        );
        return;
    };
    let Some((body_slot, body_item)) = carry.worn().into_iter().find(|(s, _)| *s == 2) else {
        println!("skip: the character save wears no body item");
        return;
    };
    let map = campaign_first_map(&install, GameType::ShadowOfThePhoenix);
    if !map.is_file() {
        return;
    }
    let mut shell = bare_shell(None);
    shell.options.install = install.clone();
    shell.game_type = GameType::ShadowOfThePhoenix;
    shell.avatar = Some(carry.choice.clone());
    shell.imported = true;
    shell.import_carry = Some(std::sync::Arc::new(carry.clone()));
    shell.options.map = Some(map);
    shell.boot = Some(Boot {
        catalogs: catalogs.clone(),
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    });
    shell.start_loading();
    shell
        .load_game()
        .expect("P201 builds with the imported hero");
    let (worn, level) = {
        let world = shell.game.as_ref().expect("a running game").world_ref();
        let avatar = world.avatar().expect("the imported hero is the avatar");
        let figure = world.figure(avatar).expect("the avatar's figure");
        (figure.equipment, figure.level)
    };
    println!(
        "imported {}: level {level}, {} worn records, paperdoll {worn:?}",
        carry.choice.name,
        carry.worn().len()
    );
    // Every worn record of the char save is on the paperdoll, at its slot.
    for (slot, item) in &carry.worn() {
        assert_eq!(
            worn.get(usize::from(*slot)),
            Some(item),
            "the char save's worn slot {slot} (item {item}) is on the imported hero"
        );
    }
    assert_ne!(
        worn.get(usize::from(body_slot)),
        Some(&0),
        "the body slot (slot {body_slot}) is not empty: it wears {body_item}"
    );
    // The item's data, for the report: its English name and its icon row.
    let db = catalogs
        .database
        .as_deref()
        .expect("the install's GameData");
    let name_id = db.table(2003).and_then(|t| {
        t.iter()
            .find(|r| r.u16("ItemID") == Some(body_item))
            .and_then(|r| r.u16("NameID"))
    });
    let mut languages = Vec::new();
    if let Some(id) = name_id {
        for row in db.text_by_id(id) {
            languages.push(row.u8("LanguageID"));
        }
    }
    let icon = db
        .table(2012)
        .is_some_and(|t| t.iter().any(|r| r.u16("ItemID") == Some(body_item)));
    println!(
        "body item {body_item}: name in GameData now {:?}, text languages {languages:?}, \
         item_ui (chunk 2012) row {icon}",
        db.item_name(body_item)
    );
    assert!(
        catalogs
            .loot
            .as_ref()
            .is_some_and(|l| l.item(body_item).is_some()),
        "the item is in the loot catalog (kind and page known)"
    );
}

// ---------------------------------------------------------------------------------------------
// travelfix-final: the playtester's Breath of Winter saves (pt-bow3 Y6/Y7/Y8)
// ---------------------------------------------------------------------------------------------

/// The playtest saves this machine keeps: `SPELLFORCE_PLAYTEST` (a folder with the pt-* trees),
/// else the parent of the lane's `CARGO_TARGET_DIR` (`Rust\target`) plus `playtest`. Skips when
/// neither exists, as the corpus tests do. The saves are read-only fixtures: each test copies the
/// one it needs into `target\` first.
fn playtest_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_PLAYTEST")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    {
        return Some(dir);
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let dir = target.parent()?.join("playtest");
    dir.is_dir().then_some(dir)
}

/// A scratch folder under `target\` (never the repo, never `std::env::temp_dir`).
fn scratch_dir(tag: &str) -> PathBuf {
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let dir = base.join("travelfix-tests").join(tag);
    std::fs::create_dir_all(&dir).expect("a scratch folder under target");
    dir
}

/// Copy one read-only playtest save under `target\` and return the copy's path.
fn copy_playtest_save(tag: &str, relative: &str) -> Option<PathBuf> {
    let source = playtest_root()?.join(relative);
    if !source.is_file() {
        eprintln!("skipped: no playtest save at {}", source.display());
        return None;
    }
    let name = relative.rsplit(['\\', '/']).next().unwrap_or(relative);
    let dir = scratch_dir(tag);
    let copy = dir.join(name);
    std::fs::copy(&source, &copy).expect("the playtest save copies under target");
    Some(copy)
}

/// Build the shell's pending map through the **loading worker** - the path the window takes. A
/// synchronous `Shell::load_game` on the shell itself would keep the shell's `hero_name`, which is
/// exactly what hid the Y6 defect: the worker is a fresh shell and has only what `spawn_load`
/// hands it.
fn load_through_worker(shell: &mut Shell) {
    shell.spawn_load();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(240);
    loop {
        if let Some(built) = shell.poll_load() {
            shell.finish_load(built.expect("the loading worker builds the map"));
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the loading worker did not finish in 240 s"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// How long a load may take before its wait gives up. A gate run's parallel tests stretch a
/// three-second load to half a minute or more; the deadline is a safety net, not a budget a
/// passing run spends.
const LOAD_DEADLINE: std::time::Duration = std::time::Duration::from_secs(300);
/// The same for a portal's travel, the next map's build included.
const TRAVEL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(300);

/// Pump the window's frame loop until `done` (the scene upload a headless test stands in for is
/// handed over each frame), bounded by a **wall-clock** deadline: how many frames a load or a
/// travel takes is the machine's business (a gate run's parallel tests make it 30 s instead of
/// 3 s), so the wait ends when the state is reached or the deadline passes - never on a frame or
/// tick count. `false` means the deadline passed with `done` still false.
fn pump_until(
    shell: &mut Shell,
    viewport: (u32, u32),
    within: std::time::Duration,
    mut done: impl FnMut(&Shell) -> bool,
) -> bool {
    let started = std::time::Instant::now();
    loop {
        shell.next_frame(viewport);
        if shell.awaiting_scene && shell.game.is_some() {
            shell.scene_handed_for_wait = true;
            shell.scene_uploaded(0);
        }
        if done(shell) {
            return true;
        }
        if started.elapsed() >= within {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// The boot an app-path test needs (the install's catalogs and add-on detection).
fn test_boot(install: &Path) -> Boot {
    Boot {
        catalogs: crate::play::Catalogs::load(Some(install)).expect("the install's catalogs"),
        strings: UiStrings::default(),
        addons: AddOns::detect(install),
    }
}

/// Take the map's portal whose table row names `platform`, through the real job-102 order: the
/// avatar is put beside it (the local teleport, the playtest's own position at t25400) and the
/// portal is used with `Command::UsePortal`; the frame's ticks raise the change map request,
/// which the caller hands to `Shell::begin_travel` as the window does.
fn take_portal(shell: &mut Shell, platform: u32) -> sf_game::MapChange {
    let (cell, portal_id) = {
        let boot = shell.boot.as_ref().expect("boot");
        let world = shell.game.as_ref().expect("a running game").world_ref();
        world
            .portals
            .iter()
            .find_map(|p| {
                boot.catalogs
                    .campaign
                    .target(p.portal_id)
                    .filter(|t| t.platform == platform)
                    .map(|_| (p.cell, p.portal_id))
            })
            .expect("the map has a portal whose row names that platform")
    };
    let game = shell.game.as_deref_mut().expect("a running game");
    let player = game.hero_player().expect("a player");
    let hero = game.world().avatar().expect("the avatar");
    // The avatar stands beside the portal as the playtest's did; the local teleport is the
    // engine's own 0xFF8 path, not a hand-written cell.
    let beside = sf_game::Cell::new(cell.x.saturating_add(1), cell.y);
    let placed = game.world_for_script().teleport_player(player, beside);
    eprintln!(
        "travelfix: avatar {hero} at {placed:?}, portal {portal_id} at {cell:?} -> platform {platform}"
    );
    let portal = game
        .world()
        .portal_at(cell)
        .expect("the portal object at that cell");
    game.queue(sf_game::Command::UsePortal {
        figure: hero,
        portal,
    });
    sf_render::set_frame_tick_budget(200);
    let mut change = None;
    for _ in 0..100 {
        game.frame((1280, 720));
        if let Some(c) = game.take_map_change() {
            change = Some(c);
            break;
        }
    }
    sf_render::set_frame_tick_budget(0);
    change.expect("the portal order raises the map change")
}

/// Y7 + Y8 (blocker): a hero who takes the first portal of The Breath of Winter and dies on the
/// new map with no stone there does **not** come back at a cell of the map he left (which had
/// walled him into the Skerg village, pt-bow3) and does not come back at the new map's first
/// start point either. The engine's 0x1F94 receiver (`0x00628630`) compares the active bind
/// point's platform with the player's (`0x00650980`) and, on a difference, sends the map change
/// `0x1F77`; the avatar is reborn at that bindstone on its own map (CAMPAIGN-01-16b). Proof from
/// the playtester's save through the app: load, the real portal order, the death, the real
/// bind-point travel.
#[test]
fn a_death_returns_the_hero_to_the_bindstone_on_the_other_map() {
    let Some(install) = install() else {
        return;
    };
    let Some(save) = copy_playtest_save("death-across-maps", "pt-bow3/bow3save.sav") else {
        return;
    };
    let boot = test_boot(&install);
    let mut shell = bare_shell(Some(scratch_dir("death-across-maps")));
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.game_type = GameType::BreathOfWinter;
    shell.options.load = Some(save);
    shell.boot = Some(boot);
    shell.start_loading();
    load_through_worker(&mut shell);

    let world = shell.game.as_ref().expect("a game").world_ref();
    assert_eq!(world.platform, 101, "the save is on Mirraw Thur");
    assert_eq!(shell.hero_name, "Marvo", "the save's hero name");
    let bind = world.bind_points.last().copied().expect("a bind point");
    assert_eq!((bind.platform, bind.x, bind.y), (101, 47, 66));

    // The real portal order to Stormcleaver Rocks, then the shell's own travel.
    let change = take_portal(&mut shell, 102);
    shell.begin_travel(change).expect("the portal's map builds");
    load_through_worker(&mut shell);
    let world = shell.game.as_ref().expect("a game").world_ref();
    assert_eq!(world.platform, 102);
    assert_eq!(
        shell.hero_name, "Marvo",
        "the name survives the portal (Y6)"
    );
    // The engine adds no bind point on arrival (CAMPAIGN-01-13): the active one is still 101's.
    assert!(
        world.bind_points.iter().all(|p| p.platform != 102),
        "no point of this map is held: {:?}",
        world.bind_points
    );
    let active = world.active_bind_point().expect("the active point");
    assert_eq!((active.platform, active.x, active.y), (101, 47, 66));
    let arrival = world
        .figure(world.avatar().expect("the avatar"))
        .unwrap()
        .cell;

    // The playtest's death: killed by the Kithar elite at (111,104), then the post-mortem's close
    // is command 0xFF1 (the sim call the screen makes).
    let player = shell
        .game
        .as_ref()
        .and_then(|g| g.hero_player())
        .expect("a player");
    let (hero, died_at) = {
        let game = shell.game.as_deref_mut().expect("a game");
        let hero = game.world().avatar().expect("the avatar");
        let cell = game.world().figure(hero).expect("the figure").cell;
        game.world_for_script().deal_damage(0, hero, 0x7FFF);
        assert!(game.world_for_script().request_respawn(player));
        (hero, cell)
    };
    sf_render::set_frame_tick_budget(1);
    shell
        .game
        .as_deref_mut()
        .expect("a game")
        .frame((1280, 720));
    sf_render::set_frame_tick_budget(0);
    let game = shell.game.as_deref_mut().expect("a game");
    let point = game
        .take_bind_travel()
        .expect("the death asks for the bindstone's own map");
    assert_eq!(
        (point.platform, point.x, point.y),
        (101, 47, 66),
        "the map change names the other map and the stone's own cell"
    );
    assert_eq!(
        game.world().figure(hero).expect("the figure").cell,
        died_at,
        "no cell of 101 was used on 102: the dead avatar stays where it fell"
    );
    assert!(
        game.world()
            .figure(hero)
            .expect("the figure")
            .has_flag(sf_game::figure::figure_flags::DEAD),
        "the avatar travels dead and is revived at the stone"
    );

    // The shell takes the death's point exactly as it takes a bind-point row's.
    shell
        .begin_travel_to(point.platform, point.cell(), "bind point".to_string())
        .expect("Mirraw Thur is restored");
    load_through_worker(&mut shell);
    // The arrival puts the fallen avatar into the stone (CAMPAIGN-01-16c), 1200 ticks at most.
    {
        let world = shell
            .game
            .as_deref_mut()
            .expect("a game")
            .world_for_script();
        assert!(world.avatar_waits_in(player).is_some(), "it waits inside");
        for _ in 0..1_201 {
            if world.avatar_waits_in(player).is_none() {
                break;
            }
            world.step(&mut sf_game::GridPlanner);
        }
        assert!(
            world.avatar_waits_in(player).is_none(),
            "the stone let it out"
        );
    }
    let world = shell.game.as_ref().expect("a game").world_ref();
    assert_eq!(world.platform, 101, "the game is back on the stone's map");
    let hero = world.avatar().expect("the avatar");
    let figure = world.figure(hero).expect("the revived avatar");
    assert!(!figure.has_flag(sf_game::figure::figure_flags::DEAD));
    assert_eq!(
        figure.stats.life.current(),
        i32::from(figure.stats.life.max()),
        "the rebirth refills the avatar"
    );
    assert!(
        figure.cell.x.abs_diff(47) <= 10 && figure.cell.y.abs_diff(66) <= 10,
        "the avatar stands beside its stone (47,66), not at the portal arrival {arrival:?}: {:?}",
        figure.cell
    );
    assert_eq!(
        shell.hero_name, "Marvo",
        "the name survives the second change"
    );
    if let Some(ui) = shell.game.as_ref().and_then(|g| g.ui()) {
        assert_eq!(ui.hero_name(), "Marvo", "the HUD shows the typed name");
    }
}

/// B5-2 (lane lobby-final, round 3): F9 on the "You have fallen" screen reaches its normal action.
/// The screen took every key press for its close (`0xFF1`, the respawn), so a quickload on the
/// death screen took the bind-point travel instead of loading (save6-final). The save and load
/// keys are the app's: F9 now replaces the world with the quicksave - the hero alive at the
/// save's cell and tick - while Escape (`escape_at_the_death_screen_returns_the_hero`) and a
/// click still close the screen.
#[test]
fn f9_at_the_death_screen_loads_the_quicksave() {
    let Some(install) = install() else {
        return;
    };
    let Some(save) = copy_playtest_save("f9-death", "pt-sotp3/copy/pt3mid.sav") else {
        return;
    };
    let boot = test_boot(&install);
    let mut shell = bare_shell(Some(scratch_dir("f9-death")));
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.game_type = GameType::ShadowOfThePhoenix;
    shell.options.load = Some(save);
    shell.boot = Some(boot);
    shell.start_loading();
    load_through_worker(&mut shell);
    let (saved_tick, saved_cell) = {
        let world = shell.game.as_ref().expect("a game").world_ref();
        let hero = world.avatar().expect("the avatar");
        (world.tick, world.figure(hero).expect("hero").cell)
    };
    shell.quicksave().expect("the quicksave is written");
    for _ in 0..20 {
        shell.tick();
    }
    let viewport = (1280u32, 720u32);
    {
        let game = shell.game.as_deref_mut().expect("a game");
        let hero = game.world().avatar().expect("the avatar");
        game.world_for_script().deal_damage(0, hero, 0x7FFF);
    }
    for _ in 0..4 {
        shell.tick();
    }
    assert!(
        shell
            .game
            .as_deref()
            .expect("a game")
            .post_mortem()
            .is_some(),
        "the death screen is up"
    );
    for pressed in [true, false] {
        shell.event(
            LiveEvent::Key {
                key: LiveKey::F9,
                pressed,
            },
            viewport,
        );
    }
    shell.tick();
    if shell.phase() == Phase::Loading {
        load_through_worker(&mut shell);
    }
    let game = shell.game.as_deref_mut().expect("a game");
    assert!(
        game.take_bind_travel().is_none(),
        "F9 did not ask for the bind point"
    );
    assert!(game.post_mortem().is_none(), "the screen is gone");
    let world = game.world_ref();
    let hero = world.avatar().expect("the avatar");
    let figure = world.figure(hero).expect("the hero");
    assert!(
        !figure.has_flag(sf_game::figure::figure_flags::DEAD),
        "the hero is alive after F9 at the death screen"
    );
    assert_eq!(figure.cell, saved_cell, "at the save's cell");
    assert!(
        world.tick <= saved_tick + 5,
        "at the save's tick: {} vs {saved_tick}",
        world.tick
    );
}

/// P3-3 (lane inputfix-final): the death screen's own text says "You have fallen. Click or press
/// Esc to return to the bind point", but on Shadow of the Phoenix's third platform the playtest's
/// Escape only repeated the notice while a mouse click returned the hero at once (pt-sotp3). The
/// screen's input rule (`Game::event`: a button **or a key** after the death camera's first turn
/// sends the respawn request `0xFF1`, CAMPAIGN-01-16) is the same for both, so the check is the
/// whole window path: Escape through `Shell::event`, which must reach the game and not open the
/// Esc menu (`Game::escape_is_mine` lists the death screen).
///
/// The playtest's state: a save of 201 whose bind stones are all on 201, then the real portal to
/// 203; the death on 203 therefore asks for the bindstone's own map (CAMPAIGN-01-16b), which the
/// shell takes as it takes any bind-point row. Escape, not a click, closes the screen here.
#[test]
fn escape_at_the_death_screen_returns_the_hero() {
    let Some(install) = install() else {
        return;
    };
    let Some(save) = copy_playtest_save("esc-death", "pt-sotp3/copy/pt3mid.sav") else {
        return;
    };
    let boot = test_boot(&install);
    let mut shell = bare_shell(Some(scratch_dir("esc-death")));
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.game_type = GameType::ShadowOfThePhoenix;
    shell.options.load = Some(save);
    shell.boot = Some(boot);
    shell.start_loading();
    load_through_worker(&mut shell);
    let world = shell.game.as_ref().expect("a game").world_ref();
    println!(
        "loaded platform {} at tick {}, hero at {:?}, binds {:?}",
        world.platform,
        world.tick,
        world.avatar().and_then(|h| world.figure(h)).map(|f| f.cell),
        world.bind_points
    );
    // The real portal to the third platform: no bind point of its own (CAMPAIGN-01-13).
    let change = take_portal(&mut shell, 203);
    shell.begin_travel(change).expect("the portal's map builds");
    load_through_worker(&mut shell);
    let world = shell.game.as_ref().expect("a game").world_ref();
    assert_eq!(world.platform, 203, "the playtest's map");
    assert!(
        world.bind_points.iter().all(|p| p.platform != 203),
        "no stone of this map is held: {:?}",
        world.bind_points
    );
    // The playtest's death: killed by the pack. Escape is pressed **at once**, as a player does
    // (ours used to swallow it for the death camera's first 15 ticks), and the screen opens on the
    // tick after the fall.
    let viewport = (1280u32, 720u32);
    let hero = {
        let game = shell.game.as_deref_mut().expect("a game");
        let hero = game.world().avatar().expect("the avatar");
        game.world_for_script().deal_damage(0, hero, 0x7FFF);
        hero
    };
    for _ in 0..4 {
        shell.tick();
    }
    let game = shell.game.as_deref_mut().expect("a game");
    assert!(
        game.post_mortem().is_some(),
        "the death screen is up after the avatar fell"
    );
    assert!(
        game.escape_is_mine(),
        "the death screen takes Escape (the shell must not open the menu)"
    );
    // Escape through the window's own event path, press and release.
    shell.event(
        LiveEvent::Key {
            key: LiveKey::Escape,
            pressed: true,
        },
        viewport,
    );
    shell.event(
        LiveEvent::Key {
            key: LiveKey::Escape,
            pressed: false,
        },
        viewport,
    );
    assert_eq!(
        shell.phase(),
        Phase::InGame,
        "Escape at the death screen does not open the Esc menu"
    );
    // Two respawn heartbeats (the engine's 200 ticks, 0x00758E00) pass before the shell's frame
    // takes the request: the screen must stay closed, and the notice must not be posted again.
    for _ in 0..80 {
        shell.tick();
    }
    {
        let game = shell.game.as_deref().expect("a game");
        assert!(
            game.post_mortem().is_none(),
            "the death screen does not re-open and repeat its notice while the respawn is on its \
             way"
        );
    }
    // The request the screen made: the bind point lies on another map, so the death asks for a
    // map change to its own platform (CAMPAIGN-01-16b) and the screen ends.
    let game = shell.game.as_deref_mut().expect("a game");
    let point = game.take_bind_travel();
    let Some(point) = point else {
        let report = {
            let game = shell.game.as_deref().expect("a game");
            let world = game.world_ref();
            format!(
                "screen {:?}, hero dead {}, pending {:?}",
                game.post_mortem(),
                world
                    .figure(hero)
                    .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD)),
                world.pending_respawns()
            )
        };
        panic!("Escape did not ask for the bindstone's map: {report}");
    };
    assert_eq!(point.platform, 201, "the stone is on the first platform");
    // The shell takes it exactly as it takes a bind-point row.
    shell
        .begin_travel_to(point.platform, point.cell(), "bind point".to_string())
        .expect("the stone's map is restored");
    load_through_worker(&mut shell);
    let world = shell.game.as_ref().expect("a game").world_ref();
    assert_eq!(world.platform, 201, "the hero is back on the stone's map");
    let hero = world.avatar().expect("the avatar");
    let figure = world.figure(hero).expect("the revived avatar");
    assert!(
        !figure.has_flag(sf_game::figure::figure_flags::DEAD),
        "the hero stands again after Escape at the death screen"
    );
    assert!(
        figure.cell.x.abs_diff(point.x) <= 10 && figure.cell.y.abs_diff(point.cell().y) <= 10,
        "the hero stands beside its stone ({}, {}): {:?}",
        point.cell().x,
        point.cell().y,
        figure.cell
    );
}

/// P3-6 (lane inputfix-final, the owner's decision of 2026-11-20): a summon (Skeleton, Undead
/// Goblin, Spectre) is a **friendly, non-controllable follower**, not a unit: it keeps by its
/// summoner with the follower AI and fights on its own, its circle is the friendly blue like the
/// messenger on Greyfell's, no player order reaches it (and none is half-issued), and K destroys
/// a selected one.
///
/// The engine: a pet is creation task 12 and the orders refuse it - `0x00679F10` answers "kind 12"
/// and both the Goto validator `0x006F9346` (command `0xFA1` -> job 38) and the attack validator
/// `0x006F85B2` (command `0xFB8`) return "not given" when it does (INPUT-01-29); the dispatcher
/// `0x006DF980` keeps a kind-12 figure in routine job `0x6A` (PetIdle) whatever else it is
/// asked. Ours refuses the same figures in `commands::orderable` (SPELL-01-27).
///
/// Proof through the app: the imported hero of the third campaign playtest, whose save carries the
/// summon spells; the cast is the order the bar sends for a selected avatar, the summon is found on
/// the world, a right click on the ground is `Game::world_click` (the window's own order call), and
/// K goes through `Shell::event`.
#[test]
fn a_summon_is_a_friendly_follower_that_takes_no_order_and_falls_to_k() {
    let Some(install) = install() else {
        return;
    };
    let Some(save) = copy_playtest_save("summon-follower", "pt-sotp3/copy/Mic7750.sav") else {
        return;
    };
    let boot = test_boot(&install);
    let mut shell = bare_shell(Some(scratch_dir("summon-follower")));
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.game_type = GameType::ShadowOfThePhoenix;
    shell.options.load = Some(save);
    shell.boot = Some(boot);
    shell.start_loading();
    load_through_worker(&mut shell);
    let viewport = (1280u32, 720u32);
    let (hero, owner) = {
        let game = shell.game.as_deref().expect("a game");
        let world = game.world_ref();
        let hero = world.avatar().expect("the imported hero's avatar");
        let owner = world.figure(hero).expect("the figure").owner;
        (hero, owner)
    };
    // A real summon row of the install, from the hero's own spell bar where it holds one (the
    // save memorised Summon Spectre/Skeleton/Goblin): a spell whose line's handler is the summon
    // shape, at a figure, of the friend relation. Tried in id order until one fills a pet (a row
    // the install's summon table does not know casts nothing).
    let is_summon = |r: &sf_game::spells::SpellRow| {
        r.target_kind == 1
            && r.relation == sf_game::spells::relation::FRIEND
            && matches!(
                sf_game::spells::kinds::handler_kind(sf_game::spells::spell_job(r.line)),
                Some(sf_game::spells::kinds::Kind::Summon)
            )
    };
    let bar: Vec<u16> = {
        let world = shell.game.as_deref().unwrap().world_ref();
        world
            .handlers
            .spellbooks
            .get(&hero)
            .map(|book| {
                book.iter()
                    .copied()
                    .filter(|s| world.handlers.spells.row(*s).is_some_and(is_summon))
                    .collect()
            })
            .unwrap_or_default()
    };
    let candidates: Vec<u16> = {
        let world = shell.game.as_deref().unwrap().world_ref();
        if bar.is_empty() {
            let mut v: Vec<u16> = world
                .handlers
                .spells
                .rows()
                .filter(|r| is_summon(r))
                .map(|r| r.id)
                .collect();
            v.sort_unstable();
            v
        } else {
            bar
        }
    };
    assert!(
        !candidates.is_empty(),
        "the install has summon spells (a Summon line at a friend figure)"
    );
    let mut summon = None;
    for spell in candidates.iter().copied().take(6) {
        {
            let game = shell.game.as_deref_mut().expect("a game");
            game.select(Some(hero));
            game.queue(sf_game::Command::Issue {
                figure: hero,
                order: sf_game::orders::Order::Cast {
                    spell,
                    target: sf_game::orders::CastTarget::Figure(hero),
                },
                mode: sf_game::orders::OrderMode::Now,
            });
        }
        for _ in 0..120 {
            shell.tick();
            let found = {
                let game = shell.game.as_deref().expect("a game");
                let world = game.world_ref();
                world
                    .figures()
                    .find(|(_, f)| f.job.task == sf_game::figure::KIND_PET && f.master == hero)
                    .map(|(s, _)| s)
            };
            if let Some(slot) = found {
                summon = Some((spell, slot));
                break;
            }
        }
        if summon.is_some() {
            break;
        }
    }
    let (spell, summon) = summon.expect("a summon spell of the install fills a pet");
    println!("spell {spell} summoned figure {summon} for hero {hero} (player {owner})");
    // 1. The follower AI: the new figure runs the pet idle (routine job 106), linked to its caster.
    {
        let game = shell.game.as_deref().expect("a game");
        let world = game.world_ref();
        let pet = world.figure(summon).expect("the summon");
        println!(
            "summon: job {} task {} master {} owner {} cell {:?}",
            pet.job.id.0, pet.job.task, pet.master, pet.owner, pet.cell
        );
        assert_eq!(pet.job.id, sf_game::JobId::PET_IDLE, "the pet idle (0x6A)");
        assert_eq!(pet.job.task, sf_game::figure::KIND_PET, "creation task 12");
        assert_eq!(pet.master, hero, "the master link is its caster");
    }
    // 2. Its circle is the friendly blue, not the player's own: the original's summon is not a
    //    unit of the player (the owner's row; the messenger on Greyfell wears the same).
    {
        let game = shell.game.as_deref().expect("a game");
        assert_eq!(
            game.figure_side(summon),
            Some(sf_render::marks::Side::Object),
            "a summon draws the friendly blue circle, not the own one"
        );
    }
    // 3. No player order reaches it - and none is left half-issued behind the refusal.
    let (before, before_job, before_next) = {
        let game = shell.game.as_deref().expect("a game");
        let pet = game.world_ref().figure(summon).expect("the summon");
        (pet.cell, pet.job.id, pet.next_job.id)
    };
    let away = sf_game::Cell::new(before.x.saturating_add(4), before.y);
    {
        let game = shell.game.as_deref_mut().expect("a game");
        game.select(Some(summon));
        game.world_click(away, None);
    }
    for _ in 0..8 {
        shell.tick();
    }
    {
        let game = shell.game.as_deref().expect("a game");
        let pet = game.world_ref().figure(summon).expect("the summon");
        println!(
            "after the move click: job {} next {} at {:?} (was job {} next {} at {before:?}, \
             ordered {away:?})",
            pet.job.id.0, pet.next_job.id.0, pet.cell, before_job.0, before_next.0
        );
        assert_eq!(
            pet.job.id,
            sf_game::JobId::PET_IDLE,
            "the walk never starts"
        );
        assert_eq!(
            (pet.job.id, pet.next_job.id),
            (before_job, before_next),
            "no half-issued pending order is left behind"
        );
        assert_eq!(pet.cell, before, "the summon did not move");
    }
    // 4. K destroys the selected summon (the engine's kill-selection 0x009EF000).
    shell.event(
        LiveEvent::Key {
            key: LiveKey::K,
            pressed: true,
        },
        viewport,
    );
    shell.event(
        LiveEvent::Key {
            key: LiveKey::K,
            pressed: false,
        },
        viewport,
    );
    for _ in 0..8 {
        shell.tick();
    }
    {
        let game = shell.game.as_deref().expect("a game");
        let world = game.world_ref();
        let gone = world
            .figure(summon)
            .is_none_or(|f| f.is_free() || f.has_flag(sf_game::figure::figure_flags::DEAD));
        assert!(gone, "K destroys the selected summon");
    }
}

/// Y5 (pt-bow3): the playtest's `spells.known` read `[]` while the spell book held War Cry and
/// Healing L1 - the observe key read the avatar's spell **bar** (the memorised memory, empty in
/// that save) instead of the book. The engine's order is parity: learning a scroll runs **no**
/// check (SPELL-01-25, the page-9 insert `0x006450C0` converts a category-4 scroll to its
/// installed item and only refuses a duplicate), the requirements check is the **memorise**
/// command's (case 10, `0x00626520`), so the book keeps a spell the hero cannot memorise and the
/// refusal comes when it is put on a memory slot. The fix is the probe's reading, not the learn.
#[test]
fn the_spell_book_is_what_spells_known_reads() {
    let Some(install) = install() else {
        return;
    };
    let Some(save) = copy_playtest_save("spell-book-known", "pt-bow3/bow3save.sav") else {
        return;
    };
    let mut shell = bare_shell(Some(scratch_dir("spell-book-known")));
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.game_type = GameType::BreathOfWinter;
    shell.options.load = Some(save);
    shell.boot = Some(test_boot(&install));
    shell.start_loading();
    load_through_worker(&mut shell);
    let game = shell.game.as_ref().expect("a game");
    let world = game.world_ref();
    let hero = world.avatar().expect("the avatar");
    let book = world.known_spell_items(sf_game::avatar::HERO_OWNER);
    assert_eq!(
        book,
        vec![3207],
        "the playtest's book holds the War Cry scroll it learned: {book:?}"
    );
    let bar: Vec<u16> = world.spellbook(hero).to_vec();
    assert!(
        bar.is_empty(),
        "the bar (the memorised memory) is empty in that save: {bar:?}"
    );
    // The probe now reads the book, and the bar has its own key.
    let (known, used) =
        crate::scenario::observe::key(&shell, "spells.known", (1280, 720)).expect("the key");
    assert_eq!(used, 2);
    assert_eq!(known, serde_json::json!(book), "spells.known is the book");
    let (memory, used) =
        crate::scenario::observe::key(&shell, "spells.memory", (1280, 720)).expect("the key");
    assert_eq!(used, 2);
    assert_eq!(memory, serde_json::json!(bar), "spells.memory is the bar");
    // The refusal point, with the install's own tables: a scroll whose installed spell the heavy
    // fighter's schools do not meet is still LEARNED (the engine's page-9 insert runs no check,
    // SPELL-01-25) and is refused by the memorise check (case 10), while the book keeps it.
    let rules = world
        .loot
        .catalog
        .as_ref()
        .expect("the item tables")
        .items
        .clone();
    let (scroll, installed) = (1u16..=10_000)
        .find_map(|id| {
            // `ItemType1` 4 is a spell scroll, 5 an installed spell (SPELL-01-25); the book's
            // page is 9 (`SCROLL_PAGE` is the scrolls' page, 8).
            if rules.row(id)?.kind != 4 {
                return None;
            }
            let installed = rules.changed(id)?;
            (rules.row(installed).is_some_and(|r| r.kind == 5)
                && !world.may_memorise(sf_game::avatar::HERO_OWNER, hero, installed, &rules))
            .then_some((id, installed))
        })
        .expect("a scroll of a school beyond the fighter's");
    let game = shell.game.as_deref_mut().expect("a game");
    let world = game.world_for_script();
    let mut bag = world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .cloned()
        .unwrap_or_default();
    let page_of = |item: u16| match rules.row(item).map(|r| r.kind) {
        Some(4) => sf_game::spellmemory::SCROLL_PAGE,
        Some(5) => sf_game::spellmemory::BOOK_PAGE,
        _ => 0,
    };
    let slot = bag
        .put(scroll, 1, sf_game::spellmemory::SCROLL_PAGE, page_of)
        .expect("the scroll goes into the bag");
    world.loot.set_inventory(sf_game::avatar::HERO_OWNER, bag);
    // The inventory is canonicalised (sorted by page) on the way in: find the row that was just
    // added by its slot and page (an older copy of the same scroll must not be the one learned).
    let index = world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .and_then(|bag| {
            bag.entries.iter().position(|e| {
                e.slot == slot && e.item == scroll && e.page == sf_game::spellmemory::SCROLL_PAGE
            })
        })
        .expect("the scroll is in the bag");
    assert_eq!(
        world.learn_spell(sf_game::avatar::HERO_OWNER, index, &rules),
        Ok(installed),
        "learning the scroll runs no check: it becomes the book's installed item"
    );
    assert!(
        world
            .known_spell_items(sf_game::avatar::HERO_OWNER)
            .contains(&installed),
        "the book holds the spell the hero cannot memorise"
    );
    assert_eq!(
        world.memorise_spell(
            sf_game::avatar::HERO_OWNER,
            0,
            hero,
            installed,
            None,
            &rules
        ),
        Err(sf_game::spellmemory::SpellError::Requirements),
        "the requirements check is the memorise command's"
    );
    assert!(
        world
            .known_spell_items(sf_game::avatar::HERO_OWNER)
            .contains(&installed),
        "the book keeps the spell after the refused memorise"
    );
}

/// Y6 (the real case: pt-bow3 Marvo -> "OpenForce" on 101 -> 102, and pt-sotp's Hero on 201 ->
/// 203): the name of a hero **loaded from a save** survives map changes. Such a shell has no
/// creation choice at all (`self.avatar` is empty), so the name lives only in the player
/// database; the loading worker used to hold no name and the HUD fell back to the player
/// folder's placeholder "OpenForce". Two changes deep, as the two playtests saw.
#[test]
fn a_loaded_heros_name_survives_two_map_changes() {
    let Some(install) = install() else {
        return;
    };
    let Some(save) = copy_playtest_save("name-loaded-hero", "pt-bow3/bow3save.sav") else {
        return;
    };
    let mut shell = bare_shell(Some(scratch_dir("name-loaded-hero")));
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.game_type = GameType::BreathOfWinter;
    shell.options.load = Some(save);
    shell.boot = Some(test_boot(&install));
    shell.start_loading();
    load_through_worker(&mut shell);
    assert!(
        shell.avatar.is_none(),
        "a loaded game has no creation choice"
    );
    assert_eq!(shell.hero_name, "Marvo", "the save's hero name");

    let change = take_portal(&mut shell, 102);
    shell.begin_travel(change).expect("the portal's map builds");
    load_through_worker(&mut shell);
    assert_eq!(shell.hero_name, "Marvo", "after the first map change");
    assert_eq!(
        shell
            .game
            .as_ref()
            .and_then(|g| g.ui())
            .map(|ui| ui.hero_name().to_string()),
        Some("Marvo".to_string()),
        "the HUD shows the typed name, not the player folder's placeholder"
    );

    // Back to Mirraw Thur through the bind point (twice as deep).
    let point = shell
        .game
        .as_ref()
        .expect("a game")
        .world_ref()
        .active_bind_point()
        .expect("the active bind point");
    shell
        .begin_travel_to(point.platform, point.cell(), "bind point".to_string())
        .expect("Mirraw Thur is restored");
    load_through_worker(&mut shell);
    assert_eq!(shell.hero_name, "Marvo", "after the second map change");
    assert_eq!(
        shell
            .game
            .as_ref()
            .and_then(|g| g.ui())
            .map(|ui| ui.hero_name().to_string()),
        Some("Marvo".to_string()),
        "the HUD still shows the typed name"
    );
}

/// Y6 (also pt-sotp Q11): the typed name survives map changes for a **created** hero too - two
/// changes deep (portal 101 -> 102, bind point 102 -> 101), with the player database's name
/// crossing in the player carry (SAVE-01-T17).
#[test]
fn a_created_heros_name_survives_two_map_changes() {
    let Some(install) = install() else {
        return;
    };
    let map = install
        .join("map")
        .join("Campaign2")
        .join("P101_Mirraw_Thur.map");
    if !map.is_file() {
        return;
    }
    let created = created_hero("Gareth", 2, sf_game::avatar::Archetype::HeavyFighter);
    let mut shell = bare_shell(Some(scratch_dir("name-across-maps")));
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.game_type = GameType::BreathOfWinter;
    shell.avatar = Some(created.clone());
    shell.options.map = Some(map);
    shell.boot = Some(test_boot(&install));
    shell.start_loading();
    load_through_worker(&mut shell);
    assert_eq!(shell.hero_name, "Gareth", "the created hero's name");

    let change = take_portal(&mut shell, 102);
    shell.begin_travel(change).expect("the portal's map builds");
    load_through_worker(&mut shell);
    assert_eq!(shell.hero_name, "Gareth", "after the first map change");
    if let Some(ui) = shell.game.as_ref().and_then(|g| g.ui()) {
        assert_eq!(ui.hero_name(), "Gareth", "the HUD after the first change");
    }

    // Back to Mirraw Thur through the bind point (the playtest's own way back).
    let point = shell
        .game
        .as_ref()
        .expect("a game")
        .world_ref()
        .active_bind_point()
        .expect("the initial bind point");
    shell
        .begin_travel_to(point.platform, point.cell(), "bind point".to_string())
        .expect("Mirraw Thur is restored");
    load_through_worker(&mut shell);
    assert_eq!(shell.hero_name, "Gareth", "after the second map change");
    if let Some(ui) = shell.game.as_ref().and_then(|g| g.ui()) {
        assert_eq!(ui.hero_name(), "Gareth", "the HUD after the second change");
    }
}

/// Z1 (pt-bow4, build 91ddc1338): the live session's save start is **two** `load bow4start`
/// steps - the second one runs while the game is up and takes the in-game load path
/// (`load_save_in_game`, which builds on the shell itself and never reached `install_game`).
/// That path left the fresh world's player name empty while the shell/HUD still showed "Marvo";
/// the next portal then rebuilt the HUD from the empty name as the player folder's "OpenForce"
/// (Z1), while the save dialog (the stale shell field) still said "Marvo" (Z4) and a load said
/// "Marvo" again. The name has one source: the built world's `player_name` (set by the build),
/// carried by the player carry, and the shell field set from the same value.
///
/// The live sequence: `load` from the menu, the window's own frame loop, F7, the portal ordered
/// from the world, the shell's own travel. The avatar is put beside the portal (the playtest
/// walked there over 18000 ticks; the order and the travel are the live ones).
#[test]
fn the_live_portal_keeps_the_name_after_an_in_game_load() {
    let Some(install) = install() else {
        return;
    };
    let Some(source) = copy_playtest_save("live-name", "pt-bow3/bow3save.sav") else {
        return;
    };
    let dir = scratch_dir("live-name");
    let save = dir.join("bow4start.sav");
    std::fs::copy(&source, &save).expect("the save copies");
    let mut shell = bare_shell(Some(dir.clone()));
    // The window's start (options.rs sets this for every windowed run) and its scripts: the live
    // session runs the map's own platform scripts.
    shell.async_load = true;
    shell.options.no_scripts = false;
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.boot = Some(test_boot(&install));
    let viewport = (1280, 720);
    let name_now = |shell: &Shell| -> (String, String, String) {
        let world = shell
            .game
            .as_ref()
            .expect("a game")
            .world_ref()
            .player_name()
            .to_string();
        let ui = shell
            .game
            .as_ref()
            .and_then(|g| g.ui())
            .map(|u| u.hero_name().to_string())
            .unwrap_or_default();
        (shell.hero_name.clone(), ui, world)
    };
    // The driver's `load bow4start` with no game running: the load list's own path.
    shell
        .load_named_save("bow4start")
        .expect("the save is found");
    assert!(
        pump_until(&mut shell, viewport, LOAD_DEADLINE, |s| {
            s.phase == Phase::InGame
        }),
        "the save loads"
    );
    assert_eq!(
        name_now(&shell),
        ("Marvo".into(), "Marvo".into(), "Marvo".into()),
        "the first load: shell, HUD and the world agree"
    );
    // The recorded session's second step: `load bow4start` while in game (the in-game path).
    shell
        .load_named_save("bow4start")
        .expect("the in-game load");
    assert!(
        pump_until(&mut shell, viewport, LOAD_DEADLINE, |s| {
            s.phase == Phase::InGame
        }),
        "the in-game load finishes"
    );
    assert_eq!(
        name_now(&shell),
        ("Marvo".into(), "Marvo".into(), "Marvo".into()),
        "the in-game load sets the world's name too (Z1's root cause)"
    );
    // F7 before the portal, as the playtester pressed it.
    shell.quicksave().expect("the quicksave writes");
    assert!(
        dir.join("Marvo~QUICKSAVE.sav").is_file(),
        "the saved file is named from the same source"
    );
    // The portal to Stormcleaver Rocks, ordered from the world; the shell's own loop travels.
    let player = shell
        .game
        .as_ref()
        .and_then(|g| g.hero_player())
        .expect("a player");
    let (cell, portal) = {
        let boot = shell.boot.as_ref().expect("boot");
        let world = shell.game.as_ref().expect("a game").world_ref();
        let cell = world
            .portals
            .iter()
            .find_map(|p| {
                boot.catalogs
                    .campaign
                    .target(p.portal_id)
                    .filter(|t| t.platform == 102)
                    .map(|_| p.cell)
            })
            .expect("the portal to p102");
        (cell, world.portal_at(cell).expect("the object"))
    };
    let game = shell.game.as_deref_mut().expect("a game");
    let hero = game.world().avatar().expect("the avatar");
    game.world_for_script()
        .teleport_player(player, sf_game::Cell::new(cell.x + 1, cell.y));
    game.queue(sf_game::Command::UsePortal {
        figure: hero,
        portal,
    });
    sf_render::set_frame_tick_budget(100);
    let arrived = pump_until(&mut shell, viewport, TRAVEL_DEADLINE, |s| {
        s.phase == Phase::InGame
            && s.game
                .as_ref()
                .is_some_and(|g| g.world_ref().platform == 102)
    });
    sf_render::set_frame_tick_budget(0);
    assert!(arrived, "the portal reaches p102");
    assert_eq!(
        name_now(&shell),
        ("Marvo".into(), "Marvo".into(), "Marvo".into()),
        "the name survives the portal (pt-bow4 Z1)"
    );
}

/// O5-32: the portal's travel animation (CAMPAIGN-01-20) plays on a live loaded game: with the
/// cloak on, an avatar standing inside the portal's circle takes the pan, the freeze and the
/// pull back out (`CloakLeg::Pan`, `Freeze`, `Morph`) before the next map plays, and never the
/// plain loading screen alone. The order is the live one and the avatar starts two cells from the
/// portal - inside the circle, not on the one cell the object leaves free.
#[test]
fn the_portal_plays_the_cloak_from_inside_the_circle() {
    use super::travel::CloakLeg;
    let Some(install) = install() else {
        return;
    };
    let Some(source) = copy_playtest_save("cloak-circle", "pt-bow3/bow3save.sav") else {
        return;
    };
    let dir = scratch_dir("cloak-circle");
    let save = dir.join("bow4start.sav");
    std::fs::copy(&source, &save).expect("the save copies");
    let mut shell = bare_shell(Some(dir.clone()));
    shell.async_load = true;
    shell.options.no_scripts = false;
    shell.options.cloak = true;
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.boot = Some(test_boot(&install));
    let viewport = (1280, 720);
    shell
        .load_named_save("bow4start")
        .expect("the save is found");
    assert!(
        pump_until(&mut shell, viewport, LOAD_DEADLINE, |s| {
            s.phase == Phase::InGame
        }),
        "the save loads"
    );
    let player = shell
        .game
        .as_ref()
        .and_then(|g| g.hero_player())
        .expect("a player");
    let (cell, portal) = {
        let boot = shell.boot.as_ref().expect("boot");
        let world = shell.game.as_ref().expect("a game").world_ref();
        let cell = world
            .portals
            .iter()
            .find_map(|p| {
                boot.catalogs
                    .campaign
                    .target(p.portal_id)
                    .filter(|t| t.platform == 102)
                    .map(|_| p.cell)
            })
            .expect("the portal to p102");
        (cell, world.portal_at(cell).expect("the object"))
    };
    let game = shell.game.as_deref_mut().expect("a game");
    let hero = game.world().avatar().expect("the avatar");
    game.world_for_script()
        .teleport_player(player, sf_game::Cell::new(cell.x + 2, cell.y));
    game.queue(sf_game::Command::UsePortal {
        figure: hero,
        portal,
    });
    sf_render::set_frame_tick_budget(100);
    let (mut pan, mut freeze, mut morph) = (false, false, false);
    let arrived = pump_until(&mut shell, viewport, TRAVEL_DEADLINE, |s| {
        match s.cloak {
            Some(CloakLeg::Pan) => pan = true,
            Some(CloakLeg::Freeze) => freeze = true,
            Some(CloakLeg::Morph) => morph = true,
            None => {}
        }
        s.phase == Phase::InGame
            && s.cloak.is_none()
            && s.game
                .as_ref()
                .is_some_and(|g| g.world_ref().platform == 102)
    });
    sf_render::set_frame_tick_budget(0);
    assert!(arrived, "the portal reaches p102");
    assert!(
        pan && freeze && morph,
        "the travel animation played: pan {pan}, freeze {freeze}, morph {morph}"
    );
}
/// Z6 (pt-bow4): the save holds the live `nfToggleNum2/6_Npc5951/6311_P102` as 0, and a load
/// must not write them: the restore brings back the map's own pollers (the pump blob's per-node
/// answer and its request stamp), so the follow toggle's transition fires when the *machine's*
/// poller would have refreshed, not because of the load.
///
/// A load must not change what the scripts do (SAVE-01-T24, the Skerg follow toggles of the
/// pt-bow4 playtest): the toggle variables, the companion's job and the number of fires are the
/// same in a world that is loaded and run on and in one that is saved, loaded again and run on
/// (compared tick by tick). The first version of this test pinned the flip to tick 6513, a number
/// read off the pump state of the old pump (SCRIPT-01-68); it is not evidence and is gone.
#[test]
fn a_load_does_not_change_what_the_skerg_follow_toggles_do() {
    const TOGGLES: [&str; 4] = [
        "nfToggleNum2_Npc5951_P102",
        "nfToggleNum6_Npc5951_P102",
        "nfToggleNum2_Npc6311_P102",
        "nfToggleNum6_Npc6311_P102",
    ];
    let Some(install) = install() else { return };
    let Some(save) = copy_playtest_save("toggle-flags", "pt-bow4/bow4mid.sav") else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).expect("catalogs");
    let roots = vec![install.clone()];
    let loaded = crate::saves::load_save(&save, &catalogs, &roots).expect("the mid save loads");
    let session = &loaded.session;
    let chunks = session.script_chunks().expect("the script chunks");
    let saved: std::collections::BTreeMap<String, i32> = chunks
        .vars
        .rows
        .iter()
        .filter(|row| row.name.starts_with("nfToggleNum"))
        .map(|row| (row.name.clone(), row.int_value))
        .collect();
    for name in TOGGLES {
        assert_eq!(
            saved.get(name).copied(),
            Some(0),
            "the save writes the live value of {name}"
        );
    }
    // The recorded second session: the first load through the worker (with scripts, as live),
    // then a second in-game load and ~9000 ticks.
    let mut shell = bare_shell(Some(scratch_dir("toggle-flags")));
    shell.async_load = true;
    shell.options.no_scripts = false;
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.options.load = Some(save);
    shell.boot = Some(test_boot(&install));
    shell.start_loading();
    load_through_worker(&mut shell);
    // The recorded second session: `load bow4mid` again while in game, then ~9000 ticks.
    shell
        .load_named_save("bow4mid")
        .expect("the in-game load of the same save");
    for _ in 0..600 {
        shell.next_frame((1280, 720));
        if shell.awaiting_scene && shell.game.is_some() {
            shell.scene_handed_for_wait = true;
            shell.scene_uploaded(0);
        }
        if shell.phase == Phase::InGame {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // The companion's job right after the in-game load (the state the save holds).
    if let Some(game) = shell.game.as_ref() {
        let world = game.world_ref();
        let job = world
            .find_npc(5951)
            .and_then(|i| world.figure(i))
            .map(|f| (f.job.id.0, f.master));
        assert_eq!(
            job.map(|(id, _)| id),
            Some(42),
            "the companion restores in the idle job the save holds (master = the hero): {job:?}"
        );
    }
    // The purpose of this test: a load must not change what the scripts do. The toggles, the
    // companion's job and the transition fires of a world that is loaded and run on must equal
    // those of the same world saved and loaded again (the pump state travels in the save: every
    // poller's last request and cached answer, the machines' states).
    //
    // Not asserted any more: that the toggles stay 0 until tick 6513. That number came from the
    // pump state this old save holds - written by the previous pump, which kept a `FigureJob`
    // answer for 600 ticks; `FigureJob` never requests (SCRIPT-01-68), so the new pump tests the
    // companion's job at once and the toggles fire on the first tick their bus answers allow.
    let toggles = |shell: &Shell| -> Vec<Option<i64>> {
        let live = shell
            .game
            .as_ref()
            .and_then(|g| g.script())
            .map(|api| api.global_vars())
            .unwrap_or_default();
        TOGGLES.iter().map(|n| live.get(*n).copied()).collect()
    };
    type Snapshot = (u64, Vec<Option<i64>>, Option<(u16, u16)>, usize);
    let snapshot = |shell: &Shell| -> Snapshot {
        let game = shell.game.as_ref().expect("a running game");
        let world = game.world_ref();
        let job = world
            .find_npc(5951)
            .and_then(|i| world.figure(i))
            .map(|f| (f.job.id.0, f.master));
        let fires = game.script().map_or(0, |api| api.fired().len());
        (world.tick, toggles(shell), job, fires)
    };
    let frame = |shell: &mut Shell| {
        shell.next_frame((1280, 720));
        if shell.awaiting_scene && shell.game.is_some() {
            shell.scene_handed_for_wait = true;
            shell.scene_uploaded(0);
        }
    };
    sf_render::set_frame_tick_budget(1);
    // Timeline 1: the loaded world, run on.
    let mut straight = std::collections::BTreeMap::new();
    for _ in 0..80 {
        frame(&mut shell);
        let s = snapshot(&shell);
        straight.insert(s.0, (s.1, s.2));
    }
    // Timeline 2: the same load, 30 ticks, a save, the save loaded, run on.
    shell
        .load_named_save("bow4mid")
        .expect("the in-game load of the same save");
    for _ in 0..600 {
        frame(&mut shell);
        if shell.phase == Phase::InGame {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for _ in 0..30 {
        frame(&mut shell);
    }
    let saved_at = snapshot(&shell).0;
    let path = shell.quicksave().expect("the quicksave");
    let name = path
        .file_stem()
        .and_then(|n| n.to_str())
        .expect("a save name")
        .to_string();
    shell.load_named_save(&name).expect("the quicksave loads");
    for _ in 0..600 {
        frame(&mut shell);
        if shell.phase == Phase::InGame {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut compared = 0;
    for _ in 0..50 {
        frame(&mut shell);
        let s = snapshot(&shell);
        if s.0 > saved_at {
            if let Some(want) = straight.get(&s.0) {
                assert_eq!(
                    (&s.1, &s.2),
                    (&want.0, &want.1),
                    "tick {}: a save and a load in between changed the toggles or the companion",
                    s.0
                );
                compared += 1;
            }
        }
    }
    sf_render::set_frame_tick_budget(0);
    assert!(
        compared >= 10,
        "the two timelines overlap on {compared} ticks (saved at {saved_at})"
    );
}
/// B5-6 / B5-7 (pt-bow5): a savegame load brings the map's RTS spawn timers and the quest book
/// back (SAVE-01-T25). The save holds `ntRtsSpawnAllowConditions1_3` 30746 and
/// `ntRtsSpawnTimer1_3` 30747, and its quest book 11 rows; the load reads exactly the save's
/// values on its first pump and the UI's book shows the 11 rows at once.
///
/// The playtest (build 2846f9351) read `quests.book` empty for ~55 ticks and the two timers as
/// 33147/33148 "restarted from the load tick". Measured here: the timers are the save's until the
/// map's own `RtsSpawnSystem-ToSpawnGroup1_3` transition fires - its `IsNpcTimeElapsed{Timer1_3}`
/// wait is long over (30747) and its other conditions (a clan-size poll) hold 13 ticks in - and
/// that is the value the playtest's loaded read saw. Nothing is re-stamped by the load.
#[test]
fn a_load_keeps_the_rts_spawn_timers_and_the_quest_book() {
    const TIMERS: [&str; 2] = [
        "ntRtsSpawnAllowConditions1_3_Npc0_P102",
        "ntRtsSpawnTimer1_3_Npc0_P102",
    ];
    let Some(install) = install() else { return };
    let Some(save) = copy_playtest_save("spawn-timers", "pt-bow5/bow5mid.sav") else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).expect("catalogs");
    let roots = vec![install.clone()];
    let loaded = crate::saves::load_save(&save, &catalogs, &roots).expect("the mid save loads");
    let chunks = loaded.session.script_chunks().expect("the script chunks");
    let saved: std::collections::BTreeMap<String, i32> = chunks
        .vars
        .rows
        .iter()
        .filter(|row| TIMERS.contains(&row.name.as_str()))
        .map(|row| (row.name.clone(), row.int_value))
        .collect();
    assert_eq!(
        saved.get(TIMERS[0]).copied(),
        Some(30746),
        "the save holds the live spawn timer stamps"
    );
    assert_eq!(saved.get(TIMERS[1]).copied(), Some(30747));
    assert_eq!(
        chunks.quests.rows.len(),
        11,
        "the save's quest book holds the playtest's 11 rows"
    );
    let mut shell = bare_shell(Some(scratch_dir("spawn-timers")));
    shell.async_load = true;
    shell.options.no_scripts = false;
    shell.options.install = install.clone();
    shell.options.corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    shell.options.load = Some(save);
    shell.boot = Some(test_boot(&install));
    shell.start_loading();
    load_through_worker(&mut shell);
    for _ in 0..600 {
        shell.next_frame((1280, 720));
        if shell.awaiting_scene && shell.game.is_some() {
            shell.scene_handed_for_wait = true;
            shell.scene_uploaded(0);
        }
        if shell.phase == Phase::InGame {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let timers = |shell: &Shell| -> Vec<Option<i64>> {
        let live = shell
            .game
            .as_ref()
            .and_then(|g| g.script())
            .map(|api| api.global_vars())
            .unwrap_or_default();
        TIMERS.iter().map(|n| live.get(*n).copied()).collect()
    };
    let book = |shell: &Shell| -> usize {
        crate::scenario::observe::key(shell, "quests.book", (1280, 720))
            .and_then(|(v, _)| v.as_array().map(|a| a.len()))
            .unwrap_or(0)
    };
    let tick = shell
        .game
        .as_ref()
        .map(|g| g.world_ref().tick)
        .expect("a running game");
    assert_eq!(
        timers(&shell),
        vec![Some(30746), Some(30747)],
        "the load reads the save's own spawn timer stamps (tick {tick})"
    );
    let rows = shell
        .game
        .as_ref()
        .and_then(|g| g.script())
        .map(|api| api.quest_rows().len())
        .unwrap_or(0);
    assert_eq!(
        rows, 11,
        "the script's book holds the save's 11 rows at the load tick ({tick})"
    );
    // The UI builds its book from those rows on its first sync (one frame; the playtest's empty
    // `quests.book` was the read at the load tick, before that sync).
    sf_render::set_frame_tick_budget(1);
    shell.next_frame((1280, 720));
    if shell.awaiting_scene && shell.game.is_some() {
        shell.scene_handed_for_wait = true;
        shell.scene_uploaded(0);
    }
    assert_eq!(
        book(&shell),
        11,
        "the UI's quest book shows the save's rows after its first sync"
    );
    // Twelve one-tick frames: a load that re-stamped the timers would write its own tick at the
    // first of them. The map's own spawn transition may stamp them (the old pump state this save
    // holds meets the new pump's timing, SCRIPT-01-67: the clan-size poll answers earlier than at
    // the 13 ticks the first version of this test measured); then the new stamp is the tick of a
    // fire of that transition, not of the load.
    let mut changed_to = None;
    for _ in 0..12 {
        shell.next_frame((1280, 720));
        if shell.awaiting_scene && shell.game.is_some() {
            shell.scene_handed_for_wait = true;
            shell.scene_uploaded(0);
        }
        let now = timers(&shell);
        if now != vec![Some(30746), Some(30747)] && changed_to.is_none() {
            changed_to = Some(now);
        }
    }
    if let Some(now) = changed_to {
        let stamp = now.first().copied().flatten().expect("a stamp");
        let fired = shell
            .game
            .as_ref()
            .and_then(|g| g.script())
            .map(|api| {
                api.fired().iter().any(|f| {
                    f.transition.contains("ToSpawnGroup1_3") && f.tick.abs_diff(stamp as u64) <= 2
                })
            })
            .unwrap_or(false);
        assert!(
            fired && stamp as u64 > tick,
            "the timers changed to {now:?} after the load tick {tick} without a fire of the map's own spawn transition"
        );
    }
    sf_render::set_frame_tick_budget(0);
    assert_eq!(book(&shell), 11, "the quest book stays whole");
}

/// Every row a game reads, each one away from its default (settingsload20), so a game that fell
/// back to the defaults is seen. The owner's own rows are among them.
const GAME_ROWS: &str = "\
Graphic.FacialAnimation = 0
Graphic.ModelLevel = 1
Graphic.Ragdolls = 1
Graphic.ShowUnitsBehind = 0
Graphic.HealthBars = 2
UserInterface.GameMode = 2
UserInterface.ExtendedStatusIcons = 1
UserInterface.AutoNorth = 0
UserInterface.InvertZoomKey = 1
UserInterface.InvertMouselook = 1
UserInterface.RMBScroll = 0
UserInterface.BorderScrollSpeed = 1250
UserInterface.ExtendedTooltips = 0
UserInterface.GlobalBuildMenu = 0
UserInterface.CommandBar = 0
Game.AvatarAutoAttack = 2
Game.HeroAutoAttack = 1
Game.OrderStagger = 1
Game.ScoutVoices = 1
";

/// What [`GAME_ROWS`] must read as in a running game (`Game::settings_probe`).
fn game_rows_wanted() -> Vec<(&'static str, serde_json::Value)> {
    use serde_json::json;
    vec![
        ("facial_animation", json!(0)),
        ("hd_models", json!(false)),
        ("ragdolls", json!(true)),
        ("show_units_behind", json!(0)),
        ("health_bars", json!(2)),
        ("game_mode", json!(2)),
        ("extended_status_icons", json!(true)),
        ("auto_north", json!(false)),
        ("invert_zoom", json!(true)),
        ("invert_look", json!(true)),
        ("rmb_scroll", json!(false)),
        ("border_speed", json!(1250.0)),
        ("extended_tooltips", json!(false)),
        ("global_build_menu", json!(0)),
        ("command_bar", json!(0)),
        ("avatar_auto_attack", json!(2)),
        ("avatar_chase", json!(true)),
        ("hero_auto_attack", json!(1)),
        ("order_stagger", json!(true)),
        ("scout_voices", json!(true)),
    ]
}

/// Every row of [`GAME_ROWS`] that the running game does not hold, as `row: read (wanted)`, and
/// the campaign's difficulty byte with them.
fn game_rows_lost(shell: &Shell) -> Vec<String> {
    let game = shell.game.as_ref().expect("a running game");
    let probe = game.settings_probe();
    let mut lost: Vec<String> = game_rows_wanted()
        .into_iter()
        .filter(|(key, wanted)| probe.get(*key) != Some(wanted))
        .map(|(key, wanted)| format!("{key}: {:?} (wanted {wanted})", probe.get(key)))
        .collect();
    let difficulty = sf_game::combat::campaign_difficulty(2);
    if game.world_ref().difficulty != difficulty {
        lost.push(format!(
            "difficulty: {} (wanted {difficulty})",
            game.world_ref().difficulty
        ));
    }
    lost
}

/// A Greyfell shell whose quicksave carries state only an install restores: a lobby's free-game
/// flag on a campaign map (the world refuses to set it there, so only
/// `set_multiplayer_free_game` can leave one for a load to clear, AI-01-27) and, with
/// `prologue`, the hero record of a save on the prologue's map. The shell's settings are
/// [`GAME_ROWS`]; its hero block is named "Mikey", so the file is `Mikey~QUICKSAVE.sav` whatever
/// the player field says. Returns the shell, the quicksave and the prologue hero it holds.
fn quicksaved_greyfell(
    tag: &str,
    prologue: bool,
) -> Option<(Shell, PathBuf, Option<sf_game::AvatarChoice>)> {
    let install = install()?;
    let dir = scratch_dir(tag);
    let config = dir.join("openforce.cfg");
    std::fs::write(&config, GAME_ROWS).expect("the test's settings file");
    let mut shell = running_shell(&install, Some(dir));
    shell.options.config = Some(config);
    shell.load_settings();
    shell.hero_name = "Mikey".to_string();
    let hero = prologue.then(|| sf_game::AvatarChoice {
        name: "Tahira".to_string(),
        ..sf_game::AvatarChoice::default()
    });
    shell.prologue_avatar = hero.clone();
    shell
        .game
        .as_deref_mut()
        .expect("a game")
        .world_for_script()
        .set_multiplayer_free_game();
    let save = shell.quicksave().expect("the quicksave writes");
    Some((shell, save, hero))
}

/// settingsload20: every way a world becomes the running game holds the player's rows. Before,
/// only the loading worker's install applied them; F9 and the load window's row, taken in game,
/// build the world on the shell itself and left it on the defaults - the owner's "settings do
/// not apply or reset when a save is loaded" (facial animation back to full, the avatar standing
/// still, the HUD's flags and the camera rows back). Greyfell is quicksaved, then loaded by F9,
/// by the load window's path and through the loading worker, and its portal to Liannon is taken.
#[test]
fn every_load_and_portal_keeps_the_settings_the_game_reads() {
    let Some((mut shell, _save, _prologue)) = quicksaved_greyfell("settings-load", false) else {
        return;
    };
    let mut lost: Vec<(&str, Vec<String>)> = Vec::new();

    shell.quickload().expect("F9 loads the quicksave");
    lost.push(("F9", game_rows_lost(&shell)));

    shell
        .load_named_save("quick")
        .expect("the load window's load");
    lost.push(("the load window in game", game_rows_lost(&shell)));

    let change = take_portal(&mut shell, 1);
    shell
        .begin_travel(change)
        .expect("the portal's travel starts");
    load_through_worker(&mut shell);
    assert_eq!(
        shell.game.as_ref().expect("a game").world_ref().platform,
        1,
        "the portal reaches Liannon"
    );
    lost.push(("the portal", game_rows_lost(&shell)));

    // A save loaded from the menu, with no game running: the loading worker.
    shell.leave_game();
    shell
        .load_named_save("quick")
        .expect("the load from the menu starts");
    shell.load_game().expect("the save loads");
    lost.push(("the load from the menu", game_rows_lost(&shell)));

    lost.retain(|(_, rows)| !rows.is_empty());
    assert!(lost.is_empty(), "rows lost per path: {lost:#?}");
}

/// What a load must restore besides the settings rows: the player's name from the file, the
/// prologue hero record the save carries, and the free-game flag a lobby's save leaves on a
/// campaign map. `None` when the shell holds what a load restored.
fn install_state_lost(
    shell: &Shell,
    player: &str,
    prologue: Option<&sf_game::AvatarChoice>,
) -> Vec<String> {
    let mut lost: Vec<String> = Vec::new();
    if shell.player != player {
        lost.push(format!(
            "the player: {:?} (wanted {player:?})",
            shell.player
        ));
    }
    if let Some(wanted) = prologue {
        match shell.prologue_avatar.as_ref() {
            Some(hero)
                if hero.name == wanted.name
                    && hero.head == wanted.head
                    && hero.stats == wanted.stats
                    && hero.level == wanted.level
                    && hero.female == wanted.female => {}
            Some(hero) => lost.push(format!("the prologue hero: {hero:?}")),
            None => lost.push("the prologue hero: none".to_string()),
        }
        if !shell.tutorial {
            lost.push("the prologue's hand-over flag: off".to_string());
        }
    }
    let game = shell.game.as_ref().expect("a running game");
    if game.world_ref().is_free_game() {
        lost.push("the free-game flag: still on".to_string());
    }
    if !game.world_ref().is_campaign_platform() {
        lost.push(format!("the platform: {}", game.world_ref().platform));
    }
    lost
}

/// settingsload20 finish: the steps a menu load takes through `Shell::install_game` are the
/// in-game loads' too - the player's name from the save's file, the prologue hero a save carries
/// and the free-game flag a lobby's save leaves on a campaign map. The owner's report did not
/// name these; they are the same skip `install_built` closes (the portal is the settings test's).
#[test]
fn every_load_path_restores_the_saves_own_state() {
    let Some((mut shell, save, prologue)) = quicksaved_greyfell("install-state", true) else {
        return;
    };
    let prologue = prologue.expect("the fixture carries the prologue hero");
    let player = crate::saves::player_of(&save).expect("the quicksave names its player");
    assert!(
        shell
            .game
            .as_ref()
            .expect("a game")
            .world_ref()
            .is_free_game(),
        "the quicksave carries the lobby's free-game flag"
    );
    let mut lost: Vec<(&str, Vec<String>)> = Vec::new();
    // Each path starts from a shell that has lost what the save holds, so what it reads after
    // the load comes from the save. The hero block's name stays: it is what names the quicksave
    // slot F9 reads. Every leg's findings are kept and asserted together below.
    let forget = |shell: &mut Shell| {
        shell.player = "Nobody".to_string();
        shell.prologue_avatar = None;
        shell.tutorial = false;
    };

    forget(&mut shell);
    shell.quickload().expect("F9 loads the quicksave");
    let f9 = install_state_lost(&shell, &player, Some(&prologue));
    assert!(f9.is_empty(), "F9: {f9:#?}");
    lost.push(("F9", f9));

    forget(&mut shell);
    shell
        .load_named_save("quick")
        .expect("the load window's load");
    let in_game = install_state_lost(&shell, &player, Some(&prologue));
    assert!(in_game.is_empty(), "the load window: {in_game:#?}");
    lost.push(("the load window in game", in_game));

    forget(&mut shell);
    shell.leave_game();
    shell
        .load_named_save("quick")
        .expect("the load from the menu starts");
    shell.load_game().expect("the save loads");
    lost.push((
        "the load from the menu",
        install_state_lost(&shell, &player, Some(&prologue)),
    ));

    lost.retain(|(_, rows)| !rows.is_empty());
    assert!(lost.is_empty(), "state lost per path: {lost:#?}");
}

/// settingsload20 finish: the install tells the player what a save could not restore - on the
/// HUD and not only in the log (REVISIT-001/005). Every load path ends in
/// [`Shell::install_built`], so this drives that one step with the loss a build reports.
#[test]
fn the_install_shows_lost_state_on_the_hud() {
    let Some(install) = install() else {
        return;
    };
    let mut shell = running_shell(&install, Some(scratch_dir("install-lost")));
    let built = {
        let game = shell.game.take().expect("a game");
        let scene = game.scene();
        let map = game.map_path().to_path_buf();
        let hero_name = shell.hero_name.clone();
        Built {
            game: *game,
            session: None,
            map,
            hero_name,
            phases: Vec::new(),
            look: shell.hero_look,
            scene,
            lost_state: vec!["the explored map of 000_Greyfell did not read".to_string()],
            mods_hash: String::new(),
        }
    };
    shell.install_built(built, None);
    let notice = shell
        .game
        .as_ref()
        .and_then(|game| game.ui())
        .and_then(|ui| ui.notice_text())
        .unwrap_or_default()
        .to_string();
    assert!(
        notice.contains("could not be restored") && notice.contains("did not read"),
        "the HUD carries the loss: {notice:?}"
    );
}

/// The file's graphics rows reach the renderer's switches through the call a player's start and
/// an Accept share (settingsload20); the scenario `settingsload20` proves the start itself in a
/// window with no mixer.
#[test]
fn the_files_graphics_rows_reach_the_renderer() {
    // The renderer's switches are process-wide: the dev-menu tests and a scenario run's pins
    // write them too (`test_locks::render_settings`).
    let _settings = crate::test_locks::render_settings();
    let dir = scratch_dir("settings-start");
    let config = dir.join("openforce.cfg");
    std::fs::write(
        &config,
        "Graphic.TextureLevel = 0\nGraphic.LightingLevel = 0\nGraphic.ShadowLevel = 0\n\
         Graphic.Reflections = 0\nGraphic.Anisotropy = 2\n",
    )
    .expect("the test's settings file");
    let mut shell = bare_shell(None);
    shell.options.config = Some(config);
    shell.load_settings();
    // Texture quality Low drops the top mip, the lighting level Simple is the classic light, the
    // shadows Simple, the reflections Simple (no planar mirror) and 2x anisotropy.
    // `OPENFORCE_LIGHTING` stands over the lighting row for the A/B runs, so a machine that
    // sets it keeps that choice and no override is written.
    let light = std::env::var_os("OPENFORCE_LIGHTING")
        .is_none()
        .then_some(false);
    let wanted = (
        sf_render::quality::Shadows::Simple,
        light,
        2,
        true,
        true,
        false,
    );
    // The switches are process-wide and a sibling test that accepts settings writes them too:
    // apply and read until this file's values are read back, so a write in between is retried.
    let mut seen = None;
    for _ in 0..100 {
        shell.apply_render_settings();
        let now = (
            sf_render::quality::shadows(),
            sf_render::quality::light_override(),
            sf_render::anisotropy_in_effect(),
            sf_render::quality::texture_min_lod() > 0.0,
            sf_render::quality::mirror_off(),
            sf_render::quality::modern_point_lights(),
        );
        if now == wanted {
            seen = Some(now);
            break;
        }
    }
    assert_eq!(
        seen,
        Some(wanted),
        "(shadows, light, anisotropy, texture low, mirror off, modern point lights)"
    );
    // Put the process-wide switches back for whatever runs next in this binary.
    sf_render::quality::set_texture_low(false);
    sf_render::quality::set_shadows(sf_render::quality::Shadows::High);
    sf_render::quality::set_mirror_off(false);
    sf_render::set_anisotropy(0);
    sf_render::quality::set_modern_point_lights(true);
    sf_render::quality::set_light_override(None);
}

/// lakewave168: a mixer's start leaves the picture alone. An audible scripted run lost its `set
/// lighting extreme` to the settings file's Lighting level when the sound system started (the
/// lake waves were missing in the owner's run and present in every `--no-audio` one).
#[test]
fn a_sound_start_keeps_the_scenarios_lighting() {
    let _settings = crate::test_locks::render_settings();
    let mut shell = bare_shell(None);
    // The switch is process-wide and a sibling test that accepts settings writes it too: set,
    // apply and read until a pass without a write in between is seen.
    let kept = (0..100).any(|_| {
        sf_render::quality::set_extreme_lights(true);
        shell.apply_sound_settings();
        sf_render::quality::extreme_lights()
    });
    sf_render::quality::set_extreme_lights(false);
    assert!(kept, "the sound rows switch Lighting Extreme off");
}

/// SAV-03 / SAVE-01-19: the session end writes the autosave. The engine requests it with flag 8
/// (single player) / 3 otherwise from the game-flow teardown (`0x00583660` -> `0x00586B00` ->
/// `0x005F9B80`, the `0x1FC4` round trip), i.e. whenever the player leaves to the main menu or
/// quits - not on a map change (CAMPAIGN-01-11). So leaving right after a portal loses nothing:
/// the `AUTOSAVE` file carries the map that was just left as its dump as well as the one played.
#[test]
fn leaving_the_game_writes_the_end_of_session_autosave() {
    let Some((mut shell, quick, _prologue)) = quicksaved_greyfell("leave-autosave", false) else {
        return;
    };
    let folder = quick
        .parent()
        .expect("the quicksave's folder")
        .to_path_buf();
    let change = take_portal(&mut shell, 1);
    shell
        .begin_travel(change)
        .expect("the portal's travel starts");
    load_through_worker(&mut shell);
    assert_eq!(
        shell.game.as_ref().expect("a game").world_ref().platform,
        1,
        "the portal reaches Liannon"
    );
    let autosave = folder.join(format!("{}~AUTOSAVE.sav", shell.save_prefix()));
    let _ = std::fs::remove_file(&autosave);
    // The player leaves: the in-game menu's Main Menu (`OptionsEvent::LeaveToMenu`).
    shell.leave_running_game();
    assert!(
        autosave.is_file(),
        "the session end wrote {}",
        autosave.display()
    );
    let bytes = std::fs::read(&autosave).expect("the autosave");
    let file = sf_save::SaveFile::parse(&bytes).expect("the autosave parses");
    let names: Vec<String> = file.dump_names().iter().map(|n| n.to_lowercase()).collect();
    assert!(
        names.iter().any(|n| n.contains("001_liannon")),
        "the map the player stood on is the current dump: {names:?}"
    );
    // The map that was just left rides in OpenForce's `0x1B5A` trailer (SAVE-01-T8), with the
    // dump the portal captured of it.
    let trailer = file
        .chunk(sf_gamesave::platform::TRAILER_CHUNK, 0)
        .expect("the save has a trailer");
    let visited = sf_gamesave::platform::read_trailer_lossy(&trailer.payload);
    let stems: Vec<String> = visited
        .dumps
        .iter()
        .map(|d| d.stem.to_lowercase())
        .collect();
    assert!(
        stems.iter().any(|s| s.contains("000_greyfell")),
        "the map that was left is carried: {stems:?} {:?}",
        visited.issues
    );
    let info = file.map_info().expect("the save-info chunk");
    assert_eq!(info.label.text, "AUTOSAVE", "the label the load list shows");
}

/// spawn25 (owner 11-29, `lonehero_r25`): `setup computer` starts a seat as the free game does,
/// so on a seat whose start point is a rune stone's own cell the avatar stands on a free cell
/// beside it and can walk away (CAMPAIGN-01-14, the free-place search 0x0074E9A0 with the range
/// {0, 10}); so does the hero `setup hero_at` puts there. Over the install; skipped without one.
#[test]
fn an_avatar_set_up_on_a_rune_stone_stands_beside_it_and_walks_away() {
    use crate::scenario::probe::{apply_setup, Vars};
    use crate::scenario::Setup;
    let Some(install) = install() else {
        return;
    };
    let mut shell = bare_shell(None);
    shell.game_type = GameType::OrderOfDawn;
    shell.options.install = install.clone();
    shell.options.map = Some(install.join("map/lanfreegame/Coop_08_light.map"));
    shell.avatar = Some(created_hero(
        "Gareth",
        2,
        sf_game::avatar::Archetype::HeavyFighter,
    ));
    shell.boot = Some(Boot {
        catalogs: crate::play::Catalogs::load(Some(&install)).unwrap(),
        strings: UiStrings::default(),
        addons: AddOns::detect(&install),
    });
    shell.start_loading();
    shell.load_game().expect("the map builds");

    let seat = sf_game::Cell::new(269, 245);
    let vars = Vars::default();
    for setup in [
        Setup::HeroAt(seat.x, seat.y),
        Setup::Computer(2, 1, seat.x, seat.y, sf_ai::Difficulty::Medium),
    ] {
        apply_setup(&mut shell, &setup, &vars, (1600, 900)).unwrap();
    }
    assert!(
        shell
            .game
            .as_deref()
            .unwrap()
            .bindstones()
            .iter()
            .any(|(_, c)| *c == seat),
        "the seat's start is a rune stone's cell"
    );
    let world = shell.game.as_deref_mut().unwrap().world_for_script();
    assert_eq!(
        world.bind_points_of(2),
        vec![sf_game::BindPoint::at(world.map_number(), seat)],
        "a scenario's computer seat is bound to its start point, as the free game's is"
    );
    for (owner, wanted) in [(1u16, (268, 230)), (2, (276, 232))] {
        let slot = world.avatar_of(owner).unwrap();
        let from = world.figure(slot).unwrap().cell;
        assert_eq!(
            world.grid.flags(from) & sf_game::map::cell_flags::BLOCKED,
            0,
            "owner {owner}'s avatar at {from:?} is not inside the stone"
        );
        let to = world
            .free_standing_near(sf_game::Cell::new(wanted.0, wanted.1), 0, 8)
            .unwrap();
        world.order_walk(slot, to, true);
        for _ in 0..300 {
            world.step(&mut sf_game::GridPlanner);
        }
        let end = world.figure(slot).unwrap().cell;
        assert!(
            sf_game::buildings::engine_distance(end, from) >= 8,
            "owner {owner}'s avatar walks away: from {from:?} to {end:?}, sent to {to:?}"
        );
    }

    // A respawn at each of the map's stones (CAMPAIGN-01-16, the same search): beside it, and
    // able to walk to ground twelve cells away.
    let stones: Vec<sf_game::Cell> = shell
        .game
        .as_deref()
        .unwrap()
        .bindstones()
        .iter()
        .map(|(_, c)| *c)
        .collect();
    assert_eq!(stones.len(), 3);
    let world = shell.game.as_deref_mut().unwrap().world_for_script();
    for stone in stones {
        let slot = world.avatar_of(1).unwrap();
        world.activate_bind_point_for(1, sf_game::BindPoint::at(world.map_number(), stone));
        world.deal_damage(0, slot, 0x7FFF);
        let from = world.respawn_player(1).expect("a free place by the stone");
        assert!(sf_game::buildings::engine_distance(from, stone) <= 10);
        assert_eq!(
            world.grid.flags(from) & sf_game::map::cell_flags::BLOCKED,
            0,
            "respawned at {from:?}, not inside the stone at {stone:?}"
        );
        let to = world
            .free_standing_near(sf_game::Cell::new(stone.x, stone.y - 12), 0, 8)
            .unwrap();
        world.order_walk(slot, to, true);
        for _ in 0..300 {
            world.step(&mut sf_game::GridPlanner);
        }
        let end = world.figure(slot).unwrap().cell;
        assert!(
            sf_game::buildings::engine_distance(end, from) >= 8,
            "walks away from {stone:?}: from {from:?} to {end:?}, sent to {to:?}"
        );
    }
}

/// The restored-content mod as the setup installs it - one package, listed enabled - in a scratch
/// install root; `None` for the same root with no mods list at all.
fn root_with_included_mod(name: &str, with_mod: bool) -> PathBuf {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/mods/restored-content");
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, std::fs::read(&path).unwrap()));
            }
        }
    }
    let root = std::env::temp_dir().join(format!("openforce-inert-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("mods")).unwrap();
    if with_mod {
        let mut files = Vec::new();
        walk(&folder, &folder, &mut files);
        let manifest = sf_mod::manifest::ModManifest::load(&folder)
            .unwrap()
            .unwrap();
        let bytes = sf_mod::package::build(
            "restored-content",
            &manifest.version.to_string(),
            None,
            files,
        )
        .unwrap();
        std::fs::write(root.join("mods/restored-content.ofpak"), bytes).unwrap();
        std::fs::write(
            root.join("mods.json"),
            r#"{ "mods": [ { "id": "restored-content", "path": "mods/restored-content.ofpak", "enabled": true } ] }"#,
        )
        .unwrap();
    }
    root
}

/// Owner 2026-12-02: an enabled mod whose every switch is off is no difference. A game with it
/// records and reports the same as a game without it, so a save made by the other loads with no
/// mod warning, and a retail / 0.1.9 save (no tuning record) is not flagged in a default install.
#[test]
fn an_enabled_mod_with_every_option_off_is_no_difference_to_a_save() {
    let (with, without) = (
        root_with_included_mod("with", true),
        root_with_included_mod("without", false),
    );
    let mut a = bare_shell(None);
    a.options.install = with.clone();
    a.load_tuning();
    let mut b = bare_shell(None);
    b.options.install = without.clone();
    b.load_tuning();
    // The mod is loaded (the Mods page lists it) but does not count.
    assert!(sf_mod::ModSet::resolve(&with)
        .ids()
        .contains(&"restored-content".to_string()));
    assert_eq!(a.tuning_mods, b.tuning_mods);
    assert!(a.tuning_mods.is_empty());
    assert_eq!(a.mods_hash(), b.mods_hash());
    assert_eq!(a.mods_hash(), "");
    // Nothing is recorded in a save, so a retail / 0.1.9-style save (no record) meets no warning
    // and a save made by the other install does not either.
    assert_eq!(a.my_tuning(), None);
    assert_eq!(a.my_tuning(), b.my_tuning());
    assert!(sf_ui::mod_mismatch(a.my_tuning().as_ref(), b.my_tuning().as_ref()).is_none());
    assert!(sf_ui::mod_mismatch(None, a.my_tuning().as_ref()).is_none());

    // One option on: the mod counts, the hash differs, and the warning appears against a save
    // made without it.
    let on = sf_mod::ModSet::resolve(&with).with_option("restored-content", "hirin-epilogue", 1);
    assert!(on.counts("restored-content"));
    assert_ne!(on.hash(), "");
    let tuning = sf_ui::SaveTuning {
        mods: on.counted_ids(),
        rules_hash: sf_game::Rules::default().hash(),
        mods_hash: on.hash(),
    };
    assert!(sf_ui::mod_mismatch(Some(&tuning), None).is_some());
    assert!(sf_ui::mod_mismatch(None, Some(&tuning)).is_some());
    let _ = std::fs::remove_dir_all(&with);
    let _ = std::fs::remove_dir_all(&without);
}

/// Owner 2026-12-03: the setup installs the mod as `<install>/mods/restored-content.ofpak`, and
/// the settings' Mods tab listed nothing because the shell read `<directory>/sfmod.json`, which a
/// package does not have. With the manifest read through `ModFiles`, the packaged mod offers its
/// options, and one switched on makes it count (MOD-OPT-01). (The list grew by
/// `lost-rewards`, RESTORE-02-37: the same manifest, one more off-by-default option.)
#[test]
fn a_packaged_mod_offers_its_options_to_the_settings_page() {
    let root = root_with_included_mod("packopts", true);
    assert!(
        super::mods::install_offers_mod_options(&root),
        "the settings find the packaged mod's options"
    );
    let mut shell = bare_shell(None);
    shell.options.install = root.clone();
    let entries = shell.mod_entries();
    let restored = entries
        .iter()
        .find(|e| e.id == "restored-content")
        .expect("the packaged mod is listed");
    let keys: Vec<&str> = restored.options.iter().map(|o| o.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "restored-content.fixed-flags",
            "restored-content.hirin-epilogue",
            "restored-content.uru-ereon",
            "restored-content.coldmark-lore",
            "restored-content.homunculus-233",
            "restored-content.dwarf-traders",
            "restored-content.mage-war",
            "restored-content.skerg-path",
            "restored-content.versus-solo",
            "restored-content.restored-wares",
            "restored-content.lost-rewards",
            "restored-content.quest-book",
        ],
        "all twelve options of the packaged mod are read"
    );
    // Every switch off: the packaged mod does not count.
    assert!(!shell
        .mods_counted_ids()
        .contains(&"restored-content".to_string()));
    // A switch set in the settings file (what the page writes): the packaged mod counts.
    shell
        .settings
        .set("Mods", "restored-content.dwarf-traders", 1);
    assert!(shell
        .mods_counted_ids()
        .contains(&"restored-content".to_string()));
    let _ = std::fs::remove_dir_all(&root);
}

/// PLAY-01-12: a save that fails at the end of a session is posted, not only logged. The
/// original raises its "Save failed..." error dialog with an OK button (`0x00599DB0` ->
/// `0x005839B0`); ours leaves the message over the menu, where the next click dismisses it.
#[test]
fn a_failed_end_of_session_save_posts_its_message_on_the_menu() {
    let Some(install) = install() else {
        return;
    };
    let mut shell = running_shell(&install, Some(scratch_dir("end-save-failed")));
    // A save folder OpenForce must not write into makes the save fail (SAVE-01-D1).
    shell.options.save_dir = Some(install.clone());
    shell.end_session();
    assert_eq!(shell.phase(), Phase::MainMenu, "the session still ends");
    assert_eq!(
        shell.menu_notice_text(),
        Some(super::flow::SAVE_FAILED_NOTICE),
        "the player reads why the autosave is missing"
    );
    // The first press is the message's: it clears it and reaches no menu button.
    shell.menu_pointer((1280, 720), Some(true));
    assert_eq!(shell.menu_notice_text(), None);
}

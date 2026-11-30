// SPDX-License-Identifier: GPL-3.0-or-later
//! The free game's character-save import (owner, 2026-11-24: "Free-game saves do not correctly
//! import character stats").
//!
//! The free game's pre-load screen lists the selected hero's **character saves**
//! (`save\char\<hero>~<label>.sav`, FREEGAME-01-03) - one row per map he left - and picking one
//! is the engine's start code 7, "load the last character" (`Eng_SaveChar_LoadCharacterAndApply`
//! 0x00586520 -> `0x005762D0`, PLAY-01-03): **start mode 3**, the imported start, whose whole
//! hero block and item list are applied (PLAY-01-07/-10). So the hero of the picked *file* is the
//! hero of the game: its level, experience, free points, seven attributes, four resistances,
//! three speeds, ten ability slots with their levels, purse, worn set, bag, spell book and bar.
//!
//! These tests read the shipped character saves (`SPELLFORCE_INSTALL\save\CHAR`) and compare the
//! running world with the file field by field. Each group is its own assertion with its own
//! message; a missing corpus skips the test.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;

fn dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn install() -> Option<PathBuf> {
    dir("SPELLFORCE_INSTALL").filter(|p| p.join("pak").is_dir())
}

/// The character saves the shipped install carries, one file per `(hero, label)`.
fn char_dir(install: &Path) -> PathBuf {
    install.join("save").join("CHAR")
}

/// A shell on the free game's own path to a character save: menu -> Free Game (the pre-load
/// screen) -> the picked character save (start code 7) -> its lobby -> Start on `stem`.
fn free_game_from_char_save(
    corpus: Option<PathBuf>,
    install: &Path,
    path: &Path,
    stem: &str,
) -> Shell {
    let mut shell = Shell::new(ShellOptions {
        install: install.to_path_buf(),
        campaign_dir: None,
        corpus,
        map: None,
        audio: AudioMode::Off,
        mp: Default::default(),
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
    shell.boot().expect("the install's catalogs");
    shell.menu_action(MenuAction::FreeGame);
    assert!(
        shell.start_from_char_save(path),
        "{} is a character save",
        path.display()
    );
    shell.free_game_character_chosen();
    let panel = &mut shell
        .free_ui
        .as_mut()
        .expect("the free game's lobby is up")
        .panel;
    assert!(panel.select_stem(stem), "{stem} is in the free-game list");
    // The hero step's avatar is the import: no ready-made template is picked (the lobby's
    // "Ready-made" avatar would replace it).
    let Some(sf_ui::FreeGameEvent::Start(setup)) = panel.act(sf_ui::FreeGameAction::Start) else {
        panic!("the free game starts");
    };
    assert!(
        setup.template.is_empty(),
        "the import is the hero step's avatar, not a template: {:?}",
        setup.template
    );
    shell.start_free_game(setup);
    shell.load_game().expect("the free game's map builds");
    shell
}

/// The hero block of the character save at `path`.
fn hero_block(path: &Path) -> sf_save::charsave::Hero {
    let bytes = std::fs::read(path).expect("the character save reads");
    let file = sf_save::SaveFile::parse(&bytes).expect("the character save parses");
    let save = file.char_save().expect("a character save");
    save.hero.clone()
}

/// The 14 base words in the hero block's order (the `apply_import` order).
fn base_words(figure: &sf_game::Figure) -> [u16; 14] {
    let blocks = [
        sf_game::AttributeId::Agility,
        sf_game::AttributeId::Charisma,
        sf_game::AttributeId::Dexterity,
        sf_game::AttributeId::Intelligence,
        sf_game::AttributeId::Stamina,
        sf_game::AttributeId::Strength,
        sf_game::AttributeId::Wisdom,
        sf_game::AttributeId::ResistFire,
        sf_game::AttributeId::ResistIce,
        sf_game::AttributeId::ResistBlack,
        sf_game::AttributeId::ResistMind,
        sf_game::AttributeId::WalkSpeed,
        sf_game::AttributeId::FightSpeed,
        sf_game::AttributeId::CastSpeed,
    ];
    let mut out = [0u16; 14];
    for (slot, id) in blocks.into_iter().enumerate() {
        out[slot] = figure.stats.get(id).base;
    }
    out
}

/// FREEGAME-01-03/PLAY-01-03: the row names *the file*, and that file's hero is the one that
/// starts. The shipped hero has twenty character saves from level 4 to 43 spaced minutes apart; a
/// name looked up again (the old `find`, "highest level, then newest") would take the level-43
/// save whichever row the player picked, which is the owner's bug: the picked Coop save's stats
/// never arrived.
#[test]
fn the_picked_character_save_is_the_file_the_row_names() {
    let Some(install) = install() else {
        return;
    };
    let chars = char_dir(&install);
    let low = chars.join("MicRaving~Coop_02_dark.sav");
    let high = chars.join("MicRaving~AUTOSAVE.sav");
    if !low.is_file() || !high.is_file() {
        println!(
            "skip: no MicRaving character saves under {}",
            chars.display()
        );
        return;
    }
    let (picked, other) = (hero_block(&low), hero_block(&high));
    assert_ne!(
        picked.level, other.level,
        "the two shipped saves are different states of the hero"
    );
    let carry = crate::saves::import_from_file(&low).expect("a character save");
    assert_eq!(carry.source, low);
    assert_eq!(carry.choice.level, picked.level, "the picked file's level");
    assert_eq!(carry.progress.xp, picked.xp, "the picked file's experience");
    assert!(
        carry.choice.level < other.level,
        "the picked file (level {}) is not the highest one (level {})",
        carry.choice.level,
        other.level
    );

    // The same choice through the shell's own entry point (the list's Load Game).
    let mut shell = crate::shell::tests::bare_shell(None);
    shell.options.install = install.clone();
    shell.game_type = GameType::FreeGame;
    assert!(shell.start_from_char_save(&low), "the row loads");
    assert!(shell.imported, "a character save is an imported start");
    assert_eq!(
        shell.import_carry.as_deref().map(|c| c.progress.level),
        Some(picked.level),
        "the shell's import is the picked file, not a name lookup"
    );
    assert_eq!(
        shell.avatar.as_ref().map(|a| a.level),
        Some(picked.level),
        "the hero step's avatar is the picked file's sheet"
    );
}

/// PLAY-01-03 code 7 -> start mode 3 (PLAY-01-07/-10): a free game started from a character save
/// keeps the whole hero. Every field group is compared with the file (level, experience, free
/// points, the seven attributes, the four resistances and three speeds, the ten ability slots,
/// Life and Mana and the derivation that gives them, the purse, the worn set, the bag, the spell
/// book and the bar, the head and the sex).
#[test]
fn a_free_game_from_a_character_save_keeps_the_whole_hero() {
    let Some(install) = install() else {
        return;
    };
    let chars = char_dir(&install);
    let path = chars.join("MicRaving~Questplace.sav");
    if !path.is_file() {
        println!("skip: no {} under {}", path.display(), chars.display());
        return;
    }
    let hero = hero_block(&path);
    let carry = crate::saves::import_from_file(&path).expect("a character save");
    let shell =
        free_game_from_char_save(dir("SPELLFORCE_CORPUS"), &install, &path, "Coop_02_light");
    let (world, slot) = {
        let game = shell.game.as_deref().expect("a running game");
        let world = game.world_ref();
        let slot = world.avatar().expect("the imported hero is the avatar");
        (world, slot)
    };
    let figure = world.figure(slot).expect("the avatar's figure");
    let owner = figure.owner;
    println!(
        "{} from {}: level {} xp {} purse {} worn {} bag {} skills {:?} bar {:?}",
        hero.name,
        path.display(),
        figure.level,
        world.xp.hero(owner).map_or(0, |p| p.xp),
        world.loot.copper(owner),
        figure.equipment.iter().filter(|item| **item != 0).count(),
        world.loot.inventory(owner).map_or(0, |i| i.entries.len()),
        world.xp.abilities(owner).map(|slots| slots.to_vec()),
        world.spellbook(slot),
    );
    println!(
        "  life {}/{}, mana {}/{}",
        figure.stats.life.current(),
        figure.stats.life.max(),
        figure.stats.mana.current(),
        figure.stats.mana.max()
    );

    // level
    assert_eq!(
        u32::from(figure.level),
        u32::from(hero.level),
        "the level is the char save's ({})",
        hero.level
    );
    // experience and the free points
    let progress = world.xp.hero(owner).expect("the hero's progress record");
    assert_eq!(progress.level, hero.level, "the progress record's level");
    assert_eq!(progress.xp, hero.xp, "the experience is the char save's");
    assert_eq!(
        progress.stat_points,
        u16::from(hero.stat_points),
        "the unspent stat points are the char save's"
    );
    assert_eq!(
        progress.ability_points,
        u16::from(hero.ability_points),
        "the unspent ability points are the char save's"
    );
    // the seven attributes, four resistances and three speeds
    assert_eq!(
        base_words(figure),
        hero.base_stats,
        "the 14 base words (attributes, resistances, speeds) are the char save's"
    );
    // the ten ability slots and their levels (the skill lines)
    assert_eq!(
        world.xp.abilities(owner).map(|slots| slots.to_vec()),
        Some(hero.ability_slots.to_vec()),
        "the skill lines are the char save's ten slots"
    );
    // Life and Mana, and the derivation that gives them (FIG-STAT-04): Stamina and Wisdom with
    // the worn set's bonuses, through the level row's factors. The base is the derivation's
    // result; the maximum adds the worn set's own words on top.
    let units = shell
        .boot
        .as_ref()
        .and_then(|b| b.catalogs.units.clone())
        .expect("the install's unit tables");
    let row = units.level_row(figure.level);
    let life = sf_game::units::life_base(
        row.health_factor,
        figure.stats.stamina.max(),
        figure.level,
        true,
    );
    let mana = sf_game::units::mana_base(row.mana_factor, figure.stats.wisdom.max());
    println!(
        "life {}/{} (derived {}, stamina {}), mana {}/{} (derived {}, wisdom {})",
        figure.stats.life.current(),
        figure.stats.life.max(),
        life,
        figure.stats.stamina.max(),
        figure.stats.mana.current(),
        figure.stats.mana.max(),
        mana,
        figure.stats.wisdom.max()
    );
    assert_eq!(
        figure.stats.life.base,
        life,
        "max Life derives from the imported Stamina ({}) at level {}",
        figure.stats.stamina.max(),
        figure.level
    );
    assert_eq!(
        figure.stats.mana.base,
        mana,
        "max Mana derives from the imported Wisdom ({})",
        figure.stats.wisdom.max()
    );
    assert!(
        figure.stats.life.max() >= figure.stats.life.base
            && figure.stats.mana.max() >= figure.stats.mana.base,
        "the worn set's words raise the maximum above the derivation"
    );
    assert!(
        figure.stats.life.current() <= i32::from(figure.stats.life.max()),
        "the life bar starts whole"
    );
    // the purse
    assert_eq!(
        world.loot.copper(owner),
        carry.copper,
        "the purse is the char save's ({} g {} s {} c)",
        hero.gold,
        hero.silver,
        hero.copper
    );
    // the worn set, slot by slot
    for (slot, item) in &carry.worn {
        assert_eq!(
            figure.equipment.get(usize::from(*slot)),
            Some(item),
            "worn slot {slot} holds the char save's item {item}"
        );
    }
    if let Some((slot, item)) = carry.worn.iter().find(|(s, _)| *s == 2) {
        assert_ne!(
            figure.equipment.get(usize::from(*slot)),
            Some(&0),
            "the body slot {slot} wears item {item}"
        );
    }
    // the bag, page and position
    assert!(
        carry.bag.entries.iter().all(|e| e.page <= 0x14),
        "the plan board's pages (0x19..0x26) are not carried by an import (PLAY-01-10): {:?}",
        carry
            .bag
            .entries
            .iter()
            .filter(|e| e.page > 0x14)
            .collect::<Vec<_>>()
    );
    let bag = world.loot.inventory(owner).expect("the imported bag");
    let missing: Vec<_> = carry
        .bag
        .entries
        .iter()
        .filter(|entry| {
            !bag.entries
                .iter()
                .any(|e| e.page == entry.page && e.slot == entry.slot && e.item == entry.item)
        })
        .collect();
    if !missing.is_empty() {
        let page = missing[0].page;
        println!(
            "missing {missing:?}; the world's page {page}: {:?}",
            bag.entries
                .iter()
                .filter(|e| e.page == page)
                .map(|e| (e.slot, e.item))
                .collect::<Vec<_>>()
        );
    }
    for entry in &carry.bag.entries {
        assert!(
            bag.entries
                .iter()
                .any(|e| e.page == entry.page && e.slot == entry.slot && e.item == entry.item),
            "bag page {} slot {} holds item {} like the char save",
            entry.page,
            entry.slot,
            entry.item
        );
    }
    // The free game's own plan board fills the plan pages (0x19..0x26, R7); the *bag* pages
    // (1, 8, 9, 0x10) hold exactly the char save's records.
    let world_bag: Vec<_> = bag.entries.iter().filter(|e| e.page <= 0x14).collect();
    assert_eq!(
        world_bag.len(),
        carry.bag.entries.len(),
        "the bag holds exactly the char save's carried records (pages 1, 8, 9, 0x10)"
    );
    // the spell book (page 9) and the bar (the memorised scrolls)
    let book: Vec<u16> = world.known_spell_items(owner);
    for item in &carry.spellbook {
        assert!(
            book.contains(item),
            "the spell book knows the char save's scroll {item}"
        );
    }
    let memory = world.spell_memory(owner, 0);
    assert_eq!(
        &memory[..carry.memory.len()],
        carry.memory.as_slice(),
        "the bar is the char save's memorised scrolls, in their slots"
    );
    assert_eq!(
        world.spellbook(slot).len(),
        carry.memory.len(),
        "the hero's bar names one spell per memorised scroll"
    );
    // name, head and sex: the block carries the head (+0x9F) and never the sex (male, FIG-STAT-07)
    assert_eq!(
        shell.avatar.as_ref().map(|a| a.name.clone()),
        Some(hero.name.clone()),
        "the hero step's name is the block's"
    );
    assert_eq!(figure.head, hero.head, "the head is the block's +0x9F word");
    assert!(
        !figure.has_flag(super::figure_flags::FEMALE),
        "a character save carries no sex; the import starts male (FIG-STAT-07)"
    );
}

/// The lobby's "Ready-made" avatar replaces the hero step's one: a free game on a predefined
/// template is not the import (PLAY-01-07's start mode 2 path), so none of the character save's
/// state may leak into it.
#[test]
fn a_ready_made_avatar_replaces_the_imported_hero() {
    let Some(install) = install() else {
        return;
    };
    let chars = char_dir(&install);
    let path = chars.join("MicRaving~Questplace.sav");
    if !path.is_file() {
        return;
    }
    let hero = hero_block(&path);
    let mut shell = Shell::new(ShellOptions {
        install: install.clone(),
        campaign_dir: None,
        corpus: dir("SPELLFORCE_CORPUS"),
        map: None,
        audio: AudioMode::Off,
        mp: Default::default(),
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
    shell.boot().expect("the install's catalogs");
    shell.menu_action(MenuAction::FreeGame);
    assert!(shell.start_from_char_save(&path));
    shell.free_game_character_chosen();
    let panel = &mut shell.free_ui.as_mut().unwrap().panel;
    assert!(panel.select_stem("Coop_02_light"));
    // The stage's "predefined Avatar" button cycles to the ready-made templates.
    panel.act(sf_ui::FreeGameAction::Template);
    let Some(sf_ui::FreeGameEvent::Start(setup)) = panel.act(sf_ui::FreeGameAction::Start) else {
        panic!("the free game starts");
    };
    if setup.template.is_empty() {
        println!("skip: the lobby's avatar list is empty");
        return;
    }
    shell.start_free_game(setup);
    assert!(!shell.imported, "a ready-made avatar is not the import");
    shell.load_game().expect("the free game's map builds");
    let world = shell.game.as_deref().unwrap().world_ref();
    let slot = world.avatar().expect("the ready-made avatar");
    let figure = world.figure(slot).unwrap();
    assert_ne!(
        figure.level, hero.level,
        "the ready-made avatar's level is its template's, not the char save's"
    );
}

/// The written-down rule of `crate::saves::import` covers the original's *saves* too: a map
/// save's player database carries the same hero block, and the import fallback reads it (level,
/// experience, the attributes, the ability slots, the purse). The worn set and the spell pages of
/// such a save are not in that item list (the database holds the bag page only).
#[test]
fn a_map_saves_player_database_gives_its_hero_block() {
    let Some(install) = install() else {
        return;
    };
    let path = install
        .join("save")
        .join("campaign3")
        .join("MicRaving~AUTOSAVE.sav");
    if !path.is_file() {
        return;
    }
    let bytes = std::fs::read(&path).unwrap();
    let file = sf_save::SaveFile::parse(&bytes).unwrap();
    let Some(db) = file.player_db() else {
        return;
    };
    let Some(hero) = db.player_main.clone() else {
        return;
    };
    // A folder with the save and no character save of the hero: the fallback reads the database.
    let tmp = std::env::temp_dir().join(format!("fgimport19-db-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let copied = tmp.join("MicRaving~AUTOSAVE.sav");
    std::fs::copy(&path, &copied).unwrap();
    let found = crate::saves::find_importable(std::slice::from_ref(&tmp), "MicRaving");
    let _ = std::fs::remove_dir_all(&tmp);
    let Some(carry) = found else {
        panic!("the save's player database names the hero");
    };
    assert_eq!(carry.choice.name, hero.name);
    assert_eq!(carry.progress.level, hero.level, "the database's level");
    assert_eq!(carry.progress.xp, hero.xp, "the database's experience");
    assert_eq!(
        carry.base_words[..7],
        hero.base_stats[..7],
        "the database's seven attributes"
    );
    assert_eq!(
        carry.abilities,
        hero.ability_slots.to_vec(),
        "the database's ten ability slots"
    );
    assert_eq!(
        carry.copper,
        hero.gold
            .saturating_mul(10_000)
            .saturating_add(hero.silver.saturating_mul(100))
            .saturating_add(hero.copper),
        "the database's purse"
    );
    println!(
        "player database: level {}, xp {}, {} bag records, {} worn (the database carries none)",
        carry.progress.level,
        carry.progress.xp,
        carry.bag.entries.len(),
        carry.worn.len()
    );
}

/// NET-04 (UI-01-66): the hero-choice page's imported character - the list beside the predefined
/// multiplayer heroes - is the stage's start import, exactly as a pre-load character save is:
/// the save's sheet, level, experience, purse and bag land in the world.
#[test]
fn a_picked_imported_avatar_in_the_hero_list_is_the_start_import() {
    let Some(install) = install() else {
        return;
    };
    let mut shell = crate::shell::tests::bare_shell(None);
    shell.options.install = install.clone();
    shell.settings.set("Game", "AvatarAutoAttack", 0);
    shell.boot().expect("the install's catalogs");
    shell.game_type = GameType::FreeGame;
    shell.menu_action(MenuAction::FreeGame);
    shell.pregame_action(sf_ui::PregameAction::PredefinedCharacter);
    let templates = {
        let boot = shell.boot.as_ref().expect("boot");
        super::freegame::free_game_templates(
            boot.catalogs.predefined.keys().map(String::as_str),
            boot.addons.addon2,
        )
        .len()
    };
    // The page's own controls (UI-01-232): the imported entry after the predefined pictures and
    // the Create button.
    let page_actions: Vec<String> = shell
        .free_game_tree()
        .map(|tree| {
            tree.buttons()
                .filter_map(|b| b.action().map(|a| format!("{a:?}")))
                .collect()
        })
        .unwrap_or_default();
    assert!(
        page_actions.contains(&format!("PickHero({templates})")),
        "the imported entry is on the page: {page_actions:?}"
    );
    assert!(
        page_actions.contains(&"CreateHero".to_string()),
        "the Create button is on the page: {page_actions:?}"
    );
    let panel = &mut shell
        .free_ui
        .as_mut()
        .expect("the hero-choice page is up")
        .panel;
    let heroes = panel.imported_all().to_vec();
    eprintln!("imported heroes: {heroes:?}");
    assert!(
        !heroes.is_empty(),
        "the install's character saves are listed"
    );
    let first = heroes.first().expect("one hero");
    let path = first.save.clone().expect("a character save path");
    let carry = crate::saves::import_from_file(std::path::Path::new(&path)).expect("readable");
    assert_eq!(carry.choice.name, first.name);
    assert_eq!(
        first.detail.lines().next(),
        Some(format!("Level {} · {} XP", carry.progress.level, carry.progress.xp).as_str())
    );
    eprintln!("templates: {templates}, pick: {templates}");
    assert_eq!(
        panel.act(sf_ui::FreeGameAction::PickHero(templates)),
        None,
        "the pick returns to the map list without an event"
    );
    assert_eq!(
        panel.imported().map(|h| h.name.clone()),
        Some(first.name.clone()),
        "the imported hero is the stage's"
    );
    assert!(panel.select_stem("Coop_02_light"));
    let Some(sf_ui::FreeGameEvent::Start(setup)) = panel.act(sf_ui::FreeGameAction::Start) else {
        panic!("the free game starts");
    };
    assert!(setup.template.is_empty(), "{setup:?}");
    shell.start_free_game(setup);
    shell.load_game().expect("the free game's map builds");
    let game = shell.game.as_deref().expect("a game");
    let hero = game.hero();
    let world = game.world_ref();
    let figure = world.figure(hero).expect("the hero");
    eprintln!(
        "hero level {} xp {:?} copper {}",
        figure.level,
        world.xp.hero(figure.owner).map(|p| p.xp),
        world.loot.copper(figure.owner)
    );
    assert_eq!(figure.level, carry.progress.level, "the save's level");
    assert_eq!(
        world.xp.hero(figure.owner).map(|p| p.xp),
        Some(carry.progress.xp),
        "the save's experience"
    );
    assert_eq!(
        world.loot.copper(figure.owner),
        carry.copper,
        "the save's purse"
    );
}

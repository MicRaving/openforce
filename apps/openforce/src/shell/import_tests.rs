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
        start_map: None,
        install: install.to_path_buf(),
        campaign_dir: None,
        corpus,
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
    assert_eq!(
        world.avatar_type, 7,
        "an imported hero's block word +0xD2 is 7 (0x0058A140)"
    );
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
    for (slot, item) in &carry.worn() {
        assert_eq!(
            figure.equipment.get(usize::from(*slot)),
            Some(item),
            "worn slot {slot} holds the char save's item {item}"
        );
    }
    if let Some((slot, item)) = carry.worn().into_iter().find(|(s, _)| *s == 2) {
        assert_ne!(
            figure.equipment.get(usize::from(slot)),
            Some(&0),
            "the body slot {slot} wears item {item}"
        );
    }
    // Every item page, page and position: the bag, the spells, the runes and the hero's own plan
    // board (0x00628A20 takes them all; FREEGAME-01-04). No seat plan is mixed in.
    let bag = world.loot.inventory(owner).expect("the imported bag");
    for entry in carry.carried() {
        assert!(
            bag.entries
                .iter()
                .any(|e| e.page == entry.kind && e.slot == entry.position && e.item == entry.item),
            "page {} place {} holds item {} like the char save",
            entry.kind,
            entry.position,
            entry.item
        );
    }
    assert_eq!(
        bag.entries.len(),
        carry.carried().count(),
        "the pages hold exactly the char save's carried records"
    );
    assert_board_like_the_list(world, owner, &carry);
    // the spell book (page 9) and the bar (the memorised scrolls)
    let book: Vec<u16> = world.known_spell_items(owner);
    for item in carry.page(9).map(|row| &row.item) {
        assert!(
            book.contains(item),
            "the spell book knows the char save's scroll {item}"
        );
    }
    let memory = world.spell_memory(owner, 0);
    for row in carry.page(10) {
        assert_eq!(
            memory[usize::from(row.position)],
            row.item,
            "the bar is the char save's memorised scrolls, in their slots"
        );
    }
    assert_eq!(
        world.spellbook(slot).iter().filter(|s| **s != 0).count(),
        carry.page(10).count(),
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

/// The rune board of `carry`'s item list is the world's: each hero place and worker place holds the
/// list's item (a rune of a character save as its board item, vtable `+0xD0`), each hero place has its creature's record, and each companion wears what the list
/// dresses him in (0x00628A20, kinds 3..=7 and 0x11..=0x17).
fn assert_board_like_the_list(
    world: &sf_game::World,
    owner: u16,
    carry: &crate::saves::ImportedAvatar,
) {
    let board = world.heroes.board(owner);
    let catalog = world.heroes.catalog.as_ref().expect("the hero tables");
    let on_board = |item: u16| catalog.board_item_of(item).unwrap_or(item);
    for row in carry.page(0x11) {
        let place = u8::try_from(row.position).unwrap();
        assert_eq!(
            board.heroes[usize::from(place)],
            on_board(row.item),
            "hero {place}"
        );
        assert_eq!(
            world.heroes.records.get(&(owner, place)).map(|r| r.creo),
            catalog.item(row.item).map(|i| i.creo),
            "the hero record of place {place}"
        );
    }
    assert_eq!(
        board.heroes.iter().filter(|item| **item != 0).count(),
        carry.page(0x11).count(),
        "no other hero is on the board"
    );
    for (place, kind) in (0x12u8..=0x17).enumerate() {
        assert_eq!(
            board.workers[place],
            carry.page(kind).next().map_or(0, |row| on_board(row.item)),
            "worker place {place}"
        );
    }
    for character in 1u8..=5 {
        let worn = world.heroes.equipment.get(&(owner, character));
        for row in carry.page(2 + character) {
            assert_eq!(
                worn.map(|w| w[usize::from(row.position)]),
                Some(row.item),
                "companion {character} wears item {} at {}",
                row.item,
                row.position
            );
        }
    }
}

/// SAVE-01-81: a savegame picked on the Shadow of the Phoenix's import panel (0x0058A140). The
/// hero keeps his sheet, worn set, spell book and bar, rune board and dressed companions; his
/// experience is capped at 350000 and his purse is 500 gold; his bag stays behind but for the
/// start map's quest item, and the plan board is the import's own fixed set. The list's pass
/// picks the start map: P201 with the Phoenix Stone, P202 with the Shadow Blade.
#[test]
fn an_imported_savegame_gives_what_the_engines_import_takes() {
    let Some(install) = install() else {
        return;
    };
    let path = install
        .join("save")
        .join("campaign3")
        .join("MicRaving~AUTOSAVE.sav");
    if !path.is_file() {
        println!("skip: no {}", path.display());
        return;
    }
    let hero = sf_save::SaveFile::parse(&std::fs::read(&path).unwrap())
        .unwrap()
        .player_db()
        .and_then(|db| db.player_main.clone())
        .expect("the player database's hero block");
    // The Phoenix Stone lies on the quest item page (store +0x67C), the Shadow Blade in the bag
    // (store +0x554).
    for (addon, stem, quest_page, quest_item) in [
        (false, "P201_Blackwater_Coast", 0x26u8, 2814u16),
        (true, "P202_City_Of_Souls", 1, 3764),
    ] {
        let carry = crate::saves::import_from_savegame(&path, addon).expect("the hero reads");
        println!("{}", carry.summary());
        let mut shell = crate::shell::tests::bare_shell(None);
        shell.options.install = install.clone();
        shell.boot().expect("the install's catalogs");
        shell.game_type = GameType::ShadowOfThePhoenix;
        shell.import_avatar(sf_ui::ImportEntry {
            name: carry.choice.name.clone(),
            level: u32::from(carry.choice.level),
            second: addon,
            path: path.display().to_string(),
            ..sf_ui::ImportEntry::default()
        });
        shell.load_game().expect("the start map builds");
        assert_eq!(
            shell
                .map_path()
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .as_deref(),
            Some(stem)
        );
        let world = shell.game.as_deref().expect("a game").world_ref();
        let slot = world.avatar().expect("the avatar");
        let figure = world.figure(slot).unwrap();
        let owner = figure.owner;
        assert_eq!(
            world.avatar_type, 7,
            "an imported savegame's block word +0xD2 is 7 (0x0058A140)"
        );
        assert_eq!(figure.level, hero.level);
        assert!(hero.xp > 350_000, "the save's hero is over the cap");
        assert_eq!(world.xp.hero(owner).map(|p| p.xp), Some(350_000), "the cap");
        assert_eq!(world.loot.copper(owner), 5_000_000, "exactly 500 gold");
        assert!(!carry.worn().is_empty());
        for (at, item) in carry.worn() {
            assert_eq!(figure.equipment[usize::from(at)], item, "worn slot {at}");
        }
        assert_eq!(
            world.heroes.equipment.get(&(owner, 0)),
            Some(&figure.equipment),
            "the character sheet's set is the figure's"
        );
        assert_eq!(carry.page(0x11).count(), 5, "five companions");
        assert!(carry.page(3).next().is_some(), "a dressed companion");
        assert_board_like_the_list(world, owner, &carry);

        let bag = world.loot.inventory(owner).expect("the pages");
        let page = |page: u8| -> Vec<u16> {
            let mut rows: Vec<(u16, u16)> = bag
                .entries
                .iter()
                .filter(|e| e.page == page)
                .map(|e| (e.slot, e.item))
                .collect();
            rows.sort_unstable();
            rows.into_iter().map(|(_, item)| item).collect()
        };
        assert!(!figure.equipment.contains(&quest_item), "not worn here");
        assert_eq!(page(quest_page), [quest_item], "the quest item");
        let other = if quest_page == 1 { 0x26 } else { 1 };
        assert!(page(other).is_empty(), "nothing else came along");
        assert!(page(8).is_empty() && page(0x10).is_empty(), "left behind");
        assert_eq!(page(9).len(), carry.page(9).count(), "the spell book");
        // The fixed plans, each as its board item, in the list's order: every one is accepted.
        let plans = &world.rts.catalog.as_ref().expect("the tables").plans;
        for kind in 0x1Au8..=0x25 {
            let want: Vec<u16> = carry
                .page(kind)
                .map(|row| plans.board_item(row.item).expect("a plan"))
                .collect();
            assert!(!want.is_empty());
            assert_eq!(page(kind), want, "plan page {kind:#x}");
        }
        assert!(world.building_plans(owner, 1).len() > 15);
    }
}

/// The cursor slot's record (kind `0x18`) and the other characters' spell memory (11..=15) have no
/// arm in the item import, a wrong category is refused, a plan is on its page once, and a rune or
/// scroll lands as the item it installs (0x00628A20).
#[test]
fn the_item_import_takes_what_the_engines_handler_takes() {
    use sf_game::heroimport::ImportItem;
    let Some(install) = install() else {
        return;
    };
    let catalogs = crate::play::Catalogs::load(Some(&install)).unwrap();
    let Some(heroes) = catalogs.heroes.clone() else {
        return;
    };
    let mut world = sf_game::World::new(
        sf_game::map::MapGrid::flat(16),
        sf_game::job::JobTable::from_millis(&[]),
    );
    world.loot.catalog = catalogs.loot.clone();
    world.heroes.catalog = Some(heroes.clone());
    let row = |kind: u8, position: u16, item: u16| ImportItem {
        kind,
        position,
        item,
        count: 1,
    };
    // Kind 0x18 is empty in every shipped file; the same with an item on it is still no page.
    let got = world.import_hero_items(1, &[row(0x18, 0, 0), row(0x18, 0, 2814), row(11, 0, 3207)]);
    assert_eq!(got.refused, [row(0x18, 0, 2814), row(11, 0, 3207)]);
    assert!(world.loot.inventory(1).is_none_or(|i| i.entries.is_empty()));

    // A plan scroll goes onto its race's page as the board item, once; on another race's page or
    // on the bag's it is refused.
    let got = world.import_hero_items(
        1,
        &[
            row(0x1A, 4, 279),
            row(0x1A, 5, 280),
            row(0x1B, 0, 279),
            row(0x20, 0, 279),
            row(1, 0, 279),
            row(0x19, 2, 279),
        ],
    );
    assert_eq!(
        got.refused,
        [
            row(0x1A, 5, 280),
            row(0x1B, 0, 279),
            row(0x20, 0, 279),
            row(1, 0, 279)
        ]
    );
    let pages: Vec<_> = world
        .loot
        .inventory(1)
        .unwrap()
        .entries
        .iter()
        .map(|e| (e.page, e.slot, e.item))
        .collect();
    assert_eq!(pages, [(0x19, 2, 279), (0x1A, 4, 280)]);

    // The human worker rune 781 becomes board item 796 and only the human page takes it.
    let got = world.import_hero_items(1, &[row(0x12, 0, 781), row(0x17, 0, 781)]);
    assert_eq!(got.refused, [row(0x17, 0, 781)]);
    assert_eq!(world.heroes.board(1).workers, [796, 0, 0, 0, 0, 0]);

    // One creature sits on one hero place.
    let hero = heroes
        .items
        .values()
        .find(|i| {
            i.is_hero()
                && heroes.board_item_of(i.id).is_some()
                && world
                    .loot
                    .catalog
                    .as_ref()
                    .is_some_and(|c| c.items.requirements(i.id).is_empty())
        })
        .map(|i| i.id);
    if let Some(rune) = hero {
        let got = world.import_hero_items(1, &[row(0x11, 0, rune), row(0x11, 1, rune)]);
        assert_eq!(got.refused, [row(0x11, 1, rune)]);
        assert_eq!(
            world.heroes.board(1).heroes[0],
            heroes.board_item_of(rune).unwrap()
        );
        assert!(world.heroes.records.contains_key(&(1, 0)));
    } else {
        println!("no hero rune without a requirement");
    }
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
        start_map: None,
        install: install.clone(),
        campaign_dir: None,
        corpus: dir("SPELLFORCE_CORPUS"),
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
    shell.boot().expect("the install's catalogs");
    shell.menu_action(MenuAction::FreeGame);
    assert!(shell.start_from_char_save(&path));
    shell.free_game_character_chosen();
    let panel = &mut shell.free_ui.as_mut().unwrap().panel;
    assert!(panel.select_stem("Coop_02_light"));
    // The stage's "predefined Avatar" button cycles to the ready-made templates.
    panel.choose_first_ready_made();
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
/// save's player database carries the same hero block, and the import fallback reads it as the
/// savegame import does (level, attributes and ability slots; experience capped, purse 500 gold:
/// SAVE-01-81).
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
    assert_eq!(
        carry.progress.xp,
        hero.xp.min(350_000),
        "the database's experience, capped"
    );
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
    assert_eq!(carry.copper, 5_000_000, "the import's purse");
    assert!(!carry.worn().is_empty(), "the worn set (0x7DA slot 0)");
}

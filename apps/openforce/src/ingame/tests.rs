// SPDX-License-Identifier: GPL-3.0-or-later
//! The HUD tests: the state read, the minimap, the damage rectangles and the zone keys.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use sf_game::{Figure, JobTable, MapGrid};

#[test]
fn the_hud_state_reads_the_hero_attribute_blocks() {
    let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let mut f = Figure::default();
    f.stats.life.base = 200;
    f.stats.life.used = 50;
    f.stats.mana.base = 80;
    f.cell = Cell::new(5, 6);
    world.insert(1, f);
    let state = GameUi::state_of(&world, 1);
    assert_eq!(state.life, (150, 200));
    assert_eq!(state.mana, (80, 80));
    assert_eq!(state.hero_cell, Some((5, 6)));
    assert_eq!(GameUi::state_of(&world, 9), HudState::default());
}

#[test]
fn the_resource_bar_shows_the_bank_of_the_produced_workers() {
    use sf_game::rts::goods::{good, side_of_race};
    use sf_game::rts::monument::Monument;
    use std::collections::VecDeque;

    let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let hero = Figure {
        owner: 1,
        race: 0, // the avatar's race is 0; the bank comes from the player's flag
        ..Default::default()
    };
    world.insert(1, hero);
    // A troll monument: before any worker exists the player's bank falls back to its race
    // (dark, side 1), not to the hero's race 0.
    world.rts.monuments.insert(
        2,
        Monument {
            object: 2,
            kind: 0x308,
            cell: Cell::new(8, 8),
            angle: 0,
            owner: 1,
            capacity: 0,
            timer: 0,
            exit: None,
            progress: 0,
            duration: 0,
            power: 0,
            power_max: 0,
            queue: VecDeque::new(),
        },
    );
    world.rts.stocks.get_mut(1).add(1, good::FOOD, 200);
    world.rts.stocks.get_mut(1).add(0, good::FOOD, 30);
    let state = GameUi::state_of(&world, 1);
    assert_eq!(state.resources, [0; 7], "state_of keeps the raw state");
    assert_eq!(
        GameUi::resources_of(&world, 1)[6],
        200,
        "the troll monument's dark bank"
    );

    // Producing a light worker sets flag bit 0; a dark worker bit 1 (0x006BA2A0).
    world.rts.banks.insert(1, 1);
    assert_eq!(GameUi::resources_of(&world, 1)[6], 30);
    world.rts.banks.insert(1, 2);
    assert_eq!(GameUi::resources_of(&world, 1)[6], 200);
    assert_eq!(side_of_race(4), 1);

    // Both banks (workers of both sides produced, flags 3): the bar shows light/dark side by
    // side, not one bank picked by the first monument (0x009F2BE0, races12).
    assert_eq!(GameUi::resources_dark_of(&world, 1), None);
    world.rts.banks.insert(1, 3);
    assert_eq!(
        GameUi::resources_of(&world, 1)[6],
        30,
        "the light bank first"
    );
    assert_eq!(
        GameUi::resources_dark_of(&world, 1).map(|d| d[6]),
        Some(200),
        "the dark bank beside it"
    );
    assert_eq!(sf_ui::hud::resource_text(30, Some(200)), "30/200");
    assert_eq!(sf_ui::hud::resource_text(30, None), "30");
}

#[test]
fn the_minimap_is_blue_over_flat_ground_without_art() {
    let world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let minimap = minimap_for(&world, None, None).unwrap();
    assert_eq!(minimap.side(), 64);
}

#[test]
fn damage_rectangles_that_touch_join_and_distant_ones_stay_apart() {
    let merged = merge_rects(vec![
        Rect::new(0, 0, 10, 10),
        Rect::new(10, 5, 10, 10),
        Rect::new(100, 100, 5, 5),
        Rect::new(3, 3, 0, 4),
    ]);
    assert_eq!(merged.len(), 2);
    assert!(merged.contains(&Rect::new(0, 0, 20, 15)));
    assert!(merged.contains(&Rect::new(100, 100, 5, 5)));
    // A chain joins through the middle one.
    let chain = merge_rects(vec![
        Rect::new(0, 0, 10, 10),
        Rect::new(30, 0, 10, 10),
        Rect::new(8, 0, 24, 4),
    ]);
    assert_eq!(chain, vec![Rect::new(0, 0, 40, 10)]);
}

/// The minimap's repaint clip (perf-r48): only when the camera's view mark is the single change
/// and its last box is known is the repaint narrowed to the mark's old and new boxes; anything
/// else - another zone change, a pointer box on the zone, or no known previous box - repaints the
/// whole zone. A stale (or missing) previous box must not narrow the clip: the mark's last pixels
/// would survive the union.
#[test]
fn the_minimap_clip_narrows_only_for_a_known_moving_mark() {
    use super::hud_minimap::{mark_clip, union};
    let zone = Rect::new(10, 20, 200, 200);
    let old = Rect::new(50, 60, 20, 20);
    let new = Rect::new(120, 130, 20, 20);
    assert_eq!(
        mark_clip(zone, true, true, true, Some(old), Some(new)),
        union(old, new),
        "only the mark moved"
    );
    assert_eq!(
        mark_clip(zone, true, true, true, None, Some(new)),
        zone,
        "no previous box: the whole zone, a stale box could miss the mark"
    );
    assert_eq!(
        mark_clip(zone, true, true, false, Some(old), Some(new)),
        zone
    );
    assert_eq!(
        mark_clip(zone, true, false, true, Some(old), Some(new)),
        zone
    );
    assert_eq!(
        mark_clip(zone, false, true, true, Some(old), Some(new)),
        zone
    );
}

/// REGRESS hudreg19: a worker taking a place in the selected building changed none of the RTS
/// panel's keys, and the slots over its picture kept the count they were painted with. The
/// detail key sees the places shown, the places filled and the picture, and nothing else of the
/// panel's keys moves with them.
#[test]
fn the_building_detail_key_sees_the_worker_slots_and_the_picture() {
    use sf_ui::rtspanel::{RtsView, WorkerRow};
    let state = HudState::default();
    let spells = [0u64; sf_ui::hud::COMMAND_COUNT];
    let keys = |rts: &RtsView| {
        ZoneKeys::of(
            &state,
            3,
            rts,
            spells,
            0,
            None,
            (0, 0, ZoneInput::default()),
        )
    };
    let hut = RtsView {
        title: "Woodcutter's Hut".into(),
        worker_row: Some(WorkerRow {
            race: 1,
            max: 5,
            assigned: 2,
        }),
        ..RtsView::default()
    };
    let base = keys(&hut);
    assert_eq!(base, keys(&hut.clone()));
    let filled = RtsView {
        worker_row: Some(WorkerRow {
            assigned: 3,
            ..hut.worker_row.unwrap()
        }),
        ..hut.clone()
    };
    let after = keys(&filled);
    assert_ne!(base.rts_detail, after.rts_detail, "a filled slot repaints");
    assert_eq!(
        (
            base.rts_title,
            base.rts_lines,
            base.rts_bar,
            base.rts_buttons
        ),
        (
            after.rts_title,
            after.rts_lines,
            after.rts_bar,
            after.rts_buttons
        ),
        "the other keys do not see it"
    );
    let bigger = RtsView {
        worker_row: Some(WorkerRow {
            max: 4,
            ..hut.worker_row.unwrap()
        }),
        ..hut.clone()
    };
    assert_ne!(
        base.rts_detail,
        keys(&bigger).rts_detail,
        "a place shown or hidden"
    );
    let tile = RtsView {
        picture: Some(260),
        ..hut.clone()
    };
    assert_ne!(base.rts_detail, keys(&tile).rts_detail, "the picture");
}

#[test]
fn a_zone_key_changes_only_with_what_its_zone_shows() {
    let state = HudState {
        life: (5, 10),
        ..HudState::default()
    };
    let spells = [0u64; sf_ui::hud::COMMAND_COUNT];
    let rts = sf_ui::rtspanel::RtsView::default();
    let base = ZoneKeys::of(
        &state,
        3,
        &rts,
        spells,
        0,
        None,
        (0, 0, ZoneInput::default()),
    );
    assert_eq!(
        base,
        ZoneKeys::of(
            &state,
            3,
            &rts,
            spells,
            0,
            None,
            (0, 0, ZoneInput::default())
        )
    );
    // The day moves the clock and the minimap veil in steps of 128.
    let later = HudState {
        day_fraction: 127,
        ..state.clone()
    };
    assert_eq!(
        base,
        ZoneKeys::of(
            &later,
            3,
            &rts,
            spells,
            0,
            None,
            (0, 0, ZoneInput::default())
        )
    );
    let next = HudState {
        day_fraction: 128,
        ..state.clone()
    };
    assert_ne!(
        base.day,
        ZoneKeys::of(
            &next,
            3,
            &rts,
            spells,
            0,
            None,
            (0, 0, ZoneInput::default())
        )
        .day
    );
    assert_ne!(
        base.map,
        ZoneKeys::of(
            &state,
            4,
            &rts,
            spells,
            0,
            None,
            (0, 0, ZoneInput::default())
        )
        .map
    );
    let mut stocked = state.clone();
    stocked.resources[2] = 5;
    assert_ne!(
        base.resources,
        ZoneKeys::of(
            &stocked,
            3,
            &rts,
            spells,
            0,
            None,
            (0, 0, ZoneInput::default())
        )
        .resources
    );
    assert_ne!(
        base.rts_title,
        ZoneKeys::of(
            &state,
            3,
            &sweep_rts_view(1),
            spells,
            0,
            None,
            (0, 0, ZoneInput::default())
        )
        .rts_title
    );
    // A button's count changes its slot alone: the panel's text block stays.
    let mut buttons = sweep_rts_view(1);
    let before = ZoneKeys::of(
        &state,
        3,
        &buttons,
        spells,
        0,
        None,
        (0, 0, ZoneInput::default()),
    );
    if let Some(b) = buttons.buttons.get_mut(0) {
        b.count = Some(9);
    }
    let after = ZoneKeys::of(
        &state,
        3,
        &buttons,
        spells,
        0,
        None,
        (0, 0, ZoneInput::default()),
    );
    assert_eq!(before.rts_title, after.rts_title);
    assert_eq!(before.rts_lines, after.rts_lines);
    assert_eq!(before.rts_bar, after.rts_bar);
    assert_ne!(before.rts_buttons[0], after.rts_buttons[0]);
    // One command slot changes alone; the other nine keys stay.
    let mut cast = spells;
    cast[2] = 7;
    let recast = ZoneKeys::of(&state, 3, &rts, cast, 0, None, (0, 0, ZoneInput::default()));
    assert_ne!(base.spells[2], recast.spells[2]);
    assert_eq!(base.spells[0], recast.spells[0]);
    assert_ne!(
        base.spell_art,
        ZoneKeys::of(
            &state,
            3,
            &rts,
            spells,
            1,
            None,
            (0, 0, ZoneInput::default())
        )
        .spell_art
    );
    assert_ne!(
        base.menu,
        ZoneKeys::of(
            &state,
            3,
            &rts,
            spells,
            0,
            Some(9),
            (0, 0, ZoneInput::default())
        )
        .menu
    );
    assert_eq!(base.notice, hash_of(state.notice.as_str()));
    let mut dotted = state.clone();
    dotted.dots.push(sf_ui::MapDot {
        cell: (3, 4),
        kind: sf_ui::DotKind::Unit,
        colour: [1, 2, 3],
    });
    assert_ne!(
        base.map,
        ZoneKeys::of(
            &dotted,
            3,
            &rts,
            spells,
            0,
            None,
            (0, 0, ZoneInput::default())
        )
        .map
    );
    let hurt = HudState {
        life: (4, 10),
        ..state
    };
    let hurt = ZoneKeys::of(
        &hurt,
        3,
        &rts,
        spells,
        0,
        None,
        (0, 0, ZoneInput::default()),
    );
    assert_ne!(base.life, hurt.life);
    assert_eq!(base.map, hurt.map);
}

#[test]
fn a_summoned_hero_is_named_by_its_record_not_by_its_slot() {
    // heroui-r39 item 1 (UI-01-78): the tooltip and the detail view name a hero figure by its
    // record, "Figure N" is only the last resort of a nameless figure.
    let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    world.insert(
        1,
        Figure {
            owner: 1,
            ..Default::default()
        },
    );
    world.insert(
        7,
        Figure {
            owner: 1,
            ..Default::default()
        },
    );
    assert_eq!(GameUi::hero_title(&world, 7), None, "no record yet");
    world.heroes.summoned.insert((1, 0), 7);
    world.heroes.records.insert(
        (1, 0),
        sf_game::heroes::HeroRecord {
            name: "Cord".to_string(),
            ..Default::default()
        },
    );
    assert_eq!(GameUi::hero_title(&world, 7).as_deref(), Some("Cord"));
    assert_eq!(
        GameUi::hero_title(&world, 1),
        None,
        "the avatar is named elsewhere"
    );
}

/// O3-2 (owner 2026-11-21: "runes are missing their extended tooltips"; round 2 after reading the
/// original's cell setters 0x009BEE50, 0x009C2C60, 0x009C3410, UI-01-135): a rune shows its name
/// over the extended text of the rune page (chunk 2059 id 0x21, or 0x2D when the avatar lacks
/// the requirements) in the backpack, at a merchant and in a loot window; a rune on the board
/// shows 0x23 (hero place), 0x2E (hero summoned) or 0x24 (worker place); an empty hero place the
/// avatar's level has not opened says 0x161. Reads the install (`SPELLFORCE_INSTALL`,
/// `SPELLFORCE_CORPUS`); skips without them.
#[test]
fn every_rune_has_its_original_extended_tooltip_wherever_an_item_tip_appears() {
    use sf_game::heroes::{item_type, BoardSlot, HeroCatalog};
    use sf_ui::charwin::{self, ItemRow};
    use sf_ui::text::{FontSet, TagTexts, UiStrings, LANGUAGE_ENGLISH};
    use sf_ui::trade::{self, Side, TradeRow, TradeTexts, TradeView, TradeWindow};
    use sf_ui::{AssetLoader, DirSource, CANVAS_HEIGHT};

    let dir = |name: &str| {
        std::env::var_os(name)
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
    };
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7, 8]).unwrap();
    let hud = sf_ui::hud::Hud::build(&mut loader, &strings).unwrap();
    let mut ui = GameUi::new(hud, fonts, TagTexts::from_database(&db, LANGUAGE_ENGLISH));
    ui.item_names = crate::ingame::item_names(&db);
    ui.ability_names = AbilityNames::from_database(&db, LANGUAGE_ENGLISH);
    let mut win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
    let catalog = std::sync::Arc::new(HeroCatalog::from_database(&db));
    ui.set_rune_catalog(Some(catalog.clone()));
    let ext = |id: u16| strings.ext_tooltip(id).unwrap().1.to_string();
    let (usable_text, unusable_text) = (ext(0x21), ext(0x2d));
    assert_ne!(usable_text, unusable_text);

    // Every rune: its name over exactly one of the two texts, nothing else (no rows).
    assert!(catalog.items.len() > 600, "the rune table is read");
    let mut seen_race = [false; 7];
    for (id, rune) in &catalog.items {
        if rune.kind != item_type::RUNE {
            assert_eq!(
                ui.rune_tip(*id, true),
                None,
                "board item {id} is no rune cell"
            );
            continue;
        }
        let tip = ui.rune_tip(*id, true).unwrap();
        assert!(!tip.title.is_empty(), "rune {id} has a name");
        assert_eq!(tip.body, usable_text, "rune {id}");
        assert!(
            tip.rows.is_empty(),
            "the original's lines are facts, not stat rows"
        );
        assert_eq!(ui.rune_tip(*id, false).unwrap().body, unusable_text);
        seen_race[usize::from(rune.race).min(6)] = true;
    }
    assert!(
        seen_race.iter().all(|s| *s),
        "a rune of the hero and of each race"
    );
    assert_eq!(ui.rune_tip(1, true), None, "a sword is no rune");

    let hero_rune = catalog
        .items
        .values()
        .find(|r| r.kind == item_type::RUNE && r.is_hero())
        .unwrap();
    let worker_rune = catalog
        .items
        .values()
        .find(|r| r.kind == item_type::RUNE && r.race == 1)
        .unwrap();
    let hero_board = catalog
        .items
        .values()
        .find(|r| r.kind == item_type::BOARD && r.is_hero())
        .unwrap();
    let worker_board = catalog
        .items
        .values()
        .find(|r| r.kind == item_type::BOARD && r.race == 1)
        .unwrap();

    // The rune of the owner's screenshot of the original (Priesterin Thalia, level 3): the lines,
    // in the original's order, from the creature's data and the UI strings (chunk 2058).
    let w = |id: u16| strings.resolve(id).unwrap().to_string();
    let thalia = catalog
        .items
        .values()
        .find(|r| r.kind == item_type::RUNE && ui.item_name(r.id).ends_with("Thalia"))
        .unwrap();
    let tip = ui.rune_tip(thalia.id, true).unwrap();
    let ab = |a: u8, b: u8| ui.ability_names.get(a, b);
    assert_eq!(tip.title, format!("Priest Thalia {}:", w(0x1149)));
    assert_eq!(tip.head_value, "3");
    let lines: Vec<(String, String, bool)> = tip
        .facts
        .iter()
        .map(|f| (f.label.clone(), f.value.clone(), f.grey))
        .collect();
    let want = vec![
        (format!("{}:", w(0x11c2)), "10.0".to_string(), true),
        (
            format!("{}:", w(0x11c6)),
            format!(" {} 2,  {} 2,  {} 2", ab(4, 0), ab(4, 1), ab(4, 2)),
            false,
        ),
        (
            format!("{}:", w(0x112a)),
            format!(
                "{} +30, {} +30, {} +32, {} +32, {} +49, {} +48, {} +30",
                w(0x112f),
                w(0x1132),
                w(0x1130),
                w(0x1131),
                w(0x112e),
                w(0x112d),
                w(0x1133)
            ),
            false,
        ),
        (
            format!("{}:", w(0x11bd)),
            format!(
                "{} +30, {} +30, {} +35, {} +30",
                w(0x11be),
                w(0x11bf),
                w(0x11c0),
                w(0x11c1)
            ),
            false,
        ),
        (
            format!("{}:", w(0x1134)),
            format!(
                "{} +100% {} +100% {} +100%",
                w(0x118c),
                w(0x118d),
                w(0x118e)
            ),
            false,
        ),
    ];
    assert_eq!(lines, want);
    assert_eq!(tip.body, usable_text);
    // The German table the screenshot was taken with carries the labels of those ids.
    let de = UiStrings::from_database(&db, 0);
    for (id, text) in [
        (0x1149u16, "Stufe"),
        (0x11c2, "Benötigte Zeit des Zaubers"),
        (0x11c6, "Fähigkeiten"),
        (0x112a, "Attribute"),
        (0x11bd, "Resistenzen"),
        (0x1134, "Geschwindigkeit"),
        (0x118c, "Laufen"),
    ] {
        assert_eq!(de.resolve(id), Some(text), "{id:#x}");
    }
    // A worker rune: the name, the level, the time and (0x009D5B90 builds them for every
    // creature, only the ability block is the hero's) the non-zero attributes, resistances and
    // speeds of its creature - never the abilities.
    let wt = ui.rune_tip(worker_rune.id, true).unwrap();
    eprintln!("WORKER {:?} {} {:?}", wt.title, wt.head_value, wt.facts);
    assert_eq!(wt.head_value, "1");
    assert_eq!(wt.facts[0].value, "3.0");
    assert!(wt.facts[0].grey);
    assert!(wt
        .facts
        .iter()
        .all(|f| f.label != format!("{}:", w(0x11c6))));
    let wb = catalog.creatures[&worker_rune.creo].bases;
    let any = |r: std::ops::Range<usize>| wb[r].iter().any(|v| *v != 0);
    let has = |id: u16| wt.facts.iter().any(|f| f.label == format!("{}:", w(id)));
    assert_eq!(has(0x112a), any(0..7));
    assert_eq!(has(0x11bd), any(7..11));
    assert_eq!(has(0x1134), any(11..14));
    eprintln!("THALIA {:?} {} {:?}", tip.title, tip.head_value, lines);
    // The backpack, through the window's hover path: a hero rune and a worker rune.
    for rune in [hero_rune, worker_rune] {
        let mut view = CharView::default();
        view.pages.insert(
            0x10,
            vec![ItemRow {
                index: 0,
                slot: 0,
                item: rune.id,
                count: 1,
                name: ui.item_name(rune.id),
                usable: true,
                wear: vec![],
                stats: None,
                tip: ui.rune_tip(rune.id, true),
            }],
        );
        win.set_page(sf_ui::Page::Runeboard);
        let a = charwin::cell_area(0);
        win.pointer_move(Some((a.0 + 20, a.1 + 20)));
        let tip = win.hover_tip(&view).unwrap();
        assert!(tip.title.ends_with("Level:"), "{}", tip.title);
        assert_eq!(tip.body, usable_text, "{}", rune.name);
        eprintln!("BACKPACK {}: {:?}", tip.title, tip.body);

        // A corpse: the loot window's cell (ours: the original's loot cells set no extended text).
        let l = charwin::loot_slot(0);
        let loot = win
            .loot_tip(
                (l.0 + 5, l.1 + 5),
                &[rune.id],
                &|i| ui.item_name(i),
                &|_| None,
                &|i| ui.rune_tip(i, true),
            )
            .unwrap();
        assert_eq!(loot.body, usable_text);
    }

    // The merchant: `refresh_trade` fills `TradeRow::tip` with `trade_item_tip`; the window's
    // hover adds the price line under the rune's text.
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let mut merchant = trade::TradeWindow::build(&mut loader, TradeTexts::from_strings(&strings))
        .map(|w: TradeWindow| w)
        .unwrap();
    let tab = sf_game::trade::tab_of_page(0x10).unwrap();
    let mut rows = Vec::new();
    for (entry, rune) in [hero_rune, worker_rune].into_iter().enumerate() {
        rows.push(TradeRow {
            item: rune.id,
            count: 1,
            name: ui.item_name(rune.id),
            unit: 12_345,
            usable: true,
            locked: false,
            tab,
            entry,
            tip: ui.trade_item_tip(&world, 1, rune.id),
        });
    }
    let view = TradeView {
        merchant: "Merchant".into(),
        goods: rows,
        ..TradeView::default()
    };
    let t = trade::tab_area(Side::Merchant, tab);
    merchant.press(t.0 + 5, t.1 + 5, &view);
    for cell in 0..2 {
        let a = trade::cell_area(Side::Merchant, cell);
        merchant.pointer_move(Some((a.0 + 10, a.1 + 10)));
        let tip = merchant.hover_tip(&view, &|_| None).unwrap();
        assert!(
            tip.title.ends_with("Level:") && !tip.facts.is_empty(),
            "{}",
            tip.title
        );
        assert!(
            tip.body.starts_with(&usable_text) && tip.body.len() > usable_text.len(),
            "the rune's text, then the price: {:?}",
            tip.body
        );
        eprintln!("MERCHANT {}: {:?}", tip.title, tip.body);
    }

    // The board: an occupied place says what the rune is for; a summoned hero's place says it is
    // activated; an empty open place and a closed one keep their own texts.
    let mut view = CharView::default();
    view.runeboard.heroes[0] = hero_board.id;
    view.runeboard.workers[0] = worker_board.id;
    view.runeboard.open = 2;
    view.rune_tips = ui.board_rune_tips(&view.runeboard);
    win.set_page(sf_ui::Page::Runeboard);
    let at = |win: &mut CharWindow, view: &CharView, slot: BoardSlot| {
        let a = charwin::rune_slot_area(slot);
        win.pointer_move(Some((a.0 + 10, a.1 + 10)));
        win.hover_tip(view).unwrap()
    };
    let tip = at(&mut win, &view, BoardSlot::Hero(0));
    assert!(
        tip.title.starts_with(&ui.item_name(hero_board.id)),
        "{}",
        tip.title
    );
    assert_eq!(tip.body, ext(0x23));
    let tip = at(&mut win, &view, BoardSlot::Worker(0));
    assert_eq!(tip.body, ext(0x24));
    eprintln!("BOARD {} / {}", ext(0x23), ext(0x24));
    view.runeboard.summoned[0] = true;
    view.rune_tips = ui.board_rune_tips(&view.runeboard);
    assert_eq!(at(&mut win, &view, BoardSlot::Hero(0)).body, ext(0x2e));
    assert_eq!(at(&mut win, &view, BoardSlot::Hero(1)).body, ext(0x25));
    assert_eq!(at(&mut win, &view, BoardSlot::Hero(2)).body, ext(0x161));
}

/// O3-4 (owner 2026-11-21, ours): a unit plan's or building plan's tooltip shows the bottom
/// portrait's stats block of what it makes, the cost, the required buildings and the
/// description, one entry a line. Over every plan item of the install: names, non-empty stats,
/// and cost, requirement and description exactly where the data has them. Reads the install;
/// skips without it.
#[test]
fn every_plan_item_has_an_extended_tooltip_with_stats_cost_requirement_and_description() {
    use sf_game::rts::plans::PlanTarget;
    use sf_game::rts::RtsCatalog;
    use sf_ui::text::{FontSet, TagTexts, UiStrings, LANGUAGE_ENGLISH};
    use sf_ui::{AssetLoader, DirSource, CANVAS_HEIGHT};

    let dir = |name: &str| {
        std::env::var_os(name)
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
    };
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7, 8]).unwrap();
    let hud = sf_ui::hud::Hud::build(&mut loader, &strings).unwrap();
    let mut ui = GameUi::new(hud, fonts, TagTexts::from_database(&db, LANGUAGE_ENGLISH));
    ui.set_unit_names(crate::ingame::unit_names(&db, LANGUAGE_ENGLISH));
    ui.set_plan_names(crate::ingame::plan_names(&db, LANGUAGE_ENGLISH));
    let catalog = std::sync::Arc::new(RtsCatalog::from_database(&db));
    let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    world.units = Some(std::sync::Arc::new(
        sf_game::units::UnitCatalog::from_database(&db),
    ));
    world.rts.catalog = Some(catalog.clone());
    assert!(ui.plan_tip(1).is_none(), "nothing before the world is read");
    ui.ensure_plan_facts(&world);

    let word = |id: u16| format!("{}:", strings.resolve(id).unwrap());
    let ext = |id: u16| strings.ext_tooltip(id).map(|(_, b)| b.to_string());
    let (mut units, mut buildings, mut with_cost, mut with_needs, mut with_text) = (0, 0, 0, 0, 0);
    let mut shown = (None, None);
    for (item, plan) in &catalog.plans.items {
        let Some(tip) = ui.plan_tip(*item) else {
            continue;
        };
        let labels: Vec<&str> = tip.facts.iter().map(|f| f.label.as_str()).collect();
        assert!(!tip.title.trim().is_empty(), "item {item} has a name");
        assert!(
            tip.facts.iter().all(|f| !f.value.trim().is_empty()),
            "item {item}: {tip:?}"
        );
        let general = ext(match plan.kind {
            6 => 0x3d,
            7 => 0x2f,
            8 => 0x33,
            _ => 0x31,
        })
        .unwrap();
        assert!(
            tip.body.ends_with(&general),
            "item {item}: the plan's own text closes it"
        );
        let (cost, needs, description) = match plan.target {
            PlanTarget::Unit(unit) => {
                units += 1;
                assert!(tip.title.ends_with(&word(0x1149)), "{}", tip.title);
                assert!(!tip.head_value.is_empty() && tip.head_value != "0");
                assert_eq!(&labels[..2], [word(0x1137), word(0x1138)], "item {item}");
                let def = catalog.army.get(&unit).unwrap();
                let description = sf_ui::tipdata::unit_ext(unit);
                shown.0.get_or_insert(tip.clone());
                (def.cost.is_empty(), def.requires.is_empty(), description)
            }
            PlanTarget::Building(kind) => {
                buildings += 1;
                assert!(tip.head_value.is_empty());
                assert_eq!(labels[0], word(0x1137), "item {item}");
                let def = catalog.buildings.get(&kind).unwrap();
                assert_eq!(tip.facts[0].value, def.life.to_string());
                shown.1.get_or_insert(tip.clone());
                (
                    def.cost.is_empty(),
                    def.requires == 0,
                    sf_ui::tipdata::building_ext(u16::from(kind)),
                )
            }
        };
        assert_eq!(
            labels.contains(&word(0x127e).as_str()),
            !cost,
            "cost row, item {item}"
        );
        assert_eq!(
            labels.contains(&word(0x11b1).as_str()),
            !needs,
            "needs row, item {item}"
        );
        with_cost += usize::from(!cost);
        with_needs += usize::from(!needs);
        if let Some(text) = description.and_then(ext).filter(|t| !t.is_empty()) {
            assert!(
                tip.body.starts_with(&text),
                "item {item}: the description comes first"
            );
            with_text += 1;
        }
    }
    eprintln!("PLANS units {units} buildings {buildings} cost {with_cost} needs {with_needs} text {with_text}");
    for tip in [&shown.0, &shown.1].into_iter().flatten() {
        eprintln!(
            "PLANTIP {:?} {} {:?} / {:?}",
            tip.title, tip.head_value, tip.facts, tip.body
        );
    }
    assert!(
        units > 50 && buildings > 50,
        "the plan tables are read: {units} {buildings}"
    );
    assert!(with_cost > 50 && with_needs > 10 && with_text > 10);

    // One source: a unit's rows are the rows of the bottom portrait's tooltip for the same numbers.
    let (item, facts) = ui
        .plan_facts
        .as_ref()
        .unwrap()
        .iter()
        .find(|(_, f)| matches!(f.target, PlanTarget::Unit(_)) && !f.attacks.is_empty())
        .unwrap();
    let tip = ui.plan_tip(*item).unwrap();
    let state = HudState {
        life: facts.life,
        mana: facts.mana.unwrap(),
        name: String::new(),
        level: facts.level,
        attacks: facts.attacks.clone(),
        ..HudState::default()
    };
    let portrait = ui.hud.figure_tip(&state);
    let rows: Vec<String> = tip
        .facts
        .iter()
        .map(|f| format!("{} {}", f.label, f.value))
        .collect();
    for line in portrait.body.lines() {
        assert!(rows.iter().any(|r| r == line), "{line} is in {rows:?}");
    }
}

/// UI-01-148: the percentage beside the portrait icon is the player's rune power (0x00A4A250), so a
/// figure at 1 life shows the same number as a healthy one, and it follows the player's power.
#[test]
fn the_portrait_percent_is_the_players_rune_power_not_the_figures_life() {
    let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let hero = Figure {
        owner: 1,
        ..Default::default()
    };
    world.insert(1, hero);
    let mut hurt = Figure {
        owner: 1,
        ..Default::default()
    };
    hurt.stats.life.base = 100;
    hurt.stats.life.used = 99;
    hurt.cell = Cell::new(4, 4);
    world.insert(2, hurt);
    world.rts.power.insert(1, (1000, 1000));
    assert_eq!(GameUi::rune_power_percent(&world, 1, Some(2)), Some(100));
    assert_eq!(world.figure(2).unwrap().stats.life.used, 99);
    world.rts.power.insert(1, (250, 1000));
    assert_eq!(GameUi::rune_power_percent(&world, 1, Some(2)), Some(25));
    // An enemy's figure shows none.
    let enemy = Figure {
        owner: 2,
        ..Default::default()
    };
    world.insert(3, enemy);
    assert_eq!(GameUi::rune_power_percent(&world, 1, Some(3)), None);
}

/// A worker hired or assigned while an army walks changes the race quick-access buttons. A slot's
/// race that appears or goes away repaints the row of faces (the old whole-cache clear made a
/// 13-20 ms full repaint five times in 120 frames of 60 figures walking); a count that merely
/// moved repaints the label it is drawn in (perf23: the faces were cut to the mask and sampled
/// again for two digits, 10-13 ms of a placement's HUD repaint at 1080p). The kept picture must
/// still equal a full paint.
#[test]
fn a_worker_count_repaints_its_label_and_a_new_race_the_row() {
    let Some((mut ui, _corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);

    let first = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        first.changes.is_empty() && first.base_rev == first.rev,
        "the first frame is a full repaint"
    );
    let mut slots = [None; sf_ui::hud::WORKER_SLOTS];
    slots[0] = Some(sf_ui::hud::WorkerSlot {
        race: 0,
        available: 3,
        selected: 1,
    });
    ui.set_worker_slots(slots);
    let row = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        row.base_rev < row.rev,
        "the row appears: a partial repaint, not a full one"
    );
    assert_eq!(ui.hud_mismatches, 0, "the appearing row");
    let row_area: u64 = row
        .changes
        .iter()
        .filter(|(rev, _)| *rev == row.rev)
        .map(|(_, r)| u64::from(r.w) * u64::from(r.h))
        .sum();
    assert!(
        row_area > 20_000,
        "the six buttons and the build row: {row_area} px"
    );

    // Only the available count moves: its label, not the face under it.
    slots[0] = Some(sf_ui::hud::WorkerSlot {
        race: 0,
        available: 2,
        selected: 1,
    });
    ui.set_worker_slots(slots);
    let labels = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(labels.base_rev < labels.rev, "the count is drawn");
    assert_eq!(
        ui.hud_mismatches, 0,
        "the count's label repaint equals a full paint"
    );
    let label_area: u64 = labels
        .changes
        .iter()
        .filter(|(rev, _)| *rev == labels.rev)
        .map(|(_, r)| u64::from(r.w) * u64::from(r.h))
        .sum();
    assert!(
        label_area > 0 && label_area * 4 < row_area,
        "only the label boxes: {label_area} of {row_area} px"
    );
}

/// A [`GameUi`] built from the install and the unpacked corpus, with the HUD self-check on (every
/// partial repaint is compared with a fresh full one; `hud_mismatches` counts the pixels that
/// differ), and the corpus root. `None` without the corpus.
fn verified_ui() -> Option<(GameUi, std::path::PathBuf)> {
    use sf_ui::text::{FontSet, TagTexts, LANGUAGE_ENGLISH};
    use sf_ui::{AssetLoader, DirSource, CANVAS_HEIGHT};
    let dir = |name: &str| {
        std::env::var_os(name)
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
    };
    let (install, corpus) = (dir("SPELLFORCE_INSTALL")?, dir("SPELLFORCE_CORPUS")?);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = sf_ui::text::UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7, 8]).unwrap();
    let hud = sf_ui::hud::Hud::build(&mut loader, &strings).unwrap();
    let mut ui = GameUi::new(hud, fonts, TagTexts::from_database(&db, LANGUAGE_ENGLISH));
    ui.hud_verify = true;
    ui.set_options_window(
        sf_ui::OptionsWindow::new(&mut loader, &strings, "ui_bgr_pregame_landscape_bg").ok(),
    );
    Some((ui, corpus))
}

/// O5-12: the in-game menu's tooltip is drawn at the pointer, which the dialog's key does not
/// carry; a pointer moving over the same button moved the tooltip without a repaint while the
/// layer recorded the new box, so leaving the button erased the recorded box only and the part
/// of the drawn tooltip outside the dialog stayed on screen. After every move the kept dialog
/// layer must equal the dialog painted whole.
#[test]
fn the_menu_tooltip_leaves_nothing_behind() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let viewport = (1024, 768);
    ui.menu_gpu = true;
    assert!(
        ui.open_menu(&sf_ui::Settings::defaults()),
        "the dialog has its art"
    );
    ui.menu_layer(viewport).unwrap();
    // Over "Load Game" (the menu page's third button, `MENU_BUTTON`: x 427..581), left to
    // right, then off the dialog.
    let (bx, by) = (
        sf_ui::options::MENU_PANEL.0 + 58,
        sf_ui::options::MENU_PANEL.1 + 32 + 88,
    );
    for (step, at) in [
        Some((bx + 10, by + 16)),
        Some((bx + 70, by + 16)),
        Some((bx + 140, by + 12)),
        Some((900, 100)),
    ]
    .into_iter()
    .enumerate()
    {
        ui.pointer_move(viewport, at.map(|(x, y)| (x as f32, y as f32)));
        ui.menu_layer(viewport).unwrap();
        assert_eq!(
            ui.menu_layer_mismatch(viewport),
            0,
            "step {step} (pointer {at:?}): the kept dialog layer differs from a whole paint"
        );
    }
}

/// perf15: a frame where nothing changed hands the window the very picture it already holds: no
/// copy of the whole picture (8 MB at 1080p, 33 MB at 4K, every frame of a quiet scene), the same
/// revision, the same pixels as a fresh full repaint. A change after it is a partial repaint of
/// a picture that is then a new one (the window still held the old).
#[test]
fn a_frame_where_nothing_changed_keeps_the_picture_it_gave_the_window() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(192), JobTable::from_millis(&[]));
    ui.set_minimap(super::minimap::minimap_for(&world, None, None));
    let viewport = (1280, 720);
    let first = ui.hud_layer(viewport, &world, 1).unwrap();
    // The window holds `first` (its clone of the layer) across the next frames.
    for frame in 0..4 {
        let again = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(
            std::sync::Arc::ptr_eq(&first.frame, &again.frame),
            "frame {frame}: the unchanged picture is the one the window holds, not a copy"
        );
        assert_eq!(again.rev, first.rev, "frame {frame}: the same revision");
        assert_eq!(ui.hud_mismatches, 0, "frame {frame}");
    }
    // A change: a partial repaint of a picture of its own (the window's stays as it was).
    ui.sweep_tweak = 3;
    let changed = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(changed.rev > first.rev && changed.base_rev < changed.rev);
    assert!(!std::sync::Arc::ptr_eq(&first.frame, &changed.frame));
    assert_ne!(
        first.frame.rgba8, changed.frame.rgba8,
        "the change is drawn"
    );
    assert_eq!(
        ui.hud_mismatches, 0,
        "the partial repaint equals a full one"
    );
}

/// The quick spell bar's cells at 4K: a cell's picture is drawn through its rounded mask and the
/// shared skin cache; the kept picture and a fresh full repaint must hold the same pixels
/// (`hud_mismatches` 0) at every step of the cells' range distances.
#[test]
fn the_quick_bars_masked_cells_repaint_equals_a_full_repaint_at_4k() {
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let viewport = (3840, 2160);
    let (world, first) = quick_bar_ui(&mut ui, corpus, viewport);
    // The cell is really drawn: the arc of its rounded mask has partial alpha at its corner.
    let (cx, cy) = ((23 + 38) * 3840 / 1024 - 6, (93 + 38) * 2160 / 768 - 6);
    let mut partial = 0;
    for y in cy..cy + 12u32 {
        for x in cx - 12..cx {
            let at = ((y * first.width + x) * 4) as usize;
            if let Some(px) = first.rgba8.get(at..at + 4) {
                if px[3] > 0 && px[3] < 255 {
                    partial += 1;
                }
            }
        }
    }
    assert!(partial > 0, "the quick bar's masked cell is drawn at 4K");
    // The hero walks up to the target: the cells' distances and their shrunk pictures change.
    for step in 1..=6i32 {
        let mut reach: [Vec<Option<u16>>; sf_ui::hud::QUICK_SPELL_COLUMNS] = Default::default();
        reach[0] = vec![Some(u16::try_from(10 + step * 5).unwrap_or(10)), Some(30)];
        if ui.hud.set_quick_reach(reach) {
            ui.invalidate_panel();
        }
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(layer.base_rev < layer.rev, "step {step}: a partial repaint");
        assert_eq!(
            ui.hud_mismatches, 0,
            "step {step}: the kept picture differs from a full repaint"
        );
    }
}

/// The inventory window's paint is kept as the pixels it changed over the HUD under it. A pixel
/// where its art happened to equal the HUD was dropped - and when the HUD under it moved later
/// (the armed slot's quick-bar cell lies under the window's top-left corner) the kept picture
/// showed the HUD while a full repaint painted the art: 292 px in `widgets17_windows_4k`.
#[test]
fn a_window_over_the_quick_bar_repaints_equals_a_full_repaint_at_4k() {
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let install = std::path::PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = sf_ui::text::UiStrings::from_database(&db, sf_ui::text::LANGUAGE_ENGLISH);
    let mut loader = sf_ui::AssetLoader::new(sf_ui::DirSource::new(&corpus));
    ui.window = Some(CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap());
    let viewport = (3840, 2160);
    let (world, _) = quick_bar_ui(&mut ui, corpus, viewport);
    ui.toggle_inventory();
    ui.hud_layer(viewport, &world, 1).unwrap();
    // The armed slot's cell (the pressed face) lies under the window's top-left corner.
    for (step, slot) in [Some(0u8), None, Some(0), None].into_iter().enumerate() {
        ui.set_armed_slot(slot);
        ui.hud_layer(viewport, &world, 1).unwrap();
        assert_eq!(
            ui.hud_mismatches, 0,
            "step {step} ({slot:?}): the kept picture differs from a full repaint"
        );
    }
}

/// The armed spell's quick-bar cell shows the pressed face instead of the plain ground
/// (`ui_btn_qs_herorace_pressed` under its picture, `Hud::draw_quick_spells`): arming and
/// disarming a slot repaints that cell (old and new) as well as the command row's, so the kept
/// picture equals a full repaint. Before, only the selection's box repainted - the panel's command
/// row - and the quick bar's cell kept the other face: 292 px at the cell's rounded corner in the
/// 4K runs (`widgets17_windows_4k`, `perf4k_rpg_o5`), RGB identical and the alpha one level off.
#[test]
fn an_armed_slot_repaints_its_quick_bar_cell_and_the_command_row() {
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let viewport = (3840, 2160);
    let (world, _) = quick_bar_ui(&mut ui, corpus, viewport);
    for (step, slot) in [Some(0u8), None, Some(1), None, Some(0)]
        .into_iter()
        .enumerate()
    {
        ui.set_armed_slot(slot);
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(
            layer.base_rev < layer.rev,
            "step {step} ({slot:?}): a partial repaint, not a whole one"
        );
        assert_eq!(
            ui.hud_mismatches, 0,
            "step {step} ({slot:?}): the kept picture differs from a full repaint"
        );
    }
}

/// REGRESS hudreg19: after its first frame the HUD read the spell icons of every re-listed bar
/// through a bare folder reader over the install, which holds no UI mesh outside its paks - the
/// command row and the quick spell bar came up empty in a shipped install (the scenarios run with
/// a corpus and never saw it). The icons are read through the loader the shell gives
/// ([`GameUi::set_spell_art`]): a source that holds nothing lists nothing, the corpus lists both.
#[test]
fn the_spell_icons_are_read_through_the_loader_the_shell_gave() {
    struct Nothing;
    impl sf_ui::AssetSource for Nothing {
        fn read(&self, _path: &str) -> Option<Vec<u8>> {
            None
        }
    }
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let meshes: std::collections::BTreeMap<u16, String> = [
        (3207, "ui_spell_em_fire_fireball".to_string()),
        (3208, "ui_spell_em_fire_fireball_chain".to_string()),
    ]
    .into_iter()
    .collect();
    world.insert(
        1,
        Figure {
            owner: 1,
            ..Default::default()
        },
    );
    let mut memory = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
    memory[0] = 3207;
    memory[1] = 3208;
    world.set_spell_memory(sf_game::avatar::HERO_OWNER, 0, None, memory);
    ui.set_spell_art(
        std::sync::Arc::new(|| sf_ui::AssetLoader::new(Nothing)),
        meshes.clone(),
    );
    ui.set_spell_row(&world, true, Some(0), None);
    assert_eq!(
        ui.quick_listed(),
        0,
        "a source that holds nothing lists nothing"
    );
    ui.set_spell_art(
        std::sync::Arc::new(move || sf_ui::AssetLoader::new(sf_ui::DirSource::new(&corpus))),
        meshes,
    );
    ui.refresh_spell_bar(&world);
    assert_eq!(ui.quick_listed(), 2, "the corpus holds both icons");
}

/// A HUD at `viewport` whose quick spell bar has two icons and two range distances: the cells
/// draw their rounded masks and shrink, as in the game. Returns the world and the first picture.
fn quick_bar_ui(
    ui: &mut GameUi,
    corpus: std::path::PathBuf,
    viewport: (u32, u32),
) -> (World, std::sync::Arc<Frame>) {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let meshes: std::collections::BTreeMap<u16, String> = [
        (3207, "ui_spell_em_fire_fireball".to_string()),
        (3208, "ui_spell_em_fire_fireball_chain".to_string()),
    ]
    .into_iter()
    .collect();
    ui.set_spell_art(
        std::sync::Arc::new({
            let corpus = corpus.clone();
            move || sf_ui::AssetLoader::new(sf_ui::DirSource::new(&corpus))
        }),
        meshes,
    );
    let mut hero = Figure {
        owner: 1,
        ..Default::default()
    };
    hero.cell = Cell::new(4, 4);
    world.insert(1, hero);
    let mut enemy = Figure {
        owner: 2,
        ..Default::default()
    };
    enemy.cell = Cell::new(40, 40);
    world.insert(2, enemy);
    let mut memory = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
    memory[0] = 3207;
    memory[1] = 3208;
    world.set_spell_memory(sf_game::avatar::HERO_OWNER, 0, None, memory);
    ui.set_spell_row(&world, true, Some(0), None);
    // The cells' distances outside their range, as a hovering target sets them (`set_quick_ranges`
    // needs the spell table, which a flat test world has not).
    let mut reach: [Vec<Option<u16>>; sf_ui::hud::QUICK_SPELL_COLUMNS] = Default::default();
    reach[0] = vec![Some(10), Some(30)];
    assert!(ui.hud.set_quick_reach(reach));
    ui.invalidate_panel();
    let first = ui.hud_layer(viewport, &world, 1).unwrap();
    (world, first.frame)
}

/// The cutscene's picture is the letterbox and the subtitle and nothing else: a step of the
/// bars' slide and a new subtitle line repaint the boxes they cover, never the whole picture, and
/// every kept picture still equals a full repaint (`hud_mismatches` 0). Before this the screen
/// dropped the picture on every event and on every tick of the slide: the Greyfell opening's 23
/// lines cost 23 whole repaints of 104 ms each at 4K (PERF-01-78).
#[test]
fn a_cutscene_repaints_the_letterbox_and_the_subtitle_not_the_whole_picture() {
    use sf_scriptapi::cutscene::{CutLine, CutsceneEvent};
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let viewport = (1280, 720);
    let whole = u64::from(viewport.0) * u64::from(viewport.1);
    // What one repaint covered: the boxes it recorded for its own revision, as texels.
    let area = |layer: &HudLayer| -> u64 {
        layer
            .changes
            .iter()
            .filter(|(rev, _)| *rev == layer.rev)
            .map(|(_, r)| u64::from(r.w) * u64::from(r.h))
            .sum()
    };
    world.tick = 100;
    ui.cutscene_event(&CutsceneEvent::Begin { tick: 100 }, "");
    let first = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        first.changes.is_empty() && first.base_rev == first.rev,
        "the cutscene's first frame is a whole repaint"
    );
    // The bars slide in over ten ticks: every step repaints the bars, not the picture.
    let mut last = first.rev;
    for tick in 101..=110u64 {
        world.tick = tick;
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(layer.rev > last, "tick {tick}: the step is drawn");
        assert!(
            layer.base_rev < layer.rev,
            "tick {tick}: a partial repaint, not a whole one"
        );
        assert!(
            area(&layer) * 4 < whole,
            "tick {tick}: {} of {whole} texels repainted",
            area(&layer)
        );
        assert_eq!(ui.hud_mismatches, 0, "tick {tick}");
        last = layer.rev;
    }
    // A subtitle line appears: the subtitle's box, not the picture.
    let line = CutLine {
        tick: 120,
        npc: 0,
        slot: None,
        tag: String::new(),
        text: "The circle of the rune mages is broken, and its shards lie scattered over the land."
            .to_string(),
        colour: 0,
        until: 200,
    };
    ui.cutscene_event(&CutsceneEvent::Line(line), "Urias");
    world.tick = 120;
    let shown = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        shown.base_rev < shown.rev,
        "a new line is a partial repaint"
    );
    assert!(
        area(&shown) * 4 < whole,
        "the line repainted {} of {whole} texels",
        area(&shown)
    );
    assert_eq!(ui.hud_mismatches, 0, "the line's repaint");
    // The same line on a later tick: nothing on the screen changed, the same picture goes out.
    world.tick = 125;
    let again = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        std::sync::Arc::ptr_eq(&shown.frame, &again.frame),
        "an unchanged cutscene frame hands the window the picture it has"
    );
    // The end slides the bars out (the line is gone with it), and then the HUD is back: that
    // picture is a whole repaint.
    ui.cutscene_event(&CutsceneEvent::End { tick: 130 }, "");
    world.tick = 132;
    let closing = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(closing.base_rev < closing.rev, "the slide out is partial");
    assert_eq!(ui.hud_mismatches, 0, "the slide out");
    crate::cutscene::tick(&mut ui.cutscene, 141);
    world.tick = 141;
    let hud = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        hud.changes.is_empty() && hud.base_rev == hud.rev,
        "the HUD coming back after the letterbox is a whole repaint"
    );
    assert_eq!(ui.hud_mismatches, 0, "the HUD again");
}

/// O5-11 (REGRESSION of perf4k-final f8b66ed21, PERF-01-70): the spell row's change repainted the
/// command panel but not the quick spell bar, which is listed and emptied with it - the avatar's
/// quick bar stayed blank after a unit was selected and the avatar again (seen on the retail
/// Eloni save: 4945 pixels of the bar differed from a full repaint). Every partial repaint of
/// the spell row's changes must equal a full repaint.
#[test]
fn the_spell_rows_zone_repaint_equals_a_full_repaint() {
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1280, 720);
    // Two spells memorised by the avatar (character 0), with the install's real icons.
    let meshes: std::collections::BTreeMap<u16, String> = [
        (3207, "ui_spell_em_fire_fireball".to_string()),
        (3208, "ui_spell_em_fire_fireball_chain".to_string()),
    ]
    .into_iter()
    .collect();
    ui.set_spell_art(
        std::sync::Arc::new({
            let corpus = corpus.clone();
            move || sf_ui::AssetLoader::new(sf_ui::DirSource::new(&corpus))
        }),
        meshes,
    );
    let mut memory = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
    memory[0] = 3207;
    memory[1] = 3208;
    world.set_spell_memory(sf_game::avatar::HERO_OWNER, 0, None, memory);

    ui.hud_layer(viewport, &world, 1).unwrap();
    for (step, show) in [true, false, true, false, true].into_iter().enumerate() {
        ui.set_spell_row(&world, show, Some(0), None);
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(
            layer.base_rev < layer.rev,
            "step {step}: a partial repaint, not a full one"
        );
        assert_eq!(
            ui.hud_mismatches, 0,
            "step {step} (row shown {show}): the zone repaint differs from a full repaint"
        );
    }
    assert!(
        ui.hud.quick_spell_count() > 0,
        "the quick bar lists the spells"
    );
}

/// O5-8/O5-10: a new figure's first detail picture repaints the whole detail zone. A box kept
/// from the earlier pictures' steps (`bust_diff`) cut the new picture to it: in a hidden Liannon
/// run the kept picture showed a goblin with its head and left side black where a fresh paint
/// drew them (4215 pixels). A picture is compared only with the shown picture of the same figure
/// at the same size.
#[test]
fn a_new_figures_first_picture_repaints_the_whole_detail_zone() {
    use super::bustanim::sel_pic_owes;
    let blank = Surface::new(40, 40).unwrap();
    let mut moved = Surface::new(40, 40).unwrap();
    moved.fill_rect(Rect::new(10, 12, 3, 4), [200, 10, 10, 255]);
    let other_size = Surface::new(40, 52).unwrap();
    // No picture shown yet, another figure's, another size's: the whole zone.
    assert_eq!(sel_pic_owes(None, 7, (40, 40), &moved), None);
    assert_eq!(
        sel_pic_owes(Some((6, (40, 40), &blank)), 7, (40, 40), &moved),
        None
    );
    assert_eq!(
        sel_pic_owes(Some((7, (40, 52), &other_size)), 7, (40, 40), &moved),
        None
    );
    // The same figure's next step: only the box the pixels differ in; the same pixels: nothing.
    assert_eq!(
        sel_pic_owes(Some((7, (40, 40), &blank)), 7, (40, 40), &moved),
        Some(Some(Rect::new(10, 12, 3, 4)))
    );
    assert_eq!(
        sel_pic_owes(Some((7, (40, 40), &blank)), 7, (40, 40), &blank),
        Some(None)
    );

    // A new selected bust, with a narrow box left from the last figure's steps and with or
    // without a multi-selection up: the next picture repaints the whole zone.
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let scale = UiScale::filling(1920, 1080);
    let zone = sf_ui::hud::HudZones::new(scale).detail;
    ui.bust_diff = Some(Rect::new(40, 30, 6, 5));
    ui.bust_whole = false;
    assert_ne!(ui.bust_zone_damage(scale, zone), zone, "a narrow step box");
    ui.set_selected_bust(Some(9), None);
    assert_eq!(ui.bust_zone_damage(scale, zone), zone);
    // Another picture's step box landing before the new figure's first picture (the avatar's
    // detail bust keeps stepping): still the whole zone until a repaint has covered it.
    ui.bust_diff = Some(Rect::new(40, 30, 6, 5));
    assert_eq!(ui.bust_zone_damage(scale, zone), zone);
}

/// A control group made, made active and dropped repaints its button and its define tab above it
/// (REGRESSION of perf4k-final f8b66ed21, PERF-01-70: only the buttons were repainted, the tabs
/// kept their old look - 6995 pixels at 1080p in the HUD self-check). Every partial repaint
/// equals a full one.
#[test]
fn a_control_group_change_repaints_its_button_and_tab() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    ui.hud_layer(viewport, &world, 1).unwrap();
    let none = [None, None, None, None, None, None];
    let mut groups = [None; sf_ui::hud::CONTROL_GROUPS];
    let mut active = [false; sf_ui::hud::CONTROL_GROUPS];
    for step in 0..4 {
        match step {
            0 => groups[1] = Some(3),
            1 => active[1] = true,
            2 => groups[4] = Some(12),
            _ => {
                groups = [None; sf_ui::hud::CONTROL_GROUPS];
                active = [false; sf_ui::hud::CONTROL_GROUPS];
            }
        }
        ui.set_control_groups(groups, active, Default::default(), none);
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(layer.base_rev < layer.rev, "step {step}: a partial repaint");
        assert_eq!(
            ui.hud_mismatches, 0,
            "step {step}: the zone repaint differs from a full repaint"
        );
    }
    // The tabs' face follows whether anything is selected (0x009E5AA0): the avatar selected,
    // then nothing.
    for (step, selected) in [Some(1), None].into_iter().enumerate() {
        ui.set_selected(selected);
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(
            layer.base_rev < layer.rev,
            "selection step {step}: a partial repaint"
        );
        assert_eq!(
            ui.hud_mismatches, 0,
            "selection step {step} ({selected:?}): the zone repaint differs from a full repaint"
        );
    }
}

/// O5-5: the press that opens the inventory paid for the window's first paint at the window's
/// size (every item picture scaled, 380-410 ms at 1080p on the retail Eloni save) and for the
/// dressed hero's and the waiting heroes' model loads (0.76-1.5 s). Both are made while the
/// window is closed: the closed window is painted once per size, and the dressing is asked for
/// once before the first open.
#[test]
fn the_inventory_is_warmed_before_its_first_open() {
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let install = std::path::PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = sf_ui::text::UiStrings::from_database(&db, sf_ui::text::LANGUAGE_ENGLISH);
    let mut loader = sf_ui::AssetLoader::new(sf_ui::DirSource::new(&corpus));
    ui.window = Some(CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap());
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    assert!(
        ui.wants_inventory_dressing(),
        "the dressing is asked for before the window was ever opened"
    );
    ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(
        ui.inv_paint_warm,
        Some(viewport),
        "the closed window was painted once"
    );
    ui.set_inventory_hero(vec![0; 18], None);
    assert!(
        !ui.wants_inventory_dressing(),
        "once dressed, a closed window asks for nothing more"
    );
    // A new size paints the closed window again; an open window is not painted for nothing.
    ui.hud_layer((1280, 720), &world, 1).unwrap();
    assert_eq!(ui.inv_paint_warm, Some((1280, 720)));
    ui.toggle_inventory();
    ui.hud_layer((1024, 768), &world, 1).unwrap();
    assert_eq!(ui.inv_paint_warm, Some((1280, 720)));
    assert!(
        ui.wants_inventory_dressing(),
        "the open equipment page dresses its hero"
    );
    assert_eq!(
        ui.hud_mismatches, 0,
        "the warm paint leaves the HUD picture as it was"
    );
}

/// UI-TREE-17: a click inside the open inventory window (a page toggle, the wheel, a press) repaints
/// the windows' rectangles and what the pointer moved, never the whole HUD picture, and the kept
/// picture equals a full repaint after each page. Before, every window state change was a new
/// full key (and every press a dropped cache): 49-169 ms a click at 4K.
#[test]
fn a_window_click_repaints_the_windows_rectangle_not_the_hud() {
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let install = std::path::PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = sf_ui::text::UiStrings::from_database(&db, sf_ui::text::LANGUAGE_ENGLISH);
    let mut loader = sf_ui::AssetLoader::new(sf_ui::DirSource::new(&corpus));
    ui.window = Some(CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap());
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1280, 720);
    ui.toggle_inventory();
    ui.hud_layer(viewport, &world, 1).unwrap();
    for page in [
        Page::CharInfo,
        Page::Equipment,
        Page::Spellbook,
        Page::Runeboard,
        Page::Plans,
        Page::Questbook,
        Page::Equipment,
    ] {
        ui.set_window_page(page);
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(
            layer.base_rev < layer.rev,
            "{page:?}: the window's rectangle is repainted in the kept picture, not the whole of it"
        );
        assert_eq!(
            ui.hud_mismatches, 0,
            "{page:?}: the partial repaint equals a full one"
        );
    }
    // A press on the window changes its look under the same page: the same rule.
    ui.touch_windows();
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(layer.base_rev < layer.rev);
    assert_eq!(ui.hud_mismatches, 0, "a touched window");
}

/// O5-43: opening and closing the inventory (and every other window of the shell) is the
/// windows' key (UI-TREE-17) and never drops the kept HUD picture; a selection made while the
/// window is open repaints the selection's zones under it, not the whole picture. Each step is
/// compared with a fresh full repaint (`hud_mismatches` 0) and must stay a partial one
/// (`base_rev < rev`).
#[test]
fn the_windows_open_close_and_a_selection_under_them_repaint_their_zones() {
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let install = std::path::PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = sf_ui::text::UiStrings::from_database(&db, sf_ui::text::LANGUAGE_ENGLISH);
    let mut loader = sf_ui::AssetLoader::new(sf_ui::DirSource::new(&corpus));
    ui.window = Some(CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap());
    let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    ui.hud_layer(viewport, &world, 1).unwrap();
    let mut f = Figure::default();
    f.stats.life.base = 100;
    world.insert(7, f);
    // Open, a selection made under the window, another page, the close.
    for (step, act) in [
        ("open", 0u8),
        ("select under it", 1),
        ("page", 2),
        ("selection off", 3),
        ("close", 0),
    ]
    .into_iter()
    .enumerate()
    {
        match act.1 {
            1 => ui.set_selected(Some(7)),
            2 => ui.set_window_page(Page::Equipment),
            3 => ui.set_selected(None),
            _ => ui.toggle_inventory(),
        }
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(
            layer.base_rev < layer.rev,
            "step {step}: the kept picture was dropped instead of repainting a zone"
        );
        assert_eq!(
            ui.hud_mismatches, 0,
            "step {step}: the zone repaint differs from a full one"
        );
    }
    assert!(!ui.inventory_open(), "step 4 closed the window");
}

/// O5-43: the bind-point travel window is drawn into the HUD's picture (`draw_travel_layer`); its
/// opening, its row choice, its wheel and its close are the windows' key, so they repaint the
/// window's rectangle and nothing else — never the whole picture.
#[test]
fn the_travel_window_repaints_its_own_rectangle() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    ui.hud_layer(viewport, &world, 1).unwrap();
    let rows: Vec<sf_ui::TravelRow> = (0..4)
        .map(|i| sf_ui::TravelRow {
            platform: i as u32,
            x: 100,
            y: 100,
            label: format!("Bind point {i}"),
            active: i == 0,
        })
        .collect();
    ui.open_travel(rows);
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(layer.base_rev < layer.rev, "the opening repaints a zone");
    assert_eq!(ui.hud_mismatches, 0, "the opening equals a full paint");
    // A press on the first row (the window's frame starts at its canvas area).
    let (x, y) = (
        sf_ui::travel::FRAME.0 + sf_ui::travel::LIST.0 + 10,
        sf_ui::travel::FRAME.1 + sf_ui::travel::LIST.1 + 8,
    );
    ui.travel_button(true, x, y);
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        layer.base_rev < layer.rev,
        "the row's press repaints a zone"
    );
    assert_eq!(ui.hud_mismatches, 0, "the row's press equals a full paint");
    ui.open_travel(
        (0..4)
            .map(|i| sf_ui::TravelRow {
                platform: i as u32,
                x: 100,
                y: 100,
                label: format!("Bind point {i}"),
                active: i == 0,
            })
            .collect(),
    );
    ui.travel_wheel(x, y, 1.0);
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(layer.base_rev < layer.rev, "the wheel repaints a zone");
    assert_eq!(ui.hud_mismatches, 0, "the wheel equals a full paint");
    ui.close_travel();
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(layer.base_rev < layer.rev, "the close repaints a zone");
    assert_eq!(ui.hud_mismatches, 0, "the close equals a full paint");
}

/// O5-43: the command strip above the detail window (its modes, hold and role) and the marks the
/// panel shows (an armed spell slot, a held RTS button) are keys of their own: they repaint their
/// boxes, not the picture.
#[test]
fn the_command_strip_and_the_panels_marks_repaint_their_boxes() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    ui.hud_layer(viewport, &world, 1).unwrap();
    let mut state = sf_ui::StripState {
        visible: true,
        ..sf_ui::StripState::default()
    };
    for (step, act) in ["shown", "armed", "hold", "role", "released"]
        .into_iter()
        .enumerate()
    {
        match act {
            "armed" => state.armed = Some(sf_ui::CommandMode::Move),
            "hold" => state.hold = true,
            "role" => state.role = 1,
            "released" => state = sf_ui::StripState::default(),
            _ => {}
        }
        ui.set_strip_state(state);
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(
            layer.base_rev < layer.rev,
            "strip step {step} ({act}) repaints a zone"
        );
        assert_eq!(
            ui.hud_mismatches, 0,
            "strip step {step} ({act}) equals a full paint"
        );
    }
    for (step, slot) in [Some(2u8), None].into_iter().enumerate() {
        ui.set_armed_slot(slot);
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(
            layer.base_rev < layer.rev,
            "armed slot step {step} repaints a zone"
        );
        assert_eq!(
            ui.hud_mismatches, 0,
            "armed slot step {step} equals a full paint"
        );
    }
}

/// O5-43: a dialog takes the bottom panel, the quick spell bar and the strip away and puts the
/// npc's square in the minimap's place; each turn of it repaints the dialog's part of the panel.
/// Every step equals a full repaint and never drops the kept picture.
#[test]
fn a_dialog_and_its_turns_repaint_the_panel_not_the_picture() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    ui.hud_layer(viewport, &world, 1).unwrap();
    let line = |text: &str| sf_ui::dialog::Line {
        tag: String::new(),
        text: text.to_string(),
        colour: 0,
    };
    ui.controller.open();
    ui.hud.set_dialog(true);
    ui.controller.on_talk(sf_ui::dialog::TalkStep {
        message: line("The first line of the conversation."),
        ..sf_ui::dialog::TalkStep::default()
    });
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        layer.base_rev < layer.rev,
        "the dialog's opening repaints a zone"
    );
    assert_eq!(ui.hud_mismatches, 0, "the opening equals a full paint");
    for (step, speaker) in ["the npc", "the hero"].into_iter().enumerate() {
        ui.set_speaker_name(speaker.to_string());
        ui.controller.skip();
        ui.controller.on_talk(sf_ui::dialog::TalkStep {
            message: line(if step == 0 {
                "And the second."
            } else {
                "And a third."
            }),
            ..sf_ui::dialog::TalkStep::default()
        });
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(layer.base_rev < layer.rev, "turn {step}: repaints a zone");
        assert_eq!(
            ui.hud_mismatches, 0,
            "turn {step} ({speaker}): equals a full paint"
        );
    }
    ui.hud.set_dialog(false);
    let _ = ui.controller.script_end();
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(layer.base_rev < layer.rev, "the close repaints a zone");
    assert_eq!(ui.hud_mismatches, 0, "the close equals a full paint");
}

/// O5-43: a new minimap picture (the map's own revision, not its dots or fog) repaints the
/// minimap's zone, not the picture.
#[test]
fn a_new_map_picture_repaints_the_minimap_zone() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(192), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    ui.set_minimap(super::minimap::minimap_for(&world, None, None));
    ui.hud_layer(viewport, &world, 1).unwrap();
    ui.set_minimap(super::minimap::minimap_for(&world, None, None));
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        layer.base_rev < layer.rev,
        "the new map picture repaints a zone"
    );
    assert_eq!(
        ui.hud_mismatches, 0,
        "the new map picture equals a full paint"
    );
}

/// PERF-01-72 item 3 (O5-43): a painted frame no longer copies the whole HUD picture. The window
/// holds the last picture while the app paints the next; the spare picture (the one from before
/// it) takes the new rects by copying only their pixels from the kept one. Fifteen changes with
/// the window always holding the last frame: not one whole-picture copy, and every kept picture
/// still equals a full repaint.
#[test]
fn a_painted_frame_copies_no_whole_picture() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    // The window holds the picture it was handed, frame after frame (and nothing older).
    let mut held = ui.hud_layer(viewport, &world, 1).unwrap().frame;
    let before = super::frame_copies();
    for step in 0..15u32 {
        // A small change the notice's zone sees.
        ui.set_notice(format!("Step {step}"));
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(
            layer.base_rev < layer.rev,
            "step {step}: a partial repaint of the kept picture"
        );
        assert_eq!(
            ui.hud_mismatches, 0,
            "step {step}: the kept picture differs from a full repaint"
        );
        assert!(
            !std::sync::Arc::ptr_eq(&held, &layer.frame),
            "step {step}: the window's picture is not painted over"
        );
        held = layer.frame.clone();
    }
    assert_eq!(
        super::frame_copies(),
        before,
        "a painted frame copied the whole picture instead of the spare's rectangles"
    );
}

/// O5-43 (a): the quick bar's headed cell at 4K. Its icon and its border are drawn through the
/// shared skin cache; a partial repaint of the cell must leave the pixels a full paint does.
#[test]
fn the_quick_bars_first_cell_repaints_at_4k() {
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (3840, 2160);
    let meshes: std::collections::BTreeMap<u16, String> = [
        (3207, "ui_spell_em_fire_fireball".to_string()),
        (3208, "ui_spell_em_fire_fireball_chain".to_string()),
    ]
    .into_iter()
    .collect();
    ui.set_spell_art(
        std::sync::Arc::new({
            let corpus = corpus.clone();
            move || sf_ui::AssetLoader::new(sf_ui::DirSource::new(&corpus))
        }),
        meshes,
    );
    let mut memory = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
    memory[0] = 3207;
    memory[1] = 3208;
    world.set_spell_memory(sf_game::avatar::HERO_OWNER, 0, None, memory);
    ui.hud_layer(viewport, &world, 1).unwrap();
    for (step, show) in [true, false, true].into_iter().enumerate() {
        ui.set_spell_row(&world, show, Some(0), None);
        let _ = ui.hud_layer(viewport, &world, 1).unwrap();
        assert_eq!(
            ui.hud_mismatches, 0,
            "step {step} (row {show}): the cell's repaint differs from a full paint"
        );
    }
}

/// O5-43: the worker slots' row and the global build menu button under the occupied slot travel
/// together (UI-01-52): a slot filling in shows the button under it and a selection's counts move
/// it, so the button's row is repainted with the six slots - not the picture.
#[test]
fn a_worker_slot_change_repaints_the_build_button_too() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    for viewport in [(1280, 720), (1920, 1080)] {
        ui.hud_layer(viewport, &world, 1).unwrap();
        let mut slots = [None; sf_ui::hud::WORKER_SLOTS];
        // The button appears under the first occupied slot, then moves to the last one.
        slots[0] = Some(sf_ui::hud::WorkerSlot {
            race: 0,
            available: 3,
            selected: 0,
        });
        ui.set_worker_slots(slots);
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(layer.base_rev < layer.rev, "the button appears: a zone");
        assert_eq!(
            ui.hud_mismatches, 0,
            "{viewport:?}: the appearing button equals a full paint"
        );
        slots[sf_ui::hud::WORKER_SLOTS - 1] = slots[0];
        slots[0] = None;
        ui.set_worker_slots(slots);
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(layer.base_rev < layer.rev, "the button moves: a zone");
        assert_eq!(
            ui.hud_mismatches, 0,
            "{viewport:?}: the moved button equals a full paint"
        );
        slots = [None; sf_ui::hud::WORKER_SLOTS];
        ui.set_worker_slots(slots);
        let _ = ui.hud_layer(viewport, &world, 1).unwrap();
        assert_eq!(
            ui.hud_mismatches, 0,
            "{viewport:?}: the hidden button equals a full paint"
        );
    }
}

// ----- the widget review's unkeyed changes (target/widget-review/REPORT.md A1..A9) ------------

/// The monument window's and the build menu's art, for the tests of what those draw (the command
/// row's pressed face, the claim places' pictures, the plan row's pager).
fn load_panel_art(ui: &mut GameUi, corpus: &std::path::Path) {
    let mut loader = sf_ui::AssetLoader::new(sf_ui::DirSource::new(corpus));
    ui.set_monument_art(sf_ui::rtspanel::MonumentArt::load(&mut loader));
    ui.set_build_menu_art(sf_ui::BuildMenuArt::load(&mut loader));
}

/// A monument view for the tests: a queue with two productions and a production percent, the
/// panel's bar and queue faces.
fn monument_view(percent: u8) -> sf_ui::rtspanel::RtsView {
    use sf_ui::rtspanel::{ActionIcon, MonumentPanel, QueueEntry, RtsAction, RtsButton};
    let button = |caption: &str| RtsButton {
        portrait: None,
        icon: None,
        action_icon: Some(ActionIcon::WorkerCue(1)),
        caption: caption.into(),
        tip: String::new(),
        alerts: Vec::new(),
        enabled: true,
        ext: None,
        count: None,
        action: RtsAction::QueueWorker,
    };
    sf_ui::rtspanel::RtsView {
        title: "Monument".into(),
        monument: Some(MonumentPanel {
            kind: "Human monument".into(),
            civilians: Some((3, 30)),
            army: Some((0, 10)),
            power: percent.into(),
            queue: vec![
                QueueEntry {
                    icon: None,
                    name: "Worker".into(),
                    level: 1,
                    portrait: None,
                    cue: Some(1),
                },
                QueueEntry {
                    icon: None,
                    name: "Worker".into(),
                    level: 1,
                    portrait: None,
                    cue: Some(1),
                },
            ],
            progress: percent,
            race: Some(1),
        }),
        buttons: vec![button("Worker"), button("Abandon")],
        ..sf_ui::rtspanel::RtsView::default()
    }
}

/// A1: a building's title, state lines and construction bar are drawn in the band at the foot of
/// the detail window; the zones that repainted them sat at its top, so a construction's percent
/// text and bar froze at the values the building was selected with.
#[test]
fn a_buildings_state_lines_and_bar_repaint_where_they_are_drawn() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    let view = |percent: u8, lines: Vec<String>| sf_ui::rtspanel::RtsView {
        title: "Woodcutter's Hut".into(),
        lines,
        progress: Some(percent),
        ..sf_ui::rtspanel::RtsView::default()
    };
    ui.set_rts_view(view(10, vec!["under construction: 10%".into()]));
    ui.hud_layer(viewport, &world, 1).unwrap();
    for percent in [35u8, 70, 99] {
        ui.set_rts_view(view(
            percent,
            vec![format!("under construction: {percent}%")],
        ));
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(layer.base_rev < layer.rev, "{percent}%: a partial repaint");
        assert_eq!(ui.hud_mismatches, 0, "{percent}%: the band's rows");
    }
    // A line more moves the band: where it was and where it is take the repaint.
    ui.set_rts_view(view(
        99,
        vec!["under construction: 99%".into(), "queue: 1 worker".into()],
    ));
    let _ = ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(ui.hud_mismatches, 0, "a line more moves the band");
    // The bar goes when the building is finished: it lies above the band.
    ui.set_rts_view(sf_ui::rtspanel::RtsView {
        title: "Woodcutter's Hut".into(),
        lines: vec!["done".into()],
        ..sf_ui::rtspanel::RtsView::default()
    });
    let _ = ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(ui.hud_mismatches, 0, "the bar goes");
}

/// A2: the monument's production bar starts two canvas rows above the zone the HUD repainted, so
/// a stepped top edge kept the old width. The zone is the panel's own bar rectangle now.
#[test]
fn the_monuments_bar_zone_covers_the_bar_it_draws() {
    let zone = sf_ui::hud::HudZones::new(sf_ui::UiScale::IDENTITY);
    let (x, y, w, h) = sf_ui::rtspanel::QUEUE_BAR;
    let r = zone.rts_queue_bar;
    assert!(
        r.x <= x
            && r.y <= y
            && r.x + r.w as i32 >= x + w as i32
            && r.y + r.h as i32 >= y + h as i32,
        "the bar at ({x}, {y}, {w}, {h}) lies in the zone {r:?}"
    );
}

/// A2, the picture: a monument's production bar changes with its percent while nothing else of
/// the window does.
#[test]
fn the_monuments_production_bar_repaints_with_its_percent() {
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    load_panel_art(&mut ui, &corpus);
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    let mut view = monument_view(1);
    assert!(view.monument.is_some(), "a monument window");
    ui.set_rts_view(view.clone());
    ui.hud_layer(viewport, &world, 1).unwrap();
    for percent in [8u8, 33, 61, 92] {
        if let Some(m) = view.monument.as_mut() {
            m.progress = percent;
        }
        ui.set_rts_view(view.clone());
        let layer = ui.hud_layer(viewport, &world, 1).unwrap();
        assert!(
            layer.base_rev < layer.rev,
            "{percent}%: the bar's zone repaints"
        );
        assert_eq!(ui.hud_mismatches, 0, "{percent}%: the bar's rows");
    }
}

/// A3: the percent beside the portrait is the **player's** rune power: building or losing a
/// monument or a worker changes it while the selection stands still. It is part of the
/// selection's key.
#[test]
fn the_rune_power_belongs_to_the_selection_key() {
    let Some((ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let state = |power: u32| HudState {
        rune_power: Some(power),
        ..HudState::default()
    };
    assert_ne!(
        ui.sel_key(&state(40)),
        ui.sel_key(&state(55)),
        "the percent beside the portrait"
    );
}

/// A1's class in the detail view's own bar: the experience bar belongs to the avatar alone. A
/// figure that earns none (a monument, a unit) takes the whole bar away, but `state.xp` may not
/// change at all - the frame's right end, drawn past the detail window, then stayed.
#[test]
fn the_experience_bar_is_keyed_with_its_visibility() {
    let state = HudState {
        xp: Some((10, 100)),
        ..HudState::default()
    };
    let keys = |state: &HudState| {
        ZoneKeys::of(
            state,
            3,
            &sf_ui::rtspanel::RtsView::default(),
            [0u64; sf_ui::hud::COMMAND_COUNT],
            0,
            None,
            (0, 0, ZoneInput::default()),
        )
        .xp
    };
    assert_eq!(keys(&state), keys(&state.clone()), "a still state");
    let unit = HudState {
        unit_selected: true,
        ..state.clone()
    };
    assert_ne!(
        keys(&state),
        keys(&unit),
        "a figure without experience takes the bar away"
    );
}

/// A5: the pressed face shows only while the pointer still holds the button; dragging off it ends
/// the look, and that move must repaint the panel (the key hashed the press alone).
#[test]
fn a_press_that_leaves_its_button_ends_the_pressed_face() {
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    load_panel_art(&mut ui, &corpus);
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    ui.set_rts_view(monument_view(20));
    ui.hud_layer(viewport, &world, 1).unwrap();
    let (x, y, w, h) = sf_ui::rtspanel::button_area(0);
    let over = (
        (x + w as i32 / 2) as f32 * 1920.0 / 1024.0,
        (y + h as i32 / 2) as f32 * 1080.0 / 768.0,
    );
    let away = (900.0, 300.0);
    ui.pointer_move(viewport, Some(over));
    let _ = ui.hud_layer(viewport, &world, 1).unwrap();
    ui.rts_press = Some(0);
    let _ = ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(ui.hud_mismatches, 0, "the pressed face appears");
    ui.pointer_move(viewport, Some(away));
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        layer.base_rev < layer.rev,
        "the pointer leaving the held button repaints the panel"
    );
    assert_eq!(ui.hud_mismatches, 0, "the pressed face goes on the move");
    ui.pointer_move(viewport, Some(over));
    let _ = ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(
        ui.hud_mismatches, 0,
        "the pressed face comes back with the pointer"
    );
    ui.rts_press = None;
    let _ = ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(ui.hud_mismatches, 0, "the release");
}

/// A6: a command slot's action picture is drawn from its payload (a claim place's race and rune,
/// a hero place's claim state, a worker cue, an upgrade's id) and a hero's rendered face is drawn
/// over it; the key hashed the action's kind alone and ignored the face, so the old art and a
/// faceless button stayed.
#[test]
fn an_action_picture_and_a_rendered_face_reach_their_slot() {
    use sf_ui::rtspanel::{ActionIcon, RtsAction, RtsButton};
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    load_panel_art(&mut ui, &corpus);
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    let button = |icon: ActionIcon, face: Option<sf_render::hud::Surface>| RtsButton {
        portrait: face,
        icon: None,
        action_icon: Some(icon),
        caption: "Claim".into(),
        tip: String::new(),
        alerts: Vec::new(),
        enabled: true,
        ext: None,
        count: None,
        action: RtsAction::Claim,
    };
    let face = |shade: u8| {
        let mut pic = sf_render::hud::Surface::new(24, 24).ok()?;
        pic.fill([shade, 40, 200, 255]);
        Some(pic)
    };
    let view = |icon: ActionIcon, shade: u8| sf_ui::rtspanel::RtsView {
        title: "Monument".into(),
        buttons: vec![button(icon, face(shade))],
        ..sf_ui::rtspanel::RtsView::default()
    };
    ui.set_rts_view(view(
        ActionIcon::ClaimRune {
            race: 1,
            rune: false,
        },
        10,
    ));
    ui.hud_layer(viewport, &world, 1).unwrap();
    // The place fills: the race's other picture, the same kind of action picture.
    ui.set_rts_view(view(
        ActionIcon::ClaimRune {
            race: 1,
            rune: true,
        },
        10,
    ));
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(layer.base_rev < layer.rev, "the filled place repaints");
    assert_eq!(ui.hud_mismatches, 0, "the rune's own picture");
    // A hero place, its claim test refusing: the alpha alone changes.
    ui.set_rts_view(view(
        ActionIcon::ClaimHeroRune {
            rune: true,
            possible: false,
        },
        10,
    ));
    let _ = ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(ui.hud_mismatches, 0, "the refused place's alpha");
    ui.set_rts_view(view(
        ActionIcon::ClaimHeroRune {
            rune: true,
            possible: true,
        },
        10,
    ));
    let _ = ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(ui.hud_mismatches, 0, "the place in claim range");
    // The hero's face arrives after the panel was keyed.
    ui.set_rts_view(view(
        ActionIcon::ClaimHeroRune {
            rune: true,
            possible: true,
        },
        180,
    ));
    let _ = ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(ui.hud_mismatches, 0, "the face on the button");
}

/// A7: a plan row of 8 plans has no navigator; the ninth shows the arrows. The row's buttons do
/// not change with the page count, so nothing else than the pager's box repaints.
#[test]
fn the_plan_rows_navigator_follows_the_page_count() {
    use sf_ui::rtspanel::{RtsAction, RtsButton};
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    load_panel_art(&mut ui, &corpus);
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1920, 1080);
    let plans = |n: u8| sf_ui::rtspanel::RtsView {
        title: "Worker".into(),
        buttons: (0..n)
            .map(|i| RtsButton {
                portrait: None,
                icon: Some(u16::from(i) + 300),
                action_icon: None,
                caption: format!("{i}"),
                tip: String::new(),
                alerts: Vec::new(),
                enabled: true,
                ext: None,
                count: None,
                action: RtsAction::Place(i),
            })
            .collect(),
        ..sf_ui::rtspanel::RtsView::default()
    };
    ui.set_rts_view(plans(8));
    ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(ui.plan_pages(), 0, "eight plans fit one page");
    ui.set_rts_view(plans(9));
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(ui.plan_pages(), 2, "the ninth plan opens a second page");
    assert!(layer.base_rev < layer.rev, "the arrows appear: a zone");
    assert_eq!(ui.hud_mismatches, 0, "the appearing navigator");
    // Back to eight: the arrows go again.
    ui.set_rts_view(plans(8));
    let _ = ui.hud_layer(viewport, &world, 1).unwrap();
    assert_eq!(ui.hud_mismatches, 0, "the navigator going");
}

/// buildq20: the row's page is the player's turn through **one** row. A rebuilt row - another
/// worker's or race's plans, or the same board after a plan was given - starts on its first page.
/// Keeping the old page drew the new row from its ninth plan on, with the first eight missing,
/// which reads as a scrambled plan order (the owner's bottom bar). The same plans in the same
/// order keep the page (a change of stock or a refusal is no new row).
#[test]
fn a_rebuilt_plan_row_turns_back_to_its_first_page() {
    use sf_ui::rtspanel::{RtsAction, RtsButton};
    let Some((mut ui, corpus)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    load_panel_art(&mut ui, &corpus);
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let plans = |first: u8, n: u8| sf_ui::rtspanel::RtsView {
        title: "Worker".into(),
        buttons: (0..n)
            .map(|i| RtsButton {
                portrait: None,
                icon: Some(u16::from(first + i) + 300),
                action_icon: None,
                caption: format!("{i}"),
                tip: String::new(),
                alerts: Vec::new(),
                enabled: true,
                ext: None,
                count: None,
                action: RtsAction::Place(first + i),
            })
            .collect(),
        ..sf_ui::rtspanel::RtsView::default()
    };
    ui.set_rts_view(plans(0, 12));
    assert_eq!(ui.plan_pages(), 2, "twelve plans, two pages");
    assert_eq!(ui.row_page(), 0);
    assert!(ui.flip_plans(1), "the player turns to the second page");
    assert_eq!(ui.row_page(), 1);
    // The same plans again (every frame): the page stays the player's.
    ui.set_rts_view(plans(0, 12));
    assert_eq!(ui.row_page(), 1, "the same row keeps its page");
    // Another worker or race (same count, other kinds): the row starts over.
    ui.set_rts_view(plans(100, 12));
    assert_eq!(ui.row_page(), 0, "a rebuilt row starts on its first page");
    // The board gains a plan while the player is on the second page: also a rebuilt row.
    ui.set_rts_view(plans(100, 12));
    assert!(ui.flip_plans(1));
    ui.set_rts_view(plans(100, 13));
    assert_eq!(ui.row_page(), 0, "a plan given is a rebuilt row");
    let _ = ui.hud_layer((1920, 1080), &world, 1).unwrap();
    assert_eq!(ui.hud_mismatches, 0, "the plan row's panel after the turn");
}

/// A8: the picture kept from before the game menu is not trusted once the kept picture was
/// dropped - a new text language, the font source, the rune catalog: closing the menu used to
/// bring the old language's captions and glyph sheets back.
#[test]
fn a_language_switch_under_the_menu_does_not_come_back() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1280, 720);
    ui.menu_gpu = false;
    ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        ui.open_menu(&sf_ui::Settings::defaults()),
        "the dialog's art"
    );
    ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        ui.menu_under.is_some(),
        "the picture under the menu is kept"
    );
    // What `refresh_language`, `set_font_source` and `set_rune_catalog` do: the kept picture is
    // dropped, so the one under the menu is stale too.
    ui.clear_cache();
    assert!(
        ui.menu_under.is_none(),
        "the picture from before the menu went with the dropped one"
    );
}

/// A9: a change that only pushes boxes onto the cache's pending list (a control group's tabs)
/// and the game menu opening on the same frame: the snapshot's pixels are from before that
/// change and the boxes it owed were emptied with it, so closing the menu showed the old tabs.
#[test]
fn a_change_while_the_menu_opens_is_repainted_after_it_closes() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    let viewport = (1280, 720);
    ui.menu_gpu = false;
    ui.hud_layer(viewport, &world, 1).unwrap();
    // A control group: the tabs show whether a group is set.
    let mut groups = [None; sf_ui::hud::CONTROL_GROUPS];
    groups[0] = Some(7);
    ui.set_control_groups(
        groups,
        [true; sf_ui::hud::CONTROL_GROUPS],
        std::array::from_fn(|_| None),
        std::array::from_fn(|_| None),
    );
    assert!(
        ui.cache.as_ref().is_some_and(|c| !c.pending.is_empty()),
        "the change owes boxes"
    );
    // ...and the menu opens before they were painted.
    assert!(
        ui.open_menu(&sf_ui::Settings::defaults()),
        "the dialog's art"
    );
    ui.hud_layer(viewport, &world, 1).unwrap();
    ui.close_menu();
    let layer = ui.hud_layer(viewport, &world, 1).unwrap();
    assert!(
        layer.base_rev < layer.rev,
        "the close repaints what changed"
    );
    assert_eq!(
        ui.hud_mismatches, 0,
        "the change made while the menu opened came back with the picture"
    );
}

/// The engine's message queue (`0x0057FCD0` shows one entry at a time, UI-01-MSGQ): the
/// free-game trigger can post a player's and a team's line in one pass, so a queued line waits
/// for the one on screen instead of replacing it (round 26, orders26).
#[test]
fn a_queued_notice_waits_for_the_one_on_screen() {
    let Some((mut ui, _)) = verified_ui() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut world = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
    world.insert(
        1,
        Figure {
            owner: 1,
            ..Default::default()
        },
    );
    let mut script = None;
    ui.set_notice("a hint");
    ui.queue_notice("first");
    assert_eq!(ui.notice_text(), Some("first"), "a hint gives way");
    ui.queue_notice("second");
    assert_eq!(ui.notice_text(), Some("first"), "the line on screen stays");
    for _ in 0..super::NOTICE_TICKS - 1 {
        ui.step(&mut world, &mut script, 1);
    }
    assert_eq!(ui.notice_text(), Some("first"), "still its own time");
    ui.step(&mut world, &mut script, 1);
    assert_eq!(
        ui.notice_text(),
        Some("second"),
        "the queued line takes the row when the first runs out"
    );
}

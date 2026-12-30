// SPDX-License-Identifier: GPL-3.0-or-later
//! The free-game setup screen built from the install: the 85 `lanfreegame` entries (84 listed in
//! the single game: `test.map` has no start point and the host page's filter hides it, MAP-01-15,
//! `0x0099D3E0`), a seat toggled to the computer player, Start. Needs `SPELLFORCE_INSTALL` and
//! `SPELLFORCE_CORPUS`; every test skips when either is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_data::Database;
use sf_ui::freegame::{race_of_label, title_of_stem, Combo};
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{
    AddOns, AssetLoader, DirSource, FreeGameAction, FreeGameEvent, FreeGamePanel, MapEntry,
    SeatInfo, SlotKind, CANVAS_HEIGHT,
};

fn dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn entries(install: &std::path::Path, db: &Database) -> Vec<MapEntry> {
    let tables = sf_game::campaign::CampaignTables::from_database(db);
    let mut paths: Vec<_> = std::fs::read_dir(install.join("map").join("lanfreegame"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("map")))
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|p| {
            let doc = sf_map::MapDocument::load(p).unwrap();
            let stem = p.file_stem().unwrap().to_string_lossy().to_string();
            let lm = doc.views.lightmap.as_ref();
            let seats = lm
                .and_then(|l| l.markers.as_ref())
                .and_then(|m| m.groups.first())
                .map(|g| {
                    g.iter()
                        .map(|k| SeatInfo {
                            label: db.text(k.label_id, 1).unwrap_or_default(),
                            race: race_of_label(k.label_id).unwrap_or(1),
                            one_race: race_of_label(k.label_id).is_some(),
                            cell: (k.x, k.y),
                            team: 0,
                        })
                        .collect()
                })
                .unwrap_or_default();
            let tags = lm
                .and_then(|l| l.markers.as_ref())
                .and_then(|m| m.groups.first())
                .and_then(|g| g.first())
                .map(|k| (k.variant.clone(), k.section.clone()))
                .unwrap_or_default();
            let preview = lm.and_then(|l| {
                let rgba: Vec<u8> = l
                    .pixels
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .flat_map(|c| {
                        // Bytes B, G, R (MAP-01-11); the empty colour is the engine's blue.
                        let [b, g, r] = *c;
                        let empty = g <= 30 && r <= 30 && (60..=140).contains(&b);
                        [r, g, b, if empty { 0 } else { 255 }]
                    })
                    .collect();
                sf_ui::assets::Texture::from_rgba(u32::from(l.width), u32::from(l.height), rgba)
                    .map(Arc::new)
            });
            MapEntry {
                title: title_of_stem(&stem),
                coop: sf_ui::freegame::is_coop_map(&stem, &tables),
                stem,
                side: doc.map_size().unwrap_or(0),
                faction: tags.0,
                level_range: tags.1,
                versus_size: None,
                seats,
                preview,
                race_starts: false,
                teams: Default::default(),
            }
        })
        .collect()
}

#[test]
fn the_panel_lists_the_shipped_maps_and_starts_with_one_ai_seat() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let maps = entries(&install, &db);
    assert_eq!(maps.len(), 85, "the install ships 85 lanfreegame maps");
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7]).unwrap();
    let mut panel = FreeGamePanel::new(
        &mut loader,
        &strings,
        AddOns::detect(&install),
        maps,
        vec!["pdc_01".to_string(), "pdc_02".to_string()],
    )
    .unwrap();
    // The single game's player limit is 1 and the map list's filter (0x0099D3E0, MAP-01-15)
    // keeps only maps with a start point: `test.map` has no 0x35 chunk, so 84 of the 85 entries
    // are listed.
    assert_eq!(panel.map_count(), 84);
    assert!(panel.maps().iter().all(|m| m.stem != "test"));
    panel.set_hero(Some(sf_ui::freegame::HeroInfo::new("Mic", "Level 1")));
    assert!(panel.select_stem("Coop_17_light"));
    // Three seats; on a coop map every other seat starts closed (owner decision 11-20,
    // UI-01-66 round 4): the coop maps are built for players on one side.
    assert_eq!(
        panel.slots(),
        &[SlotKind::Human, SlotKind::Closed, SlotKind::Closed]
    );
    let report = sf_ui::render_png(
        panel.screen(),
        &fonts,
        &std::env::temp_dir().join("freegame_setup.png"),
    )
    .unwrap();
    assert!(report.skin_texels > 100_000);
    assert!(report.glyph_texels > 0);
    // Accept goes to the stage; the two other seats join as computer players when the player
    // opens them (the coop map's seats are closed by default).
    assert_eq!(panel.act(FreeGameAction::Accept), None);
    assert!(panel.is_stage());
    panel.toggle_slot(1);
    panel.toggle_slot(2);
    assert_eq!(panel.slots()[1], SlotKind::Computer);
    assert_eq!(panel.slots()[2], SlotKind::Computer);
    sf_ui::render_png(
        panel.screen(),
        &fonts,
        &std::env::temp_dir().join("freegame_stage.png"),
    )
    .unwrap();
    // The human seat moves on through the start-point drop-down; the seat it left becomes a
    // computer player.
    panel.act(FreeGameAction::Box(Combo::Startpoint));
    panel.act(FreeGameAction::Pick(Combo::Startpoint, 1));
    assert_eq!(panel.slots()[1], SlotKind::Human);
    assert_eq!(panel.slots()[0], SlotKind::Computer);
    let Some(FreeGameEvent::Start(setup)) = panel.act(FreeGameAction::Start) else {
        panic!("Start gives the setup");
    };
    assert_eq!(setup.map_stem, "Coop_17_light");
    assert_eq!(
        setup.template, "",
        "the hero of the hero step is the default"
    );
    assert_eq!(
        setup
            .slots
            .iter()
            .filter(|k| **k == SlotKind::Computer)
            .count(),
        2
    );
    // Cancel returns to the list; Back leaves the screen.
    panel.act(FreeGameAction::Cancel);
    assert!(!panel.is_stage());
    assert_eq!(panel.act(FreeGameAction::Back), Some(FreeGameEvent::Back));
}

#[test]
fn a_coop_map_closes_its_computer_seats_and_a_listed_map_keeps_its_default() {
    let Some((mut panel, _loader)) = panel_and_loader() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    // A coop map: table 2052 does not list it, so it runs the coop platform 6666
    // (`is_coop_map`, CAMPAIGN-01-03b). Every seat but the human's starts closed.
    assert!(panel.select_stem("Coop_08_light"));
    assert_eq!(
        panel.slots(),
        &[SlotKind::Human, SlotKind::Closed, SlotKind::Closed],
        "a coop map's computer seats are closed by default"
    );
    // The player opens an enemy seat with its controller drop-down (entry 0 = Computer), and
    // closes it again (entry 1 = Closed).
    panel.act(FreeGameAction::Pick(Combo::Seat(1), 0));
    assert_eq!(panel.slots()[1], SlotKind::Computer);
    assert_eq!(panel.setup().unwrap().slots[1], SlotKind::Computer);
    panel.act(FreeGameAction::Pick(Combo::Seat(1), 1));
    assert_eq!(panel.slots()[1], SlotKind::Closed);
    // The human's own seat has no controller entry that changes it.
    panel.act(FreeGameAction::Pick(Combo::Seat(0), 1));
    assert_eq!(panel.slots()[0], SlotKind::Human);
    // A map table 2052 lists (Marketplace, platform 309) runs its own platform, where the world
    // refuses a computer seat (AI-01-27): the lobby offers none - closed by default, and neither
    // the controller drop-down nor the seat toggle nor the start-point move can open one.
    assert!(panel.select_stem("Marketplace"));
    assert!(!panel.computer_seats_offered());
    let closed = [SlotKind::Human, SlotKind::Closed, SlotKind::Closed];
    assert_eq!(panel.slots(), &closed, "a listed map has no computer seat");
    panel.act(FreeGameAction::Pick(Combo::Seat(1), 0));
    panel.toggle_slot(2);
    assert_eq!(panel.slots(), &closed, "a computer seat cannot be opened");
    panel.set_human_seat(1);
    assert_eq!(
        panel.slots(),
        &[SlotKind::Closed, SlotKind::Human, SlotKind::Closed],
        "the seat the human leaves stays closed"
    );
    // Questplace is listed too (platform 310) and has one seat only.
    assert!(panel.select_stem("Questplace"));
    assert_eq!(panel.slots(), &[SlotKind::Human]);
    // Back on the coop map the default is closed again - the table is per map, not sticky.
    assert!(panel.select_stem("Coop_08_light"));
    assert_eq!(
        panel.slots(),
        &[SlotKind::Human, SlotKind::Closed, SlotKind::Closed]
    );
}

#[test]
fn the_first_ready_made_hero_stands_in_without_a_hero_of_its_own() {
    let Some((mut panel, _loader)) = panel_and_loader() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    // With a hero of the step (a created or imported avatar) the setup asks for no template.
    panel.set_hero(Some(sf_ui::freegame::HeroInfo::new("Mic", "Level 3")));
    panel.act(FreeGameAction::Accept);
    let Some(FreeGameEvent::Start(setup)) = panel.act(FreeGameAction::Start) else {
        panic!("Start gives the setup");
    };
    assert_eq!(setup.template, "", "the hero of the step plays");
    // Without one the first of the ten ready-made heroes stands in (UI-01-327).
    panel.act(FreeGameAction::Cancel);
    panel.set_hero(None);
    panel.act(FreeGameAction::Accept);
    let Some(FreeGameEvent::Start(setup)) = panel.act(FreeGameAction::Start) else {
        panic!("Start gives the setup");
    };
    assert_eq!(
        setup.template, "pdc_01",
        "the first ready-made hero stands in"
    );
    // The retained ready-made pick (the dev `--freegame` path, the sim tests): the first one.
    panel.act(FreeGameAction::Cancel);
    panel.set_hero(Some(sf_ui::freegame::HeroInfo::new("Mic", "Level 3")));
    panel.choose_first_ready_made();
    panel.act(FreeGameAction::Accept);
    let Some(FreeGameEvent::Start(setup)) = panel.act(FreeGameAction::Start) else {
        panic!("Start gives the setup");
    };
    assert_eq!(
        setup.template, "pdc_01",
        "the picked ready-made hero replaces the hero"
    );
}

#[test]
fn a_click_on_a_list_row_selects_the_map() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let maps = entries(&install, &db);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let mut panel = FreeGamePanel::new(
        &mut loader,
        &strings,
        AddOns::detect(&install),
        maps,
        vec![],
    )
    .unwrap();
    // The third list row: x inside the list, y = 225 + 2 * 20 + 5.
    panel.pointer_down(400, 270);
    assert_eq!(panel.pointer_up(400, 270), None);
    assert_eq!(panel.selected(), 2);
    // Back at (60, 700) leaves.
    panel.pointer_down(60, 700);
    assert_eq!(panel.pointer_up(60, 700), Some(FreeGameEvent::Back));
}

/// The panel over the install, with fonts loaded for each tested window height.
fn panel_and_loader() -> Option<(FreeGamePanel, AssetLoader)> {
    let (install, corpus) = (dir("SPELLFORCE_INSTALL")?, dir("SPELLFORCE_CORPUS")?);
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let maps = entries(&install, &db);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let panel = FreeGamePanel::new(
        &mut loader,
        &strings,
        AddOns::detect(&install),
        maps,
        vec!["pdc_01".to_string(), "pdc_02".to_string()],
    )
    .unwrap();
    Some((panel, loader))
}

fn click(panel: &mut FreeGamePanel, x: i32, y: i32) -> Option<FreeGameEvent> {
    panel.pointer_move(x, y);
    panel.pointer_down(x, y);
    panel.pointer_up(x, y)
}

#[test]
fn the_difficulty_drop_down_opens_lists_and_picks_with_the_mouse() {
    let Some((mut panel, _)) = panel_and_loader() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    // The engine's default is entry 1 (normal).
    assert_eq!(panel.difficulty(), 1);
    // The difficulty box (90, DIFFICULTY_BOX_Y, 149, 29) opens its list; the entries stack below
    // it (owner 2026-12-02's setup page).
    click(&mut panel, 120, 430);
    assert_eq!(panel.open_combo(), Some(Combo::Difficulty));
    // Entry 2 ("more") is the third box below: y = DIFFICULTY_BOX_Y + 29 + 2 * 29.
    click(&mut panel, 120, 430 + 3 * 29 + 10);
    assert_eq!(panel.open_combo(), None);
    assert_eq!(panel.difficulty(), 2);
    // Extreme (ours) is the fourth.
    click(&mut panel, 120, 430);
    click(&mut panel, 120, 430 + 4 * 29 + 10);
    assert_eq!(panel.difficulty(), 3);
    assert_eq!(panel.setup().unwrap().difficulty, 3);
    // A click outside closes the list without picking; Escape does too and stays on the page.
    click(&mut panel, 120, 430);
    click(&mut panel, 700, 100);
    assert_eq!(panel.open_combo(), None);
    assert_eq!(panel.difficulty(), 3);
    click(&mut panel, 120, 430);
    assert_eq!(panel.escape(), None);
    assert_eq!(panel.open_combo(), None);
}

#[test]
fn the_stage_drop_downs_set_the_start_point_and_the_controllers() {
    let Some((mut panel, _)) = panel_and_loader() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    assert!(panel.select_stem("Coop_17_light"));
    panel.act(FreeGameAction::Accept);
    // A coop map: every other seat starts closed (owner decision 11-20).
    assert_eq!(
        panel.slots(),
        &[SlotKind::Human, SlotKind::Closed, SlotKind::Closed]
    );
    // `cbStartpoint` stands in the human's own row of the Startpoint column
    // (501, seat_top, ..; owner 2026-12-03, UI-01-328): click it, then the third seat.
    click(&mut panel, 600, 195);
    assert_eq!(panel.open_combo(), Some(Combo::Startpoint));
    click(&mut panel, 600, 209 + 2 * 29 + 10);
    assert_eq!(panel.human_seat(), Some(2));
    // The human took a closed seat, so the seat it left stays closed (the table keeps its
    // opponents); the other seat keeps its controller.
    assert_eq!(
        panel.slots(),
        &[SlotKind::Closed, SlotKind::Closed, SlotKind::Human]
    );
    // Seat 0 is opened as a computer player by its own drop-down (789, 180, 149, 29).
    click(&mut panel, 800, 195);
    assert_eq!(panel.open_combo(), Some(Combo::Seat(0)));
    click(&mut panel, 800, 209 + 10);
    assert_eq!(panel.slots()[0], SlotKind::Computer);
    // Seat 1's controller drop-down (789, 211, 149, 29): Closed is its second entry, so the
    // seat opens with the first entry and closes with the second.
    click(&mut panel, 800, 225);
    assert_eq!(panel.open_combo(), Some(Combo::Seat(1)));
    click(&mut panel, 800, 240 + 10);
    assert_eq!(panel.slots()[1], SlotKind::Computer);
    click(&mut panel, 800, 225);
    click(&mut panel, 800, 240 + 29 + 10);
    assert_eq!(panel.slots()[1], SlotKind::Closed);
    // The setup carries the table.
    let setup = panel.setup().unwrap();
    assert_eq!(
        setup.slots,
        vec![SlotKind::Computer, SlotKind::Closed, SlotKind::Human]
    );
}

#[test]
fn every_caption_fits_its_widget_at_1280x720_and_1920x1080() {
    let Some((mut panel, mut loader)) = panel_and_loader() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    panel.set_hero(Some(sf_ui::freegame::HeroInfo::new(
        "Mic the Maximally Named",
        "Level 12",
    )));
    for (w, h) in [(1280, 720), (1920, 1080), (1024, 768)] {
        let fonts = FontSet::load(&mut loader, h, &[6, 7]).unwrap();
        let scale = sf_ui::UiScale::filling(w, h);
        let mut bad = Vec::new();
        for i in 0..panel.map_count() {
            panel.select_map(i);
            for page in 0..2 {
                if page == 1 {
                    panel.act(FreeGameAction::Accept);
                }
                for o in panel.screen().overflowing(&fonts, scale) {
                    bad.push(format!("{w}x{h} map {i} page {page}: {o:?}"));
                }
            }
            panel.act(FreeGameAction::Cancel);
        }
        bad.sort();
        bad.dedup_by(|a, b| a[a.find(": ").unwrap_or(0)..] == b[b.find(": ").unwrap_or(0)..]);
        assert!(
            bad.is_empty(),
            "captions that overflow:\n{}",
            bad.join("\n")
        );
    }
}

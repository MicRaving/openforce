// SPDX-License-Identifier: GPL-3.0-or-later
//! The in-game HUD and the dialog box rendered offscreen from the install at 1024x768 (M-A lane
//! L5, round 2).
//!
//! Needs the install (`SPELLFORCE_INSTALL`, for `data\GameData.cff`) and the unpacked art
//! (`SPELLFORCE_CORPUS`); every test **skips** when either is absent. `SF_UI_OUT` names the
//! directory the PNGs go to (default: the system temp directory).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_render::hud::{Rect, Surface};
use sf_ui::dialog::{self, AnswerOption, Line};
use sf_ui::hud::{self, Hud, HudAction, HudState};
use sf_ui::text::{FontSet, TagTexts, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{AssetLoader, DirSource, CANVAS_HEIGHT, CANVAS_WIDTH};

struct Env {
    install: PathBuf,
    corpus: PathBuf,
}

fn env() -> Option<Env> {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    };
    Some(Env {
        install: dir("SPELLFORCE_INSTALL")?,
        corpus: dir("SPELLFORCE_CORPUS")?,
    })
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("SF_UI_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("sf-ui-out"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Rig {
    db: Database,
    fonts: FontSet,
    hud: Hud,
    corpus: PathBuf,
}

fn rig(env: &Env) -> Rig {
    let db = Database::load(&env.install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&env.corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7, 8]).unwrap();
    let hud = Hud::build(&mut loader, &strings).unwrap();
    Rig {
        db,
        fonts,
        hud,
        corpus: env.corpus.clone(),
    }
}

/// A stand-in for the 3D view: a vertical gradient (the HUD is drawn over the real scene in the
/// game; here only the HUD is under test).
fn world_backdrop() -> Surface {
    let mut s = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
    for y in 0..CANVAS_HEIGHT {
        let t = u8::try_from(y * 90 / CANVAS_HEIGHT).unwrap();
        s.fill_rect(
            Rect::new(0, i32::try_from(y).unwrap(), CANVAS_WIDTH, 1),
            [40 + t / 2, 70 + t, 45 + t / 2, 255],
        );
    }
    s
}

/// A synthetic 128-cell map: grass with a blue lake (the minimap's raster rules are tested in
/// `sf-ui`; here only that the HUD draws it).
fn some_minimap(_corpus: &std::path::Path) -> Option<sf_ui::MinimapView> {
    let n = 128usize;
    let water: Vec<bool> = (0..n * n)
        .map(|i| (40..60).contains(&(i % n)) && (40..60).contains(&(i / n)))
        .collect();
    sf_ui::MinimapView::build(&sf_ui::MinimapInputs {
        side: 128,
        colour: Some(&vec![[70, 120, 50]; n * n]),
        heights: &vec![0; n * n],
        water: &water,
        playable: &vec![true; n * n],
    })
}

fn state() -> HudState {
    HudState {
        life: (180, 240),
        mana: (60, 120),
        hero_cell: Some((66, 154)),
        name: "Hero".to_string(),
        level: 1,
        ..HudState::default()
    }
}

/// The resource bar of the owner's sixth playtest: the icons are keyed out of their black ground,
/// each slot has a plain dark box, the amount is drawn, and the clock is the 214 x 18 strip drawn
/// one strip pixel per canvas pixel (the sun is a circle, not the stretched ellipse of the 1 x 1
/// `ui_clock_sunmoon` quad).
#[test]
fn the_resource_bar_has_plain_slots_an_amount_and_the_strip_clock() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let r = rig(&env);
    let mut canvas = world_backdrop();
    let mut state = state();
    state.resources = [40, 0, 0, 0, 0, 0, 0];
    state.day_fraction = 32_768;
    r.hud.draw_scaled(
        &mut canvas,
        &r.fonts,
        sf_ui::UiScale::filling(CANVAS_WIDTH, CANVAS_HEIGHT),
        &state,
        &hud::HudScene::default(),
    );
    let px = |x: i32, y: i32| {
        canvas
            .pixel(u32::try_from(x).unwrap(), u32::try_from(y).unwrap())
            .unwrap()
    };
    // The slot interior is dark, not the backdrop's green, and nearly opaque to the world.
    let slot = px(70, 10);
    assert!(slot[0] < 30 && slot[1] < 30 && slot[2] < 35, "{slot:?}");
    // The amount "40" is ink in the first label's strip.
    let ink = (100..=114)
        .flat_map(|x| (2..22).map(move |y| (x, y)))
        .filter(|(x, y)| {
            let p = px(*x, *y);
            p[0] > 190 && p[1] > 190 && p[2] > 190
        })
        .count();
    assert!(ink >= 6, "the wood amount is drawn: {ink} ink pixels");
    // The clock's 109 x 18 window shows the 214-px strip at 1:1: day and night differ.
    write(canvas.clone(), "hud_resource_bar.png");
    let (x0, y0, w, h) = hud::scaled_rect(hud::CLOCK, sf_ui::UiScale::IDENTITY);
    let mut dark = 0;
    let mut light = 0;
    for y in y0..y0 + i32::try_from(h).unwrap() {
        for x in x0..x0 + i32::try_from(w).unwrap() {
            let p = px(x, y);
            let sum = u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
            if sum < 430 {
                dark += 1;
            } else {
                light += 1;
            }
        }
    }
    assert!(
        dark > 100 && light > 100,
        "clock strip: {dark} dark, {light} light"
    );
    write(canvas, "hud_resource_bar.png");
}

fn write(surface: Surface, name: &str) -> PathBuf {
    let path = out_dir().join(name);
    sf_render::write_png(&path, &surface.into_frame()).unwrap();
    eprintln!("wrote {}", path.display());
    path
}

#[test]
fn the_hud_renders_with_its_art_buttons_bars_and_text() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut r = rig(&env);
    let minimap = some_minimap(&env.corpus);
    eprintln!("minimap available: {}", minimap.is_some());
    let has_minimap = minimap.is_some();
    if let Some(m) = minimap {
        r.hud.set_minimap(Some(m));
    }

    let mut canvas = world_backdrop();
    let backdrop = canvas.clone();
    let report = r.hud.draw(&mut canvas, &r.fonts, &state(), None);
    assert!(report.glyph_texels > 100, "{report:?}");
    assert!(report.missing_faces.is_empty(), "{report:?}");
    // Both big pieces of art were drawn: the bottom panel (1024 x 241) and the top bar.
    assert!(report.skin_texels > 100_000, "{report:?}");

    let changed = |area: hud::Area| -> u64 {
        let mut n = 0;
        for y in area.1..area.1 + i32::try_from(area.3).unwrap() {
            for x in area.0..area.0 + i32::try_from(area.2).unwrap() {
                let (x, y) = (u32::try_from(x).unwrap(), u32::try_from(y).unwrap());
                if canvas.pixel(x, y) != backdrop.pixel(x, y) {
                    n += 1;
                }
            }
        }
        n
    };
    // The art is on screen where the spec puts it, and the world shows through elsewhere.
    assert!(changed(hud::BOTTOM) > 20_000, "bottom panel drawn");
    if has_minimap {
        assert!(changed(hud::MINIMAP_MAP) > 15_000, "minimap raster drawn");
        // y is flipped: the bottom-left pixel of the map is cell row 0.
        let (_, bottom) = r.hud.minimap_cell_at(900, 750).unwrap();
        let (_, top) = r.hud.minimap_cell_at(900, 620).unwrap();
        assert!(bottom < top, "north is up");
    }
    assert!(changed((0, 0, 1024, 29)) > 5_000, "top bar drawn");
    assert_eq!(
        changed((300, 300, 300, 100)),
        0,
        "the middle of the screen is the world's"
    );
    // The ten command buttons, three small buttons and the options button are drawn.
    for (action, area) in hud::button_areas() {
        assert!(changed(area) > 50, "{action:?} at {area:?} drew nothing");
    }
    // The thin life line over the detail view is filled to 180/240 = 75 percent in green.
    let (x, y, w, _) = hud::DETAIL_LIFE;
    let at = |dx: i32| canvas.pixel(u32::try_from(x + dx).unwrap(), u32::try_from(y).unwrap());
    let full = at(4).unwrap();
    assert!(full[1] > full[0] + 60, "life fill is green: {full:?}");
    let empty = at(i32::try_from(w).unwrap() - 3).unwrap();
    assert!(empty[1] < 40, "past the fill the line is dark: {empty:?}");

    write(canvas, "hud.png");
}

#[test]
fn the_hud_hit_test_gives_the_world_its_click_through_ranges() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut r = rig(&env);
    // A click on the options button fires its action and is the HUD's.
    let (_, options) = hud::button_areas()
        .into_iter()
        .find(|(a, _)| *a == HudAction::Options)
        .unwrap();
    let (x, y) = (options.0 + 20, options.1 + 5);
    assert!(r.hud.blocks_pointer(x, y));
    r.hud.pointer_down(x, y);
    assert_eq!(r.hud.pointer_up(x, y), Some(HudAction::Options));
    // The monument, formation and inventory buttons fire theirs.
    for (action, area) in hud::button_areas() {
        if !matches!(
            action,
            HudAction::Monument | HudAction::Formation | HudAction::Inventory
        ) {
            continue;
        }
        let (x, y) = (area.0 + 10, area.1 + 20);
        r.hud.pointer_move(x, y);
        // The tooltip ids (279, 162, 182) are not in chunk 2058: no tooltip, never a miss text.
        assert!(r.hud.tooltip().is_none_or(|t| !t.contains("no entry")));
        r.hud.pointer_down(x, y);
        assert_eq!(r.hud.pointer_up(x, y), Some(action));
    }
    // The disabled command buttons swallow the click but fire nothing.
    let (_, cmd) = hud::button_areas()
        .into_iter()
        .find(|(a, _)| *a == HudAction::Command(0))
        .unwrap();
    r.hud.pointer_down(cmd.0 + 5, cmd.1 + 5);
    assert_eq!(r.hud.pointer_up(cmd.0 + 5, cmd.1 + 5), None);
    assert!(r.hud.blocks_pointer(cmd.0 + 5, cmd.1 + 5));
    // The world's part of the panel is click-through.
    assert!(!r.hud.blocks_pointer(500, 527 + 40));
}

#[test]
fn a_layout_moves_the_click_zones_and_a_rebound_button_follows_its_new_action() {
    use sf_ui::mod_layout::ModLayout;
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut r = rig(&env);
    let (_, options) = hud::button_areas()
        .into_iter()
        .find(|(a, _)| *a == HudAction::Options)
        .unwrap();
    let old = (options.0 + 20, options.1 + 5);
    assert!(
        r.hud.blocks_pointer(old.0, old.1),
        "the options button blocks"
    );
    let layout = ModLayout::parse(
        br#"{"controls":{"Options":{"x":400,"y":300,"w":60,"h":20},
             "Monument":{"command":"inventory"}}}"#,
    )
    .unwrap();
    let report = r.hud.apply_layout(&layout);
    assert_eq!(report.moved, ["Options"]);
    assert_eq!(report.rebound, ["Monument"]);
    // The old place is the world's again; the new place is the HUD's and fires the action.
    assert!(
        !r.hud.blocks_pointer(old.0, old.1),
        "the old zone is released"
    );
    assert!(r.hud.blocks_pointer(420, 310));
    r.hud.pointer_down(420, 310);
    assert_eq!(r.hud.pointer_up(420, 310), Some(HudAction::Options));
    // The monument button now runs the inventory action.
    let (_, monument) = hud::button_areas()
        .into_iter()
        .find(|(a, _)| *a == HudAction::Monument)
        .unwrap();
    let at = (monument.0 + 5, monument.1 + 5);
    r.hud.pointer_down(at.0, at.1);
    assert_eq!(r.hud.pointer_up(at.0, at.1), Some(HudAction::Inventory));
    // The avatar and the command slots are refused, not moved.
    let refused =
        ModLayout::parse(br#"{"controls":{"Avatar":{"x":5},"Command(0)":{"x":5}}}"#).unwrap();
    let report = r.hud.apply_layout(&refused);
    assert!(report.moved.is_empty());
    assert_eq!(report.refused.len(), 2);
}
#[test]
fn the_dialog_box_shows_the_localised_line_and_the_answers_in_the_bottom_panel() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut r = rig(&env);
    let texts = TagTexts::from_database(&r.db, LANGUAGE_ENGLISH);
    // The tags of the Captain's dialog resolve to the English text, not the script's German.
    let npc = texts.resolve("captain001", "Aonirs Licht");
    assert!(npc.to_lowercase().contains("welcome"), "{npc}");
    let pc = texts.resolve("captain003PC", "Wie gelange ich nach Graufurt?");
    assert_eq!(pc, "How do I get to Greyfell?");
    assert_ne!(
        texts.get("captain001"),
        Some("Aonirs Licht, seid willkommen in den Nordreichen!")
    );

    r.hud.set_dialog(true);
    if let Some(m) = some_minimap(&r.corpus) {
        r.hud.set_minimap(Some(m));
    }
    let view = dialog::DialogView {
        speaker: Some(dialog::Speaker::Npc),
        text: npc.clone(),
        colour: 0,
        options: vec![AnswerOption {
            id: 4,
            line: Line {
                tag: "captain003PC".into(),
                text: pc.clone(),
                colour: 0,
            },
        }],
        // The capture predates the ESC row (DIALOG-01-18); it checks the HUD layout only.
        esc_ends: false,
    };
    let mut canvas = world_backdrop();
    let report = r
        .hud
        .draw(&mut canvas, &r.fonts, &state(), Some((&view, Some(0))));
    assert!(report.skin_texels > 50_000, "{report:?}");
    // Text ink inside the text block and the answer row, nowhere outside the panel.
    let ink_in = |area: hud::Area| -> u64 {
        let mut n = 0;
        for y in area.1..area.1 + i32::try_from(area.3).unwrap() {
            for x in area.0..area.0 + i32::try_from(area.2).unwrap() {
                let p = canvas
                    .pixel(u32::try_from(x).unwrap(), u32::try_from(y).unwrap())
                    .unwrap();
                // Parchment text is light and warm; the panel and the world are darker.
                if p[0] > 200 && p[1] > 190 {
                    n += 1;
                }
            }
        }
        n
    };
    assert!(ink_in(dialog::TEXT_AREA) > 80, "the NPC line is drawn");
    assert!(
        ink_in(dialog::option_rect_area(0)) > 20,
        "the answer row is drawn"
    );
    // The dialog panel replaced the selection panel: its buttons are gone.
    let mut selection = world_backdrop();
    r.hud.set_dialog(false);
    r.hud.draw(&mut selection, &r.fonts, &state(), None);
    assert_ne!(canvas, selection);
    write(canvas, "hud_dialog.png");
}

/// The dialog's two squares are the engine's own views (UI-01-195, `CUiDialog` Init
/// 0x00A40E90): the current NPC speaker on the **left** at (3, 597) and the player's avatar on
/// the **right** at (854, 597), 167 x 167 canvas pixels each - not the HUD's detail window or
/// minimap holder. 0x00A422E0 re-sets both views every frame.
#[test]
fn the_dialog_squares_show_the_npc_on_the_left_and_the_hero_on_the_right() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut r = rig(&env);
    r.hud.set_dialog(true);
    let solid = |size: (u32, u32), colour: [u8; 4]| -> Surface {
        let mut s = Surface::new(size.0.max(1), size.1.max(1)).unwrap();
        s.fill_rect(Rect::new(0, 0, size.0.max(1), size.1.max(1)), colour);
        s
    };
    for (w, h) in [(1024u32, 768u32), (1280, 720), (1920, 1080)] {
        let scale = sf_ui::UiScale::filling(w, h);
        let npc = solid(
            hud::portrait_pixels(hud::DIALOG_PORTRAIT_LEFT, scale),
            [200, 40, 40, 255],
        );
        let hero = solid(
            hud::portrait_pixels(hud::DIALOG_PORTRAIT_RIGHT, scale),
            [40, 40, 200, 255],
        );
        let scene = hud::HudScene {
            npc_bust: Some(&npc),
            dialog_hero_bust: Some(&hero),
            ..hud::HudScene::default()
        };
        let mut canvas = Surface::new(w, h).unwrap();
        canvas.fill_rect(Rect::new(0, 0, w, h), [30, 60, 30, 255]);
        r.hud
            .draw_scaled(&mut canvas, &r.fonts, scale, &state(), &scene);
        let px = |x: i32, y: i32| -> [u8; 4] {
            canvas
                .pixel(u32::try_from(x).unwrap(), u32::try_from(y).unwrap())
                .unwrap()
        };
        for (area, colour, name) in [
            (
                hud::DIALOG_PORTRAIT_LEFT,
                [200, 40, 40],
                "the NPC's left square",
            ),
            (
                hud::DIALOG_PORTRAIT_RIGHT,
                [40, 40, 200],
                "the hero's right square",
            ),
        ] {
            let (x, y, bw, bh) = hud::scaled_rect(area, scale);
            let (bw, bh) = (bw as i32, bh as i32);
            for (cx, cy) in [
                (x, y),
                (x + bw - 1, y),
                (x, y + bh - 1),
                (x + bw - 1, y + bh - 1),
                (x + bw / 2, y + bh / 2),
            ] {
                assert_eq!(
                    &px(cx, cy)[..3],
                    &colour[..],
                    "{name} at {w}x{h}: ({cx}, {cy})"
                );
            }
        }
        // The engine's square is not the HUD's own window: one pixel outside the NPC's right
        // edge is the panel art, not the bust.
        let (lx, ly, lw, _) = hud::scaled_rect(hud::DIALOG_PORTRAIT_LEFT, scale);
        assert_ne!(
            &px(lx + lw as i32, ly + 2)[..3],
            &[200, 40, 40],
            "the bust ends at the square's edge at {w}x{h}"
        );
    }
}

/// The spell bar with the hero's Pain, the armed slot frame and tooltips (UI-01-44), at 1920x1080
/// and 3840x2160: `bar_<h>.png`, `bar_armed_<h>.png`, `tip_spell_<h>.png`, `tip_button_<h>.png`
/// and `tip_item_<h>.png`.
#[test]
fn the_spell_bar_shows_the_armed_slot_and_the_tooltips() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = Database::load(&env.install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let catalog = sf_game::spells::SpellCatalog::from_database(&db);
    let row = catalog.row(14).expect("Pain");
    let line = catalog.line(row.line).expect("line");
    let mesh = line.ui_handle.trim().trim_end_matches(".msh").to_string();
    let name = db.text(line.text_id, LANGUAGE_ENGLISH).unwrap_or_default();
    let tip = sf_ui::Tip::new(name, format!("Mana: {}", row.mana));

    for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
        let mut loader = AssetLoader::new(DirSource::new(&env.corpus));
        let mut hud = Hud::build(&mut loader, &strings).unwrap();
        let fonts = FontSet::load(&mut loader, h, &[6, 7, 8]).unwrap();
        hud.set_spell_icons(&mut loader, &[Some(mesh.clone())]);
        hud.set_spell_tips(&[Some(tip.clone())]);
        let scale = sf_ui::UiScale::filling(w, h);
        let backdrop = {
            let mut s = Surface::new(w, h).unwrap();
            s.fill_rect(Rect::new(0, 0, w, h), [60, 100, 50, 255]);
            s
        };
        let draw = |hud: &Hud, at: Option<(i32, i32)>| {
            let mut s = backdrop.clone();
            hud.draw_scaled(&mut s, &fonts, scale, &state(), &hud::HudScene::default());
            if let Some(at) = at {
                hud.draw_tooltip(&mut s, &fonts, scale, at, &state());
            }
            s
        };
        write(draw(&hud, None), &format!("bar_{h}.png"));
        hud.set_armed(Some(0));
        write(draw(&hud, None), &format!("bar_armed_{h}.png"));
        let slot = hud::button_areas()
            .into_iter()
            .find(|(a, _)| *a == HudAction::Command(0))
            .unwrap()
            .1;
        let at = (slot.0 + 23, slot.1 + 23);
        hud.pointer_move(at.0, at.1);
        assert!(
            hud.hover_tip(at, &state()).is_some(),
            "the spell slot has a tooltip"
        );
        write(draw(&hud, Some(at)), &format!("tip_spell_{h}.png"));
        let inv = hud::button_areas()
            .into_iter()
            .find(|(a, _)| *a == HudAction::Inventory)
            .unwrap()
            .1;
        let at = (inv.0 + 10, inv.1 + 10);
        hud.pointer_move(at.0, at.1);
        assert!(
            hud.hover_tip(at, &state()).is_some(),
            "the inventory button has one"
        );
        write(draw(&hud, Some(at)), &format!("tip_button_{h}.png"));
    }
}

/// The quick spell bar (UI-01-58): the avatar's column of the hero's spells under the quick-select
/// row, and a click on a filled cell fires its cast action. Needs the install/corpus.
#[test]
fn the_quick_spell_bar_shows_the_avatars_spells_and_is_clickable() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = Database::load(&env.install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let catalog = sf_game::spells::SpellCatalog::from_database(&db);
    let row = catalog.row(14).expect("Pain");
    let line = catalog.line(row.line).expect("line");
    let mesh = line.ui_handle.trim().trim_end_matches(".msh").to_string();
    let name = db.text(line.text_id, LANGUAGE_ENGLISH).unwrap_or_default();
    let tip = sf_ui::Tip::new(name, "A quick spell".to_string());

    let mut loader = AssetLoader::new(DirSource::new(&env.corpus));
    let mut hud = Hud::build(&mut loader, &strings).unwrap();
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7, 8]).unwrap();
    hud.set_quick_spells(&mut loader, &[Some(mesh)], &[Some(tip)]);

    // The first cell is under the avatar, at the exact grid position.
    let cell = hud::quick_spell_cell(0, 0);
    assert_eq!(cell, (23, 93, 38, 38));

    let mut canvas = world_backdrop();
    let backdrop = canvas.clone();
    hud.draw_scaled(
        &mut canvas,
        &fonts,
        sf_ui::UiScale::IDENTITY,
        &state(),
        &hud::HudScene::default(),
    );
    let mut changed = 0;
    for y in cell.1..cell.1 + i32::try_from(cell.3).unwrap() {
        for x in cell.0..cell.0 + i32::try_from(cell.2).unwrap() {
            let (x, y) = (u32::try_from(x).unwrap(), u32::try_from(y).unwrap());
            if canvas.pixel(x, y) != backdrop.pixel(x, y) {
                changed += 1;
            }
        }
    }
    assert!(changed > 100, "the quick spell cell drew: {changed} px");

    // A click on the filled cell fires its cast action; the bar blocks the world there.
    let at = (cell.0 + 19, cell.1 + 19);
    assert!(hud.blocks_pointer(at.0, at.1));
    assert_eq!(hud.quick_spell_at(at.0, at.1), Some(0));
    hud.pointer_down(at.0, at.1);
    assert_eq!(hud.pointer_up(at.0, at.1), Some(HudAction::QuickSpell(0)));
    // An empty row below fires nothing.
    let empty = hud::quick_spell_cell(0, 5);
    assert_eq!(hud.quick_spell_at(empty.0 + 19, empty.1 + 19), None);

    // The bottom row belongs to the selected figure (the owner's round-36 finding): clearing it
    // empties the quick bar and the command row, and a click fires nothing.
    hud.clear_spells();
    assert_eq!(
        hud.quick_spell_at(at.0, at.1),
        None,
        "a cleared quick bar fires nothing"
    );
    let command = hud::button_areas()
        .into_iter()
        .find(|(a, _)| *a == HudAction::Command(0))
        .unwrap()
        .1;
    let at_command = (command.0 + 23, command.1 + 23);
    hud.pointer_down(at_command.0, at_command.1);
    assert_eq!(
        hud.pointer_up(at_command.0, at_command.1),
        None,
        "a cleared command slot fires nothing"
    );

    write(canvas, "hud_quick_spell_bar.png");
}

/// A tooltip over an item of the character window (UI-01-44): `tip_item_<h>.png`.
#[test]
fn an_item_of_the_character_window_has_a_tooltip() {
    use sf_ui::charwin::{self, CharView, CharWindow, ItemRow};
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = Database::load(&env.install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&env.corpus));
    let mut win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
    win.set_page(sf_ui::Page::Equipment);
    let mut view = CharView::default();
    view.pages.insert(
        0x01,
        vec![ItemRow {
            index: 0,
            slot: 0,
            item: 1,
            count: 1,
            name: "Dagger".to_string(),
            usable: true,
            wear: vec![],
            stats: None,
            tip: None,
        }],
    );
    let a = charwin::cell_area(0);
    let at = (a.0 + 20, a.1 + 20);
    win.pointer_move(Some(at));
    let tip = win.hover_tip(&view).expect("the item has a tooltip");
    assert_eq!(tip.title, "Dagger");
    for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
        let fonts = FontSet::load(&mut loader, h, &[6, 7, 8]).unwrap();
        let mut s = Surface::new(w, h).unwrap();
        s.fill_rect(Rect::new(0, 0, w, h), [60, 100, 50, 255]);
        win.draw(&mut s, &view, &sf_ui::QuestbookData::default());
        sf_ui::tooltip::draw(&mut s, &fonts, sf_ui::UiScale::filling(w, h), &tip, at);
        write(s, &format!("tip_item_{h}.png"));
    }
}

/// The extended status icons (ours, icons-r70, UI-01-81b): off, the clocks change nothing and the
/// original's four a side draw; on, six buffs stand in a column of small icons, each with a
/// time-left bar. Writes `status_off.png` / `status_on.png`.
#[test]
fn the_extended_status_icons_show_more_with_bars_and_off_is_the_original() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = Database::load(&env.install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&env.corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7, 8]).unwrap();
    let mut hud = Hud::build(&mut loader, &strings).unwrap();
    let art = [
        "ui_spell_WM_Blessing_Invulnerability",
        "ui_spell_WM_Blessing_Flexibility",
        "ui_spell_WM_Life_AuraStrength",
        "ui_spell_EM_Fire_FireShield",
        "ui_spell_EM_Ice_IceShield",
        "ui_spell_WM_Nature_ThornShield",
        "ui_spell_BM_Curse_Poison",
        "ui_spell_EM_Fire_FireBurst",
    ];
    let icons: Vec<(u16, String)> = (1u16..).zip(art.iter().map(|s| s.to_string())).collect();
    hud.set_line_icons(&mut loader, &icons);
    let mut plain = state();
    plain.buffs = (1..=6).collect();
    plain.debuffs = vec![7, 8];
    let mut timed = plain.clone();
    let clock = |left, total| Some(hud::EffectClock { left, total });
    timed.buff_clocks = vec![
        clock(300, 300),
        clock(150, 300),
        clock(45, 300),
        None,
        clock(8, 300),
        clock(30, 60),
    ];
    timed.debuff_clocks = vec![clock(60, 120), clock(5, 120)];
    let scale = sf_ui::UiScale::filling(CANVAS_WIDTH, CANVAS_HEIGHT);
    let draw = |hud: &Hud, state: &HudState| {
        let mut canvas = world_backdrop();
        hud.draw_scaled(&mut canvas, &fonts, scale, state, &hud::HudScene::default());
        canvas
    };
    let off_plain = draw(&hud, &plain);
    let off_timed = draw(&hud, &timed);
    assert!(
        off_plain.rgba8() == off_timed.rgba8(),
        "off: the clocks change no pixel"
    );
    hud.set_extended_status(true);
    let on = draw(&hud, &timed);
    let (bs, ds) = hud::extended_slots(6, 2);
    assert_eq!((bs.len(), ds.len()), (6, 2));
    // The sixth buff stands below the original's fourth row's top: nothing there when off.
    let differs = |a: hud::Area| {
        (a.1..a.1 + a.3 as i32)
            .flat_map(|y| (a.0..a.0 + a.2 as i32).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let (x, y) = (x as u32, y as u32);
                on.pixel(x, y) != off_plain.pixel(x, y)
            })
            .count()
    };
    assert!(differs(bs[5]) > 40, "the sixth buff is drawn");
    // The first buff's bar is full: its bottom row of the inner icon is the border's colour all
    // the way; the third's (45 of 300) is mostly trough.
    let bar_row = |a: hud::Area| -> Vec<[u8; 4]> {
        let y = (a.1 + a.3 as i32 - 2) as u32;
        (a.0 + 1..a.0 + a.2 as i32 - 1)
            .map(|x| on.pixel(x as u32, y).unwrap())
            .collect()
    };
    let lit = |row: &[[u8; 4]]| row.iter().filter(|p| p[0].max(p[1]).max(p[2]) > 90).count();
    let full = bar_row(bs[0]);
    let third = bar_row(bs[2]);
    assert!(lit(&full) >= full.len() - 1, "full bar: {full:?}");
    assert!(lit(&third) <= third.len() / 3 + 1, "short bar: {third:?}");
    write(off_plain, "status_off.png");
    write(on, "status_on.png");
}

/// The loot window's ground is its transparency pass (`ui_cnt_loot_transparency`, placed with
/// the border by CUiMain 0x009E7550 through the shared layout 0x0090FD30) under the border,
/// as authored (material mode 6 at opacity 249, texels black): over a white ground the strip
/// inside the border is near-black (about 6), not white. The slot middles themselves are cut
/// out for the item pictures.
#[test]
fn the_loot_window_draws_its_shade_under_the_border() {
    use sf_ui::charwin::CharWindow;
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = Database::load(&env.install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&env.corpus));
    let win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
    let mut s = Surface::new(1024, 768).unwrap();
    s.fill([255, 255, 255, 255]);
    win.draw_loot(&mut s, &[]);
    // (31, 200): inside the border strip below the first slot's cut-out, where the border
    // art is clear and only the shade pass darkens the ground (near-black over white at the
    // material's authored opacity 249).
    let px = s.pixel(31, 200).expect("shade texel");
    let outside = s.pixel(200, 200).expect("outside texel");
    eprintln!("loot shade={px:?} outside={outside:?}");
    assert_eq!(
        outside,
        [255, 255, 255, 255],
        "outside the window keeps the ground"
    );
    assert!(
        px[..3].iter().all(|&c| c < 40),
        "inside the border reads {px:?}: the transparency pass under the border is missing"
    );
}

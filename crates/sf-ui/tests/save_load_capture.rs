// SPDX-License-Identifier: GPL-3.0-or-later
//! The save/load window rendered offscreen from the install (lane windows-r38, E3).
//! Skips without `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS`; `SF_UI_OUT` names the PNG folder.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_render::hud::Surface;
use sf_ui::save_load::format_stamp;
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{
    AssetLoader, DirSource, Paint, SaveLoadMode, SaveLoadWindow, SaveRow, CANVAS_HEIGHT,
    CANVAS_WIDTH,
};

fn dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn rows() -> Vec<SaveRow> {
    let row = |label: &str, timestamp: u32| SaveRow {
        label: label.into(),
        map: "Campaign\\000 Greyfell".into(),
        level: 2,
        timestamp,
        is_char: false,
        player: String::new(),
        frame: None,
        equipment: Vec::new(),
        look: None,
        damaged: None,
        tuning: None,
        path: String::new(),
    };
    vec![
        row("AUTOSAVE", 1_792_927_068),
        row("000 Greyfell", 1_792_849_515),
        row("000 Greyfell levelup", 1_792_849_246),
        row("000 Greyfell start", 1_792_848_483),
    ]
}

#[test]
fn a_unix_time_formats_as_the_engines_day_month_year() {
    assert_eq!(format_stamp(0), "");
    assert_eq!(format_stamp(86_400 * 365), "01.01.1971 00:00:00");
    assert_eq!(format_stamp(1_709_164_800 + 3_661), "29.02.2024 01:01:01");
}

#[test]
fn the_save_and_load_windows_draw_the_engines_art() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        return;
    };
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7, 8, 9]).unwrap();
    let out = std::env::var_os("SF_UI_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("sf-ui-out"));
    std::fs::create_dir_all(&out).unwrap();
    for (mode, name) in [
        (SaveLoadMode::Save, "save_menu.png"),
        (SaveLoadMode::Load, "load_menu.png"),
    ] {
        let mut w = SaveLoadWindow::new(&mut loader, &strings, mode).unwrap();
        w.set_player("Grarg".into());
        w.set_entries(rows());
        let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
        canvas.fill([40, 60, 40, 255]);
        let mut paint = Paint::canvas(&mut canvas, &fonts);
        w.draw(&mut paint);
        sf_render::write_png(&out.join(name), &canvas.into_frame()).unwrap();
        if mode == SaveLoadMode::Save {
            // Selecting a row copies its label into the name edit.
            assert_eq!(w.name, "AUTOSAVE");
        }
    }
}

/// S-025c: the original's accept (0x00A23C50) has no empty-name test - an empty name is a new
/// name and goes to the save callback. (The window used to swallow the press and say nothing.)
#[test]
fn an_empty_name_is_accepted_like_any_new_name() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        return;
    };
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let mut w = SaveLoadWindow::new(&mut loader, &strings, SaveLoadMode::Save).unwrap();
    w.set_player("Grarg".into());
    w.set_entries(rows());
    w.name.clear();
    // The accept button's middle (the canvas rectangle 628, 586, 57 x 50).
    let event = w.pointer_up(628 + 28, 586 + 25);
    assert!(
        matches!(&event, Some(sf_ui::SaveLoadEvent::Save(name)) if name.is_empty()),
        "the accept answered something else"
    );
}

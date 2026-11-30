// SPDX-License-Identifier: GPL-3.0-or-later
//! The options dialog rendered offscreen from the install (M-A lane L5).
//!
//! Needs the install and the unpacked art (`SPELLFORCE_INSTALL`, `SPELLFORCE_CORPUS`); every test
//! skips when either is absent. `SF_UI_OUT` names the directory for the PNGs.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_render::hud::Surface;
use sf_ui::options::{self, OptionsEvent};
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{
    AssetLoader, DirSource, OptionsContext, OptionsWindow, Paint, Settings, CANVAS_HEIGHT,
    CANVAS_WIDTH,
};

fn dirs() -> Option<(PathBuf, PathBuf)> {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    };
    Some((dir("SPELLFORCE_INSTALL")?, dir("SPELLFORCE_CORPUS")?))
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("SF_UI_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("sf-ui-out"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn window() -> Option<(OptionsWindow, FontSet)> {
    let (install, corpus) = dirs()?;
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7, 8, 9]).unwrap();
    let w = OptionsWindow::new(&mut loader, &strings, "ui_bgr_pregame_landscape_bg").unwrap();
    Some((w, fonts))
}

fn shot(w: &OptionsWindow, fonts: &FontSet, name: &str) {
    let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
    canvas.fill([40, 60, 40, 255]);
    let mut paint = Paint::canvas(&mut canvas, fonts);
    w.draw(&mut paint);
    sf_render::write_png(&out_dir().join(name), &canvas.into_frame()).unwrap();
}

fn click(w: &mut OptionsWindow, name: &str) -> Option<OptionsEvent> {
    let a = w
        .control_area(name)
        .unwrap_or_else(|| panic!("no control {name}"));
    let (x, y) = (a.0 + a.2 as i32 / 2, a.1 + a.3 as i32 / 2);
    w.pointer_move(x, y);
    w.pointer_down(x, y);
    w.pointer_up(x, y)
}

#[test]
fn the_main_menus_dialog_draws_and_edits() {
    let Some((mut w, fonts)) = window() else {
        return;
    };
    w.open(OptionsContext::MainMenu, &Settings::defaults());
    shot(&w, &fonts, "options_menu_game.png");
    assert_eq!(w.page(), 1);
    // The volume sliders are on the General tab (mode 0) since the r70 reorder; the music volume is row 10.
    click(&mut w, "mode 0");
    shot(&w, &fonts, "options_menu_sound.png");
    // A slider: a click at the middle of the music volume row.
    let a = w.control_area("row 10").unwrap();
    let (x, y) = (a.0 + a.2 as i32 / 2, a.1 + a.3 as i32 / 2);
    w.pointer_down(x, y);
    w.pointer_up(x, y);
    let v = w.working().int("Sound", "VolumeMusic", -1);
    assert!(
        (40..=60).contains(&v),
        "the middle of the slider is about half: {v}"
    );
    click(&mut w, "mode 1");
    click(&mut w, "row 0");
    assert_eq!(w.open_row(), Some(0));
    shot(&w, &fonts, "options_menu_video_open.png");
    click(&mut w, "entry 5");
    assert_eq!(w.working().window_size(), (1920, 1080));
    // The window row applies at once, so no restart note (r70).
    assert!(!w.restart_note());
    shot(&w, &fonts, "options_menu_video_restart.png");
    match click(&mut w, "accept") {
        Some(OptionsEvent::Accepted(s)) => {
            assert_eq!(s.window_size(), (1920, 1080));
            assert!((40..=60).contains(&s.int("Sound", "VolumeMusic", -1)));
        }
        other => panic!("accept gave {other:?}"),
    }
}

#[test]
fn the_games_menu_page_and_confirm_box() {
    let Some((mut w, fonts)) = window() else {
        return;
    };
    w.open(OptionsContext::InGame, &Settings::defaults());
    assert_eq!(w.page(), 0);
    shot(&w, &fonts, "options_ingame_menu.png");
    assert_eq!(click(&mut w, "menu 1"), Some(OptionsEvent::SaveGame));
    // The Load Game button (ours, the third): it asks the shell for the Load-mode window.
    assert_eq!(click(&mut w, "menu 2"), Some(OptionsEvent::LoadGame));
    assert_eq!(click(&mut w, "menu 3"), None);
    assert!(w.confirming());
    shot(&w, &fonts, "options_ingame_confirm.png");
    assert_eq!(click(&mut w, "cancel"), None);
    assert!(!w.confirming());
    click(&mut w, "menu 4");
    assert_eq!(click(&mut w, "ok"), Some(OptionsEvent::QuitProgram));
    click(&mut w, "menu 0");
    assert_eq!(w.page(), 1);
    shot(&w, &fonts, "options_ingame_settings.png");
    // Back returns to the menu page, a second Back (Cancel on the menu page) closes.
    assert_eq!(click(&mut w, "back"), None);
    assert_eq!(w.page(), 0);
    assert_eq!(click(&mut w, "menu 5"), Some(OptionsEvent::Closed));
    let _ = options::SPECS.len();
}

#[test]
fn the_games_dialog_dims_the_world_under_it() {
    let Some((mut w, fonts)) = window() else {
        return;
    };
    w.open(OptionsContext::InGame, &Settings::defaults());
    // A window-sized, transparent picture: the HUD layer the world shows through.
    let mut surface = Surface::new(1280, 720).unwrap();
    let mut paint = Paint::filling(&mut surface, &fonts, &fonts);
    w.draw(&mut paint);
    let px = surface.pixel(10, 400).unwrap();
    assert!(
        px[3] >= 100,
        "the dim is a translucent black over the whole picture: {px:?}"
    );
    assert!(px[0] < 20);
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The widescreen rule rendered offscreen (M-A lane L5): menu, loading, character creation and
//! the in-game HUD at window sizes other than 1024x768.
//!
//! Needs `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS`; skips without them. `SF_UI_OUT` names
//! the output directory; `SF_UI_SIZES` is a comma list such as `1920x1080,3840x2160`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_render::hud::{Rect, Surface};
use sf_ui::hud::{Hud, HudState};
use sf_ui::main_menu::{self, MainMenuOptions};
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{
    AbilityNames, AddOns, AssetLoader, CharCreate, DirSource, Viewport, CANVAS_HEIGHT, CANVAS_WIDTH,
};

fn dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("SF_UI_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("sf-ui-out"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sizes() -> Vec<(u32, u32)> {
    let text = std::env::var("SF_UI_SIZES").unwrap_or_else(|_| "1920x1080,3840x2160".to_string());
    text.split(',')
        .filter_map(|s| {
            let (w, h) = s.trim().split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .collect()
}

fn write(surface: Surface, stem: &str, size: (u32, u32)) {
    let path = out_dir().join(format!("{stem}_{}x{}.png", size.0, size.1));
    sf_render::write_png(&path, &surface.into_frame()).unwrap();
    eprintln!("wrote {}", path.display());
}

#[test]
fn the_screens_fill_widescreen_windows() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let addons = AddOns::detect(&install);
    assert_eq!(addons, AddOns::BOTH, "platinum.sem stands for both add-ons");
    let mut loader = AssetLoader::new(DirSource::new(&corpus));

    for size in sizes() {
        let (w, h) = size;
        let fonts = FontSet::load(&mut loader, h, &[6, 7]).unwrap();

        let menu =
            main_menu::build(&mut loader, &strings, addons, &MainMenuOptions::default()).unwrap();
        let (surface, report) = sf_ui::render_filling(&menu, &fonts, w, h).unwrap();
        assert!(report.missing_faces.is_empty());
        write(surface, "menu", size);

        let loading = sf_ui::loading::build(&mut loader, 0, "Initializing Platform").unwrap();
        let (surface, _) = sf_ui::render_filling(&loading, &fonts, w, h).unwrap();
        write(surface, "loading", size);

        let creator = CharCreate::new(
            &mut loader,
            &strings,
            AbilityNames::from_database(&db, LANGUAGE_ENGLISH),
            addons,
            40,
            Vec::new(),
            sf_ui::Campaign::OrderOfDawn,
        )
        .unwrap();
        let (surface, _) = sf_ui::render_filling(creator.screen(), &fonts, w, h).unwrap();
        write(surface, "charcreate", size);

        // The HUD still draws its canvas first; the viewport stretches it over the window.
        let canvas_fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7]).unwrap();
        let hud = Hud::build(&mut loader, &strings).unwrap();
        let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
        canvas.fill_rect(
            Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
            [40, 70, 45, 255],
        );
        let state = HudState {
            life: (180, 240),
            mana: (60, 120),
            hero_cell: None,
            name: "Hero".to_string(),
            ..HudState::default()
        };
        hud.draw(&mut canvas, &canvas_fonts, &state, None);
        write(Viewport::new(w, h).present(&canvas).unwrap(), "hud", size);
    }
}

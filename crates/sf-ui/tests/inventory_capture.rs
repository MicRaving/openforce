// SPDX-License-Identifier: GPL-3.0-or-later
//! The inventory panel rendered offscreen from the install (M-A L5). Skips without the install
//! and the unpacked art; `SF_UI_OUT` names the PNG directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_render::hud::Surface;
use sf_ui::hud::{Hud, HudState};
use sf_ui::inventory::{InventoryPanel, InventoryRow, InventoryView, PANEL_SIZE};
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{AssetLoader, DirSource, CANVAS_HEIGHT, CANVAS_WIDTH};

fn dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

#[test]
fn the_inventory_panel_draws_slots_names_and_the_purse() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        return;
    };
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7]).unwrap();
    let hud = Hud::build(&mut loader, &strings).unwrap();
    let panel = InventoryPanel::build(&mut loader).unwrap();
    assert_eq!(
        panel.frame_size(),
        PANEL_SIZE,
        "the frame is the size we place it at"
    );

    let rows = ["Iron Sword", "Healing Herb", "Wolf Pelt", "Rusty Dagger"]
        .iter()
        .enumerate()
        .map(|(i, n)| InventoryRow {
            slot: i as u16,
            name: n.to_string(),
            count: if i == 1 { 7 } else { 1 },
        })
        .collect();
    let view = InventoryView {
        rows,
        copper: 123_456,
    };
    let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
    canvas.fill([40, 70, 45, 255]);
    let state = HudState {
        life: (150, 200),
        mana: (80, 80),
        hero_cell: None,
        name: "Avatar".into(),
        ..HudState::default()
    };
    hud.draw(&mut canvas, &fonts, &state, None);
    panel.draw(&mut canvas, &fonts, &view);
    let out = std::env::var_os("SF_UI_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("sf-ui-out"));
    std::fs::create_dir_all(&out).unwrap();
    sf_render::write_png(&out.join("inventory.png"), &canvas.into_frame()).unwrap();
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The top bar's seven resource icons are cut-outs over the bar's art (UI-01-R25-icons25-1): the
//! shipped atlases hold them on opaque black, and after the bar's composition that ground shows
//! the bar's own art. Also: the HUD's art comes from the shipped `texture/` files only, never an
//! HD copy. Needs `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS`; skips without them.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use sf_data::Database;
use sf_render::hud::Surface;
use sf_ui::hud::{self, Hud, HudScene, HudState};
use sf_ui::skin::Skin;
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{AssetLoader, AssetSource, DirSource, UiScale, CANVAS_HEIGHT, CANVAS_WIDTH};

fn dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The corpus, with every path asked for written down.
struct Recorded(DirSource, Arc<Mutex<Vec<String>>>);

impl AssetSource for Recorded {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.1.lock().unwrap().push(path.to_string());
        self.0.read(path)
    }
}

#[test]
fn the_resource_icons_ground_shows_the_bars_art_after_the_composition() {
    let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut loader = AssetLoader::new(Recorded(DirSource::new(&corpus), Arc::clone(&asked)));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7, 8]).unwrap();
    let hud = Hud::build(&mut loader, &strings).unwrap();

    // No resources, so no amount is written over a slot.
    let mut composed = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
    hud.draw_scaled(
        &mut composed,
        &fonts,
        UiScale::IDENTITY,
        &HudState::default(),
        &HudScene::default(),
    );
    let mut bar = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
    hud.draw_backgrounds(&mut bar, UiScale::IDENTITY);

    for (i, mesh) in hud::RESOURCE_MESHES.iter().enumerate() {
        // The shipped picture at its own pixels: its corners and edges are the black ground.
        let mut shipped = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
        let (x0, y0) = (hud::RESOURCE_ICON_X[i], hud::RESOURCE_ICON_Y);
        Skin::load(&mut loader, mesh)
            .unwrap()
            .cropped()
            .draw(&mut shipped, x0, y0);
        let (w, h) = (
            hud::RESOURCE_ICON_SIZE.0 as i32,
            hud::RESOURCE_ICON_SIZE.1 as i32,
        );
        let (mut ground, mut black, mut art) = (0, 0, 0);
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let at = (x as u32, y as u32);
                let own = shipped.pixel(at.0, at.1).unwrap();
                let out = composed.pixel(at.0, at.1).unwrap();
                let behind = bar.pixel(at.0, at.1).unwrap();
                let dark = own[3] == 255 && own[..3].iter().all(|c| *c < 28);
                black += usize::from(dark);
                if dark && out == behind {
                    ground += 1;
                } else if !dark {
                    // The art itself is drawn as shipped.
                    assert_eq!(out, own, "{mesh} at ({x}, {y}): the art changed");
                    art += 1;
                }
            }
        }
        // The icon's four corner texels that are ground show the bar.
        let mut corners = 0;
        for (x, y) in [
            (x0, y0),
            (x0 + w - 1, y0),
            (x0, y0 + h - 1),
            (x0 + w - 1, y0 + h - 1),
        ] {
            let own = shipped.pixel(x as u32, y as u32).unwrap();
            if own[..3].iter().all(|c| *c < 28) {
                corners += 1;
                assert_eq!(
                    composed.pixel(x as u32, y as u32),
                    bar.pixel(x as u32, y as u32),
                    "{mesh}: the corner ({x}, {y}) is a black box over the bar"
                );
            }
        }
        assert!(corners >= 2, "{mesh}: {corners} black corners");
        // Nearly all of the black is ground (the rest is black art inside the picture).
        assert!(
            ground >= 55 && ground * 10 >= black * 9,
            "{mesh}: {ground} of {black} black texels show the bar"
        );
        assert!(art >= 130, "{mesh}: only {art} texels of art are left");
    }

    // The HUD asks for the shipped files only: no HD pack can change these pictures.
    let asked = asked.lock().unwrap();
    assert!(asked.iter().any(|p| p == "texture/ui_btn11.dds"));
    assert!(asked
        .iter()
        .all(|p| !p.starts_with("textures") && !p.ends_with(".ktx2")));
}

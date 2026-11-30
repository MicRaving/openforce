// SPDX-License-Identifier: GPL-3.0-or-later
//! The bottom panel's two windows fill their frames exactly (round 43, the owner's finding: the
//! minimap and the unit portrait had moved down again, leaving empty space inside their frames).
//!
//! The frame art draws each window as a flat translucent fill inside a gold border. The test
//! measures that fill from the art ([`sf_ui::frame_fit::window_rect`]) at 1280x720, 1920x1080 and
//! 2560x1440 (and the 1024 x 768 canvas), checks the HUD's rectangle for the element against it,
//! and then draws the whole HUD over a magenta backdrop and checks the frame edges pixel by
//! pixel: the content runs up to the fill's edge on every side and the frame's own border shows
//! just outside it.
//!
//! Needs `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS`; skips without them. `SF_UI_OUT` names the
//! folder for the PNGs.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_render::hud::Surface;
use sf_ui::frame_fit::window_rect;
use sf_ui::hud::{self, scaled_rect, Hud, HudScene, HudState};
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{AssetLoader, DirSource, UiScale};

const SIZES: [(u32, u32); 4] = [(1024, 768), (1280, 720), (1920, 1080), (2560, 1440)];
const MAGENTA: [u8; 4] = [255, 0, 255, 255];
/// The pixels along one edge: (just inside the element, just outside it).
type Pairs = Vec<([u8; 4], [u8; 4])>;

struct Rig {
    hud: Hud,
    loader: AssetLoader,
}

fn rig() -> Option<Rig> {
    let dir = |n: &str| {
        std::env::var_os(n)
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    };
    let (install, corpus) = (dir("SPELLFORCE_INSTALL")?, dir("SPELLFORCE_CORPUS")?);
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let mut hud = Hud::build(&mut loader, &strings).unwrap();
    let n = 128usize;
    let water: Vec<bool> = (0..n * n)
        .map(|i| (40..60).contains(&(i % n)) && (40..60).contains(&(i / n)))
        .collect();
    hud.set_minimap(sf_ui::MinimapView::build(&sf_ui::MinimapInputs {
        side: 128,
        colour: Some(&vec![[70, 120, 50]; n * n]),
        heights: &vec![0; n * n],
        water: &water,
        playable: &vec![true; n * n],
    }));
    Some(Rig { hud, loader })
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("SF_UI_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("sf-ui-out"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The window fill of the art, in pixels, found from a seed inside each window.
fn measured(hud: &Hud, w: u32, h: u32) -> [(u32, u32, u32, u32); 2] {
    let mut art = Surface::new(w, h).unwrap();
    hud.draw_backgrounds(&mut art, UiScale::filling(w, h));
    let seed = |x: i32, y: i32| {
        let s = UiScale::filling(w, h);
        (
            u32::try_from(s.x(x)).unwrap(),
            u32::try_from(s.y(y)).unwrap(),
        )
    };
    [seed(90, 680), seed(940, 680)]
        .map(|s| window_rect(&art, s).expect("the window fill is a rectangle"))
}

#[test]
fn the_elements_rects_are_the_frames_inner_rects_at_every_size() {
    let Some(mut r) = rig() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    for dialog in [false, true] {
        r.hud.set_dialog(dialog);
        for (w, h) in SIZES {
            let scale = UiScale::filling(w, h);
            let found = measured(&r.hud, w, h);
            // The dialog's art frames the same detail square; its right square is the speaker's,
            // not the minimap's, and keeps the holder rectangle.
            let windows: &[(&str, hud::FrameWindow, hud::Area)] = if dialog {
                &[("detail", hud::FrameWindow::Detail, hud::DETAIL_WINDOW)]
            } else {
                &[
                    ("detail", hud::FrameWindow::Detail, hud::DETAIL_WINDOW),
                    ("minimap", hud::FrameWindow::Minimap, hud::MINIMAP_MAP),
                ]
            };
            for ((name, which, canvas), frame) in windows.iter().zip(found) {
                // The rectangle the HUD places the element in is the frame's fill, to the pixel.
                let placed = r.hud.window_px(*which, scale);
                assert_eq!(
                    placed,
                    (frame.0 as i32, frame.1 as i32, frame.2, frame.3),
                    "{name} at {w}x{h} (dialog {dialog})"
                );
                // The canvas rectangle (the hit tests' and the fallback) is that fill within the
                // sub-pixel the art's soft edge hides: 2 device pixels at 2560 wide.
                let stand_in = scaled_rect(*canvas, scale);
                let near = |a: i32, b: i32| (a - b).abs() <= 2;
                assert!(
                    near(stand_in.0, placed.0)
                        && near(stand_in.1, placed.1)
                        && near(stand_in.0 + stand_in.2 as i32, placed.0 + placed.2 as i32)
                        && near(stand_in.1 + stand_in.3 as i32, placed.1 + placed.3 as i32),
                    "{name} canvas rect {stand_in:?} drifts from the frame {placed:?} at {w}x{h}"
                );
            }
        }
    }
}
#[test]
fn the_content_fills_the_frames_down_to_the_border_at_every_size() {
    let Some(mut r) = rig() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let out = out_dir();
    for (w, h) in SIZES {
        let scale = UiScale::filling(w, h);
        let fonts = FontSet::load(&mut r.loader, h, &[6, 7, 8]).unwrap();
        let mut canvas = Surface::new(w, h).unwrap();
        canvas.fill_rect(sf_render::hud::Rect::new(0, 0, w, h), MAGENTA);
        // Nothing selected: the detail window is its plain black square.
        let state = HudState {
            nothing_selected: true,
            ..HudState::default()
        };
        r.hud
            .draw_scaled(&mut canvas, &fonts, scale, &state, &HudScene::default());
        sf_render::write_png(
            &out.join(format!("hud_frames_{w}x{h}.png")),
            &canvas.clone().into_frame(),
        )
        .unwrap();
        for (name, which) in [
            ("detail", hud::FrameWindow::Detail),
            ("minimap", hud::FrameWindow::Minimap),
        ] {
            let (x, y, rw, rh) = r.hud.window_px(which, scale);
            let (x1, y1) = (x + rw as i32 - 1, y + rh as i32 - 1);
            let px = |x: i32, y: i32| canvas.pixel(x as u32, y as u32).unwrap();
            // Each side: the content's first line is one flat colour, with no backdrop showing
            // through, and the frame's own pixels lie just outside it.
            let sides: [(&str, Pairs); 4] = [
                (
                    "left",
                    (y + 2..y1 - 1).map(|j| (px(x, j), px(x - 1, j))).collect(),
                ),
                (
                    "right",
                    (y + 2..y1 - 1)
                        .map(|j| (px(x1, j), px(x1 + 1, j)))
                        .collect(),
                ),
                (
                    "top",
                    (x + 2..x1 - 1).map(|i| (px(i, y), px(i, y - 1))).collect(),
                ),
                (
                    "bottom",
                    (x + 2..x1 - 1)
                        .map(|i| (px(i, y1), px(i, y1 + 1)))
                        .collect(),
                ),
            ];
            for (side, pairs) in sides {
                // The minimap's raster is not one flat colour (its lake): compare to the
                // backdrop, not to one value, and require the outside not to be content.
                let backdrop_inside = pairs.iter().filter(|(a, _)| *a == MAGENTA).count();
                assert_eq!(
                    backdrop_inside, 0,
                    "{name} {side} at {w}x{h}: the backdrop shows inside the element's edge"
                );
                let frame_outside = pairs
                    .iter()
                    .filter(|(a, b)| b != a && *b != MAGENTA)
                    .count();
                assert!(
                    frame_outside * 100 >= pairs.len() * 97,
                    "{name} {side} at {w}x{h}: the frame's border does not start right outside \
                     the element ({frame_outside} of {} pixels)",
                    pairs.len()
                );
            }
        }
    }
}

/// The minimap's view mark: its repaint clip is built from the box `Hud::minimap_mark_box`
/// returns, so that box must cover every pixel the mark changes on the minimap (perf-r48). It is
/// measured in the rectangle the mark is drawn in ([`Hud::window_px`]), not in the grown zone a
/// repaint is clipped to: the zone's box cut the mark's pixels at the map's right and bottom
/// edges, leaving the old mark when a repaint only moved it.
#[test]
fn the_minimap_mark_box_covers_the_drawn_mark() {
    let Some(mut r) = rig() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let (w, h) = (1280u32, 720u32);
    let scale = UiScale::filling(w, h);
    let fonts = FontSet::load(&mut r.loader, h, &[6, 7, 8]).unwrap();
    let draw = |mark: Option<sf_ui::CameraMark>| {
        let mut canvas = Surface::new(w, h).unwrap();
        let state = HudState {
            camera: mark,
            ..HudState::default()
        };
        r.hud
            .draw_scaled(&mut canvas, &fonts, scale, &state, &HudScene::default());
        canvas
    };
    let plain = draw(None);
    for (cx, cy) in [(64u16, 64u16), (2, 2), (125, 125), (64, 2), (2, 125)] {
        let mark = sf_ui::CameraMark::north_at(cx, cy);
        let marked = draw(Some(mark));
        let box_ = r
            .hud
            .minimap_mark_box(scale, mark)
            .expect("the mark has a box");
        let bx1 = box_.x + i32::try_from(box_.w).unwrap_or(0);
        let by1 = box_.y + i32::try_from(box_.h).unwrap_or(0);
        let mut changed = 0;
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                if plain.pixel(x as u32, y as u32) != marked.pixel(x as u32, y as u32) {
                    changed += 1;
                    assert!(
                        x >= box_.x && y >= box_.y && x < bx1 && y < by1,
                        "the mark at {cx},{cy} changes ({x},{y}), outside its box {box_:?}"
                    );
                }
            }
        }
        assert!(changed > 0, "the mark at {cx},{cy} changed nothing");
    }
}

/// The owner's round-43 finding 4: the level row and the experience bar belong to the avatar's
/// portrait alone; a unit's portrait runs to the frame's bottom edge without them.
#[test]
fn only_the_avatar_shows_the_level_and_the_experience_bar() {
    let Some(mut r) = rig() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let (w, h) = (1280, 720);
    let scale = UiScale::filling(w, h);
    let fonts = FontSet::load(&mut r.loader, h, &[6, 7, 8]).unwrap();
    let state = |unit_selected: bool| HudState {
        level: 7,
        xp: Some((40, 100)),
        name: "Somebody".into(),
        unit_selected,
        ..HudState::default()
    };
    let bar_rows = |unit_selected: bool| {
        let mut canvas = Surface::new(w, h).unwrap();
        canvas.fill_rect(sf_render::hud::Rect::new(0, 0, w, h), MAGENTA);
        r.hud.draw_scaled(
            &mut canvas,
            &fonts,
            scale,
            &state(unit_selected),
            &HudScene::default(),
        );
        // The experience frame lies over the window's last rows (canvas y 745..763, x 0..173):
        // count the pixels there that are not the window's plain black.
        let (x0, x1) = (scale.x(8), scale.x(165));
        let (y0, y1) = (scale.y(746), scale.y(762));
        let mut lit = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                if canvas.pixel(x as u32, y as u32).unwrap() != [0, 0, 0, 255] {
                    lit += 1;
                }
            }
        }
        lit
    };
    assert!(
        bar_rows(false) > 2000,
        "the avatar's portrait carries the experience bar and the level"
    );
    assert_eq!(
        bar_rows(true),
        0,
        "a unit's portrait is plain to the frame's bottom edge"
    );
}

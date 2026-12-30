// SPDX-License-Identifier: GPL-3.0-or-later
//! The main menu rendered offscreen from the install (M-A lane L5).
//!
//! Needs the install (`SPELLFORCE_INSTALL`, for `data\GameData.cff` and the add-on markers) and
//! the unpacked art (`SPELLFORCE_CORPUS`); every test **skips** when either is absent, because
//! the game's data is never committed. `SF_UI_OUT` names the directory the PNGs are written to
//! (default: the system temp directory).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_data::Database;
use sf_render::hud::Rect;
use sf_ui::main_menu::{self, MainMenuOptions};
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::widget::Widget;
use sf_ui::{AddOns, AssetLoader, DirSource, MenuAction, Screen, CANVAS_HEIGHT, CANVAS_WIDTH};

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

struct World {
    loader: AssetLoader,
    strings: UiStrings,
    fonts: FontSet,
}

fn world(env: &Env) -> World {
    let db = Database::load(&env.install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&env.corpus));
    let fonts = FontSet::load(&mut loader, CANVAS_HEIGHT, &[6, 7]).unwrap();
    World {
        loader,
        strings,
        fonts,
    }
}

fn menu(w: &mut World, addons: AddOns) -> Screen<MenuAction> {
    main_menu::build(
        &mut w.loader,
        &w.strings,
        addons,
        &MainMenuOptions::default(),
    )
    .unwrap()
}

fn button_rects(screen: &Screen<MenuAction>) -> Vec<(u32, Rect)> {
    screen.buttons().map(|b| (b.tag, b.rect)).collect()
}

#[test]
fn captions_come_from_the_install_text_tables() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let w = world(&env);
    // UI-01-40 test vectors (English).
    assert_eq!(w.strings.get(0x1979), "Campaign");
    assert_eq!(w.strings.get(0x197A), "Multiplayer");
    assert_eq!(w.strings.get(0x197B), "Options");
    assert_eq!(w.strings.get(0x1B6E), "Credits");
    assert_eq!(w.strings.get(0x1166), "Exit");
    assert_eq!(w.strings.get(0x1BC0), "Free game mode");
    // The other two captions and the hint resolve to real text, not the engine's miss literal.
    for id in [0x1BBF, 0x1CB8, 0x1D8D] {
        let text = w.strings.get(id);
        assert!(!text.contains("<has no entry>"), "{id:#x}: {text}");
    }
}

#[test]
fn the_installed_main_menu_renders_with_its_layout_and_art() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut w = world(&env);
    let detected = AddOns::detect(&env.install);
    eprintln!("detected add-ons: {detected:?}");
    let screen = menu(&mut w, detected);

    // Layout: the created buttons are 227x36 at x = 109, y = 140 + 44 k.
    let rects = button_rects(&screen);
    let expected = main_menu::plan(detected);
    assert_eq!(rects.len(), expected.len());
    for (k, ((tag, rect), plan)) in rects.iter().zip(&expected).enumerate() {
        assert_eq!(*tag, u32::from(plan.tag));
        assert_eq!(
            *rect,
            Rect::new(109, 140 + 44 * i32::try_from(k).unwrap(), 227, 36)
        );
    }
    // Captions resolved from the install's tables.
    let first = screen.button_by_tag(0).unwrap();
    assert_eq!(first.caption, "CAMPAIGN");
    assert!(screen
        .buttons()
        .all(|b| !b.caption.contains("<has no entry>")));
    assert_eq!(screen.button_by_tag(7).unwrap().caption, "EXIT");

    // Every skin found its texture.
    for widget in screen.widgets() {
        match widget {
            Widget::Image(i) => assert!(i.skin.missing_textures().is_empty()),
            Widget::Stretched(i) => assert!(i.skin.missing_textures().is_empty()),
            Widget::Nine(i, _) => assert!(i.skin.missing_textures().is_empty()),
            Widget::Fill(_) => {}
            Widget::Button(b) => {
                assert!(b.skins.normal.missing_textures().is_empty());
                assert_eq!(b.skins.normal.size(), (227, 36));
                assert_eq!(b.skins.pressed.size(), (227, 36));
                assert_eq!(b.skins.disabled.size(), (227, 36));
            }
            Widget::Label(_) => {}
        }
    }

    // Draw it, with and without the fonts: the difference is the captions and nothing else.
    let (with_text, report) = sf_ui::render_canvas(&screen, &w.fonts).unwrap();
    let (without_text, bare) = sf_ui::render_canvas(&screen, &FontSet::new()).unwrap();
    assert_eq!(with_text.width(), 1024);
    assert_eq!(with_text.height(), 768);
    assert!(report.missing_faces.is_empty(), "{report:?}");
    assert!(report.glyph_texels > 100, "{report:?}");
    assert_eq!(bare.glyph_texels, 0);
    assert_eq!(bare.missing_faces, vec![7]);
    // The background: 1024 x 741 picture texels (the bottom 27-px strip is atlas filler,
    // UI-01-03), plus the button skins on top.
    assert!(report.skin_texels >= 1024 * 741, "{report:?}");

    let mut diff_outside_buttons = 0u64;
    let mut diff_in_first = 0u64;
    for y in 0..CANVAS_HEIGHT {
        for x in 0..CANVAS_WIDTH {
            if with_text.pixel(x, y) == without_text.pixel(x, y) {
                continue;
            }
            if first.rect.contains(x, y) {
                diff_in_first += 1;
            }
            if !rects.iter().any(|(_, r)| r.contains(x, y)) {
                diff_outside_buttons += 1;
            }
        }
    }
    assert!(
        diff_in_first > 50,
        "the first caption has ink: {diff_in_first}"
    );
    assert_eq!(
        diff_outside_buttons, 0,
        "captions stay inside their buttons"
    );

    // The picture itself is drawn: the screen is not black where the art is.
    let lit = (0..CANVAS_HEIGHT)
        .step_by(8)
        .flat_map(|y| (0..CANVAS_WIDTH).step_by(8).map(move |x| (x, y)))
        .filter(|(x, y)| {
            with_text
                .pixel(*x, *y)
                .is_some_and(|p| p[0] > 8 || p[1] > 8 || p[2] > 8)
        })
        .count();
    assert!(lit > 3000, "{lit} lit samples");

    let png = out_dir().join("main_menu.png");
    sf_ui::render_png(&screen, &w.fonts, &png).unwrap();
    assert!(png.is_file());
    eprintln!("wrote {}", png.display());
}

#[test]
fn both_expansions_show_all_eight_buttons_and_the_phoenix_picture() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut w = world(&env);
    let mut screen = menu(&mut w, AddOns::BOTH);
    let rects = button_rects(&screen);
    let ys: Vec<i32> = rects.iter().map(|(_, r)| r.y).collect();
    assert_eq!(ys, vec![140, 184, 228, 272, 316, 360, 404, 448]);
    assert_eq!(
        screen.button_by_tag(2).unwrap().caption,
        w.strings.get(0x1CB8).to_uppercase()
    );
    assert_eq!(screen.button_by_tag(3).unwrap().caption, "FREE GAME MODE");

    // Clicking the centre of each button yields its action.
    for (tag, rect) in &rects {
        let cx = rect.x + 100;
        let cy = rect.y + 18;
        let action = screen.click(cx, cy);
        assert_eq!(
            action,
            MenuAction::from_tag(u8::try_from(*tag).unwrap()),
            "tag {tag}"
        );
    }
    // The gap between two buttons is not a button.
    assert_eq!(screen.click(200, 140 + 36 + 2), None);

    let png = out_dir().join("main_menu_both_addons.png");
    sf_ui::render_png(&screen, &w.fonts, &png).unwrap();

    // The picture differs per expansion (three different meshes).
    let (a, _) = sf_ui::render_canvas(&menu(&mut w, AddOns::NONE), &FontSet::new()).unwrap();
    let (b, _) = sf_ui::render_canvas(&menu(&mut w, AddOns::BOTH), &FontSet::new()).unwrap();
    assert_ne!(a, b);
    // The base game has five buttons.
    assert_eq!(menu(&mut w, AddOns::NONE).buttons().count(), 5);
}

#[test]
fn the_aryn_button_is_disabled_with_the_installed_hint_when_only_phoenix_is_present() {
    let Some(env) = env() else {
        eprintln!("skip: no install/corpus");
        return;
    };
    let mut w = world(&env);
    let only2 = AddOns {
        addon1: false,
        addon2: true,
    };
    let mut screen = menu(&mut w, only2);
    let aryn = screen.button_by_tag(1).unwrap().clone();
    assert!(!aryn.enabled);
    let hint = aryn.hint.clone().unwrap();
    assert!(hint.contains("Breath of Winter"), "{hint}");
    assert_eq!(screen.click(aryn.rect.x + 5, aryn.rect.y + 5), None);
    screen.pointer_move(aryn.rect.x + 5, aryn.rect.y + 5);
    assert_eq!(screen.hover_hint(), Some(hint.as_str()));
}

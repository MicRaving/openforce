// SPDX-License-Identifier: GPL-3.0-or-later
//! The top bar's portrait buttons (UI-01-139a): a selected hero, avatar or control group has no
//! lasting frame; only a held button changes (the engine's pressed state, 0x0091D5F0), and its
//! `_selected` face is the pressed one while its figures are the selection (0x009E4AA0).
//!
//! Needs `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS`; skips without them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;

use sf_data::Database;
use sf_render::hud::Surface;
use sf_ui::hud::{self, Area, HeroButton, Hud, HudAction, HudScene, HudState};
use sf_ui::text::{FontSet, UiStrings, LANGUAGE_ENGLISH};
use sf_ui::{AssetLoader, DirSource, UiScale};

fn rig() -> Option<(Hud, FontSet)> {
    let dir = |n: &str| {
        std::env::var_os(n)
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    };
    let (install, corpus) = (dir("SPELLFORCE_INSTALL")?, dir("SPELLFORCE_CORPUS")?);
    let db = Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let strings = UiStrings::from_database(&db, LANGUAGE_ENGLISH);
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let hud = Hud::build(&mut loader, &strings).unwrap();
    let fonts = FontSet::load(&mut loader, 768, &[6, 7, 8]).unwrap();
    Some((hud, fonts))
}

/// The pixels of `area` (canvas = surface at 1024 x 768) of the whole HUD drawn now.
fn pixels(hud: &Hud, fonts: &FontSet, state: &HudState, area: Area) -> Vec<[u8; 4]> {
    let mut surface = Surface::new(1024, 768).unwrap();
    hud.draw_scaled(
        &mut surface,
        fonts,
        UiScale::filling(1024, 768),
        state,
        &HudScene::default(),
    );
    let (x, y, w, h) = area;
    (0..h)
        .flat_map(|row| (0..w).map(move |col| (x as u32 + col, y as u32 + row)))
        .map(|(px, py)| surface.pixel(px, py).unwrap())
        .collect()
}

fn centre(area: Area) -> (i32, i32) {
    (area.0 + area.2 as i32 / 2, area.1 + area.3 as i32 / 2)
}

fn hero(selected: bool) -> [Option<HeroButton>; hud::HERO_BUTTONS] {
    let mut buttons: [Option<HeroButton>; hud::HERO_BUTTONS] = Default::default();
    buttons[0] = Some(HeroButton {
        name: "Hero".into(),
        level: 1,
        life: (10, 10),
        mana: (10, 10),
        selected,
        dead: false,
    });
    buttons
}

/// The button's picture without the press, held, and after the release; the pointer is moved
/// away again each time so no hover is left.
fn press_cycle(
    hud: &mut Hud,
    fonts: &FontSet,
    state: &HudState,
    area: Area,
) -> (Vec<[u8; 4]>, Vec<[u8; 4]>, Option<HudAction>) {
    hud.pointer_move(-1, -1);
    let idle = pixels(hud, fonts, state, area);
    let (x, y) = centre(area);
    hud.pointer_move(x, y);
    hud.pointer_down(x, y);
    let held = pixels(hud, fonts, state, area);
    // Dragged off: the press does not show.
    hud.pointer_move(500, 400);
    assert_eq!(pixels(hud, fonts, state, area), idle, "dragged off");
    hud.pointer_move(x, y);
    let action = hud.pointer_up(x, y);
    hud.pointer_move(-1, -1);
    assert_eq!(pixels(hud, fonts, state, area), idle, "after the release");
    (idle, held, action)
}

#[test]
fn a_selected_hero_has_no_frame_and_a_held_button_shows_the_pressed_face() {
    let Some((mut hud, fonts)) = rig() else {
        return;
    };
    let state = HudState::default();
    let slot = hud::hero_slot(0);
    let area: Area = (slot.0, slot.1, 43, 52);
    hud.set_hero_buttons(hero(false));
    let (idle, held, action) = press_cycle(&mut hud, &fonts, &state, area);
    assert_eq!(action, Some(HudAction::HeroSlot(0)));
    assert_ne!(held, idle, "the held button differs");
    hud.set_hero_buttons(hero(true));
    let (idle_selected, held_selected, _) = press_cycle(&mut hud, &fonts, &state, area);
    assert_eq!(idle_selected, idle, "no lasting frame on a selected hero");
    assert_ne!(held_selected, held, "the selected face is the pressed one");
}

#[test]
fn a_selected_control_group_has_no_frame_and_shows_it_while_held() {
    let Some((mut hud, fonts)) = rig() else {
        return;
    };
    let mut groups = [None; hud::CONTROL_GROUPS];
    groups[0] = Some(3);
    let area = hud::control_group_button(0);
    let mut shots = Vec::new();
    for active in [false, true] {
        let mut flags = [false; hud::CONTROL_GROUPS];
        flags[0] = active;
        hud.set_control_groups(groups, flags);
        let state = HudState {
            control_groups: groups,
            control_group_active: flags,
            ..HudState::default()
        };
        shots.push(press_cycle(&mut hud, &fonts, &state, area));
    }
    assert_eq!(shots[0].2, Some(HudAction::GroupSelect(0)));
    assert_eq!(
        shots[0].0, shots[1].0,
        "no lasting frame on the selected group"
    );
    assert_ne!(shots[0].1, shots[0].0, "the held button differs");
    assert_ne!(
        shots[1].1, shots[0].1,
        "the selected face is the pressed one"
    );
}

#[test]
fn the_held_avatar_button_follows_whether_the_avatar_is_selected() {
    let Some((mut hud, fonts)) = rig() else {
        return;
    };
    let state = HudState::default();
    let area = hud::button_areas()
        .into_iter()
        .find(|(a, _)| *a == HudAction::Avatar)
        .map(|(_, area)| area)
        .unwrap();
    let (idle, held, action) = press_cycle(&mut hud, &fonts, &state, area);
    assert_eq!(action, Some(HudAction::Avatar));
    assert_ne!(held, idle);
    hud.set_avatar_selected(true);
    let (idle_selected, held_selected, _) = press_cycle(&mut hud, &fonts, &state, area);
    assert_eq!(idle_selected, idle);
    assert_ne!(held_selected, held);
}

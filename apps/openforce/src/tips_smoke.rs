// SPDX-License-Identifier: GPL-3.0-or-later
//! The tooltip captures of the smoke (`--charwin`, UI-01-44): the pointer over a spell button, the
//! avatar, a bar, a resource, the clock, the menu, the minimap, a monster, the pages of the
//! character window.

use super::*;
use sf_ui::hud;

/// A capture: its file, the window page (inventory open) and the pointer in canvas pixels.
type Spot<'a> = (&'a str, Option<sf_ui::Page>, Option<(i32, i32)>);

impl Shell {
    /// Capture a tooltip over each element in `spots` (canvas pixels) at the window size, setting
    /// the window page first when one is given. Appends the PNG paths to `shots`.
    pub(super) fn smoke_tip_shots(
        &mut self,
        root: &Path,
        (w, h): (u32, u32),
        shots: &mut Vec<String>,
    ) {
        let Some(game) = self.game.as_deref_mut() else {
            return;
        };
        let canvas_to_window = |x: i32, y: i32| {
            (
                x as f32 * w as f32 / sf_ui::CANVAS_WIDTH as f32,
                y as f32 * h as f32 / sf_ui::CANVAS_HEIGHT as f32,
            )
        };
        let centre = |a: hud::Area| (a.0 + a.2 as i32 / 2, a.1 + a.3 as i32 / 2);
        let button = |action: sf_ui::HudAction| {
            hud::button_areas()
                .into_iter()
                .find(|(a, _)| *a == action)
                .map(|(_, area)| centre(area))
        };
        let win = |x: i32, y: i32| {
            (
                sf_ui::questbook::WINDOW_POS.0 + x,
                sf_ui::questbook::WINDOW_POS.1 + y,
            )
        };
        let toggle = |page: sf_ui::Page| centre(sf_ui::questbook::toggle_area(page));
        // (file, window page when the inventory is open, pointer in canvas pixels)
        let spots: Vec<Spot> = vec![
            (
                "tip_hud_spell.png",
                None,
                button(sf_ui::HudAction::Command(0)),
            ),
            ("tip_hud_avatar.png", None, Some(centre(hud::AVATAR_BUTTON))),
            ("tip_hud_life.png", None, Some(centre(hud::AVATAR_LIFE))),
            ("tip_hud_mana.png", None, Some(centre(hud::AVATAR_MANA))),
            (
                "tip_hud_resource.png",
                None,
                Some((hud::RESOURCE_ICON_X[0] + 10, hud::RESOURCE_ICON_Y + 8)),
            ),
            ("tip_hud_clock.png", None, Some(centre(hud::CLOCK))),
            ("tip_hud_menu.png", None, Some(centre(hud::OPTIONS_BUTTON))),
            (
                "tip_hud_minimap.png",
                None,
                Some(centre(hud::MINIMAP_HOLDER)),
            ),
            (
                "tip_hud_monument.png",
                None,
                button(sf_ui::HudAction::Monument),
            ),
            ("tip_hud_xp.png", None, Some((90, hud::XP_FRAME.1 + 9))),
            ("tip_hud_detail.png", None, Some(centre(hud::DETAIL_WINDOW))),
            (
                "tip_win_book_spell.png",
                Some(sf_ui::Page::Spellbook),
                Some(centre(sf_ui::charwin::book_area(0))),
            ),
            (
                "tip_win_book_empty.png",
                Some(sf_ui::Page::Spellbook),
                Some(centre(sf_ui::charwin::book_area(23))),
            ),
            (
                "tip_win_toggle_runes.png",
                Some(sf_ui::Page::Equipment),
                Some(toggle(sf_ui::Page::Runeboard)),
            ),
            (
                "tip_win_close.png",
                Some(sf_ui::Page::Equipment),
                Some(centre(sf_ui::questbook::CLOSE_AREA)),
            ),
            (
                "tip_win_doll_head.png",
                Some(sf_ui::Page::Equipment),
                sf_ui::charwin::doll_area(4).map(centre),
            ),
            (
                "tip_win_stat_strength.png",
                Some(sf_ui::Page::CharInfo),
                Some(win(410, 130)),
            ),
            (
                "tip_win_resist_fire.png",
                Some(sf_ui::Page::CharInfo),
                Some(win(410, 246)),
            ),
            (
                "tip_win_ability.png",
                Some(sf_ui::Page::CharInfo),
                Some(win(150, 130)),
            ),
            (
                "tip_win_plan_slot.png",
                Some(sf_ui::Page::Plans),
                Some(win(361 + 29, 93 + 29)),
            ),
            (
                "tip_win_rune_slot.png",
                Some(sf_ui::Page::Runeboard),
                Some(win(341 + 185, 52 + 56)),
            ),
        ];
        for (name, page, at) in spots {
            let Some(ui) = game.ui_mut() else {
                return;
            };
            match page {
                Some(p) => {
                    if !ui.inventory_open() {
                        ui.toggle_inventory();
                    }
                    ui.set_window_page(p);
                }
                None => {
                    if ui.inventory_open() {
                        ui.toggle_inventory();
                    }
                }
            }
            ui.pointer_move((w, h), at.map(|(x, y)| canvas_to_window(x, y)));
            let frame = game.offscreen(w, h).ok().flatten();
            let path = root.join(name);
            if game.capture_window_png(frame, w, h, false, &path).is_ok() {
                shots.push(path.display().to_string());
            }
        }
        // A monster under the pointer: the 3D view's tooltip is set by the live frame; the
        // capture sets it the same way for the figure nearest the hero.
        let hero = game.hero();
        let near = game
            .world_ref()
            .figure(hero)
            .map(|h| h.cell)
            .and_then(|at| {
                game.world_ref()
                    .figures()
                    .filter(|(i, f)| *i != hero && !f.is_free())
                    .min_by_key(|(i, f)| (sf_game::path::heuristic(f.cell, at), *i))
                    .map(|(i, _)| i)
            });
        let tip = near.and_then(|slot| {
            game.ui()
                .and_then(|ui| ui.figure_tip(game.world_ref(), slot, hero))
        });
        if let Some(ui) = game.ui_mut() {
            if ui.inventory_open() {
                ui.toggle_inventory();
            }
            ui.set_world_tip(tip);
            ui.pointer_move((w, h), Some(canvas_to_window(520, 300)));
        }
        let frame = game.offscreen(w, h).ok().flatten();
        let path = root.join("tip_world_monster.png");
        if game.capture_window_png(frame, w, h, false, &path).is_ok() {
            shots.push(path.display().to_string());
        }
        if let Some(ui) = game.ui_mut() {
            ui.set_world_tip(None);
            ui.pointer_move((w, h), None);
        }
    }
}

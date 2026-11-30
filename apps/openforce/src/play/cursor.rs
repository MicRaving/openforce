// SPDX-License-Identifier: GPL-3.0-or-later
//! The context cursor (`UI-01-35`, `INPUT-01-24`): which of the shipped cursors the game shows,
//! picked per frame the way the engine's tools pick it. Every tool is a scroll tool underneath,
//! and the scroll tool's update (0x00A35970) chooses among three names: the scroll cursor while
//! a right-button drag scrolls, the rotate cursor while one turns the view, else the tool's own
//! pair (idle name, name while a button is down).

use super::*;

impl Game {
    /// The cursor the window shows now. A camera drag that has moved shows the scroll or the
    /// rotate cursor over everything; then the build tool and the cast tool own the pointer
    /// while they are active; over the HUD the control's state decides; elsewhere the select
    /// tool's pointer.
    pub(super) fn context_cursor(&self, viewport: (u32, u32)) -> Option<sf_ui::GameCursor> {
        // The camera drag (0x00A35970): once the mouse has moved with the scroll flag set the
        // scroll cursor shows, with the rotate flag the rotate cursor; the middle button sets
        // the rotate state at the press. Every tool's own cursor gives way to it.
        if self.middle_down {
            return Some(sf_ui::GameCursor::Rotate);
        }
        if let Some(press) = self.right.filter(|press| press.moved) {
            match press.mode {
                Some(RightUse::Scroll) => return Some(sf_ui::GameCursor::Scroll),
                Some(RightUse::Look) => return Some(sf_ui::GameCursor::Rotate),
                None => {}
            }
        }
        let ui = self.ui.as_ref()?;
        // The rally tool (0x00A37920): the enabled pointer over a cell that takes the rally
        // point (an own monument's cell plus a destination in its sector), else the disabled one.
        if let Some(object) = self.rts.rally {
            let valid = self.cursor.is_some_and(|at| {
                self.cell_under(at, viewport)
                    .is_some_and(|cell| self.world.rally_allowed(self.player(), object, cell))
            });
            return Some(sf_ui::GameCursor::SetRallyPoint { valid });
        }
        // The build placement (the build tool, 0x00A370B0): the site the preview stood on this
        // frame says whether the building fits there.
        if self.rts.placing.is_some() {
            return Some(sf_ui::GameCursor::BuildHouse {
                valid: self.rts.preview.at.is_some_and(|(_, fits)| fits),
            });
        }
        // The cast tool (0x00A377D0): the valid-target pointer over a figure the cast test
        // takes, else the cast pointer. The engine names no cursor for a spell that is still
        // recharging (`norecastspell` is in the table, in no code), so none shows.
        if let Some(spell) = self.armed {
            // The test runs for the armed caster (a quick-bar hero column's own hero, else the
            // avatar). A position spell tests the ground cell under the pointer (0x00A377D0's
            // kind-4/5 arm -> 0x00A37C20), a figure spell the figure under it (0x00A37AD0).
            let caster = self.armed_caster.unwrap_or(self.hero);
            let valid = match self.cursor.and_then(|at| self.figure_under(at, viewport)) {
                Some(target) => self.cast_allowed(caster, spell, target),
                None => self
                    .cursor
                    .and_then(|at| self.cell_under(at, viewport))
                    .is_some_and(|cell| self.cast_allowed_at(caster, spell, cell)),
            };
            return Some(if valid {
                sf_ui::GameCursor::CastSpellValid
            } else {
                sf_ui::GameCursor::CastSpell
            });
        }
        // Over the HUD: the control's state (0x00912C70).
        if ui.pointer_over_ui() {
            return Some(if ui.hovered_disabled() {
                sf_ui::GameCursor::Disabled
            } else {
                sf_ui::GameCursor::Enabled
            });
        }
        // The world: the select tool's pointer, nothing else. v1.66 names no other picture for a
        // target under the pointer (the exe carries no `target`/`axe`/`pickaxe`/`hammer`/`grab`
        // string; the behaviours only set the hint line, 0x00A3F780), so an enemy, a corpse, a
        // tree or an NPC keeps the pointer (UI-01-67, the owner's round-37 D5).
        // The select tool (0x00A3C350, base 0x00A35970): the click pointer while any button the
        // tool owns is down, the default pointer otherwise.
        let held =
            self.left_press.is_some() || self.right.is_some_and(|press| press.mode.is_some());
        Some(if held {
            sf_ui::GameCursor::Click
        } else {
            sf_ui::GameCursor::Pointer
        })
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The in-game confirm box (UI-01-370): what it asks, what its OK does and how it holds the
//! input. The original builds one dialog for every question (0x009DE450) and carries the answer
//! out in one place (0x009F03A0), by the kind the dialog was opened with.

use super::rtsplay::Asked;
use super::*;

impl Game {
    /// The box the window shows now; `None` while nothing is asked.
    pub fn confirm_box(&self) -> Option<sf_ui::rtspanel::ConfirmBox> {
        let t = &self.rts.texts;
        let text = match self.rts.asked? {
            Asked::Release { hero, .. } => t.release_ask.get(usize::from(hero) * 2).cloned()?,
            Asked::Destroy(_) => t.destroy_ask.clone(),
            Asked::KillFigures => t.kill_ask.clone(),
            Asked::Quickload => t.load_ask.clone(),
            Asked::SaveRefused => t.save_refused.clone(),
            Asked::LoadRefused => t.load_refused.clone(),
        };
        Some(sf_ui::rtspanel::ConfirmBox {
            text,
            ok: t.confirm_ok.clone(),
            cancel: t.confirm_cancel.clone(),
        })
    }

    /// Put a question up. The box is there in the same frame: the next click is its own.
    pub(super) fn ask(&mut self, question: Asked) {
        self.rts.asked = Some(question);
        let shown = self.confirm_box();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_confirm(shown);
        }
    }

    /// F9 with a quicksave to load: ask first (0x009EF3A0, kind 11). `false` when there is no
    /// window to ask in: the caller loads at once.
    pub fn ask_quickload(&mut self) -> bool {
        if self.ui.is_none() {
            return false;
        }
        self.ask(Asked::Quickload);
        true
    }

    /// F7 quicksave or F12 save menu in a mode that may not save (0x009EF770 / 0x009EF1B0,
    /// kind 0x14, text 0x1C78; UI-01-378): the confirm box is shown and its buttons only close
    /// it. `false` without a game UI (nothing to show it in).
    pub fn ask_save_refused(&mut self) -> bool {
        if self.ui.is_none() {
            return false;
        }
        self.ask(Asked::SaveRefused);
        true
    }

    /// F9 quickload outside a single-player campaign (0x009EF3A0, kind 0x15, text 0x1C7B;
    /// UI-01-378): the refusal box; `false` without a game UI.
    pub fn ask_load_refused(&mut self) -> bool {
        if self.ui.is_none() {
            return false;
        }
        self.ask(Asked::LoadRefused);
        true
    }

    /// OK (`true`) or Cancel. The figures are the ones selected when OK is clicked; a monument
    /// or a building is the one the question was asked about (0x009F03A0).
    pub(super) fn answer_confirm(&mut self, ok: bool) {
        let asked = self.rts.asked.take();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_confirm(None);
        }
        let player = self.player();
        match asked.filter(|_| ok) {
            // `0xFCA` with the monument (0x00A4E700 -> 0x0069FE00); the sim gives it up
            // (0x00756530 -> 0x006BB190 -> 0x006BB6E0).
            Some(Asked::Release { object, .. }) => {
                self.queue(sf_game::Command::ReleaseMonument { player, object });
            }
            // `0xFAD` with the building (RTS-01-98).
            Some(Asked::Destroy(building)) => {
                self.queue(sf_game::Command::DestroyBuilding { player, building });
            }
            Some(Asked::KillFigures) => self.kill_selected_figures(),
            Some(Asked::Quickload) => self.quick = Some(QuickAction::LoadConfirmed),
            // The mode refusal boxes (kinds 0x14 and 0x15): the OK only closes them.
            Some(Asked::SaveRefused | Asked::LoadRefused) | None => {}
        }
    }

    /// Whether the box is on the screen and has the input: the game menu and a cutscene draw
    /// over it and keep theirs.
    pub(super) fn confirm_up(&self) -> bool {
        self.rts.asked.is_some() && self.ui.is_some() && !self.menu_open() && !self.in_cutscene()
    }

    /// The box takes the keys and the mouse buttons while it is up, as the other confirm boxes
    /// do (SAVE-01-C1): Escape cancels, a click acts on its buttons only. A release still lets go
    /// of what was held before. Returns whether the event ends here.
    pub(super) fn confirm_event(&mut self, event: &LiveEvent, viewport: (u32, u32)) -> bool {
        if !self.confirm_up() {
            return false;
        }
        match *event {
            LiveEvent::Key { key, pressed: true } => {
                if key == LiveKey::Escape {
                    self.answer_confirm(false);
                }
                true
            }
            LiveEvent::Key {
                key,
                pressed: false,
            } => {
                self.held.set(key, false);
                self.release_walk_lock(key);
                true
            }
            LiveEvent::Button { button, pressed } => {
                match (button, pressed) {
                    (LiveButton::Left, true) => self.left_down(viewport),
                    (LiveButton::Left, false) => self.left_up(viewport),
                    (LiveButton::Right, _) => {
                        self.right = None;
                        self.raw_motion = false;
                    }
                    (LiveButton::Middle, _) => {
                        self.middle_down = false;
                        self.raw_motion = false;
                    }
                }
                true
            }
            LiveEvent::Wheel(_) => true,
            _ => false,
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The bind-point travel window in the live game (`CUiTravel`, CAMPAIGN-01-14): the monument's
//! bind-point button fills it from the player's `DB 0x815` list, a row click asks the sim to
//! travel, and the app either teleports inside the map (0xFF8) or starts the map change.

use super::*;

impl GameUi {
    /// The window's art and its two button strings (text ids 0x11D1 / 0x1139 from the install).
    pub fn set_travel_art(
        &mut self,
        art: sf_ui::TravelArt,
        ok: impl Into<String>,
        cancel: impl Into<String>,
    ) {
        self.travel.set_art(art);
        self.travel.set_texts(ok, cancel);
        // The window is part of the windows' key ([`GameUi::windows_key`]): its own rectangle.
        self.touch_windows();
    }

    /// Show the window with the player's bind points.
    pub fn open_travel(&mut self, rows: Vec<sf_ui::TravelRow>) {
        self.travel.open(rows);
        self.touch_windows();
    }

    /// Mark the rows on the chosen quest's next maps (HINTS-01-04); repaints when one changed.
    pub(crate) fn mark_travel(&mut self, maps: &std::collections::BTreeSet<u32>) {
        if self.travel.mark(maps) {
            self.touch_windows();
        }
    }

    pub fn close_travel(&mut self) {
        self.travel.close();
        self.touch_windows();
    }

    pub fn travel_open(&self) -> bool {
        self.travel.is_open()
    }

    /// The window, while it is up (the probes read it).
    pub fn travel_window(&self) -> Option<&sf_ui::TravelWindow> {
        self.travel.is_open().then_some(&self.travel)
    }

    /// The row a click asked to travel to, once.
    pub fn take_travel_request(&mut self) -> Option<sf_ui::TravelRow> {
        self.travel_requests.pop()
    }

    /// A primary-button change in the travel window; `true` when the window took it.
    pub(super) fn travel_button(&mut self, pressed: bool, x: i32, y: i32) -> bool {
        if !self.travel.is_open() {
            return false;
        }
        let click = if pressed && self.travel.contains(x, y) {
            self.travel.click(x, y)
        } else if pressed {
            None
        } else {
            // A release inside the window is the window's (a press outside already passed on).
            self.travel.pointer_up(x, y);
            self.travel
                .contains(x, y)
                .then_some(sf_ui::TravelClick::Nothing)
        };
        let Some(click) = click else {
            return false;
        };
        match click {
            sf_ui::TravelClick::Travel(index) => {
                if let Some(row) = self.travel.rows().get(index).cloned() {
                    self.travel_requests.push(row);
                }
                self.travel.close();
            }
            sf_ui::TravelClick::Close => self.travel.close(),
            sf_ui::TravelClick::Nothing => {}
        }
        self.touch_windows();
        true
    }

    /// The pointer moved over the travel window: a grabbed thumb scrolls the list.
    /// `true` when the list moved, so the window repaints.
    pub(super) fn travel_pointer_move(&mut self, x: i32, y: i32) -> bool {
        if !self.travel.is_open() {
            return false;
        }
        let before = self.travel.scroll();
        self.travel.pointer_move(x, y);
        let moved = self.travel.scroll() != before;
        if moved {
            self.touch_windows();
        }
        moved
    }

    /// The wheel over the window scrolls its list; `true` when it took the wheel.
    pub(super) fn travel_wheel(&mut self, x: i32, y: i32, notches: f32) -> bool {
        // The event's notches count away from the user: turning the wheel away scrolls the list
        // up (the save/load list's rule; ours).
        let took = self.travel.wheel(x, y, -notches.round() as i32);
        if took {
            self.touch_windows();
        }
        took
    }

    /// Draw the window over the HUD and the other windows.
    pub(super) fn draw_travel(&self, canvas: &mut Surface) {
        if !self.travel.is_open() {
            return;
        }
        let mut paint = sf_ui::Paint::canvas(canvas, &self.fonts);
        self.travel.draw(&mut paint);
    }

    /// Draw the window over a window-sized HUD layer (layout with the canvas faces, glyphs with
    /// the window's, as the inventory window does).
    pub(super) fn draw_travel_layer(&self, surface: &mut Surface, glyphs: &FontSet) {
        if !self.travel.is_open() {
            return;
        }
        let mut paint = sf_ui::Paint::filling(surface, &self.fonts, glyphs);
        self.travel.draw(&mut paint);
    }
}

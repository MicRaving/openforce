// SPDX-License-Identifier: GPL-3.0-or-later
//! The bind-point travel window (`CUiTravel`, CAMPAIGN-01-14): the player's bind points in a
//! list, "OK" and "Cancel".
//!
//! # What is exact
//!
//! * The frame is `ui_bgr_playermonument_border.msb` at canvas (306, 210), 411 x 348
//!   (`CUiTravel_vt202` 0x00A54830: `CUiLoot_vt174(306.0, 210.0, 411.0, 348.0)`).
//! * The list's frame is `ui_bgr_playermonument_border_listbox.msb` at (31, 42) of the window,
//!   351 x 226, and the list box itself sits at (43, 54), 305 x 200 (`CUiTravel_vt195`
//!   0x00A53ED0, `< >lbxBindpoints`).
//! * The scrollbar (`<Ctrl>sbListbox`) is at (354, 54), 40 x 208, with `ui_oth_scrollbar_border_04`,
//!   `ui_oth_scrollbar_bar_small` and the four arrow meshes.
//! * `<Ctrl>UiTravelButtonOk` is at (61, 283), 122 x 32 and `<Ctrl>UiTravelButton1` (Cancel) at
//!   (229, 283), 122 x 32, both with `ui_btn_standardgold_small_{default,pressed,disabled}`; their
//!   strings are text 0x11D1 and 0x1139.
//!
//! # What is ours
//!
//! * The row height (16 px) and the text position inside a row; the original's list box rows are
//!   not measured.
//! * A row with no named place in reach shows the platform's map name from table 2052's file and
//!   the cell. The engine labels a bind point with the text of the map's own named place within 3
//!   cells (chunk `0x37`, `0x009E70D0`, UI-01-72); the app supplies that text as the row's label.
//! * A click on a row travels at once. The original stores the row on OK and sends the command
//!   from the monument's travel button (`0x00A4F1E0` -> 0x006A0D60, command 0x1FBA); OpenForce's
//!   window is the one place a player travels from, so the row click is the command and OK/Cancel
//!   close the window.
//! * Scrolling with the wheel and the bar's thumb.

use sf_render::hud::Surface;

use crate::assets::AssetLoader;
use crate::hud::Area;
use crate::paint::{Paint, TextAlign};
use crate::skin::Skin;

/// The window frame (`CUiTravel_vt202`).
pub const FRAME: Area = (306, 210, 411, 348);
/// The list frame, relative to [`FRAME`] (`CUiTravel_vt195`).
pub const LIST_FRAME: Area = (31, 42, 351, 226);
/// The list box, relative to [`FRAME`] (`< >lbxBindpoints`).
pub const LIST: Area = (43, 54, 305, 200);
/// The scrollbar, relative to [`FRAME`] (`<Ctrl>sbListbox`).
pub const SCROLLBAR: Area = (354, 54, 40, 208);
/// `<Ctrl>UiTravelButtonOk`, relative to [`FRAME`].
pub const OK_BUTTON: Area = (61, 283, 122, 32);
/// `<Ctrl>UiTravelButton1` (Cancel), relative to [`FRAME`].
pub const CANCEL_BUTTON: Area = (229, 283, 122, 32);
/// One row's height (ours).
pub const ROW_HEIGHT: i32 = 16;
/// Rows the list shows at once (`LIST.3 / ROW_HEIGHT`).
pub const VISIBLE_ROWS: usize = 12;

/// One bind point the window lists: the `DB 0x815` entry and its label.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TravelRow {
    pub platform: u32,
    pub x: u16,
    pub y: u16,
    pub label: String,
    /// Whether this is the active bind point (the last entry, CAMPAIGN-01-13).
    pub active: bool,
}

/// What a click in the window asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TravelClick {
    /// Travel to this row.
    Travel(usize),
    /// Close the window.
    Close,
    /// The click is the window's but does nothing (its frame, a gap, a disabled button).
    Nothing,
}

/// The window's art (`CUiTravel_vt195` / `_vt202`).
#[derive(Clone, Debug, Default)]
pub struct TravelArt {
    pub frame: Option<Skin>,
    pub list_frame: Option<Skin>,
    pub scrollbar: Option<Skin>,
    pub bar: Option<Skin>,
    pub ok: [Option<Skin>; 3],
    pub cancel: [Option<Skin>; 3],
}

impl TravelArt {
    /// Load the meshes; a missing one leaves that part unpainted. OK and Cancel share the gold
    /// skins (the engine draws both with `ui_btn_standardgold_small_*`).
    pub fn load(loader: &mut AssetLoader) -> TravelArt {
        let mut skin = |name: &str| Skin::load(loader, name).ok();
        let frame = skin("ui_bgr_playermonument_border.msb");
        let list_frame = skin("ui_bgr_playermonument_border_listbox.msb");
        let scrollbar = skin("ui_oth_scrollbar_border_04.msb");
        let bar = skin("ui_oth_scrollbar_bar_small.msb");
        let gold = [
            skin("ui_btn_standardgold_small_default"),
            skin("ui_btn_standardgold_small_pressed"),
            skin("ui_btn_standardgold_small_disabled"),
        ];
        TravelArt {
            frame,
            list_frame,
            scrollbar,
            bar,
            ok: gold.clone(),
            cancel: gold,
        }
    }
}

/// The state of the travel window.
#[derive(Clone, Debug, Default)]
pub struct TravelWindow {
    open: bool,
    rows: Vec<TravelRow>,
    selected: Option<usize>,
    scroll: usize,
    ok_text: String,
    cancel_text: String,
    art: TravelArt,
}

impl TravelWindow {
    /// Show the window with the player's bind points.
    pub fn open(&mut self, rows: Vec<TravelRow>) {
        self.open = true;
        self.rows = rows;
        self.selected = None;
        self.scroll = 0;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.rows.clear();
        self.selected = None;
        self.scroll = 0;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn rows(&self) -> &[TravelRow] {
        &self.rows
    }

    /// The first row shown (the scrollbar's position, for the tests and the probe).
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn set_art(&mut self, art: TravelArt) {
        self.art = art;
    }

    pub fn art(&self) -> &TravelArt {
        &self.art
    }

    /// The window's strings (text ids 0x11D1 and 0x1139, from the install's text table).
    pub fn set_texts(&mut self, ok: impl Into<String>, cancel: impl Into<String>) {
        self.ok_text = ok.into();
        self.cancel_text = cancel.into();
    }

    fn list_rect(&self) -> Area {
        (FRAME.0 + LIST.0, FRAME.1 + LIST.1, LIST.2, LIST.3)
    }

    /// The row under a canvas position.
    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let (lx, ly, lw, lh) = self.list_rect();
        let (lw, lh) = (lw as i32, lh as i32);
        if x < lx || y < ly || x >= lx + lw || y >= ly + lh {
            return None;
        }
        // The 200-px list holds 12 whole rows; the sliver below the last one draws nothing, so
        // it picks nothing.
        let shown = usize::try_from((y - ly) / ROW_HEIGHT).ok()?;
        let row = shown + self.scroll;
        (shown < VISIBLE_ROWS && row < self.rows.len()).then_some(row)
    }

    /// The thumb's rectangle in canvas pixels, when the list scrolls (the draw and the track
    /// clicks share the rule).
    fn thumb_area(&self) -> Option<Area> {
        if self.rows.len() <= VISIBLE_ROWS {
            return None;
        }
        let track = SCROLLBAR.3.saturating_sub(20);
        let share = u32::try_from(VISIBLE_ROWS).unwrap_or(1);
        let total = u32::try_from(self.rows.len()).unwrap_or(1).max(1);
        let thumb = (track * share / total).max(8);
        let max = self.rows.len() - VISIBLE_ROWS;
        let offset = if max == 0 {
            0
        } else {
            track.saturating_sub(thumb) * u32::try_from(self.scroll).unwrap_or(0)
                / u32::try_from(max).unwrap_or(1)
        };
        Some((
            FRAME.0 + SCROLLBAR.0 + 8,
            FRAME.1 + SCROLLBAR.1 + 10 + i32::try_from(offset).unwrap_or(0),
            24,
            thumb,
        ))
    }

    /// A click at a canvas position: an entry travels, OK travels to the selection (or closes),
    /// Cancel and a click outside the inside of the frame close it.
    pub fn click(&mut self, x: i32, y: i32) -> Option<TravelClick> {
        if !self.open {
            return None;
        }
        let inside = |a: Area| x >= a.0 && y >= a.1 && x < a.0 + a.2 as i32 && y < a.1 + a.3 as i32;
        let frame = FRAME;
        let ok = (
            frame.0 + OK_BUTTON.0,
            frame.1 + OK_BUTTON.1,
            OK_BUTTON.2,
            OK_BUTTON.3,
        );
        let cancel = (
            frame.0 + CANCEL_BUTTON.0,
            frame.1 + CANCEL_BUTTON.1,
            CANCEL_BUTTON.2,
            CANCEL_BUTTON.3,
        );
        if inside(ok) {
            return Some(
                self.selected
                    .map_or(TravelClick::Close, TravelClick::Travel),
            );
        }
        if inside(cancel) {
            return Some(TravelClick::Close);
        }
        // The scrollbar's track pages (the save/load list's rule: above the thumb a page up,
        // below it a page down); the list was the one place the bar did not answer.
        if let Some(thumb) = self.thumb_area() {
            let in_bar = x >= FRAME.0 + SCROLLBAR.0
                && x < FRAME.0 + SCROLLBAR.0 + SCROLLBAR.2 as i32
                && y >= FRAME.1 + SCROLLBAR.1
                && y < FRAME.1 + SCROLLBAR.1 + SCROLLBAR.3 as i32;
            if in_bar {
                let page = i32::try_from(VISIBLE_ROWS).unwrap_or(1);
                self.wheel(x, y, if y < thumb.1 { -page } else { page });
                return Some(TravelClick::Nothing);
            }
        }
        if let Some(row) = self.row_at(x, y) {
            self.selected = Some(row);
            return Some(TravelClick::Travel(row));
        }
        if inside(frame) {
            return Some(TravelClick::Nothing);
        }
        None
    }

    /// The window takes a click at this canvas position (it is over the UI).
    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.open
            && x >= FRAME.0
            && y >= FRAME.1
            && x < FRAME.0 + FRAME.2 as i32
            && y < FRAME.1 + FRAME.3 as i32
    }

    /// A hash of what the window shows (its rows, the chosen row, the scroll and its two
    /// strings): the shell's windows key repaints the window's rectangle when it changes
    /// (UI-TREE-17, O5-43), never the HUD picture.
    pub fn state_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.open.hash(&mut h);
        self.selected.hash(&mut h);
        self.scroll.hash(&mut h);
        self.ok_text.hash(&mut h);
        self.cancel_text.hash(&mut h);
        for row in &self.rows {
            (row.label.as_str(), row.active).hash(&mut h);
        }
        h.finish()
    }

    /// The window's canvas rectangle (its frame).
    pub fn area(&self) -> Area {
        FRAME
    }

    /// The wheel over the list scrolls it (ours: the original's list box is not measured).
    pub fn wheel(&mut self, x: i32, y: i32, notches: i32) -> bool {
        if !self.contains(x, y) {
            return false;
        }
        let max = self.rows.len().saturating_sub(VISIBLE_ROWS);
        let next = (i64::from(self.scroll as u32) + i64::from(notches))
            .clamp(0, i64::try_from(max).unwrap_or(0));
        self.scroll = usize::try_from(next).unwrap_or(0);
        true
    }

    /// Draw the window over the HUD (a canvas-sized surface).
    pub fn draw(&self, paint: &mut Paint) {
        if !self.open {
            return;
        }
        let (fx, fy, fw, fh) = FRAME;
        if let Some(frame) = self.art.frame.as_ref() {
            paint.skin_in(frame, FRAME);
        } else {
            paint.fill(FRAME, [20, 16, 10, 240]);
            paint.fill((fx, fy, fw, 1), [170, 140, 80, 255]);
            paint.fill((fx, fy + fh as i32 - 1, fw, 1), [170, 140, 80, 255]);
        }
        let list_frame = (
            fx + LIST_FRAME.0,
            fy + LIST_FRAME.1,
            LIST_FRAME.2,
            LIST_FRAME.3,
        );
        if let Some(list) = self.art.list_frame.as_ref() {
            paint.skin_in(list, list_frame);
        } else {
            paint.fill(list_frame, [12, 10, 6, 235]);
        }
        let list = self.list_rect();
        paint.fill(list, [12, 10, 6, 235]);
        let line = paint.line_height(6).max(12);
        for (visible, row) in self
            .rows
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(VISIBLE_ROWS)
        {
            let y = list.1 + i32::try_from(visible - self.scroll).unwrap_or(0) * ROW_HEIGHT;
            let selected = self.selected == Some(visible);
            if selected {
                paint.fill((list.0, y, list.2, ROW_HEIGHT as u32), [60, 50, 30, 255]);
            }
            let colour = if row.active {
                [222, 190, 110]
            } else if selected {
                [255, 255, 255]
            } else {
                [210, 200, 180]
            };
            paint.text(
                6,
                list.0 + 4,
                y + (ROW_HEIGHT - line) / 2,
                &row.label,
                colour,
                TextAlign::Left,
            );
        }
        // The scrollbar's frame and thumb.
        let bar = (fx + SCROLLBAR.0, fy + SCROLLBAR.1, SCROLLBAR.2, SCROLLBAR.3);
        if let Some(skin) = self.art.scrollbar.as_ref() {
            paint.skin_in(skin, bar);
        } else {
            paint.fill(bar, [10, 8, 5, 220]);
        }
        if let Some(area) = self.thumb_area() {
            if let Some(skin) = self.art.bar.as_ref() {
                paint.skin_in(skin, area);
            } else {
                paint.fill(area, [170, 140, 80, 255]);
            }
        }
        let ok = (fx + OK_BUTTON.0, fy + OK_BUTTON.1, OK_BUTTON.2, OK_BUTTON.3);
        let cancel = (
            fx + CANCEL_BUTTON.0,
            fy + CANCEL_BUTTON.1,
            CANCEL_BUTTON.2,
            CANCEL_BUTTON.3,
        );
        for (area, skin, text) in [
            (ok, self.art.ok[0].as_ref(), &self.ok_text),
            (cancel, self.art.cancel[0].as_ref(), &self.cancel_text),
        ] {
            match skin {
                Some(skin) => {
                    paint.skin_in(skin, area);
                }
                None => paint.fill(area, [40, 34, 22, 235]),
            }
            let line = paint.line_height(6).max(12);
            paint.text(
                6,
                area.0 + area.2 as i32 / 2,
                area.1 + area.3 as i32 / 2 - line / 2,
                text,
                [255, 255, 255],
                TextAlign::Centre,
            );
        }
    }

    /// Draw the window onto a canvas surface (tests and captures).
    pub fn draw_on(&self, surface: &mut Surface, fonts: &crate::text::FontSet) {
        let mut paint = Paint::canvas(surface, fonts);
        self.draw(&mut paint);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn window() -> TravelWindow {
        let mut w = TravelWindow::default();
        w.set_texts("OK", "Cancel");
        w.open(vec![
            TravelRow::default(),
            TravelRow::default(),
            TravelRow::default(),
        ]);
        w
    }

    #[test]
    fn the_rectangles_are_the_engines() {
        assert_eq!(FRAME, (306, 210, 411, 348));
        assert_eq!(LIST_FRAME, (31, 42, 351, 226));
        assert_eq!(LIST, (43, 54, 305, 200));
        assert_eq!(SCROLLBAR, (354, 54, 40, 208));
        assert_eq!(OK_BUTTON, (61, 283, 122, 32));
        assert_eq!(CANCEL_BUTTON, (229, 283, 122, 32));
    }

    #[test]
    fn a_click_on_a_row_travels_to_it_and_cancel_closes() {
        let mut w = window();
        // Row 1 starts at LIST.1 + 16 = 70 of the frame; the frame is at (306, 210).
        assert_eq!(
            w.click(FRAME.0 + LIST.0 + 3, FRAME.1 + LIST.1 + ROW_HEIGHT + 3),
            Some(TravelClick::Travel(1))
        );
        assert_eq!(w.selected(), Some(1));
        assert_eq!(
            w.click(FRAME.0 + CANCEL_BUTTON.0 + 3, FRAME.1 + CANCEL_BUTTON.1 + 3),
            Some(TravelClick::Close)
        );
        // Outside the window a click is not the window's.
        assert_eq!(w.click(0, 0), None);
        assert!(!w.contains(0, 0));
        assert!(w.contains(FRAME.0 + 1, FRAME.1 + 1));
    }

    #[test]
    fn the_scrollbar_track_pages_the_list() {
        let mut w = TravelWindow::default();
        w.open((0..40).map(|_| TravelRow::default()).collect());
        // The track below the thumb pages down, above it pages up (the save/load list's rule).
        assert!(w.thumb_area().is_some());
        let below = (
            FRAME.0 + SCROLLBAR.0 + 8,
            FRAME.1 + SCROLLBAR.1 + SCROLLBAR.3 as i32 - 4,
        );
        assert_eq!(w.click(below.0, below.1), Some(TravelClick::Nothing));
        assert_eq!(w.scroll(), VISIBLE_ROWS);
        let above = (FRAME.0 + SCROLLBAR.0 + 8, FRAME.1 + SCROLLBAR.1 + 12);
        assert_eq!(w.click(above.0, above.1), Some(TravelClick::Nothing));
        assert_eq!(w.scroll(), 0);
        // With every row shown the bar takes no click.
        let mut short = TravelWindow::default();
        short.open((0..3).map(|_| TravelRow::default()).collect());
        assert!(short.thumb_area().is_none());
        assert_eq!(
            short.click(FRAME.0 + SCROLLBAR.0 + 8, FRAME.1 + SCROLLBAR.1 + 100),
            Some(TravelClick::Nothing)
        );
        assert_eq!(short.scroll(), 0);
    }

    #[test]
    fn the_sliver_below_the_last_whole_row_picks_nothing() {
        let mut w = TravelWindow::default();
        w.open((0..20).map(|_| TravelRow::default()).collect());
        // Row 11 is the last drawn one; y offset 195 lies in the unshown 13th band.
        assert_eq!(
            w.click(FRAME.0 + LIST.0 + 3, FRAME.1 + LIST.1 + 195),
            Some(TravelClick::Nothing)
        );
        assert_eq!(
            w.click(FRAME.0 + LIST.0 + 3, FRAME.1 + LIST.1 + 11 * ROW_HEIGHT + 2),
            Some(TravelClick::Travel(11))
        );
    }

    #[test]
    fn the_wheel_scrolls_a_long_list() {
        let mut w = TravelWindow::default();
        w.open((0..20).map(|_| TravelRow::default()).collect());
        assert!(w.wheel(FRAME.0 + LIST.0, FRAME.1 + LIST.1, -3));
        assert_eq!(w.scroll, 0);
        assert!(w.wheel(FRAME.0 + LIST.0, FRAME.1 + LIST.1, 3));
        assert_eq!(w.scroll, 3);
    }
}

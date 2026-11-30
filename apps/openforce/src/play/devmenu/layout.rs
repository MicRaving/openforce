// SPDX-License-Identifier: GPL-3.0-or-later
//! The developer menu's geometry (`docs/DEVMENU.md`): the panel's rectangles, the hit test and
//! the scroll bar, as pure functions of the window size and the text metrics. The painter and
//! the pointer both read this, so what is drawn is what is hit.

use super::Metrics;

/// Space between the panel's edge and its content.
pub(super) const PAD: i32 = 6;
/// Space between the label column and the controls.
pub(super) const GAP: i32 = 8;

/// A rectangle in window pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rect {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) w: i32,
    pub(super) h: i32,
}

impl Rect {
    fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// What the pointer is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Hit {
    /// Not on the panel: the game's.
    Outside,
    /// The panel's frame, header or footer.
    Panel,
    Close,
    /// A row's label (or any part of an action row).
    Row(usize),
    Dec(usize),
    Inc(usize),
    /// A row's value box, with the pointer's place in it `0..1`.
    Value {
        row: usize,
        frac: f32,
    },
    /// The scroll bar's track.
    Scroll,
}

/// Where everything of the panel is, for a window of a given size. Pure: the painter and the
/// pointer both read it, so what is drawn is what is hit.
///
/// The panel sits at the window's left edge, as tall as the window allows; the rows past that
/// scroll (`first` is the first shown). It never leaves the window.
#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    pub(super) panel: Rect,
    pub(super) close: Rect,
    pub(super) line: i32,
    pub(super) rows_y: i32,
    pub(super) first: usize,
    pub(super) shown: usize,
    pub(super) total: usize,
    pub(super) label_x: i32,
    pub(super) label_w: i32,
    dec_x: i32,
    value_x: i32,
    value_w: i32,
    inc_x: i32,
    /// The right edge of the rows (the scroll bar lies beyond it).
    rows_right: i32,
    pub(super) track: Option<Rect>,
}

impl Layout {
    pub(super) fn new(window: (i32, i32), m: &Metrics, total: usize, first: usize) -> Self {
        let (ww, wh) = window;
        let line = m.line.max(8);
        let margin = (line / 2).max(6);
        let btn = line;
        let bar_w = (line / 2).max(8);
        let natural = PAD + m.label_w + GAP + btn + m.value_w + btn + 3 + bar_w + 2;
        let w = natural.min(ww - 2 * margin).max(60);
        let header = line * 3 + PAD;
        let footer = line + PAD;
        let room = (wh - 2 * margin - header - footer).max(line);
        let shown = usize::try_from(room / line)
            .unwrap_or(1)
            .clamp(1, total.max(1));
        let h = header + shown as i32 * line + footer;
        let (x, y) = (margin, margin);
        let rows_y = y + header;
        let rows_right = x + w - bar_w - 2;
        let inc_x = rows_right - 3 - btn;
        let value_x = inc_x - m.value_w;
        let dec_x = value_x - btn;
        let label_x = x + PAD;
        let first = first.min(total.saturating_sub(shown));
        let track = (total > shown).then_some(Rect {
            x: x + w - bar_w - 1,
            y: rows_y,
            w: bar_w,
            h: shown as i32 * line,
        });
        Self {
            panel: Rect { x, y, w, h },
            close: Rect {
                x: x + w - line - 2,
                y: y + 2,
                w: line,
                h: line - 3,
            },
            line,
            rows_y,
            first,
            shown,
            total,
            label_x,
            label_w: (dec_x - GAP - label_x).max(0),
            dec_x,
            value_x,
            value_w: m.value_w,
            inc_x,
            rows_right,
            track,
        }
    }

    /// The row slot `slot` (0 is the first shown), full width.
    pub(super) fn row_rect(&self, slot: usize) -> Rect {
        Rect {
            x: self.panel.x + 2,
            y: self.rows_y + slot as i32 * self.line,
            w: self.rows_right - self.panel.x - 2,
            h: self.line,
        }
    }

    fn button(&self, slot: usize, x: i32, w: i32) -> Rect {
        let r = self.row_rect(slot);
        Rect {
            x,
            y: r.y + 1,
            w,
            h: r.h - 2,
        }
    }

    pub(super) fn dec_rect(&self, slot: usize) -> Rect {
        self.button(slot, self.dec_x, self.line)
    }

    pub(super) fn value_rect(&self, slot: usize) -> Rect {
        self.button(slot, self.value_x, self.value_w)
    }

    pub(super) fn inc_rect(&self, slot: usize) -> Rect {
        self.button(slot, self.inc_x, self.line)
    }

    /// The slider fraction `0..1` at window x.
    pub(super) fn value_frac(&self, x: i32) -> f32 {
        ((x - self.value_x) as f32 / self.value_w.max(1) as f32).clamp(0.0, 1.0)
    }

    /// The scroll bar's thumb.
    pub(super) fn thumb(&self) -> Option<Rect> {
        let track = self.track?;
        let span = self.total.saturating_sub(self.shown).max(1);
        let h = (track.h * self.shown as i32 / self.total.max(1) as i32).max(self.line);
        let y = track.y + (track.h - h) * self.first as i32 / span as i32;
        Some(Rect {
            x: track.x,
            y,
            w: track.w,
            h,
        })
    }

    /// The first row to show when the thumb's middle is dragged to window y.
    pub(super) fn scroll_for(&self, y: i32) -> usize {
        let Some(track) = self.track else {
            return 0;
        };
        let thumb = self.thumb().map_or(self.line, |t| t.h);
        let free = (track.h - thumb).max(1) as f32;
        let frac = ((y - track.y - thumb / 2) as f32 / free).clamp(0.0, 1.0);
        let span = self.total.saturating_sub(self.shown);
        (frac * span as f32).round() as usize
    }

    /// The first row to show so that row `sel` is in view.
    pub(super) fn follow(&self, sel: usize) -> usize {
        if sel < self.first {
            sel
        } else if sel >= self.first + self.shown {
            sel + 1 - self.shown
        } else {
            self.first
        }
    }

    /// What lies at window pixel `(x, y)`.
    pub(super) fn hit(&self, x: i32, y: i32) -> Hit {
        if !self.panel.contains(x, y) {
            return Hit::Outside;
        }
        if self.close.contains(x, y) {
            return Hit::Close;
        }
        if self.track.is_some_and(|t| t.contains(x, y)) {
            return Hit::Scroll;
        }
        let rows_h = self.shown as i32 * self.line;
        if y < self.rows_y || y >= self.rows_y + rows_h || x >= self.rows_right {
            return Hit::Panel;
        }
        let slot = ((y - self.rows_y) / self.line) as usize;
        let row = self.first + slot;
        if row >= self.total {
            return Hit::Panel;
        }
        if self.dec_rect(slot).contains(x, y) {
            Hit::Dec(row)
        } else if self.inc_rect(slot).contains(x, y) {
            Hit::Inc(row)
        } else if self.value_rect(slot).contains(x, y) {
            Hit::Value {
                row,
                frac: self.value_frac(x),
            }
        } else {
            Hit::Row(row)
        }
    }
}

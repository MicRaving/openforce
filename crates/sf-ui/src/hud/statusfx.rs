// SPDX-License-Identifier: GPL-3.0-or-later
//! The extended status icons of the portrait (ours, UI-01-81b; idea from the mod BetterIcons by
//! Somka). The original shows at most four buffs and four debuffs (UI-01-81). With the Game
//! page's row `UserInterface/ExtendedStatusIcons` on, each side shows up to [`SIDE_MAX`] icons:
//! up to four keep the original's 26-px column, five or more shrink to columns of six smaller
//! icons, and a side takes up to three such columns. Every icon carries a bar of the share of its
//! effect's time left, in the colour of its border, and below ten seconds the seconds left
//! in the spell bar's cooldown number style (UI-01-44). With the row off nothing here runs: the
//! original's layout draws exactly as before.

use sf_render::hud::{Rect, Surface};

use super::{
    reaches, scaled_rect, Area, Hud, HudState, DETAIL_WINDOW, LABEL_FONT, STATUS_ICONS,
    STATUS_PITCH, STATUS_RIGHT_MARGIN, STATUS_SIZE, STATUS_Y,
};
use crate::skin::{Skin, UiScale};
use crate::text::FontSet;
use crate::widget::DrawReport;

/// The most icons one side shows (three columns of six).
pub const SIDE_MAX: usize = SMALL_ROWS * 3;
/// Rows of a small column: six fit the height of the original's four (4 x 29 - 3 = 113 px).
pub const SMALL_ROWS: usize = 6;
/// A small icon's side and pitch: 6 x 19 - 2 = 112 px, inside the four big rows' 113.
pub const SMALL_SIZE: u32 = 17;
const SMALL_PITCH: i32 = 19;
/// The bar's height in percent of the icon's inner height (the mod's default, 14 %).
const BAR_PERCENT: u32 = 14;
/// Below this many seconds the seconds left are written on the icon (the mod's default).
const SHOW_SECONDS_BELOW: u32 = 10;
/// The trough under the bar: the cooldown shade of the spell bar (UI-01-44).
const BAR_TROUGH: [u8; 4] = [20, 20, 24, 200];
/// The bar's colour when a border has no art to take it from.
const BUFF_BAR_FALLBACK: [u8; 4] = [70, 190, 60, 255];
const DEBUFF_BAR_FALLBACK: [u8; 4] = [210, 50, 40, 255];
const NUMBER: [u8; 3] = [255, 255, 255];
const NUMBER_SHADOW: [u8; 3] = [12, 10, 8];
const TICKS_PER_SECOND: u32 = sf_view::TICKS_PER_SECOND;

/// How long a lasting effect still runs: the ticks left and its whole length (both > 0 when
/// shown). Read from the sim's spell slot timers by the app; display only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EffectClock {
    pub left: u32,
    pub total: u32,
}

impl EffectClock {
    /// The bar's filled width out of `width` pixels: the share left, rounded up so an effect
    /// that still runs never shows an empty bar.
    pub fn filled(self, width: u32) -> u32 {
        let total = u64::from(self.total.max(1));
        let left = u64::from(self.left.min(self.total));
        u32::try_from((u64::from(width) * left).div_ceil(total)).unwrap_or(width)
    }

    /// The seconds written on the icon below [`SHOW_SECONDS_BELOW`]: whole seconds rounded up,
    /// tenths under one second ("0.7"); `None` above the limit or when it has run out.
    pub fn label(self) -> Option<String> {
        let seconds = self.left.div_ceil(TICKS_PER_SECOND);
        if self.left == 0 || seconds >= SHOW_SECONDS_BELOW {
            return None;
        }
        if self.left < TICKS_PER_SECOND {
            return Some(format!("0.{}", self.left * 10 / TICKS_PER_SECOND));
        }
        Some(seconds.to_string())
    }

    /// What the icon shows of it: the bar's width in steps of the big icon's inner width and the
    /// label. Two clocks with the same key draw the same pixels (the HUD repaints on a change).
    pub fn shown(self) -> (u32, Option<String>) {
        (self.filled(STATUS_SIZE - 4), self.label())
    }
}

/// One side's icon areas: up to four in the original's 26-px column; five or more in columns of
/// [`SMALL_ROWS`] small icons, the first column outermost. `right` is the edge the first column
/// ends at; returns the areas and the edge the next column ends at.
fn side_slots(n: usize, right: i32) -> (Vec<Area>, i32) {
    let n = n.min(SIDE_MAX);
    if n == 0 {
        return (Vec::new(), right);
    }
    let big = n <= STATUS_ICONS;
    let (rows, size, pitch) = if big {
        (STATUS_ICONS, STATUS_SIZE, STATUS_PITCH)
    } else {
        (SMALL_ROWS, SMALL_SIZE, SMALL_PITCH)
    };
    let side = i32::try_from(size).unwrap_or(0);
    let gap = pitch - side;
    let mut out = Vec::with_capacity(n);
    let mut edge = right;
    for column in 0..n.div_ceil(rows) {
        let x = edge - side;
        let in_column = (n - column * rows).min(rows);
        for row in 0..in_column {
            let y = STATUS_Y + pitch * i32::try_from(row).unwrap_or(0);
            out.push((x, y, size, size));
        }
        edge = x - gap;
    }
    (out, edge)
}

/// The extended layout's areas for `buffs` and `debuffs` icons: the buff columns from the detail
/// window's right edge, the debuff columns to their left (the original's flow of UI-01-81, where
/// every icon stands at the right edge; a side of at most four icons stands exactly where the
/// original's would).
pub fn extended_slots(buffs: usize, debuffs: usize) -> (Vec<Area>, Vec<Area>) {
    let right = DETAIL_WINDOW.0 + i32::try_from(DETAIL_WINDOW.2).unwrap_or(0) - STATUS_RIGHT_MARGIN;
    let (buff_areas, edge) = side_slots(buffs, right);
    let (debuff_areas, _) = side_slots(debuffs, edge);
    (buff_areas, debuff_areas)
}

/// The colour of a border's art: the mean of its strongly coloured opaque texels, drawn once at
/// the big icon's size, brightened so its strongest channel is 230. `None` without art.
pub(super) fn border_colour(border: Option<&Skin>) -> Option<[u8; 4]> {
    let border = border?;
    let size = STATUS_SIZE;
    let mut surface = Surface::new(size, size).ok()?;
    let side = i32::try_from(size).unwrap_or(0);
    border.draw_into(&mut surface, 0, 0, side, side);
    let mut sum = [0u64; 3];
    let mut count = 0u64;
    for &[r, g, b, a] in surface.rgba8().as_chunks::<4>().0 {
        let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
        if a >= 200 && hi.saturating_sub(lo) >= 40 {
            sum[0] += u64::from(r);
            sum[1] += u64::from(g);
            sum[2] += u64::from(b);
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    let mean = sum.map(|s| s / count);
    let hi = mean.iter().copied().max().unwrap_or(1).max(1);
    let lift = |c: u64| u8::try_from((c * 230 / hi).min(255)).unwrap_or(255);
    Some([lift(mean[0]), lift(mean[1]), lift(mean[2]), 255])
}

impl Hud {
    /// Whether the portrait shows the extended status icons (the Game row
    /// `UserInterface/ExtendedStatusIcons`, ours; off by default).
    pub fn set_extended_status(&mut self, on: bool) {
        self.extended_status = on;
    }

    pub fn extended_status(&self) -> bool {
        self.extended_status
    }

    /// Draw the extended status icons (the row on): see the module header.
    pub(super) fn draw_status_extended(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        report: &mut DrawReport,
    ) {
        let (buff_areas, debuff_areas) = extended_slots(state.buffs.len(), state.debuffs.len());
        let sides = [
            (
                &buff_areas,
                &state.buffs,
                &state.buff_clocks,
                self.buff_border.as_ref(),
                self.status_bar_colours[0],
            ),
            (
                &debuff_areas,
                &state.debuffs,
                &state.debuff_clocks,
                self.debuff_border.as_ref(),
                self.status_bar_colours[1],
            ),
        ];
        for (areas, lines, clocks, border, colour) in sides {
            for (k, (area, line)) in areas.iter().zip(lines.iter()).enumerate() {
                let clock = clocks.get(k).copied().flatten();
                self.draw_status_icon(
                    surface,
                    fonts,
                    scale,
                    (*area, border, *line),
                    clock.map(|c| (c, colour)),
                    report,
                );
            }
        }
    }

    fn draw_status_icon(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        (area, border, line): (Area, Option<&Skin>, u16),
        clock: Option<(EffectClock, [u8; 4])>,
        report: &mut DrawReport,
    ) {
        if !reaches(surface, scale, area) {
            return;
        }
        let dims = |r: (i32, i32, u32, u32)| {
            (
                r.0,
                r.1,
                i32::try_from(r.2).unwrap_or(0),
                i32::try_from(r.3).unwrap_or(0),
            )
        };
        let (x, y, w, h) = dims(scaled_rect(area, scale));
        if let Some(border) = border {
            report.skin_texels += border.draw_into_small(surface, (x, y, w, h), &self.small);
        }
        // The original's inset is 2 px on its 26-px icon; a small icon keeps the same share.
        let inset = if area.2 >= STATUS_SIZE { 2 } else { 1 };
        let inner_area = (
            area.0 + inset,
            area.1 + inset,
            area.2.saturating_sub(2 * inset.unsigned_abs()),
            area.3.saturating_sub(2 * inset.unsigned_abs()),
        );
        let (ix, iy, iw, ih) = dims(scaled_rect(inner_area, scale));
        if let Some(art) = self.line_icons.get(&line) {
            report.skin_texels += art.draw_into_small(surface, (ix, iy, iw, ih), &self.small);
        }
        let Some((clock, colour)) = clock else {
            return;
        };
        let (Ok(width), Ok(height)) = (u32::try_from(iw), u32::try_from(ih)) else {
            return;
        };
        let bar_h = (height * BAR_PERCENT).div_ceil(100).max(2).min(height);
        let bar_y = iy + ih - i32::try_from(bar_h).unwrap_or(0);
        surface.fill_rect(Rect::new(ix, bar_y, width, bar_h), BAR_TROUGH);
        let filled = clock.filled(width);
        if filled > 0 {
            surface.fill_rect(Rect::new(ix, bar_y, filled, bar_h), colour);
        }
        let (Some(mut text), Some(face)) = (clock.label(), fonts.get(LABEL_FONT)) else {
            return;
        };
        let width_of = |t: &str| i32::try_from(face.text_width(t)).unwrap_or(0);
        if width_of(&text) > iw {
            // A small icon has no room for the tenths: the whole seconds, rounded up.
            text = clock.left.div_ceil(TICKS_PER_SECOND).to_string();
            if width_of(&text) > iw {
                return;
            }
        }
        let tw = width_of(&text);
        let th = i32::from(face.table().line_height());
        let (tx, ty) = (ix + (iw - tw) / 2, iy + (ih - th) / 2);
        report.glyph_texels += face.draw_text_tinted(surface, tx + 1, ty + 1, &text, NUMBER_SHADOW);
        report.glyph_texels += face.draw_text_tinted(surface, tx, ty, &text, NUMBER);
    }
}

/// The bar colours of the two sides, from the borders' art (fallbacks without it).
pub(super) fn bar_colours(buff: Option<&Skin>, debuff: Option<&Skin>) -> [[u8; 4]; 2] {
    [
        border_colour(buff).unwrap_or(BUFF_BAR_FALLBACK),
        border_colour(debuff).unwrap_or(DEBUFF_BAR_FALLBACK),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud::status_slot;

    #[test]
    fn four_a_side_stand_where_the_originals_do() {
        // Buffs first from the right edge, debuffs in the next column: the vanilla flow.
        for (b, d) in [(0, 0), (1, 0), (4, 0), (0, 3), (2, 4), (4, 4)] {
            let (bs, ds) = extended_slots(b, d);
            assert_eq!(bs.len(), b);
            assert_eq!(ds.len(), d);
            for (k, a) in bs.iter().chain(ds.iter()).enumerate() {
                let column = if k < b { 0 } else { usize::from(b > 0) };
                let row = if k < b { k } else { k - b };
                assert_eq!(*a, status_slot(column * STATUS_ICONS + row), "{b}+{d} #{k}");
            }
        }
    }

    #[test]
    fn five_or_more_shrink_into_columns_of_six() {
        let (bs, ds) = extended_slots(7, 13);
        assert_eq!(bs.len(), 7);
        assert_eq!(ds.len(), 13);
        assert!(bs.iter().chain(ds.iter()).all(|a| a.2 == SMALL_SIZE));
        // The first buff column is flush with the original's right edge.
        assert_eq!(bs[0].0 + 17, status_slot(0).0 + 26);
        // Six rows inside the original's four rows' height.
        assert_eq!(bs[5].1 + 17, status_slot(3).1 + 26 - 1);
        assert_eq!(bs[6].0, bs[0].0 - 19);
        assert_eq!(ds[0].0, bs[6].0 - 19);
        assert_eq!(ds[12].0, ds[0].0 - 2 * 19);
        // Nothing overlaps, and everything stays inside the detail window.
        let all: Vec<_> = bs.iter().chain(ds.iter()).copied().collect();
        for (i, a) in all.iter().enumerate() {
            assert!(a.0 >= DETAIL_WINDOW.0);
            for b in &all[i + 1..] {
                let apart =
                    a.0 + 17 <= b.0 || b.0 + 17 <= a.0 || a.1 + 17 <= b.1 || b.1 + 17 <= a.1;
                assert!(apart, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn a_side_holds_at_most_eighteen() {
        let (bs, ds) = extended_slots(40, 40);
        assert_eq!((bs.len(), ds.len()), (SIDE_MAX, SIDE_MAX));
        assert!(ds.iter().all(|a| a.0 >= DETAIL_WINDOW.0));
    }

    #[test]
    fn the_clock_fills_and_counts_down() {
        let c = |left, total| EffectClock { left, total };
        assert_eq!(c(150, 300).filled(22), 11);
        assert_eq!(c(1, 300).filled(22), 1);
        assert_eq!(c(300, 300).filled(22), 22);
        assert_eq!(c(150, 300).label(), None);
        assert_eq!(c(100, 300).label(), None);
        assert_eq!(c(99, 300).label(), None);
        assert_eq!(c(91, 300).label(), None);
        assert_eq!(c(90, 300).label().as_deref(), Some("9"));
        assert_eq!(c(81, 300).label().as_deref(), Some("9"));
        assert_eq!(c(10, 300).label().as_deref(), Some("1"));
        assert_eq!(c(9, 300).label().as_deref(), Some("0.9"));
        assert_eq!(c(0, 300).label(), None);
    }
}

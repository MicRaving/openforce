// SPDX-License-Identifier: GPL-3.0-or-later
//! A vertical scroll bar: its art, its rectangles and the four ways the player scrolls a list
//! (`CMnuScrollbar`, UI-01-196/212).
//!
//! # What is exact
//!
//! * A bar is 40 px wide and carries **its own picture**, which already draws the two end arrows
//!   and their ornaments: `ui_oth_scrollbar_border` (40 x 249 + an 18-px bottom piece = 40 x 267,
//!   `0x00A21870`, `0x009B87A0`) and, for the bind-point list's shorter bar,
//!   `ui_oth_scrollbar_border_04` (one 40 x 208 quad, `0x00A53ED0`). The separate
//!   `ui_btn_scrollbar_arrow_{up,down}_{default,pressed}` pictures are the *button faces*; drawn
//!   over the bar's own heads they gave two heads per end (owner, 2026-12-06: "the arrow buttons
//!   sit over the end caps twice and misaligned"), so the bar's picture is drawn once and a press
//!   moves the list at once.
//! * The thumb is its own picture, 10 px wide: `ui_oth_scrollbar_bar` (10 x 141) in the 267-px
//!   bars, `ui_oth_scrollbar_bar_small` (10 x 75) in the bind-point list's (`0x00A53ED0`).
//! * The parts sit at fixed offsets inside the bar, from the three Init call sites (`0x00A53ED0`,
//!   `0x00A21870`, `0x009B87A0`): see [`ScrollBarParts`].
//! * The bar reports its position as a percentage of the track (`0x0092BB10`, UI-01-212): the
//!   thumb's offset over the room it has, so the last page reaches the end.
//!
//! # What is ours
//!
//! * The thumb's *length* is the visible share of the list (`track * page / total`), at least
//!   12 px so a grip stays grabbable; the engine's own sizing was not read.
//! * The page step of a track click (the list's visible rows) and the wheel's one row per notch.

use crate::assets::AssetLoader;
use crate::hud::Area;
use crate::paint::Paint;
use crate::skin::Skin;

/// The shortest thumb, so a list with thousands of rows keeps a grabbable grip (ours).
pub const MIN_THUMB: i32 = 12;

/// A bar's pictures (UI-01-196: a `CMnuScrollbar` owns the bar's own picture and three button
/// faces: the up arrow, the down arrow and the thumb).
#[derive(Clone, Debug, Default)]
pub struct ScrollBarArt {
    /// The bar's own picture: the frame, the two arrow heads and the groove.
    pub border: Option<Skin>,
    /// The thumb's picture, 10 px wide.
    pub bar: Option<Skin>,
    /// The up arrow's faces: `[default, pressed]`.
    pub up: [Option<Skin>; 2],
    /// The down arrow's faces: `[default, pressed]`.
    pub down: [Option<Skin>; 2],
}

impl ScrollBarArt {
    /// The art named by one `CMnuScrollbar` Init: the bar's picture and the thumb's.
    pub fn load(loader: &mut AssetLoader, border: &str, bar: &str) -> ScrollBarArt {
        let mut skin = |name: &str| Skin::load(loader, name).ok();
        ScrollBarArt {
            border: skin(border),
            bar: skin(bar),
            up: [
                skin("ui_btn_scrollbar_arrow_up_default"),
                skin("ui_btn_scrollbar_arrow_up_pressed"),
            ],
            down: [
                skin("ui_btn_scrollbar_arrow_down_default"),
                skin("ui_btn_scrollbar_arrow_down_pressed"),
            ],
        }
    }

    /// The 40 x 267 bar of the save/load list and the quest book (`sbGames`, `sbQuestMain`).
    pub fn tall(loader: &mut AssetLoader) -> ScrollBarArt {
        Self::load(
            loader,
            "ui_oth_scrollbar_border.msb",
            "ui_oth_scrollbar_bar.msb",
        )
    }

    /// The 40 x 208 bar of the bind-point list (`sbListbox`, `0x00A53ED0`).
    pub fn small(loader: &mut AssetLoader) -> ScrollBarArt {
        Self::load(
            loader,
            "ui_oth_scrollbar_border_04.msb",
            "ui_oth_scrollbar_bar_small.msb",
        )
    }
}

/// Where a bar's parts sit, in canvas pixels (absolute). Every number is one Init's argument
/// (`0x00A53ED0`, `0x00A21870`, `0x009B87A0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollBarParts {
    /// The bar itself, 40 px wide.
    pub bar: Area,
    /// `< >Scrollbar_btUpLeft`: the up arrow's button.
    pub up: Area,
    /// `< >Scrollbar_btDownRight`: the down arrow's button.
    pub down: Area,
    /// `< >Scrollbar_btSlider` at its first layout: the groove the thumb travels in.
    pub track: Area,
}

impl ScrollBarParts {
    /// The 40 x 267 bar at `(x, y)`: arrows `(3, 3)` and `(3, 234)`, 32 x 27; the track
    /// `(15, 36, 10, 192)` (`0x00A21870` `sbGames`, `0x009B87A0` `sbQuestMain`).
    pub const fn tall(x: i32, y: i32) -> ScrollBarParts {
        ScrollBarParts {
            bar: (x, y, 40, 267),
            up: (x + 3, y + 3, 32, 27),
            down: (x + 3, y + 234, 32, 27),
            track: (x + 15, y + 36, 10, 192),
        }
    }

    /// The quest book's *detail* bar: the same, its groove one pixel left (`0x009B87A0`'s
    /// `sbQuestDetail` passed `(14, 36, 10, 192)`).
    pub const fn tall_detail(x: i32, y: i32) -> ScrollBarParts {
        ScrollBarParts {
            bar: (x, y, 40, 267),
            up: (x + 3, y + 3, 32, 27),
            down: (x + 3, y + 234, 32, 27),
            track: (x + 14, y + 36, 10, 192),
        }
    }

    /// The 40 x 208 bar of the bind-point list at `(x, y)`: arrows `(3, 4)` and `(3, 174)`,
    /// 32 x 27; the track `(14, 37, 10, 133)` (`0x00A53ED0`).
    pub const fn small(x: i32, y: i32) -> ScrollBarParts {
        ScrollBarParts {
            bar: (x, y, 40, 208),
            up: (x + 3, y + 4, 32, 27),
            down: (x + 3, y + 174, 32, 27),
            track: (x + 14, y + 37, 10, 133),
        }
    }

    /// A bar of a height of our own (the Mods tab's list): the 267-px bar's offsets, its groove
    /// stretched to leave the two 27-px arrows their places. Ours.
    pub fn of_height(x: i32, y: i32, h: u32) -> ScrollBarParts {
        let h = h.max(96);
        let head = 36;
        let foot = 39;
        ScrollBarParts {
            bar: (x, y, 40, h),
            up: (x + 3, y + 3, 32, 27),
            down: (x + 3, y + i32::try_from(h).unwrap_or(0) - 33, 32, 27),
            track: (
                x + 15,
                y + head,
                10,
                h.saturating_sub(head as u32 + foot as u32),
            ),
        }
    }
}

/// What the pointer is on, inside one bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollHit {
    /// The up arrow's button.
    Up,
    /// The down arrow's button.
    Down,
    /// The groove above the thumb: one page up.
    PageUp,
    /// The groove below the thumb: one page down.
    PageDown,
    /// The thumb itself (a press starts a drag).
    Thumb,
    /// The bar's frame, or the groove where the thumb lies: nothing.
    Bar,
    /// Outside the bar.
    Outside,
}

impl ScrollHit {
    /// Whether the hit is the bar's own (the caller keeps the press from the list behind it).
    pub fn is_bar(self) -> bool {
        !matches!(self, ScrollHit::Outside)
    }
}

/// The thumb's rectangle in a bar: its top edge and its height, in canvas pixels.
///
/// Its length is the visible share of the list (`track * page / total`, at least
/// [`MIN_THUMB`]) and its place is the scroll position over the room it has, so the last row
/// puts it at the groove's end (the percentage rule of `0x0092BB10`, UI-01-212).
pub fn thumb(parts: &ScrollBarParts, top: usize, total: usize, page: usize) -> (i32, i32) {
    let track = i32::try_from(parts.track.3).unwrap_or(0);
    let page = page.max(1);
    let total = total.max(1);
    if total <= page {
        // The whole list shows: the thumb fills the groove (the engine draws no shorter grip).
        return (parts.track.1, track);
    }
    let len =
        i64::from(track) * i64::try_from(page).unwrap_or(1) / i64::try_from(total).unwrap_or(1);
    let len = i32::try_from(len)
        .unwrap_or(track)
        .clamp(MIN_THUMB.min(track), track);
    let room = track - len;
    let max_top = total - page;
    let offset = if max_top == 0 {
        0
    } else {
        i64::from(room) * i64::try_from(top).unwrap_or(0) / i64::try_from(max_top).unwrap_or(1)
    };
    (parts.track.1 + i32::try_from(offset).unwrap_or(0), len)
}

/// The hit of a canvas position inside (or outside) a bar.
pub fn hit(
    parts: &ScrollBarParts,
    x: i32,
    y: i32,
    top: usize,
    total: usize,
    page: usize,
) -> ScrollHit {
    let inside = |a: Area| x >= a.0 && y >= a.1 && x < a.0 + a.2 as i32 && y < a.1 + a.3 as i32;
    if !inside(parts.bar) {
        return ScrollHit::Outside;
    }
    if inside(parts.up) {
        return ScrollHit::Up;
    }
    if inside(parts.down) {
        return ScrollHit::Down;
    }
    let (thumb_y, thumb_h) = thumb(parts, top, total, page);
    if inside(parts.track) {
        if y < thumb_y {
            return ScrollHit::PageUp;
        }
        if y >= thumb_y + thumb_h {
            return ScrollHit::PageDown;
        }
        return ScrollHit::Thumb;
    }
    // The thumb is drawn within the groove, but a grip slightly over its edge still counts.
    if x >= parts.track.0
        && x < parts.track.0 + parts.track.2 as i32
        && y >= thumb_y
        && y < thumb_y + thumb_h
    {
        return ScrollHit::Thumb;
    }
    ScrollHit::Bar
}

/// The first row shown after a click on `hit` (arrows step one row, the groove one page).
pub fn step(hit: ScrollHit, top: usize, total: usize, page: usize) -> usize {
    let page = page.max(1);
    let delta: i64 = match hit {
        ScrollHit::Up => -1,
        ScrollHit::Down => 1,
        ScrollHit::PageUp => -(page as i64),
        ScrollHit::PageDown => page as i64,
        _ => 0,
    };
    let max_top = total.saturating_sub(page);
    (i64::try_from(top).unwrap_or(0) + delta).clamp(0, i64::try_from(max_top).unwrap_or(0)) as usize
}

/// The first row shown while the thumb is dragged to canvas `y`, from the grab point
/// `(grab_y, top0)`: the thumb follows the pointer over the groove (UI-01-212's percentage,
/// inverted).
pub fn drag(
    parts: &ScrollBarParts,
    top0: usize,
    total: usize,
    page: usize,
    grab_y: i32,
    y: i32,
) -> usize {
    let track = i32::try_from(parts.track.3).unwrap_or(0);
    let page = page.max(1);
    let total = total.max(1);
    if total <= page || track == 0 {
        return 0;
    }
    let (_, thumb_h) = thumb(parts, top0, total, page);
    let room = (track - thumb_h).max(1);
    let max_top = total - page;
    let moved = i64::from(y - grab_y) * i64::try_from(max_top).unwrap_or(0) / i64::from(room);
    (i64::try_from(top0).unwrap_or(0) + moved).clamp(0, i64::try_from(max_top).unwrap_or(0))
        as usize
}

/// Draw a bar: its own picture (frame, the two arrow heads and the groove) and the thumb.
///
/// The heads are part of the bar's picture; the separate arrow pictures are their *button faces*
/// and sit inside those heads, so drawing one over the other showed two arrows (owner,
/// 2026-12-06). A press is answered by the list moving at once, not by a second picture.
pub fn draw(
    paint: &mut Paint,
    art: &ScrollBarArt,
    parts: &ScrollBarParts,
    top: usize,
    total: usize,
    page: usize,
) {
    match art.border.as_ref() {
        Some(border) => {
            paint.skin_in(border, parts.bar);
        }
        None => {
            // A bar without its picture still shows its arrows and groove.
            paint.fill(parts.bar, [10, 8, 5, 220]);
            if let Some(up) = art.up[0].as_ref() {
                paint.skin_in(up, parts.up);
            }
            if let Some(down) = art.down[0].as_ref() {
                paint.skin_in(down, parts.down);
            }
        }
    }
    let (y, h) = thumb(parts, top, total, page);
    let area = (
        parts.track.0,
        y,
        parts.track.2,
        u32::try_from(h).unwrap_or(0),
    );
    match art.bar.as_ref() {
        Some(bar) => {
            paint.skin_in(bar, area);
        }
        None => paint.fill(area, [150, 120, 52, 255]),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_are_the_engines() {
        let tall = ScrollBarParts::tall(670, 193);
        assert_eq!(tall.bar, (670, 193, 40, 267));
        assert_eq!(tall.up, (673, 196, 32, 27));
        assert_eq!(tall.down, (673, 427, 32, 27));
        assert_eq!(tall.track, (685, 229, 10, 192));
        let small = ScrollBarParts::small(354, 54);
        assert_eq!(small.bar, (354, 54, 40, 208));
        assert_eq!(small.up, (357, 58, 32, 27));
        assert_eq!(small.down, (357, 228, 32, 27));
        assert_eq!(small.track, (368, 91, 10, 133));
    }

    #[test]
    fn the_thumb_fills_the_groove_when_the_list_fits_and_is_a_share_otherwise() {
        let parts = ScrollBarParts::tall(0, 0);
        assert_eq!(thumb(&parts, 0, 5, 14), (36, 192));
        // 40 rows in a 14-row page: 192 * 14 / 40 = 67 px, at the groove's top.
        let (y, h) = thumb(&parts, 0, 40, 14);
        assert_eq!((y, h), (36, 67));
        // The last row puts its bottom edge on the groove's end.
        let (y, _) = thumb(&parts, 26, 40, 14);
        assert_eq!(y + h, 36 + 192);
    }

    #[test]
    fn a_click_steps_pages_and_clamps_at_both_ends() {
        assert_eq!(step(ScrollHit::Down, 0, 40, 14), 1);
        assert_eq!(step(ScrollHit::Up, 0, 40, 14), 0);
        assert_eq!(step(ScrollHit::PageDown, 0, 40, 14), 14);
        assert_eq!(step(ScrollHit::PageDown, 20, 40, 14), 26);
        assert_eq!(step(ScrollHit::PageUp, 3, 40, 14), 0);
    }

    #[test]
    fn the_hit_splits_the_groove_at_the_thumb() {
        let parts = ScrollBarParts::tall(670, 193);
        assert_eq!(hit(&parts, 680, 200, 0, 40, 14), ScrollHit::Up);
        assert_eq!(hit(&parts, 680, 440, 26, 40, 14), ScrollHit::Down);
        // Above the thumb pages up, below it pages down; on it starts a drag (13 rows down: the
        // 67-px thumb sits at 291..358 of the groove's 229..421).
        assert_eq!(hit(&parts, 690, 250, 13, 40, 14), ScrollHit::PageUp);
        assert_eq!(hit(&parts, 690, 400, 13, 40, 14), ScrollHit::PageDown);
        assert_eq!(hit(&parts, 690, 300, 13, 40, 14), ScrollHit::Thumb);
        // Outside the bar is not the bar's.
        assert_eq!(hit(&parts, 0, 0, 0, 40, 14), ScrollHit::Outside);
    }

    #[test]
    fn dragging_the_thumb_follows_the_pointer() {
        let parts = ScrollBarParts::tall(0, 0);
        // Grab at the thumb's top (36) and drag to the groove's end: the last row.
        assert_eq!(drag(&parts, 0, 40, 14, 40, 36 + 192), 26);
        assert_eq!(drag(&parts, 0, 40, 14, 40, 36 - 100), 0);
        // Half the room is half the list (67-px thumb, 62 of its 125 px of room).
        assert_eq!(drag(&parts, 0, 40, 14, 36, 36 + (192 - 67) / 2), 12);
    }
}

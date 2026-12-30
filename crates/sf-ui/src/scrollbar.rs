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
//! * The thumb's length is the visible share of the groove (`groove * shown / rows`) at
//!   `groove * first / rows`; below the 30-px floor it is the floor, placed over the room to the
//!   down arrow (`0x00931A00`, the listbox refresh `0x009234F0`; UI-01-321 round 2).
//! * A bar for a height of our own takes the engine picture nearest that height
//!   ([`Variant::nearest`]); the engine names one fixed picture per window.
//!
//! # What is ours
//!
//! * The string-grid lists (save/load, quest book) use the listbox's sizing too: the engine's
//!   grids never resize their thumb and what it then draws is unread.
//! * The page step of a track click (the list's visible rows; a string grid steps one row) and
//!   the wheel's one row per notch.

use crate::assets::AssetLoader;
use crate::hud::Area;
use crate::paint::Paint;
use crate::skin::Skin;

/// The shortest thumb: 30 px, what every list window's Init sets (`+0x371`, `0x00932890`; the
/// constructor's 9 is never left in a list bar).
pub const MIN_THUMB: i32 = 30;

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

    /// The art of a bar of a height of our own (the Mods tab's list): the engine's border
    /// variant nearest that height ([`Variant::nearest`]) with its own thumb picture.
    pub fn of_height(loader: &mut AssetLoader, h: u32) -> ScrollBarArt {
        let variant = Variant::nearest(h);
        Self::load(loader, variant.border, variant.thumb)
    }
}

/// One of the engine's scroll bar pictures and the part offsets its windows' Inits pass
/// (UI-01-321 round 2: every Init names one fixed picture; nothing picks a variant by height).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Variant {
    /// The bar's own picture.
    pub border: &'static str,
    /// The thumb's picture.
    pub thumb: &'static str,
    /// The bar's height the picture is drawn at by the engine.
    pub height: u32,
    /// The up arrow's top inside the bar.
    pub up_y: i32,
    /// The down arrow's top, measured from the bar's bottom edge.
    pub down_from_bottom: i32,
    /// The groove's left edge inside the bar.
    pub groove_x: i32,
    /// The groove's top inside the bar.
    pub groove_y: i32,
    /// From the groove's end to the bar's bottom edge.
    pub groove_foot: i32,
}

/// The four pictures the engine's windows use, by height: `_05` (the LAN stage list,
/// `0x00981070`), `_04` (the travel list, `0x00A53ED0`), the base picture (save/load
/// `0x00A21870`, the quest book `0x009B87A0`) and `_03` (the LAN/internet client and host lists,
/// `0x00981070`). `_02` ships but no window names it, so it is not offered.
pub const VARIANTS: [Variant; 4] = [
    Variant {
        border: "ui_oth_scrollbar_border_05.msb",
        thumb: "ui_oth_scrollbar_bar.msb",
        height: 172,
        up_y: 4,
        down_from_bottom: 34,
        groove_x: 15,
        groove_y: 36,
        groove_foot: 39,
    },
    Variant {
        border: "ui_oth_scrollbar_border_04.msb",
        thumb: "ui_oth_scrollbar_bar_small.msb",
        height: 208,
        up_y: 4,
        down_from_bottom: 34,
        groove_x: 14,
        groove_y: 37,
        groove_foot: 38,
    },
    Variant {
        border: "ui_oth_scrollbar_border.msb",
        thumb: "ui_oth_scrollbar_bar.msb",
        height: 267,
        up_y: 3,
        down_from_bottom: 33,
        groove_x: 15,
        groove_y: 36,
        groove_foot: 39,
    },
    Variant {
        border: "ui_oth_scrollbar_border_03.msb",
        thumb: "ui_oth_scrollbar_bar.msb",
        height: 352,
        up_y: 4,
        down_from_bottom: 33,
        groove_x: 15,
        groove_y: 37,
        groove_foot: 37,
    },
];

impl Variant {
    /// The picture for a bar of height `h` the engine has no window for (ours, the Mods tab):
    /// the variant whose own height is nearest, so the picture is stretched the least (the
    /// engine itself stretches only once, the base picture to the import list's 352 px,
    /// `0x009FAE50`). A tie takes the taller picture.
    pub fn nearest(h: u32) -> Variant {
        let mut best = VARIANTS[0];
        for v in VARIANTS {
            if v.height.abs_diff(h) <= best.height.abs_diff(h) {
                best = v;
            }
        }
        best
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

    /// A bar of a height of our own (the Mods tab's list): the offsets of the engine's picture
    /// nearest that height ([`Variant::nearest`]), the up arrow and the groove's head from the
    /// top, the down arrow and the groove's foot from the bottom, so the stretched picture's
    /// arrow heads keep their places. Ours.
    pub fn of_height(x: i32, y: i32, h: u32) -> ScrollBarParts {
        let h = h.max(96);
        let v = Variant::nearest(h);
        let hi = i32::try_from(h).unwrap_or(0);
        ScrollBarParts {
            bar: (x, y, 40, h),
            up: (x + 3, y + v.up_y, 32, 27),
            down: (x + 3, y + hi - v.down_from_bottom, 32, 27),
            track: (
                x + v.groove_x,
                y + v.groove_y,
                10,
                u32::try_from(hi - v.groove_y - v.groove_foot).unwrap_or(0),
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
    let max_top = total - page;
    let top = top.min(max_top);
    let (g, shown, first, rows) = (
        i64::from(track),
        i64::try_from(page).unwrap_or(1),
        i64::try_from(top).unwrap_or(0),
        i64::try_from(total).unwrap_or(1),
    );
    let len = g * shown / rows;
    let min = i64::from(MIN_THUMB.min(track));
    if len >= min {
        // The share: `groove * shown / rows` long at `groove * first / rows` (0x00931A00).
        let len = i32::try_from(len).unwrap_or(track);
        let offset = i32::try_from(g * first / rows).unwrap_or(0);
        return (parts.track.1 + offset, len);
    }
    // Below the floor: the floor's length, placed over the room from the groove's head to the
    // down arrow (not the groove's end), by the share of the scrolled rows.
    let room = i64::from(floor_room(parts));
    let offset = room * first / i64::try_from(max_top).unwrap_or(1).max(1);
    (
        parts.track.1 + i32::try_from(offset).unwrap_or(0),
        i32::try_from(min).unwrap_or(track),
    )
}

/// The room a floor-length thumb travels: from the groove's head to the down arrow's near edge,
/// less the floor (`0x00931A00`; 234 - 36 - 30 = 168 in the 267-px bars). Never negative.
fn floor_room(parts: &ScrollBarParts) -> i32 {
    let track = i32::try_from(parts.track.3).unwrap_or(0);
    (parts.down.1 - parts.track.1 - MIN_THUMB.min(track)).max(0)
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

/// The first row shown after a click on `hit` in a **string grid's** bar (the save/load list,
/// the quest book's lists): the engine's grid handler `0x009275F0` steps one row for a click in
/// the groove as for an arrow (events 1/5 up, 2/6 down), it does not page.
pub fn step_grid(hit: ScrollHit, top: usize, total: usize, page: usize) -> usize {
    let as_arrow = match hit {
        ScrollHit::PageUp => ScrollHit::Up,
        ScrollHit::PageDown => ScrollHit::Down,
        other => other,
    };
    step(as_arrow, top, total, page)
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
    let share =
        i64::from(track) * i64::try_from(page).unwrap_or(1) / i64::try_from(total).unwrap_or(1);
    let room = if share < i64::from(MIN_THUMB.min(track)) {
        floor_room(parts)
    } else {
        track - thumb_h
    }
    .max(1);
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
        // The place is `groove * first / rows` (0x00931A00): the last page puts the thumb at
        // 192 * 26 / 40 = 124, its end one pixel short of the groove's by the division.
        let (y, _) = thumb(&parts, 26, 40, 14);
        assert_eq!(y, 36 + 124);
        assert!(y + h <= 36 + 192);
    }

    /// UI-01-321 round 2: below the 30-px floor the thumb is 30 long and travels the room from
    /// the groove's head to the down arrow (234 - 36 - 30 = 168 in the 267-px bars).
    #[test]
    fn a_long_list_gets_the_floor_thumb_over_the_room_to_the_down_arrow() {
        let parts = ScrollBarParts::tall(0, 0);
        // 200 rows in a 14-row page: 192 * 14 / 200 = 13 < 30.
        assert_eq!(thumb(&parts, 0, 200, 14), (36, 30));
        let (y, h) = thumb(&parts, 186, 200, 14);
        assert_eq!(
            (y, h),
            (36 + 168, 30),
            "the last page reaches the down arrow"
        );
        // Half way: 93 of 186 scrolled rows is 84 of the 168.
        assert_eq!(thumb(&parts, 93, 200, 14).0, 36 + 84);
        // The drag inverts the same room.
        assert_eq!(drag(&parts, 0, 200, 14, 40, 40 + 168), 186);
        assert_eq!(drag(&parts, 0, 200, 14, 40, 40 + 84), 93);
    }

    /// scroll-mods-art: a bar of a height of our own takes the nearest engine picture and its
    /// part offsets; the engine's own bars keep theirs.
    #[test]
    fn a_bar_of_our_height_takes_the_nearest_engine_picture() {
        assert_eq!(
            Variant::nearest(392).border,
            "ui_oth_scrollbar_border_03.msb"
        );
        assert_eq!(Variant::nearest(267).border, "ui_oth_scrollbar_border.msb");
        assert_eq!(
            Variant::nearest(200).border,
            "ui_oth_scrollbar_border_04.msb"
        );
        assert_eq!(
            Variant::nearest(150).border,
            "ui_oth_scrollbar_border_05.msb"
        );
        // Each variant at its own height gives the offsets its window's Init passes.
        assert_eq!(
            ScrollBarParts::of_height(0, 0, 267),
            ScrollBarParts::tall(0, 0)
        );
        let travel = ScrollBarParts::of_height(354, 54, 208);
        let small = ScrollBarParts::small(354, 54);
        assert_eq!(
            (travel.up, travel.down, travel.track),
            (small.up, small.down, small.track)
        );
        // The Mods tab's 392-px bar: `_03`'s arrows (3, 4) and 33 px above the foot, its groove
        // from 37 to 37 above the foot.
        let mods = ScrollBarParts::of_height(818, 118, 392);
        assert_eq!(mods.up, (821, 122, 32, 27));
        assert_eq!(mods.down, (821, 118 + 392 - 33, 32, 27));
        assert_eq!(mods.track, (833, 155, 10, 392 - 74));
    }

    /// A string grid's groove click steps one row (0x009275F0), a listbox's pages.
    #[test]
    fn a_string_grid_steps_a_row_for_a_groove_click() {
        assert_eq!(step_grid(ScrollHit::PageDown, 0, 40, 14), 1);
        assert_eq!(step_grid(ScrollHit::PageUp, 5, 40, 14), 4);
        assert_eq!(step_grid(ScrollHit::Down, 0, 40, 14), 1);
        assert_eq!(step(ScrollHit::PageDown, 0, 40, 14), 14);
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

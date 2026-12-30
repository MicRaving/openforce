// SPDX-License-Identifier: GPL-3.0-or-later
//! The global build menu (owner's seventh playtest, UI-01-52): every plan the player's boards
//! hold, grouped by the plans' requirement chain (Tier 1 = no building required, Tier 2 needs a
//! Tier-1 building, ...), as a five-column grid on the right of the 1024x768 canvas with a small
//! divider between the tiers (ours: the owner's requested layout). The art is the original build
//! button set (`ui_btn_build_default/pressed/disabled/bg_green`), the pictures are the plans' own
//! chunk-2012 building pictures (RTS-01-17, UI-01-47).
//!
//! The original opens its plan row from a worker's hammer (the command row fills with the plan
//! icons); the grid and its tier grouping are the owner's requested extension, so the panel's
//! rectangle and labels are ours while the button art and pictures are the game's.

use crate::assets::AssetLoader;
use crate::charwin::ItemArt;
use crate::hud::{Area, BOTTOM_Y};
use crate::paint::{Paint, TextAlign};
use crate::skin::Skin;
use crate::viewport::CANVAS_WIDTH;

/// One buildable plan.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BuildEntry {
    /// The building type (chunk 2029 `BuildingID`).
    pub kind: u8,
    /// The requirement depth: 1 = no other building, 2 = one Tier-1 building, ...
    pub tier: u8,
    pub name: String,
    /// The cost line, e.g. "40 Wood".
    pub cost: String,
    /// The missing requirement, when the building cannot be placed yet.
    pub requires: Option<String>,
    /// The plan item whose picture the button shows (chunk 2003 board/scroll).
    pub icon: Option<u16>,
    /// How many of this building the player has built (the owner's round-63 finding: hovering
    /// a building icon also shows the count; ours reads the world's buildings of the kind).
    pub built: u32,
    pub enabled: bool,
}

/// One place of the global queue row (ours; the original has no plan queue): a plan that waits
/// as a ghost on the map, or a site the queue started, in queue order.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct QueueItem {
    /// The building type.
    pub kind: u8,
    /// The plan item whose picture the place shows.
    pub icon: Option<u16>,
    pub name: String,
    /// `None`: the plan waits (the ghost look). `Some(percent)`: the site stands and is built
    /// that far (the spell slot's recast sweep, [`crate::hud::cooldown_view`]).
    pub progress: Option<u8>,
    /// The builders attached to the site now (0 for a waiting plan).
    pub builders: u8,
    /// The builder places the engine gives the site (its footprint's entry cells, 0 when not
    /// known); a waiting plan shows none.
    pub places: u8,
}

/// What the menu shows: the entries (already in tier order), the plan chosen now and the queued
/// placements behind it.
/// The menu's view hashes itself (the HUD's window key): a change repaints the menu's rectangle.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct BuildMenuView {
    /// The queue row: started sites first, then the waiting plans, in queue order.
    pub queue: Vec<QueueItem>,
    /// How many plans of each race button's board the queue holds (the order of `tabs`).
    pub tab_queued: Vec<u16>,
    /// The races the menu has a button for, in button order (engine race numbers 1..=6, as
    /// [`crate::rtspanel::CUE_RACES`]); polish12 hud12 (f): the menu lists one race's plans at a
    /// time, as the inventory's plans page does (`btRace0..5`, UI-01-163), one button per race.
    pub tabs: Vec<u8>,
    /// The engine race whose picture each tab wears, by tab (a faction wears its engine race's
    /// face, FACTION-01); a tab without an entry wears its own race's.
    pub tab_art: Vec<u8>,
    /// The race whose plans `entries` list (one of `tabs`; 0 without tabs).
    pub race: u8,
    pub entries: Vec<BuildEntry>,
    /// The building type a click chose (the armed placement), shown pressed.
    pub selected: Option<u8>,
    /// How many placements a shift click has queued.
    pub queued: usize,
    /// The board scrolled this many pixels up (0 = the first row). The wheel over the panel sets
    /// it; [`BuildMenuView::max_scroll`] bounds it, so a board that fits does not move.
    pub scroll: u32,
    /// Where a mod UI's document put the panel (`build.panel`, UI-MOD-23), in canvas pixels;
    /// `None` keeps the original place (under the top bar at the right edge).
    pub place: Option<PanelPlace>,
}

/// A panel place a mod UI document gives (ours, UI-MOD-23): the panel's right edge and top, and
/// the most height it may take (it scrolls beyond), all in canvas pixels. The panel keeps its
/// own width (five plan columns).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PanelPlace {
    pub right: i32,
    pub top: i32,
    pub max_height: i32,
}

/// The menu's art: the original build button skins.
#[derive(Clone, Default)]
pub struct BuildMenuArt {
    pub normal: Option<Skin>,
    pub pressed: Option<Skin>,
    pub disabled: Option<Skin>,
    /// The green ground of an affordable plan (`ui_btn_build_bg_green`).
    pub affordable: Option<Skin>,
    /// The pager's arrows (left, right; `ui_btn_togglearrow_{left,right}_default`, 53 x 40):
    /// the engine's own plan-container pager (UI-01-39's `navLeft`), whose arrows flank the
    /// page number. The grid is ours, so its pager place (the footer's right end, scaled to
    /// the band) is ours too; the art is the engine's.
    pub pager: [Option<Skin>; 2],
    /// The race buttons' pictures (`ui_btn_race_<race>`, the worker's face the inventory's race
    /// buttons and the monument's first button wear), by engine race 1..=6.
    pub races: [Option<Skin>; 6],
    /// The shape mask of the plan pictures (I3, UI-01-78), loaded but not applied: the owner's
    /// round-47 finding, item 14 - NO bottom-bar icon is cut out, the original draws them
    /// square (the round-40 lane's cut made the buildings round).
    pub mask: Option<crate::skin::AlphaMask>,
}

impl BuildMenuArt {
    pub fn load(loader: &mut AssetLoader) -> BuildMenuArt {
        let mut get = |name: &str| Skin::load(loader, name).ok();
        BuildMenuArt {
            normal: get("ui_btn_build_default.msb"),
            pressed: get("ui_btn_build_pressed.msb"),
            disabled: get("ui_btn_build_disabled.msb"),
            affordable: get("ui_btn_build_bg_green.msb"),
            pager: [
                get("ui_btn_togglearrow_left_default.msb"),
                get("ui_btn_togglearrow_right_default.msb"),
            ],
            races: crate::rtspanel::CUE_RACES.map(|race| get(&format!("ui_btn_race_{race}.msb"))),
            mask: crate::skin::AlphaMask::load(loader, "ui_btn_alpha_actionspell"),
        }
    }
}

/// The owner's layout: five columns on the **right** of the canvas, a small divider per tier.
pub const COLUMNS: usize = 5;
/// One plan button (the original build skin is 58 x 56).
pub const BUTTON: (u32, u32) = (58, 56);
/// Between two buttons.
const GAP: i32 = 4;
/// Column pitch (button + gap).
const PITCH: i32 = BUTTON.0 as i32 + GAP;
/// The panel's inner margin.
const MARGIN: i32 = 6;
/// The panel's width: five buttons, four gaps and the margin on both sides.
pub const PANEL_WIDTH: u32 =
    (COLUMNS as i32 * BUTTON.0 as i32 + (COLUMNS as i32 - 1) * GAP + 2 * MARGIN) as u32;
/// The panel's right edge, 8 px inside the canvas: the right part of the screen.
pub const PANEL_RIGHT: i32 = CANVAS_WIDTH as i32 - 8;
/// The panel's top edge, under the top bar.
pub const PANEL_TOP: i32 = 112;
/// The panel keeps this far above the bottom panel's top edge.
const BOTTOM_GAP: i32 = 8;
/// The header's band ("Build").
const HEADER: i32 = 22;
/// The race buttons' band under the header: a 48 x 26 button per race, three pixels apart (six
/// of them fill the panel's width), and a gap before the first tier.
const TAB: (u32, u32) = (48, 26);
const TAB_GAP: i32 = 3;
const TAB_BAND: i32 = TAB.1 as i32 + 4;
/// One row's band (button + gap).
const ROW_STEP: i32 = BUTTON.1 as i32 + GAP;
/// The footer's band (the hovered plan's name, cost and requirement).
const FOOTER: i32 = 18;
/// The band a tier divider takes (its line and the "Tier N" label).
const DIVIDER: i32 = 16;
/// The pager's arrows in the footer: the engine's 53 x 40 toggle arrows scaled to the band
/// (53:40 as 24:18).
const PAGER_ARROW: (u32, u32) = (24, 18);
const PANEL_BACK: [u8; 4] = [12, 10, 8, 238];
const PANEL_EDGE: [u8; 4] = [92, 74, 42, 255];
const DIVIDER_COLOUR: [u8; 4] = [74, 60, 36, 255];
const SELECTED_EDGE: [u8; 4] = [222, 186, 96, 255];
const WHITE_EDGE: [u8; 4] = [236, 230, 205, 255];
const FONT: u8 = 6;
const WHITE: [u8; 3] = [236, 230, 205];
const GOLD: [u8; 3] = [222, 186, 96];
const RED: [u8; 3] = [214, 116, 100];

/// The queue places the row can show: a row of [`queue_columns`], at most this many rows.
const QUEUE_MAX_ROWS: usize = 3;
/// The air above and between the queue row's places.
const QUEUE_GAP: i32 = 3;
/// The empty place's ground (the production queue's, `rtspanel`'s slot back).
const QUEUE_BACK: [u8; 4] = [30, 25, 18, 255];

/// A queue place is the unit production queue's waiting slot (`rtspanel::queue_slot`): its size
/// and the pitch between two of them.
fn queue_cell() -> (u32, u32, i32) {
    let (first, second) = (
        crate::rtspanel::queue_slot(0),
        crate::rtspanel::queue_slot(1),
    );
    (first.2, first.3, second.0 - first.0)
}

/// How many places fit in one row of the panel.
fn queue_columns() -> usize {
    let (w, _, pitch) = queue_cell();
    let room = PANEL_WIDTH as i32 - 2 * MARGIN;
    usize::try_from((room - w as i32) / pitch.max(1) + 1).unwrap_or(1)
}

/// What a press in the board's own scroll bar is (ours, round 31).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarHit {
    /// The thumb itself: a press starts a drag.
    Thumb,
    /// The strip above the thumb: one page up.
    Above,
    /// The strip below the thumb: one page down.
    Below,
}

/// The board's own bar's width, in canvas pixels (ours).
const BAR_WIDTH: i32 = 3;

impl BuildMenuView {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.tabs.is_empty()
    }

    /// How many queue places are drawn (the row's rows are capped).
    pub fn queue_shown(&self) -> usize {
        self.queue.len().min(queue_columns() * QUEUE_MAX_ROWS)
    }

    /// The height of the queue row's band above the footer (0 without a queue).
    fn queue_band(&self) -> i32 {
        let shown = self.queue_shown();
        if shown == 0 {
            return 0;
        }
        let (_, h, _) = queue_cell();
        let rows = i32::try_from(shown.div_ceil(queue_columns())).unwrap_or(1);
        QUEUE_GAP + rows * (h as i32 + QUEUE_GAP)
    }

    /// The bottom band the plans never cover: the queue row and the footer.
    fn foot(&self) -> i32 {
        FOOTER + self.queue_band()
    }

    /// The canvas rectangle of queue place `i` (the row sits above the footer).
    pub fn queue_slot_area(&self, i: usize) -> Option<Area> {
        if i >= self.queue_shown() {
            return None;
        }
        let (w, h, pitch) = queue_cell();
        let cols = queue_columns();
        let area = self.area();
        let bottom = area.1 + i32::try_from(area.3).unwrap_or(0);
        let top = bottom - self.foot() + QUEUE_GAP;
        let (col, row) = (
            i32::try_from(i % cols).unwrap_or(0),
            i32::try_from(i / cols).unwrap_or(0),
        );
        Some((
            area.0 + MARGIN + pitch * col,
            top + row * (h as i32 + QUEUE_GAP),
            w,
            h,
        ))
    }

    /// The queue place under a canvas position.
    pub fn queue_hit(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.queue_shown()).find(|i| self.queue_slot_area(*i).is_some_and(|a| inside(a, x, y)))
    }

    /// The header's height with the race buttons under it (when the menu has any).
    fn head(&self) -> i32 {
        HEADER + if self.tabs.is_empty() { 0 } else { TAB_BAND }
    }

    /// The canvas rectangle of race button `i` (the order of [`BuildMenuView::tabs`]).
    pub fn tab_area(&self, i: usize) -> Option<Area> {
        if i >= self.tabs.len() {
            return None;
        }
        let area = self.area();
        let step = TAB.0 as i32 + TAB_GAP;
        Some((
            area.0 + MARGIN + step * i32::try_from(i).unwrap_or(0),
            area.1 + HEADER,
            TAB.0,
            TAB.1,
        ))
    }

    /// The band the footer line is written in: the panel's width from its left edge, and on to the
    /// canvas' right edge. The line is not cut at the panel's edge, so it may be wider than the
    /// panel and a full paint writes it as far as the canvas reaches; the band a partial repaint
    /// clears and paints must reach as far too, wherever a mod UI places the panel (UI-MOD-23) -
    /// not stop at a multiple of the panel's width (PERF-01-R27-perf207-8).
    pub fn footer_area(&self) -> Area {
        let (x, y, w, h) = self.area();
        let room = u32::try_from(CANVAS_WIDTH as i32 - x).unwrap_or(0);
        (
            x,
            y + i32::try_from(h).unwrap_or(0) - FOOTER,
            room.max(w),
            u32::try_from(FOOTER).unwrap_or(0),
        )
    }

    /// The race whose button lies under a canvas position.
    pub fn tab_hit(&self, x: i32, y: i32) -> Option<u8> {
        (0..self.tabs.len())
            .find(|i| self.tab_area(*i).is_some_and(|a| inside(a, x, y)))
            .and_then(|i| self.tabs.get(i).copied())
    }

    /// The rows in draw order: one per (tier, [`COLUMNS`]-button band), each with the y offset of
    /// its button band from the panel's top (a new tier's first row starts after its divider).
    fn row_layout(&self) -> Vec<(u8, Vec<usize>, i32)> {
        let mut out: Vec<(u8, Vec<usize>, i32)> = Vec::new();
        let mut y = self.head();
        let mut last_tier: Option<u8> = None;
        let mut current: Option<(u8, Vec<usize>)> = None;
        for (i, e) in self.entries.iter().enumerate() {
            let start = match &current {
                Some((tier, row)) => *tier != e.tier || row.len() >= COLUMNS,
                None => true,
            };
            if start {
                if let Some((tier, row)) = current.take() {
                    out.push((tier, row, y));
                    y += ROW_STEP;
                }
                if last_tier != Some(e.tier) {
                    y += DIVIDER;
                    last_tier = Some(e.tier);
                }
                current = Some((e.tier, Vec::new()));
            }
            if let Some((_, row)) = current.as_mut() {
                row.push(i);
            }
        }
        if let Some((tier, row)) = current {
            out.push((tier, row, y));
        }
        out
    }

    /// The panel rectangle for the current entries: five columns wide, on the right, its height
    /// following the tier rows and kept above the bottom panel. A board taller than the space
    /// between the bars is scrolled by [`BuildMenuView::scroll`] (the wheel over the panel).
    pub fn area(&self) -> Area {
        let h = self.visible_height();
        let (right, top) = self
            .place
            .map_or((PANEL_RIGHT, PANEL_TOP), |p| (p.right, p.top));
        (
            right - i32::try_from(PANEL_WIDTH).unwrap_or(0),
            top,
            PANEL_WIDTH,
            u32::try_from(h).unwrap_or(0),
        )
    }

    /// The most height the panel may take: down to the bottom panel, or the height a mod UI's
    /// place gives (at least one row with its header and footer, so the board stays usable).
    fn max_height(&self) -> i32 {
        match self.place {
            Some(p) => {
                // The first row's own top (its tier divider above it) plus the row and footer.
                let first = self
                    .row_layout()
                    .first()
                    .map_or(self.head(), |(_, _, top)| *top);
                p.max_height.max(first + ROW_STEP + self.foot())
            }
            None => BOTTOM_Y - BOTTOM_GAP - PANEL_TOP,
        }
    }

    /// The height the whole board needs, unclipped (header, the tier rows and the footer).
    fn content_height(&self) -> i32 {
        let rows = self.row_layout();
        let h = rows
            .last()
            .map_or(self.head() + self.foot(), |(_, _, top)| {
                top + ROW_STEP + self.foot()
            });
        h.max(self.head() + self.foot() + ROW_STEP)
    }

    /// The visible panel height: the board's, kept above the bottom panel.
    fn visible_height(&self) -> i32 {
        self.content_height().min(self.max_height())
    }

    /// How far the board can scroll (0 when the whole board fits).
    pub fn max_scroll(&self) -> i32 {
        (self.content_height() - self.visible_height()).max(0)
    }

    /// The scroll in pixels, clamped to the board.
    pub fn scroll_px(&self) -> i32 {
        i32::try_from(self.scroll)
            .unwrap_or(0)
            .clamp(0, self.max_scroll())
    }

    /// Put the scroll at these pixels, clamped to the board (a thumb drag, ours).
    pub fn set_scroll_px(&mut self, px: i32) {
        self.scroll = u32::try_from(px.clamp(0, self.max_scroll())).unwrap_or(0);
    }

    /// The board's own bar at the panel's right edge, when the board is taller than it: the
    /// strip it runs in and the thumb (ours, 3 px wide). The draw and the clicks share it.
    pub fn bar_parts(&self) -> Option<(Area, Area)> {
        let max = self.max_scroll();
        if max <= 0 {
            return None;
        }
        let area = self.area();
        let track_top = area.1 + self.head();
        let track_h = (i32::try_from(area.3).unwrap_or(0) - self.head() - self.foot()).max(1);
        let thumb_h = (track_h * track_h / self.content_height()).clamp(12, track_h);
        let off = (track_h - thumb_h) * self.scroll_px() / max;
        let track = (
            area.0 + i32::try_from(area.2).unwrap_or(0) - BAR_WIDTH,
            track_top,
            BAR_WIDTH as u32,
            u32::try_from(track_h).unwrap_or(1),
        );
        let thumb = (
            track.0,
            track_top + off,
            BAR_WIDTH as u32,
            u32::try_from(thumb_h).unwrap_or(3),
        );
        Some((track, thumb))
    }

    /// What a press in the board's bar is: the thumb, the strip above it or the strip below.
    pub fn bar_hit(&self, x: i32, y: i32) -> Option<BarHit> {
        let (track, thumb) = self.bar_parts()?;
        let in_strip = x >= track.0 && x < track.0 + track.2 as i32 && y >= track.1;
        if !in_strip || y >= track.1 + track.3 as i32 {
            return None;
        }
        Some(if y < thumb.1 {
            BarHit::Above
        } else if y >= thumb.1 + thumb.3 as i32 {
            BarHit::Below
        } else {
            BarHit::Thumb
        })
    }

    /// The scroll a thumb drag asks for, from a press at `grab_y` that began at `top0` (pixels).
    pub fn bar_drag(&self, top0: i32, grab_y: i32, y: i32) -> i32 {
        let Some((track, thumb)) = self.bar_parts() else {
            return self.scroll_px();
        };
        let room =
            (i32::try_from(track.3).unwrap_or(1) - i32::try_from(thumb.3).unwrap_or(0)).max(1);
        let want = top0 + (y - grab_y) * self.max_scroll() / room;
        want.clamp(0, self.max_scroll())
    }

    /// One page of the board in pixels (a click in the bar's strip scrolls this far, ours).
    pub fn bar_page_px(&self) -> i32 {
        (self.page_height() / ROW_STEP).max(1) * ROW_STEP
    }

    /// Scroll by `rows` (positive is down), clamped to the board. Returns the new offset.
    pub fn scroll_by(&mut self, rows: i32) -> u32 {
        let want = self.scroll_px() + rows * ROW_STEP;
        let clamped = want.clamp(0, self.max_scroll());
        self.scroll = u32::try_from(clamped).unwrap_or(0);
        self.scroll
    }

    /// The content band one page shows (the visible panel height less its header and footer).
    fn page_height(&self) -> i32 {
        (self.max_height() - self.head() - self.foot()).max(ROW_STEP)
    }

    /// How many pages the board has (1 when it fits; a page is one content band, the engine's
    /// container pages its list by the viewport, UI-01-39).
    pub fn page_count(&self) -> usize {
        let scrollable = self.max_scroll();
        if scrollable <= 0 {
            return 1;
        }
        let ph = self.page_height();
        usize::try_from((scrollable + ph - 1) / ph).unwrap_or(1)
    }

    /// The page the board is on now (0-based).
    pub fn page(&self) -> usize {
        usize::try_from(self.scroll_px() / self.page_height()).unwrap_or(0)
    }

    /// Flip one page (`-1` up, `1` down), clamped to the board. Returns the new scroll. The
    /// flip lands on the target page's boundary whatever offset a wheel scroll left the board
    /// at: the target page is the page the board is on now, so flipping up and down from a
    /// mid-page offset returns to it.
    pub fn flip_page(&mut self, dir: i32) -> u32 {
        let page = self.page() as i32 + dir;
        let clamped = (page * self.page_height()).clamp(0, self.max_scroll());
        self.scroll = u32::try_from(clamped).unwrap_or(0);
        self.scroll
    }

    /// The two pager arrow areas (left, right) when the board has more than one page: the
    /// engine's pager draws the arrows with the page number between them (UI-01-39's
    /// `navLeft`); ours sits in the footer's right end, the 53 x 40 arrows scaled to the band.
    pub fn pager_areas(&self) -> Option<(Area, Area)> {
        if self.page_count() <= 1 {
            return None;
        }
        let area = self.area();
        let y = area.1 + i32::try_from(area.3).unwrap_or(0) - FOOTER;
        let right = area.0 + i32::try_from(area.2).unwrap_or(0) - MARGIN;
        let aw = i32::try_from(PAGER_ARROW.0).unwrap_or(1);
        Some((
            (right - 2 * aw, y, PAGER_ARROW.0, PAGER_ARROW.1),
            (right - aw, y, PAGER_ARROW.0, PAGER_ARROW.1),
        ))
    }

    /// The pager arrow under a canvas position: `-1` left, `1` right.
    pub fn pager_hit(&self, x: i32, y: i32) -> Option<i32> {
        let (left, right) = self.pager_areas()?;
        if inside(left, x, y) {
            Some(-1)
        } else if inside(right, x, y) {
            Some(1)
        } else {
            None
        }
    }

    /// The rows: one per (tier, [`COLUMNS`]-button band) pair, in entry order (tests).
    #[cfg(test)]
    fn rows(&self) -> Vec<Vec<usize>> {
        self.row_layout()
            .into_iter()
            .map(|(_, row, _)| row)
            .collect()
    }

    /// The canvas rectangle of the button of `entry`, if it is shown.
    pub fn entry_area(&self, kind: u8) -> Option<Area> {
        let index = self.entries.iter().position(|e| e.kind == kind)?;
        self.entry_area_at(index)
    }

    /// The canvas rectangle of the entry at `index`, when it is inside the visible band.
    pub fn entry_area_at(&self, index: usize) -> Option<Area> {
        let area = self.area();
        let top = area.1;
        let bottom = top + i32::try_from(area.3).unwrap_or(0);
        let scroll = self.scroll_px();
        let (_, row, row_top) = self
            .row_layout()
            .into_iter()
            .find(|(_, row, _)| row.contains(&index))?;
        let col = row.iter().position(|i| *i == index)?;
        let x = area.0 + MARGIN + PITCH * i32::try_from(col).unwrap_or(0);
        let y = area.1 + row_top - scroll;
        // Only a row wholly inside the content band is shown and clickable (the header and the
        // footer keep their own bands).
        (y >= top + self.head() && y + i32::try_from(BUTTON.1).unwrap_or(0) <= bottom - self.foot())
            .then_some((x, y, BUTTON.0, BUTTON.1))
    }

    /// The tiers shown and the y each divider's label is drawn at.
    pub fn tier_labels(&self) -> Vec<(u8, i32)> {
        let area = self.area();
        let scroll = self.scroll_px();
        let mut out = Vec::new();
        let mut last: Option<u8> = None;
        for (tier, _, top) in self.row_layout() {
            if last != Some(tier) {
                out.push((tier, area.1 + top - DIVIDER - scroll));
                last = Some(tier);
            }
        }
        out
    }

    /// The entry under a canvas position.
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.entries.len()).find(|i| self.entry_area_at(*i).is_some_and(|a| inside(a, x, y)))
    }

    /// Whether a canvas position is inside the panel.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        inside(self.area(), x, y)
    }

    /// The footer line: the hovered (else chosen) plan's name, cost and a missing requirement.
    #[cfg(test)]
    fn footer(&self, hover: Option<usize>) -> String {
        self.footer_with(hover, None)
    }

    /// The footer line with the queue place under the pointer: its plan, how far it is built and
    /// the builders on it.
    fn footer_with(&self, hover: Option<usize>, queue_hover: Option<usize>) -> String {
        if let Some(item) = queue_hover.and_then(|i| self.queue.get(i)) {
            return match item.progress {
                None => format!("{}: waiting - right click cancels", item.name),
                Some(percent) => {
                    let crew = if item.places > 0 {
                        format!("{}/{}", item.builders, item.places)
                    } else {
                        item.builders.to_string()
                    };
                    format!("{}: {percent}% built, {crew} builders", item.name)
                }
            };
        }
        let chosen = self
            .selected
            .and_then(|kind| self.entries.iter().position(|e| e.kind == kind));
        let Some(e) = hover.or(chosen).and_then(|i| self.entries.get(i)) else {
            return if self.queued > 0 {
                format!("{} queued: shift click the ground", self.queued)
            } else {
                "Click a plan; shift click the ground queues it".into()
            };
        };
        let mut line = if e.cost.is_empty() {
            e.name.clone()
        } else {
            format!("{} ({})", e.name, e.cost)
        };
        if e.built > 0 {
            line.push_str(&format!(" - built: {}", e.built));
        }
        if let Some(need) = &e.requires {
            line.push_str(&format!(" - needs {need}"));
        }
        if self.queued > 0 {
            line.push_str(&format!("  [{} queued]", self.queued));
        }
        line
    }

    /// Draw the panel over the HUD.
    pub fn draw(
        &self,
        p: &mut Paint,
        icons: Option<&ItemArt>,
        art: &BuildMenuArt,
        hover: Option<usize>,
        pressed: Option<usize>,
        queue_hover: Option<usize>,
    ) {
        if self.is_empty() {
            return;
        }
        let panel = self.area();
        p.fill(panel, PANEL_BACK);
        let (x, y, w, h) = panel;
        for line in [
            (x, y, w, 1),
            (x, y + i32::try_from(h).unwrap_or(0) - 1, w, 1),
            (x, y, 1, h),
            (x + i32::try_from(w).unwrap_or(0) - 1, y, 1, h),
        ] {
            p.fill(line, PANEL_EDGE);
        }
        p.text(FONT, x + MARGIN, y + 5, "Build", GOLD, TextAlign::Left);
        // One button per race (polish12 hud12 f): the chosen race's face shows pressed under a
        // gold frame; the picture is the race's worker face (`ui_btn_race_<race>`).
        for (i, race) in self.tabs.iter().enumerate() {
            let Some(area) = self.tab_area(i) else {
                continue;
            };
            let chosen = *race == self.race;
            let ground = if chosen {
                art.pressed.as_ref()
            } else {
                art.normal.as_ref()
            };
            if let Some(skin) = ground {
                p.skin_in(skin, area);
            } else {
                p.fill(area, [40, 34, 24, 255]);
            }
            let (ax, ay, aw, ah) = area;
            let face = (ax + 6, ay + 2, aw.saturating_sub(12), ah.saturating_sub(4));
            let art_race = self.tab_art.get(i).copied().unwrap_or(*race);
            if let Some(skin) = usize::from(art_race)
                .checked_sub(1)
                .and_then(|n| art.races.get(n))
                .and_then(Option::as_ref)
            {
                p.skin_in(skin, face);
            } else {
                p.text(
                    FONT,
                    ax + aw as i32 / 2,
                    ay + 6,
                    &race.to_string(),
                    WHITE,
                    TextAlign::Centre,
                );
            }
            if chosen {
                for edge in [
                    (ax, ay, aw, 1),
                    (ax, ay + ah as i32 - 1, aw, 1),
                    (ax, ay, 1, ah),
                    (ax + aw as i32 - 1, ay, 1, ah),
                ] {
                    p.fill(edge, SELECTED_EDGE);
                }
            }
            // The plans of this race that wait or build in the queue: a count in the corner.
            if let Some(count) = self.tab_queued.get(i).copied().filter(|n| *n > 0) {
                let label = count.to_string();
                let (tx, ty) = (ax + aw as i32 - 3, ay + 1);
                p.text(FONT, tx + 1, ty + 1, &label, [12, 10, 8], TextAlign::Right);
                p.text(FONT, tx, ty, &label, GOLD, TextAlign::Right);
            }
        }
        // The tier dividers: a hairline with the tier's label at its left (the label cuts it).
        let line_height = p.line_height(FONT).max(10);
        let scroll = self.scroll_px();
        let band_top = y + self.head();
        let band_bottom = y + i32::try_from(h).unwrap_or(0) - self.foot();
        let mut last: Option<u8> = None;
        for (tier, _, top) in self.row_layout() {
            if last == Some(tier) {
                continue;
            }
            last = Some(tier);
            let band = y + top - DIVIDER - scroll;
            if band < band_top || band + DIVIDER > band_bottom {
                continue;
            }
            let label = format!("Tier {tier}");
            let ly = band + (DIVIDER - line_height) / 2;
            p.text(FONT, x + MARGIN, ly, &label, GOLD, TextAlign::Left);
            let start = x + MARGIN + i32::try_from(p.text_width(FONT, &label)).unwrap_or(0) + 4;
            let end = x + i32::try_from(w).unwrap_or(0) - MARGIN;
            if end > start {
                p.fill(
                    (
                        start,
                        band + DIVIDER / 2,
                        u32::try_from(end - start).unwrap_or(0),
                        1,
                    ),
                    DIVIDER_COLOUR,
                );
            }
        }
        for (i, e) in self.entries.iter().enumerate() {
            let Some(area) = self.entry_area_at(i) else {
                continue;
            };
            let chosen = self.selected == Some(e.kind);
            let ground = if !e.enabled {
                art.disabled.as_ref()
            } else if pressed == Some(i) || chosen {
                // The button class has no hover face: the pressed one shows while the pointer
                // holds the button down, or while it is the chosen plan (0x00A4AEE0 family).
                art.pressed.as_ref()
            } else {
                art.affordable.as_ref().or(art.normal.as_ref())
            };
            if let Some(skin) = ground {
                p.skin_in(skin, area);
            } else {
                p.fill(area, [40, 34, 24, 255]);
            }
            if let (Some(item), Some(icons)) = (e.icon, icons) {
                icons.draw_picture_masked(
                    p,
                    item,
                    (
                        area.0 + 3,
                        area.1 + 2,
                        area.2.saturating_sub(6),
                        area.3.saturating_sub(4),
                    ),
                    None,
                );
            }
            if !e.enabled {
                p.fill(area, [0, 0, 0, 90]);
            }
            if chosen {
                // The chosen plan keeps a gold frame: the menu stays up while it is placed.
                let (ax, ay, aw, ah) = area;
                for edge in [
                    (ax, ay, aw, 1),
                    (ax, ay + i32::try_from(ah).unwrap_or(0) - 1, aw, 1),
                    (ax, ay, 1, ah),
                    (ax + i32::try_from(aw).unwrap_or(0) - 1, ay, 1, ah),
                ] {
                    p.fill(edge, SELECTED_EDGE);
                }
            }
        }
        // The board's own bar at the panel's right edge while the board is taller than it (ours:
        // the thumb is one rule for the draw and the clicks).
        if let Some((_, thumb)) = self.bar_parts() {
            p.fill(thumb, [150, 120, 70, 200]);
        }
        // The pager: the engine's toggle arrows with the page number between them, in the
        // footer's right end, while the board has more than one page (UI-01-39's `navLeft`).
        if let Some((left, right)) = self.pager_areas() {
            for (at, face) in [
                (left, art.pager[0].as_ref()),
                (right, art.pager[1].as_ref()),
            ] {
                if let Some(skin) = face {
                    p.skin_in(skin, at);
                } else {
                    p.fill(at, [92, 74, 42, 255]);
                }
            }
            let label = format!("{}/{}", self.page() + 1, self.page_count());
            let mid = (left.0 + i32::try_from(left.2).unwrap_or(0) + right.0) / 2;
            p.text(FONT, mid, right.1 + 3, &label, GOLD, TextAlign::Centre);
        }
        self.draw_queue(p, icons, queue_hover);
        let footer = self.footer_with(hover, queue_hover);
        let colour = if hover
            .or_else(|| {
                self.selected
                    .and_then(|kind| self.entries.iter().position(|e| e.kind == kind))
            })
            .and_then(|i| self.entries.get(i))
            .is_some_and(|e| !e.enabled)
        {
            RED
        } else {
            WHITE
        };
        p.text(
            FONT,
            x + MARGIN,
            y + i32::try_from(h).unwrap_or(0) - FOOTER + 3,
            &footer,
            colour,
            TextAlign::Left,
        );
    }
}

impl BuildMenuView {
    /// The queue row above the footer: one place per plan, in queue order, drawn as the unit
    /// production queue's waiting slots. A waiting plan is dimmed whole (the ghost look); a
    /// started site is dimmed over the part still to build, which shrinks with its progress
    /// (the spell slot's recast sweep, [`crate::hud::cooldown_view`]), under a gold frame and
    /// with its builders' count in the corner (the footer names "n/places" on a hover).
    fn draw_queue(&self, p: &mut Paint, icons: Option<&ItemArt>, hover: Option<usize>) {
        for (i, item) in self.queue.iter().enumerate() {
            let Some(area) = self.queue_slot_area(i) else {
                break;
            };
            p.fill(area, QUEUE_BACK);
            if let (Some(picture), Some(icons)) = (item.icon, icons) {
                icons.draw_picture_masked(
                    p,
                    picture,
                    (
                        area.0 + 1,
                        area.1 + 1,
                        area.2.saturating_sub(2),
                        area.3.saturating_sub(2),
                    ),
                    None,
                );
            } else {
                let caption: String = item.name.chars().take(2).collect();
                p.text(
                    FONT,
                    area.0 + area.2 as i32 / 2,
                    area.1 + 4,
                    &caption,
                    WHITE,
                    TextAlign::Centre,
                );
            }
            let (x, y, w, h) = area;
            let grey = crate::hud::COOLDOWN_GREY;
            match item.progress {
                None => p.fill(area, [grey[0], grey[1], grey[2], 120]),
                Some(percent) => {
                    let done = crate::hud::cooldown_view(crate::hud::Cooldown {
                        remaining_ms: u32::from(100u8.saturating_sub(percent)) * 10,
                        total_ms: 1000,
                    })
                    .0;
                    let covered_from = (w as f32 * done) as i32;
                    let rest = w as i32 - covered_from;
                    if rest > 0 {
                        p.fill(
                            (x + covered_from, y, u32::try_from(rest).unwrap_or(0), h),
                            grey,
                        );
                    }
                    for edge in [
                        (x, y, w, 1),
                        (x, y + h as i32 - 1, w, 1),
                        (x, y, 1, h),
                        (x + w as i32 - 1, y, 1, h),
                    ] {
                        p.fill(edge, SELECTED_EDGE);
                    }
                    let label = item.builders.to_string();
                    let (tx, ty) = (x + w as i32 - 1, y + h as i32 - p.line_height(FONT).max(8));
                    p.text(FONT, tx + 1, ty + 1, &label, [12, 10, 8], TextAlign::Right);
                    p.text(FONT, tx, ty, &label, WHITE, TextAlign::Right);
                }
            }
            if hover == Some(i) {
                for edge in [
                    (x, y, w, 1),
                    (x, y + h as i32 - 1, w, 1),
                    (x, y, 1, h),
                    (x + w as i32 - 1, y, 1, h),
                ] {
                    p.fill(edge, WHITE_EDGE);
                }
            }
        }
    }
}

fn inside(a: Area, x: i32, y: i32) -> bool {
    let (bx, by, w, h) = a;
    x >= bx && y >= by && x < bx + w as i32 && y < by + h as i32
}

/// The requirement depth of a building type in a plan table (Tier 1 = no other building).
/// `requires` maps a type to its `DependentBuildingID`; a missing predecessor ends the chain.
pub fn tier_of(kind: u8, requires: &std::collections::BTreeMap<u8, u16>) -> u8 {
    let mut tier = 1u8;
    let mut at = kind;
    let mut guard = 0;
    while let Some(&next) = requires.get(&at) {
        if next == 0 || next > u16::from(u8::MAX) {
            break;
        }
        let next = u8::try_from(next).unwrap_or(0);
        if next == 0 || next == kind || guard >= 16 {
            break;
        }
        tier = tier.saturating_add(1);
        at = next;
        guard += 1;
    }
    tier
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: u8, tier: u8) -> BuildEntry {
        BuildEntry {
            kind,
            tier,
            name: format!("B{kind}"),
            cost: String::new(),
            requires: None,
            icon: None,
            built: 0,
            enabled: true,
        }
    }

    #[test]
    fn pages_cover_the_scrollable_board_and_the_pager_flips_them() {
        let mut view = BuildMenuView::default();
        // One row fits; one page, no pager.
        for kind in 1u8..=5 {
            view.entries.push(entry(kind, 1));
        }
        assert_eq!(view.page_count(), 1);
        assert!(view.pager_areas().is_none());
        // Twelve rows: several pages, the pager shows, flipping moves a page and clamps.
        for kind in 1u8..=60 {
            view.entries.push(entry(kind, 1));
        }
        let count = view.page_count();
        assert!(count > 1);
        assert!(view.pager_areas().is_some());
        assert_eq!(view.page(), 0);
        view.flip_page(1);
        assert_eq!(view.page(), 1);
        for _ in 0..(count + 2) {
            view.flip_page(1);
        }
        assert_eq!(view.page(), count - 1);
        view.flip_page(-1);
        assert_eq!(view.page(), count - 2);
        view.flip_page(-1);
        assert_eq!(view.page(), 0);
    }

    #[test]
    fn a_flip_snaps_to_the_page_boundary_a_wheel_scroll_left() {
        let mut view = BuildMenuView::default();
        for kind in 1u8..=60 {
            view.entries.push(entry(kind, 1));
        }
        assert!(view.page_count() > 1);
        // A manual wheel scroll leaves the board mid-page.
        let page_h = u32::try_from(view.page_height()).unwrap_or(1).max(1);
        view.scroll_by(2);
        assert_ne!(u32::try_from(view.scroll_px()).unwrap_or(0) % page_h, 0);
        assert_eq!(view.page(), 0);
        // Flipping down lands on the next page's boundary, flipping up back on the first.
        assert_eq!(view.flip_page(1) % page_h, 0);
        assert_eq!(view.page(), 1);
        assert_eq!(view.flip_page(-1), 0);
        assert_eq!(view.page(), 0);
    }

    #[test]
    fn the_footer_names_the_built_count() {
        let mut view = BuildMenuView::default();
        let mut e = entry(3, 1);
        e.cost = "40 Wood".into();
        e.built = 2;
        view.entries.push(e);
        assert_eq!(view.footer(Some(0)), "B3 (40 Wood) - built: 2");
        let mut e = entry(4, 1);
        e.requires = Some("B3".into());
        view.entries.push(e);
        assert_eq!(view.footer(Some(1)), "B4 - needs B3");
    }

    #[test]
    fn tiers_follow_the_requirement_chain() {
        let mut requires = std::collections::BTreeMap::new();
        requires.insert(4u8, 0u16);
        requires.insert(75u8, 4);
        requires.insert(81u8, 75);
        assert_eq!(tier_of(4, &requires), 1);
        assert_eq!(tier_of(75, &requires), 2);
        assert_eq!(tier_of(81, &requires), 3);
        // A cycle stops instead of looping.
        let mut cycle = std::collections::BTreeMap::new();
        cycle.insert(1u8, 2u16);
        cycle.insert(2u8, 1u16);
        assert!(tier_of(1, &cycle) <= 17);
    }

    #[test]
    fn the_grid_wraps_after_five_buttons() {
        let view = BuildMenuView {
            entries: (0..12).map(|i| entry(i, 1)).collect(),
            selected: None,
            queued: 0,
            scroll: 0,
            ..BuildMenuView::default()
        };
        assert_eq!(view.rows().len(), 3);
        let a = view.entry_area_at(0).expect("first row");
        let b = view.entry_area_at(4).expect("fifth column");
        let c = view.entry_area_at(5).expect("second row");
        assert_eq!(b.1, a.1, "five buttons share a row");
        assert_eq!(b.0, a.0 + PITCH * 4);
        assert!(c.1 > a.1, "the sixth wraps");
        assert_eq!(c.0, a.0);
    }

    #[test]
    fn the_panel_sits_on_the_right_with_five_columns() {
        let view = BuildMenuView {
            entries: vec![entry(4, 1), entry(7, 1), entry(9, 2)],
            selected: None,
            queued: 0,
            scroll: 0,
            ..BuildMenuView::default()
        };
        let (x, y, w, h) = view.area();
        assert_eq!(w, PANEL_WIDTH);
        assert_eq!(x + i32::try_from(w).unwrap_or(0), PANEL_RIGHT);
        assert!(x > CANVAS_WIDTH as i32 / 2, "the right half");
        assert_eq!(y, PANEL_TOP);
        // Header, tier 1's divider and row, tier 2's divider and row, the footer.
        assert_eq!(
            h,
            (HEADER + DIVIDER + ROW_STEP + DIVIDER + ROW_STEP + FOOTER) as u32
        );
        // A tier change starts a divider: the second tier's button is below the first's.
        let a = view.entry_area_at(0).expect("tier 1");
        let b = view.entry_area_at(2).expect("tier 2");
        assert!(b.1 >= a.1 + ROW_STEP + DIVIDER);
        assert_eq!(view.tier_labels().len(), 2);
    }

    #[test]
    fn the_panel_stays_above_the_bottom_panel() {
        let view = BuildMenuView {
            entries: (0..40).map(|i| entry(i, 1)).collect(),
            selected: None,
            queued: 0,
            scroll: 0,
            ..BuildMenuView::default()
        };
        let (_, y, _, h) = view.area();
        assert_eq!(y, PANEL_TOP);
        assert!(y + i32::try_from(h).unwrap_or(0) <= BOTTOM_Y - BOTTOM_GAP);
        // The rows beyond the panel's bottom edge are not drawn, so they take no click.
        assert!(view.entry_area_at(10).is_some(), "a row that fits");
        assert!(
            (0..40).any(|i| view.entry_area_at(i).is_none()),
            "the long board is cut"
        );
        for i in 0..40 {
            if let Some((_, ey, _, eh)) = view.entry_area_at(i) {
                assert!(ey + i32::try_from(eh).unwrap_or(0) <= BOTTOM_Y - BOTTOM_GAP);
            }
        }
    }

    /// UI-MOD-23 (UICOMB-4): a mod UI's place moves the panel and bounds its height; every
    /// button and the board's scrolling follow it.
    #[test]
    fn a_placed_panel_takes_its_right_edge_top_and_height() {
        let place = PanelPlace {
            right: 900,
            top: 200,
            max_height: 260,
        };
        let view = BuildMenuView {
            entries: (0..40).map(|i| entry(i, 1)).collect(),
            place: Some(place),
            ..BuildMenuView::default()
        };
        let (x, y, w, h) = view.area();
        assert_eq!((x + i32::try_from(w).unwrap_or(0), y), (900, 200));
        assert_eq!(h, 260, "the long board is held to the place's height");
        assert!(view.max_scroll() > 0, "and scrolls");
        for i in 0..40 {
            if let Some((ex, ey, ew, eh)) = view.entry_area_at(i) {
                assert!(ex >= x && ex + i32::try_from(ew).unwrap_or(0) <= 900);
                assert!(ey >= 200 && ey + i32::try_from(eh).unwrap_or(0) <= 460);
            }
        }
        // A short board keeps its own height inside the place.
        let short = BuildMenuView {
            entries: vec![entry(4, 1)],
            place: Some(place),
            ..BuildMenuView::default()
        };
        assert!(short.area().3 < 260);
        // A place too small for one row still shows one.
        let tiny = BuildMenuView {
            entries: vec![entry(4, 1)],
            place: Some(PanelPlace {
                max_height: 10,
                ..place
            }),
            ..BuildMenuView::default()
        };
        assert!(tiny.entry_area_at(0).is_some());
    }

    /// PERF-01-R27-perf207-8 (review 1226 finding 3): the footer line runs past the panel to the
    /// canvas' right edge and a full paint draws it there unclipped; the band a repaint clears and
    /// paints reaches that edge wherever a mod UI places the panel, never less than the panel.
    #[test]
    fn the_footer_band_reaches_the_canvas_edge_wherever_the_panel_stands() {
        let board = |place: Option<PanelPlace>| BuildMenuView {
            entries: vec![entry(4, 1)],
            place,
            ..BuildMenuView::default()
        };
        // The default place: from the panel's left edge to the canvas' right edge, no wider. (It
        // used to stop at twice the panel's width, which here is behind the canvas' edge.)
        let view = board(None);
        let (px, py, pw, ph) = view.area();
        let (fx, fy, fw, fh) = view.footer_area();
        assert_eq!(
            (fx, fw),
            (px, CANVAS_WIDTH - px as u32),
            "the default place"
        );
        assert_eq!(fw, pw + (CANVAS_WIDTH as i32 - (px + pw as i32)) as u32);
        assert_eq!((fy, fh), (py + ph as i32 - FOOTER, FOOTER as u32));
        // A mod UI's place moved left: the band still reaches the canvas' edge. At right 600 and
        // 500 the old cap of twice the panel's width stopped at canvas x 918 and 818.
        for right in [500, 600, 705, 706, 900] {
            let view = board(Some(PanelPlace {
                right,
                top: 120,
                max_height: 300,
            }));
            let (px, _, pw, _) = view.area();
            let (fx, _, fw, _) = view.footer_area();
            assert_eq!(fx, px, "{right}: the panel's left edge");
            assert!(fw >= pw, "{right}: at least the panel");
            assert!(
                fx + fw as i32 >= CANVAS_WIDTH as i32,
                "{right}: the band reaches the canvas' right edge, ends at {}",
                fx + fw as i32
            );
            assert!(
                fx + fw as i32 <= (right + PANEL_WIDTH as i32).max(CANVAS_WIDTH as i32),
                "{right}: and no farther than the line can reach"
            );
        }
        // Placed off the canvas' right edge: the panel's own width, which covers what shows.
        let view = board(Some(PanelPlace {
            right: 1100,
            top: 120,
            max_height: 300,
        }));
        let (fx, _, fw, _) = view.footer_area();
        assert_eq!((fx, fw), (1100 - PANEL_WIDTH as i32, PANEL_WIDTH));
    }

    #[test]
    fn hit_testing_follows_the_drawn_rectangles() {
        let view = BuildMenuView {
            entries: vec![entry(4, 1), entry(7, 1), entry(75, 2)],
            selected: None,
            queued: 0,
            scroll: 0,
            ..BuildMenuView::default()
        };
        for (i, e) in view.entries.iter().enumerate() {
            let area = view.entry_area_at(i).expect("area");
            let cx = area.0 + i32::try_from(area.2).unwrap_or(0) / 2;
            let cy = area.1 + i32::try_from(area.3).unwrap_or(0) / 2;
            assert_eq!(view.hit(cx, cy), Some(i), "entry {e:?}");
        }
        assert_eq!(view.hit(0, 0), None);
    }

    #[test]
    fn a_tall_board_scrolls_and_keeps_its_last_row_reachable() {
        let mut view = BuildMenuView {
            entries: (0..40).map(|i| entry(i, 1)).collect(),
            selected: None,
            queued: 0,
            scroll: 0,
            ..BuildMenuView::default()
        };
        assert!(view.max_scroll() > 0, "the board is taller than the panel");
        // Without a scroll the last row is past the panel's edge.
        assert!(view.entry_area_at(39).is_none());
        view.scroll_by(view.max_scroll());
        assert_eq!(view.scroll, u32::try_from(view.max_scroll()).unwrap_or(0));
        assert!(view.entry_area_at(39).is_some(), "scrolled to the last row");
        assert!(
            view.entry_area_at(0).is_none(),
            "the first row scrolled off"
        );
        // A board that fits does not move.
        let mut small = BuildMenuView {
            entries: vec![entry(4, 1)],
            selected: None,
            queued: 0,
            scroll: 0,
            ..BuildMenuView::default()
        };
        assert_eq!(small.max_scroll(), 0);
        assert_eq!(small.scroll_by(4), 0);
    }

    #[test]
    fn the_board_bar_steps_pages_and_drags() {
        let mut view = BuildMenuView {
            entries: (0..40).map(|i| entry(i, 1)).collect(),
            selected: None,
            queued: 0,
            scroll: 0,
            ..BuildMenuView::default()
        };
        let (track, thumb) = view.bar_parts().expect("a tall board has a bar");
        assert_eq!(track.2, BAR_WIDTH as u32);
        assert_eq!(thumb.1, track.1, "the thumb starts at the strip's top");
        let x = track.0 + 1;
        // A press on the thumb grabs it; the same point above it pages up, below it pages down.
        assert_eq!(view.bar_hit(x, thumb.1 + 2), Some(BarHit::Thumb));
        let below = track.1 + i32::try_from(track.3).unwrap_or(0) - 2;
        assert_eq!(view.bar_hit(x, below), Some(BarHit::Below));
        let page = view.bar_page_px().min(view.max_scroll());
        view.set_scroll_px(page);
        assert_eq!(view.scroll_px(), page);
        assert_eq!(view.bar_hit(x, track.1 + 2), Some(BarHit::Above));
        // A drag of the whole room reaches the end, and the strip clamps at both ends.
        let (_, thumb) = view.bar_parts().expect("bar");
        let room = i32::try_from(track.3).unwrap_or(0) - i32::try_from(thumb.3).unwrap_or(0);
        let grab = thumb.1 + i32::try_from(thumb.3).unwrap_or(0) / 2;
        assert_eq!(view.bar_drag(0, grab, grab + room + 100), view.max_scroll());
        assert_eq!(view.bar_drag(0, grab, grab - room - 100), 0);
        // A board that fits has no bar.
        let small = BuildMenuView {
            entries: vec![entry(4, 1)],
            ..BuildMenuView::default()
        };
        assert!(small.bar_parts().is_none());
        assert_eq!(small.bar_hit(0, 0), None);
    }

    #[test]
    fn the_footer_names_the_chosen_plan_without_a_hover() {
        let mut e = entry(4, 1);
        e.name = "Woodcutter".into();
        e.cost = "40 Wood".into();
        let view = BuildMenuView {
            entries: vec![e],
            selected: Some(4),
            queued: 2,
            scroll: 0,
            ..BuildMenuView::default()
        };
        assert_eq!(view.footer(None), "Woodcutter (40 Wood)  [2 queued]");
        assert!(view.footer(None).contains("2 queued"));
        assert_eq!(view.footer(Some(0)), "Woodcutter (40 Wood)  [2 queued]");
    }

    /// polish12 hud12 (f): one button per race under the header, in the panel's width; the
    /// plans start below them and a click on a button names its race.
    #[test]
    fn one_button_per_race_sits_under_the_header() {
        let view = BuildMenuView {
            tabs: vec![1, 2, 3, 4, 5, 6],
            race: 3,
            entries: vec![entry(4, 1), entry(7, 1)],
            ..BuildMenuView::default()
        };
        let (px, py, pw, _) = view.area();
        let first = view.tab_area(0).expect("first button");
        let last = view.tab_area(5).expect("sixth button");
        assert!(view.tab_area(6).is_none());
        assert_eq!(first.1, py + HEADER);
        assert!(first.0 >= px, "inside the panel on the left");
        assert!(
            last.0 + last.2 as i32 <= px + pw as i32,
            "the sixth button stays inside the panel"
        );
        // The plans sit under the buttons.
        let plan = view.entry_area_at(0).expect("a plan");
        assert!(plan.1 >= first.1 + first.3 as i32);
        // Each button answers to its own race.
        for (i, race) in view.tabs.iter().enumerate() {
            let a = view.tab_area(i).expect("button");
            let (cx, cy) = (a.0 + a.2 as i32 / 2, a.1 + a.3 as i32 / 2);
            assert_eq!(view.tab_hit(cx, cy), Some(*race));
        }
        assert_eq!(view.tab_hit(0, 0), None);
        // Without races there are no buttons and the plans start under the header alone.
        let bare = BuildMenuView {
            entries: vec![entry(4, 1)],
            ..BuildMenuView::default()
        };
        assert!(bare.tab_area(0).is_none());
        assert!(bare.entry_area_at(0).expect("plan").1 < plan.1);
    }

    fn queue_item(kind: u8, progress: Option<u8>) -> QueueItem {
        QueueItem {
            kind,
            icon: None,
            name: format!("B{kind}"),
            progress,
            builders: 2,
            places: 5,
        }
    }

    /// bqueue21: the queue row sits above the footer, a place per plan in queue order, and takes
    /// a click only on its own rectangles; the plans keep clear of it.
    #[test]
    fn the_queue_row_sits_above_the_footer_and_hits_its_places() {
        let bare = BuildMenuView {
            entries: vec![entry(4, 1), entry(7, 1)],
            ..BuildMenuView::default()
        };
        assert_eq!(bare.queue_slot_area(0), None, "no queue, no place");
        assert_eq!(bare.queue_hit(100, 100), None);
        let view = BuildMenuView {
            queue: vec![
                queue_item(13, Some(40)),
                queue_item(13, None),
                queue_item(4, None),
            ],
            ..bare.clone()
        };
        let (px, py, pw, ph) = view.area();
        assert!(ph > bare.area().3, "the panel grows by the row");
        let first = view.queue_slot_area(0).expect("first place");
        let second = view.queue_slot_area(1).expect("second place");
        assert_eq!(
            (first.2, first.3),
            (22, 22),
            "the production queue's slot size"
        );
        assert_eq!(second.0 - first.0, 25, "its pitch");
        assert_eq!(second.1, first.1, "one row");
        assert!(
            first.0 >= px && second.0 + 22 <= px + pw as i32,
            "inside the panel"
        );
        assert!(
            first.1 + 22 <= py + ph as i32 - FOOTER,
            "the row is above the footer's band"
        );
        let plan = view.entry_area_at(0).expect("a plan");
        assert!(
            plan.1 + BUTTON.1 as i32 <= first.1,
            "the plans end above the row"
        );
        for i in 0..3 {
            let a = view.queue_slot_area(i).expect("place");
            let (cx, cy) = (a.0 + 11, a.1 + 11);
            assert_eq!(view.queue_hit(cx, cy), Some(i));
            assert_eq!(view.hit(cx, cy), None, "a place is not a plan");
        }
        assert_eq!(view.queue_slot_area(3), None);
    }

    /// bqueue21: a row longer than one line wraps and is capped (the panel never grows past the
    /// rows it can show).
    #[test]
    fn a_long_queue_wraps_into_rows_and_is_capped() {
        let cols = queue_columns();
        assert_eq!(
            cols, 12,
            "twelve 22 px places at a 25 px pitch fit the panel"
        );
        let view = BuildMenuView {
            entries: vec![entry(4, 1)],
            queue: (0..cols * QUEUE_MAX_ROWS + 5)
                .map(|_| queue_item(4, None))
                .collect(),
            ..BuildMenuView::default()
        };
        assert_eq!(view.queue_shown(), cols * QUEUE_MAX_ROWS);
        let a = view.queue_slot_area(0).expect("first");
        let b = view.queue_slot_area(cols).expect("second row");
        assert_eq!(b.0, a.0);
        assert!(b.1 > a.1);
        assert_eq!(view.queue_slot_area(cols * QUEUE_MAX_ROWS), None);
    }

    /// bqueue21: the footer names the hovered place: a waiting plan, or a site with its percent
    /// and builders (the engine's places when known).
    #[test]
    fn the_footer_names_the_hovered_queue_place() {
        let view = BuildMenuView {
            entries: vec![entry(4, 1)],
            queue: vec![queue_item(13, Some(40)), queue_item(13, None)],
            ..BuildMenuView::default()
        };
        assert_eq!(
            view.footer_with(None, Some(0)),
            "B13: 40% built, 2/5 builders"
        );
        assert!(view.footer_with(None, Some(1)).starts_with("B13: waiting"));
        let mut open = view.clone();
        if let Some(item) = open.queue.first_mut() {
            item.places = 0;
        }
        assert_eq!(
            open.footer_with(None, Some(0)),
            "B13: 40% built, 2 builders"
        );
    }

    /// bqueue21: the row's look as pixels - a waiting plan is dimmed whole (over the slot's
    /// ground), a started site keeps the built part clear and dims the rest under a gold frame.
    #[test]
    fn a_waiting_place_is_dimmed_whole_and_a_site_dims_only_its_rest() {
        use sf_render::hud::Surface;
        let view = BuildMenuView {
            entries: vec![entry(4, 1)],
            queue: vec![queue_item(13, None), queue_item(13, Some(40))],
            ..BuildMenuView::default()
        };
        let mut canvas = Surface::new(CANVAS_WIDTH, 768).expect("canvas");
        let fonts = crate::text::FontSet::new();
        let mut p = Paint::canvas(&mut canvas, &fonts);
        view.draw(&mut p, None, &BuildMenuArt::default(), None, None, None);
        let waiting = view.queue_slot_area(0).expect("waiting place");
        let site = view.queue_slot_area(1).expect("site place");
        let at = |a: Area, dx: i32, dy: i32| {
            canvas
                .pixel(
                    u32::try_from(a.0 + dx).unwrap_or(0),
                    u32::try_from(a.1 + dy).unwrap_or(0),
                )
                .map(|px| [px[0], px[1], px[2]])
                .unwrap_or([0; 3])
        };
        let ground = [QUEUE_BACK[0], QUEUE_BACK[1], QUEUE_BACK[2]];
        // The waiting place: no pixel of its inside keeps the clear ground.
        assert_ne!(at(waiting, 6, 11), ground, "waiting is dimmed");
        assert_ne!(
            at(waiting, 18, 11),
            ground,
            "waiting is dimmed on the right too"
        );
        // The site at 40 %: the left (built) part is clear, the right (to build) part is dimmed.
        assert_eq!(at(site, 2, 11), ground, "the built part is clear");
        assert_ne!(at(site, 19, 11), ground, "the part to build is dimmed");
        // Its frame is the gold of a chosen plan.
        assert_eq!(
            at(site, 0, 5),
            [SELECTED_EDGE[0], SELECTED_EDGE[1], SELECTED_EDGE[2]]
        );
        // A waiting place has no gold frame of its own.
        assert_ne!(
            at(waiting, 0, 5),
            [SELECTED_EDGE[0], SELECTED_EDGE[1], SELECTED_EDGE[2]]
        );
        assert!(view.hit(waiting.0 + 11, waiting.1 + 11).is_none());
    }
}

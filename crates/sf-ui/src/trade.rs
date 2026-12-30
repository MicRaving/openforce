// SPDX-License-Identifier: GPL-3.0-or-later
//! The merchant window (ITEM-01-8, `CUiCMerchant`, `docs/spec/ITEM-01.md`).
//!
//! It is a page of the inventory window: the backpack on the left (the container
//! `<>cntSlottableL`, 266 x 329 at (67, 49)), the merchant's goods on the right
//! (`<>cntSlottableR`, the same size, mirrored), a tab column beside each container with five
//! kinds (equipment, magic spells, runes, plans, quest items; the strings 0x113C, 0x1B02, 0x1B01,
//! 0x113E, 0x1B00), the price and total windows between them (`<Ctrl>imgPrice`, `<Ctrl>imgTotal`,
//! `ui_cnt_price_window`, 187 x 84), and the trade button below (`<Ctrl>btTrade`, 195 x 36,
//! `ui_btn_inv_buysell_*`, hint 0x195C). The rectangles are read from `CUiCMerchant::Init`
//! (0x009B7DB0) and `CUiCInventory::Init` (0x009B4870): exact.
//!
//! How a deal is put together is the original's slot click (0x009C0080, UI-01-180,
//! [`TradeState::click`]). Ours are the two arrows beside the total, which change the quantity of
//! the stack clicked last.

#![allow(clippy::indexing_slicing)]

use sf_render::R;

use crate::assets::AssetLoader;
use crate::charwin::{fit_icon, ItemArt};
use crate::hud::Area;
use crate::paint::{Paint, TextAlign};
use crate::questbook::{CLOSE_AREA, WINDOW_POS};
use crate::skin::Skin;
use crate::text::UiStrings;
use crate::tooltip::Tip;

/// Columns and rows of a container, cells per page.
pub const COLUMNS: usize = 4;
pub const PER_PAGE: usize = 20;
/// Tabs on each side.
pub const TABS: usize = 5;

/// The backpack container, window-local; the goods container is the same shape 572 px right.
const BACKPACK: (i32, i32) = (67, 49);
const GOODS: (i32, i32) = (639, 49);
const CONTAINER: (u32, u32) = (266, 329);
const CELL_OFFSET: (i32, i32) = (6, 9);
const CELL_PITCH: (i32, i32) = (63, 60);
const CELL: (u32, u32) = (57, 56);
/// The tab columns (exact: x 326 beside the backpack, x 581 beside the goods; y = 62 + 61 i).
const TAB_X: [i32; 2] = [326, 581];
const TAB_Y0: i32 = 62;
const TAB_STEP: i32 = 61;
const TAB_SIZE: (u32, u32) = (56, 50);
/// The pagers under the containers (draft: the inventory window's, mirrored).
const NAV: [(i32, i32); 2] = [(144, 375), (716, 375)];
/// The backpack's sort button: the inventory window's own `<>btSort` place (285, 374), 40 x 35
/// (the goods side has no sort in the engine; this is the same control over the trade page).
const SORT: Area = (285, 374, 40, 35);
/// The price window, the total window (exact) and the trade button (exact).
const PRICE_BOX: Area = (391, 182, 187, 84);
const TOTAL_BOX: Area = (391, 269, 187, 84);
const TRADE_BG: (i32, i32) = (338, 362);
const TRADE_BUTTON: Area = (385, 368, 195, 36);
/// The quantity arrows inside the total window (draft).
const ARROW_LESS: Area = (397, 292, 32, 32);
const ARROW_MORE: Area = (533, 292, 32, 32);
/// The text face of the window's body labels (plain face, `FONT` 6 is the title label's).
const FONT: u8 = 7;
/// The window's page title `<>lbMode` (UI-01-233): x 482, baseline 27, font 6, palette 0x100,
/// centred, upper-cased by the mode switch (`0x009C97A0`, case 5 sets string 0x1252).
const TITLE_X: i32 = 482;
const TITLE_BASELINE: i32 = 27;
const TITLE_FONT: u8 = 6;
const TITLE_INK: [u8; 3] = [232, 186, 76];

/// The backpack's sort button on the canvas (for the scenario harness).
pub fn sort_area() -> Area {
    win(SORT)
}

const WHITE: [u8; 3] = [236, 232, 220];
const GREEN: [u8; 3] = [76, 190, 112];
const GOLD: [u8; 3] = [255, 180, 0];
const BEIGE: [u8; 3] = [170, 160, 125];
const RED: [u8; 3] = [236, 84, 72];

/// How far a cell's red tile sits inside the slot frame (measured on the golden
/// `trade_merchant/window_open.png`: the plate leaves the slot's gold frame visible).
const TILE_INSET: i32 = 2;

fn inset(a: Area, by: i32) -> Area {
    (
        a.0 + by,
        a.1 + by,
        a.2.saturating_sub(2 * by as u32),
        a.3.saturating_sub(2 * by as u32),
    )
}

/// The tab art names, by tab (the files `ui_btn_inv_<name>_{default,pressed,disabled}`).
const TAB_ART: [&str; TABS] = ["equipment", "spellbook", "bloodrune", "plans", "loot"];

/// Which side of the deal a stack is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// The player's backpack: a sale.
    Backpack,
    /// The merchant's goods: a purchase.
    Merchant,
}

impl Side {
    fn index(self) -> usize {
        match self {
            Side::Backpack => 0,
            Side::Merchant => 1,
        }
    }
}

/// One stack in a container.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TradeRow {
    pub item: u16,
    /// Pieces in the stack (the backpack's count, the merchant's stock).
    pub count: u16,
    pub name: String,
    /// Copper for one piece after the merchant's rate and the hero's Charisma; 0 means the item
    /// is not for sale.
    pub unit: u32,
    /// False when the hero fails the equip check: the cell is drawn red.
    pub usable: bool,
    /// A quest item (flag 0x04): listed on its tab, but a click does not pick it up (UI-01-90).
    pub locked: bool,
    /// The tab the stack is listed on.
    pub tab: usize,
    /// The index of the backpack entry (what a sale refers to).
    pub entry: usize,
    /// A tooltip that replaces the item's own.
    pub tip: Option<Tip>,
}

/// What the window shows of the deal.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TradeView {
    pub merchant: String,
    pub goods: Vec<TradeRow>,
    pub backpack: Vec<TradeRow>,
    pub copper: u32,
    /// The line the last refused deal left ("Sorry, not enough money").
    pub notice: String,
    /// The trading figure's cell and the merchant's, when both are known (`merchant_reach`).
    pub cells: Option<((i32, i32), (i32, i32))>,
}

/// The merchant's reach (0x009C11D0): the trade button stays enabled only while the two units
/// stand within it. The engine measures `max(dx, dy) + 13/32 * min(dx, dy) < 14` cells - the
/// larger axis plus a third of the smaller - so a diagonal pair may stand up to 13 cells apart on
/// one axis while a pair on one axis only fits 13.
pub fn merchant_reach(a: (i32, i32), b: (i32, i32)) -> bool {
    let dx = (a.0 - b.0).unsigned_abs();
    let dy = (a.1 - b.1).unsigned_abs();
    let (large, small) = (dx.max(dy), dx.min(dy));
    u64::from(large) * 32 + u64::from(small) * 13 < 14 * 32
}

impl TradeView {
    fn rows(&self, side: Side) -> &[TradeRow] {
        match side {
            Side::Backpack => &self.backpack,
            Side::Merchant => &self.goods,
        }
    }

    /// Whether the merchant and the trading figure stand within [`merchant_reach`]; `true` while
    /// their cells are unknown (nothing to gate on).
    pub fn in_reach(&self) -> bool {
        self.cells.is_none_or(|(a, b)| merchant_reach(a, b))
    }
}

/// Whether a cell of `side` draws the invalid-item red tile (0x9C1860's page-5 branch for the
/// left table, 0x9C1C90 for the right; UI-01-379). Both sides mark an item the hero cannot use;
/// the left table (the player's backpack, `Side::Backpack`) also marks a quest item (flags byte
/// bit 2, 0x04), which the merchant's goods side (0x9C1C90) does not test. Page 5 is the trade
/// mode (`CUiMain +0x3A8 == 5`, set when the merchant window opens), not a tab.
pub fn invalid_tile(side: Side, row: &TradeRow) -> bool {
    !row.usable || (side == Side::Backpack && row.locked)
}

/// The fixed words of the window (UI strings).
#[derive(Clone, Debug, Default)]
pub struct TradeTexts {
    pub title: String,
    pub buy: String,
    pub sell: String,
    pub buy_sell: String,
    pub merchant_demands: String,
    pub merchant_offers: String,
    pub demand: String,
    pub offer: String,
    pub per_item: String,
    pub total: String,
    pub not_for_sale: String,
    pub trade_hint: String,
    pub tabs: [String; TABS],
    /// Gold, silver, copper: the purse's short hints (0x1AFD..0x1AFF).
    pub coins: [String; 3],
}

impl TradeTexts {
    /// The window's words from the UI strings (0x1252 title, 0x1159..0x1160, 0x113C, 0x1B02,
    /// 0x1B01, 0x113E, 0x1B00, 0x1B9D, 0x195C).
    pub fn from_strings(strings: &UiStrings) -> Self {
        TradeTexts {
            // The merchant page's title `0x1252` ("Merchant" / "Händler"), drawn upper-cased
            // (`CUiCInventory` mode 5, 0x009C97A0): the engine has no merchant-name label here.
            title: strings.get(0x1252),
            buy: strings.get(0x1159),
            sell: strings.get(0x115E),
            buy_sell: strings.get(0x1160),
            merchant_demands: strings.get(0x115A),
            merchant_offers: strings.get(0x115F),
            demand: strings.get(0x115D),
            offer: strings.get(0x115C),
            per_item: strings.get(0x115B),
            // Draft: the engine has no caption for the total window.
            total: "Total".to_string(),
            not_for_sale: strings.get(0x1B9D),
            trade_hint: strings.get(0x195C),
            tabs: [
                strings.get(0x113C),
                strings.get(0x1B02),
                strings.get(0x1B01),
                strings.get(0x113E),
                strings.get(0x1B00),
            ],
            coins: crate::tipdata::trade::COINS.map(|id| strings.get(id)),
        }
    }
}

/// What the player asked for with a click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TradeAction {
    /// The close button.
    Close,
    /// Buy `count` of `item` from the merchant.
    Buy { item: u16, count: u8 },
    /// Sell `count` of the backpack entry `entry`.
    Sell { entry: usize, count: u8 },
    /// The backpack's sort button: sort the player's inventory (`CUiCInventory`'s `<>btSort`).
    Sort,
    /// Several stacks were picked: every deal, run one stack at a time as the engine's trade
    /// commands do (0x1F61 / 0x1F63, ITEM-01-8).
    Many(Vec<TradeAction>),
}

/// The modifier keys a stack is clicked with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClickKeys {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// The most pieces of one stack a deal takes: its count is a byte.
const MOST: u16 = 255;

/// The pure state of the window: tabs, pages, the picked stacks and their quantities.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TradeState {
    tab: [usize; 2],
    page: [usize; 2],
    /// The picked stacks: the side, the row's `entry` (the backpack's bag entry, the goods' place
    /// in the view) and the pieces taken. All are of one side (0x009C0080). The last one is the
    /// current stack: the price window shows it and the arrows change it. Keyed by the stack, not
    /// the item id: two stacks of one item are two deals.
    picks: Vec<(Side, usize, u16)>,
}

impl TradeState {
    /// The stacks listed on a side's current tab, in the view's order.
    pub fn listed<'a>(&self, view: &'a TradeView, side: Side) -> Vec<&'a TradeRow> {
        view.rows(side)
            .iter()
            .filter(|r| r.tab == self.tab[side.index()])
            .collect()
    }

    /// The inventory page the backpack side shows: what its sort button sorts.
    pub fn backpack_page(&self) -> Option<u8> {
        sf_game::trade::page_of_tab(self.tab[Side::Backpack.index()])
    }

    /// How many pages a side's current tab fills (at least one).
    pub fn page_count(&self, view: &TradeView, side: Side) -> usize {
        self.listed(view, side).len().div_ceil(PER_PAGE).max(1)
    }

    /// The stack in cell `cell` of a side's current page.
    pub fn row_in_cell<'a>(
        &self,
        view: &'a TradeView,
        side: Side,
        cell: usize,
    ) -> Option<&'a TradeRow> {
        let at = self.page[side.index()] * PER_PAGE + cell;
        self.listed(view, side).get(at).copied()
    }

    /// The selected stack, if the view still has it.
    pub fn selected_row<'a>(&self, view: &'a TradeView) -> Option<(Side, &'a TradeRow)> {
        let (side, entry, _) = self.picks.last().copied()?;
        view.rows(side)
            .iter()
            .find(|r| r.entry == entry)
            .map(|r| (side, r))
    }

    /// The quantity of the deal, within the stack.
    pub fn quantity(&self, view: &TradeView) -> u16 {
        match self.selected_row(view) {
            Some((_, row)) => self.taken_of(row, self.picks.last().map_or(1, |p| p.2)),
            None => 0,
        }
    }

    /// `pieces` of a stack, within one and what it holds.
    fn taken_of(&self, row: &TradeRow, pieces: u16) -> u16 {
        pieces.clamp(1, row.count.clamp(1, MOST))
    }

    /// A left click on a stack (0x009C0080, UI-01-180). The picks are of one side: a click on the
    /// other drops them all, also when the stack clicked is a quest item, which is never picked.
    ///
    /// - The backpack: a plain click takes the whole stack, and on a picked stack puts all of it
    ///   back; Shift takes one piece more, Ctrl one less. Shift and Ctrl together, and Alt alone,
    ///   do nothing.
    /// - The merchant's goods: a plain click takes one piece, and on a picked stack puts it back;
    ///   with a modifier nothing happens.
    ///
    /// The body knows no double click - its second click puts the stack back - and no price: a
    /// stack the purse cannot pay is picked like any other, and the server refuses the deal.
    pub fn click(&mut self, view: &TradeView, side: Side, entry: usize, keys: ClickKeys) {
        let Some(row) = view.rows(side).iter().find(|r| r.entry == entry) else {
            return;
        };
        if self.picks.iter().any(|p| p.0 != side) {
            self.picks.clear();
        }
        if row.locked {
            return;
        }
        let whole = row.count.clamp(1, MOST);
        let at = self.picks.iter().position(|p| p.1 == entry);
        let now = at
            .and_then(|at| self.picks.get(at))
            .map_or(0, |p| p.2.min(whole));
        let next = match (side, keys.shift, keys.ctrl, keys.alt) {
            (Side::Backpack, true, false, _) => (now + 1).min(whole),
            (Side::Backpack, false, true, _) => now.saturating_sub(1),
            (_, false, false, false) if now != 0 => 0,
            (Side::Backpack, false, false, false) => whole,
            (Side::Merchant, false, false, false) => 1,
            _ => return,
        };
        if let Some(at) = at {
            self.picks.remove(at);
        }
        if next != 0 {
            self.picks.push((side, entry, next));
        }
    }

    /// Whether a stack is picked.
    pub fn is_picked(&self, side: Side, entry: usize) -> bool {
        self.picks.iter().any(|p| (p.0, p.1) == (side, entry))
    }

    /// Every picked stack that the view still has, with its quantity; the current one last.
    pub fn picks<'a>(&self, view: &'a TradeView) -> Vec<(Side, &'a TradeRow, u16)> {
        self.picks
            .iter()
            .filter_map(|(side, entry, q)| {
                let row = view.rows(*side).iter().find(|r| r.entry == *entry)?;
                Some((*side, row, self.taken_of(row, *q)))
            })
            .collect()
    }

    /// The deals of the picks in the order they run (0x009C4B40 walks the page's cells): the buys
    /// as the goods are listed; the sales with the highest bag entry first (ours: a stack that
    /// empties must not shift the entries still to sell). An item that is not for sale makes none.
    pub fn deals(&self, view: &TradeView) -> Vec<TradeAction> {
        let mut picks = self.picks(view);
        picks.retain(|(_, row, _)| row.unit != 0);
        picks.sort_by_key(|(side, row, _)| match side {
            Side::Merchant => row.entry,
            Side::Backpack => usize::MAX - row.entry,
        });
        picks
            .into_iter()
            .map(|(side, row, q)| {
                let count = u8::try_from(q).unwrap_or(u8::MAX);
                match side {
                    Side::Backpack => TradeAction::Sell {
                        entry: row.entry,
                        count,
                    },
                    Side::Merchant => TradeAction::Buy {
                        item: row.item,
                        count,
                    },
                }
            })
            .collect()
    }

    /// The action the trade button makes: the single deal, or all of them (`Many`). In the trade
    /// window (mode 5) it makes nothing while the merchant and the trading figure stand beyond
    /// the engine's reach (0x009C11D0, UI-01-128b, corrected ui227: the button has no tab).
    pub fn button_action(&self, view: &TradeView) -> Option<TradeAction> {
        if !view.in_reach() {
            return None;
        }
        let mut deals = self.deals(view);
        match deals.len() {
            0 => None,
            1 => deals.pop(),
            _ => Some(TradeAction::Many(deals)),
        }
    }

    /// The pieces of every picked stack together.
    pub fn picked_pieces(&self, view: &TradeView) -> u32 {
        self.picks(view).iter().map(|(_, _, q)| u32::from(*q)).sum()
    }

    /// Change the quantity by `delta` pieces, within 1 and the stack (at most 255: a deal's
    /// count is a byte).
    pub fn step(&mut self, view: &TradeView, delta: i32) {
        let Some((_, row)) = self.selected_row(view) else {
            return;
        };
        let most = i32::from(row.count.min(MOST));
        let now = i32::from(self.quantity(view)) + delta;
        if let Some(pick) = self.picks.last_mut() {
            pick.2 = u16::try_from(now.clamp(1, most.max(1))).unwrap_or(1);
        }
    }

    /// Whether the selected deal is a buy the purse cannot pay (the engine refuses it with
    /// answer 7, "Sorry, not enough money", 0x1156).
    pub fn short_of_money(&self, view: &TradeView) -> bool {
        self.picks.last().is_some_and(|p| p.0 == Side::Merchant) && self.total(view) > view.copper
    }

    /// The price of all picks in copper: to pay for goods, to receive for the backpack's.
    pub fn total(&self, view: &TradeView) -> u32 {
        self.picks(view).iter().fold(0u32, |sum, (_, row, q)| {
            sum.saturating_add(row.unit.saturating_mul(u32::from(*q)))
        })
    }

    /// Turn a side to another tab; the picks go (0x009C7410).
    pub fn tab(&mut self, side: Side, tab: usize) {
        let tab = tab.min(TABS - 1);
        if self.tab[side.index()] != tab {
            self.clear();
        }
        self.tab[side.index()] = tab;
        self.page[side.index()] = 0;
    }

    /// Turn a side's page; picks of that side go (0x009C1400).
    pub fn flip(&mut self, view: &TradeView, side: Side, forward: bool) {
        let last = self.page_count(view, side) - 1;
        let page = &mut self.page[side.index()];
        let old = *page;
        *page = if forward {
            (old + 1).min(last)
        } else {
            old.saturating_sub(1)
        };
        if *page != old {
            self.picks.retain(|p| p.0 != side);
        }
    }

    /// Drop the selection (after a deal; or when the stack is gone).
    pub fn clear(&mut self) {
        self.picks.clear();
    }

    /// Keep the page and the selection valid for a view that changed.
    pub fn settle(&mut self, view: &TradeView) {
        for side in [Side::Backpack, Side::Merchant] {
            let last = self.page_count(view, side) - 1;
            let page = &mut self.page[side.index()];
            *page = (*page).min(last);
        }
        // The picks whose stacks are gone leave.
        self.picks
            .retain(|(s, e, _)| view.rows(*s).iter().any(|r| r.entry == *e));
    }
}

fn inside(a: Area, x: i32, y: i32) -> bool {
    x >= a.0 && y >= a.1 && x < a.0 + a.2 as i32 && y < a.1 + a.3 as i32
}

fn win(a: Area) -> Area {
    (a.0 + WINDOW_POS.0, a.1 + WINDOW_POS.1, a.2, a.3)
}

/// The cell `cell` (0..20) of a side's container, canvas pixels.
pub fn cell_area(side: Side, cell: usize) -> Area {
    let origin = match side {
        Side::Backpack => BACKPACK,
        Side::Merchant => GOODS,
    };
    let (c, r) = (
        i32::try_from(cell % COLUMNS).unwrap_or(0),
        i32::try_from(cell / COLUMNS).unwrap_or(0),
    );
    win((
        origin.0 + CELL_OFFSET.0 + CELL_PITCH.0 * c,
        origin.1 + CELL_OFFSET.1 + CELL_PITCH.1 * r,
        CELL.0,
        CELL.1,
    ))
}

/// The tab button `tab` of a side, canvas pixels.
pub fn tab_area(side: Side, tab: usize) -> Area {
    win((
        TAB_X[side.index()],
        TAB_Y0 + TAB_STEP * i32::try_from(tab).unwrap_or(0),
        TAB_SIZE.0,
        TAB_SIZE.1,
    ))
}

fn pager_areas(side: Side) -> (Area, Area) {
    let (x, y) = NAV[side.index()];
    (win((x, y, 32, 32)), win((x + 73, y, 32, 32)))
}

/// The quantity arrow (`more` or the other), canvas pixels.
pub fn arrow_area(more: bool) -> Area {
    win(if more { ARROW_MORE } else { ARROW_LESS })
}

/// The trade button, canvas pixels.
pub fn button_area() -> Area {
    win(TRADE_BUTTON)
}

/// Whether a canvas point is inside the window.
pub fn contains(x: i32, y: i32) -> bool {
    inside(
        (
            WINDOW_POS.0,
            WINDOW_POS.1,
            crate::questbook::WINDOW_SIZE.0,
            crate::questbook::WINDOW_SIZE.1,
        ),
        x,
        y,
    )
}

struct Art {
    container: Skin,
    tabs: Vec<[Skin; 3]>,
    tab_selected: Skin,
    price: Skin,
    trade_bg: Skin,
    trade_button: [Skin; 3],
    arrow_left: [Skin; 2],
    arrow_right: [Skin; 2],
    pager_left: [Skin; 2],
    pager_right: [Skin; 2],
    selection: Skin,
    /// `ui_btn_inv_invalid_item`: the 57 x 56 red tile (rounded corners) the engine puts under
    /// an item the hero cannot use; the same size as the cell.
    invalid: Skin,
    sort: Skin,
    sort_pressed: Skin,
    coins: [Skin; 3],
}

/// The merchant window.
pub struct TradeWindow {
    art: Art,
    texts: TradeTexts,
    state: TradeState,
    pointer: Option<(i32, i32)>,
    /// The button the primary button holds down (its pressed face shows while the pointer stays
    /// on it): the sort button or the trade button.
    down: Option<Area>,
}

impl TradeWindow {
    /// Load the window's art.
    pub fn build(loader: &mut AssetLoader, texts: TradeTexts) -> R<TradeWindow> {
        let mut load = |n: &str| Skin::load(loader, n);
        let tab = |load: &mut dyn FnMut(&str) -> R<Skin>, name: &str| -> R<[Skin; 3]> {
            Ok([
                load(&format!("ui_btn_inv_{name}_default"))?,
                load(&format!("ui_btn_inv_{name}_pressed"))?,
                load(&format!("ui_btn_inv_{name}_disabled"))?,
            ])
        };
        let mut tabs = Vec::new();
        for name in TAB_ART {
            tabs.push(tab(&mut load, name)?);
        }
        let art = Art {
            container: load("ui_cnt_inventory_t1_border")?,
            tabs,
            tab_selected: load("ui_btn_inv_selectedregister_56x50")?,
            price: load("ui_cnt_price_window")?,
            trade_bg: load("ui_btn_inv_buysell_border")?,
            trade_button: [
                load("ui_btn_inv_buysell_default")?,
                load("ui_btn_inv_buysell_pressed")?,
                load("ui_btn_inv_buysell_disabled")?,
            ],
            arrow_left: [
                load("ui_btn_trade_left_default")?,
                load("ui_btn_trade_left_disabled")?,
            ],
            arrow_right: [
                load("ui_btn_trade_right_default")?,
                load("ui_btn_trade_right_disabled")?,
            ],
            pager_left: [
                load("ui_btn_togglearrow_left_default")?,
                load("ui_btn_togglearrow_left_disabled")?,
            ],
            pager_right: [
                load("ui_btn_togglearrow_right_default")?,
                load("ui_btn_togglearrow_right_disabled")?,
            ],
            selection: load("ui_btn_inv_itemselection")?,
            invalid: load("ui_btn_inv_invalid_item")?,
            sort: load("ui_btn_inv_sort_default")?,
            sort_pressed: load("ui_btn_inv_sort_pressed")?,
            coins: [
                load("ui_btn_inv_coin_gold_15x15")?,
                load("ui_btn_inv_coin_silver_15x15")?,
                load("ui_btn_inv_coin_copper_15x15")?,
            ],
        };
        Ok(TradeWindow {
            art,
            texts,
            state: TradeState::default(),
            pointer: None,
            down: None,
        })
    }

    /// The primary button went up: no button is held any more.
    pub fn release(&mut self) {
        self.down = None;
    }

    /// Whether `button` is held down with the pointer still on it.
    fn held(&self, button: Area) -> bool {
        self.down == Some(button) && self.pointer.is_some_and(|(px, py)| inside(button, px, py))
    }

    /// What the pressed faces on this window's buttons show: the button held down and whether
    /// the pointer is still on it. The HUD's window key hashes it, so dragging off a held sort or
    /// trade button repaints the face it ends (the command row's rule, A5, in a window: the
    /// press alone left the pressed face standing). `None` while nothing is held.
    pub fn drawn_press(&self) -> Option<bool> {
        self.down.map(|button| self.held(button))
    }

    pub fn state(&self) -> &TradeState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut TradeState {
        &mut self.state
    }

    pub fn pointer_move(&mut self, at: Option<(i32, i32)>) {
        self.pointer = at;
    }

    /// Keep the pages and the selection valid for `view`.
    pub fn settle(&mut self, view: &TradeView) {
        self.state.settle(view);
    }

    /// A primary press at a canvas point with the held modifier `keys`. Picks and paging change
    /// the window's own state; the result is what the game must do (close, buy, sell).
    pub fn press(
        &mut self,
        x: i32,
        y: i32,
        view: &TradeView,
        keys: ClickKeys,
    ) -> Option<TradeAction> {
        if inside(CLOSE_AREA, x, y) {
            return Some(TradeAction::Close);
        }
        if inside(win(SORT), x, y) {
            self.down = Some(win(SORT));
            return Some(TradeAction::Sort);
        }
        for side in [Side::Backpack, Side::Merchant] {
            for tab in 0..TABS {
                if inside(tab_area(side, tab), x, y) {
                    self.state.tab(side, tab);
                    return None;
                }
            }
            let (back, forward) = pager_areas(side);
            if inside(back, x, y) {
                self.state.flip(view, side, false);
                return None;
            }
            if inside(forward, x, y) {
                self.state.flip(view, side, true);
                return None;
            }
            for cell in 0..PER_PAGE {
                if inside(cell_area(side, cell), x, y) {
                    if let Some(row) = self.state.row_in_cell(view, side, cell) {
                        self.state.click(view, side, row.entry, keys);
                    }
                    return None;
                }
            }
        }
        if inside(win(ARROW_LESS), x, y) {
            self.state.step(view, -1);
            return None;
        }
        if inside(win(ARROW_MORE), x, y) {
            self.state.step(view, 1);
            return None;
        }
        if inside(win(TRADE_BUTTON), x, y) {
            self.down = Some(win(TRADE_BUTTON));
            return self.state.button_action(view);
        }
        None
    }

    /// The stack under the pointer, with its side.
    fn row_at<'a>(&self, view: &'a TradeView, x: i32, y: i32) -> Option<(Side, &'a TradeRow)> {
        for side in [Side::Backpack, Side::Merchant] {
            for cell in 0..PER_PAGE {
                if inside(cell_area(side, cell), x, y) {
                    return self.state.row_in_cell(view, side, cell).map(|r| (side, r));
                }
            }
        }
        None
    }

    /// The control under the pointer that the original gives an extended tooltip: its short hint
    /// (empty for a pager) and the tooltip's id (`crate::tipdata::trade`, UI-01-366): the
    /// merchant's tabs, the two pagers and the coins of the purse. The app looks the text up, so
    /// the `ExtendedTooltips` option holds here too.
    pub fn control_ext(&self, view: &TradeView) -> Option<(String, u16)> {
        use crate::tipdata::trade as t;
        let (x, y) = self.pointer?;
        for (tab, text) in self.texts.tabs.iter().enumerate().take(TABS) {
            if inside(tab_area(Side::Merchant, tab), x, y) {
                return Some((text.clone(), *t::GOODS.get(tab)?));
            }
        }
        for (side, id) in [
            (Side::Merchant, t::GOODS_PAGER),
            (Side::Backpack, t::OWN_PAGER),
        ] {
            let (back, forward) = pager_areas(side);
            if inside(back, x, y) || inside(forward, x, y) {
                return Some((String::new(), id));
            }
        }
        let coin = (0..self.texts.coins.len())
            .find(|i| purse_area(view.copper, *i).is_some_and(|a| inside(a, x, y)))?;
        Some((self.texts.coins.get(coin)?.clone(), t::PURSE))
    }

    /// The tooltip for what the pointer is over.
    pub fn hover_tip(
        &self,
        view: &TradeView,
        stats_tip: &dyn Fn(u16) -> Option<Tip>,
    ) -> Option<Tip> {
        let (x, y) = self.pointer?;
        if !contains(x, y) {
            return None;
        }
        if let Some((side, row)) = self.row_at(view, x, y) {
            let mut tip = row
                .tip
                .clone()
                .or_else(|| stats_tip(row.item))
                .unwrap_or_else(|| Tip::new(row.name.clone(), ""));
            let line = if row.unit == 0 {
                self.texts.not_for_sale.clone()
            } else {
                let (g, s, c) = split(row.unit);
                let who = match side {
                    Side::Backpack => &self.texts.merchant_offers,
                    Side::Merchant => &self.texts.merchant_demands,
                };
                format!("{who}: {g}g {s}s {c}c {}", self.texts.per_item)
            };
            tip.body = if tip.body.is_empty() {
                line
            } else {
                format!("{}\n{line}", tip.body)
            };
            return Some(tip);
        }
        if inside(win(SORT), x, y) {
            // Ours (the engine only has the button in the inventory window).
            return Some(Tip::new("Sort", "Sort your backpack"));
        }
        for side in [Side::Backpack, Side::Merchant] {
            for (tab, text) in self.texts.tabs.iter().enumerate().take(TABS) {
                if inside(tab_area(side, tab), x, y) {
                    return Some(Tip::new(text.clone(), ""));
                }
            }
        }
        if inside(win(TRADE_BUTTON), x, y) {
            return Some(Tip::new(
                self.texts.buy_sell.clone(),
                self.texts.trade_hint.clone(),
            ));
        }
        None
    }

    /// Draw the window: `frame` draws the inventory window's frame under it.
    pub fn draw_with(
        &self,
        p: &mut Paint,
        frame: &dyn Fn(&mut Paint),
        items: &ItemArt,
        view: &TradeView,
    ) {
        frame(p);
        // The title on the engine label's scaled baseline (`<>lbMode`, CMnuLabel slot 0x2C with
        // the scaled-baseline flag, as UI-01-382): no merchant-name label sits above either grid
        // (mode 5 hides `<>lbFigureName` and shows `<>lbMode` with 0x1252, 0x009C97A0).
        p.text_baseline(
            TITLE_FONT,
            WINDOW_POS.0 + TITLE_X,
            WINDOW_POS.1 + TITLE_BASELINE,
            &self.texts.title.to_uppercase(),
            TITLE_INK,
            TextAlign::Centre,
        );
        for side in [Side::Backpack, Side::Merchant] {
            self.draw_side(p, items, view, side);
        }
        self.draw_deal(p, view);
    }

    fn draw_side(&self, p: &mut Paint, items: &ItemArt, view: &TradeView, side: Side) {
        let origin = match side {
            Side::Backpack => BACKPACK,
            Side::Merchant => GOODS,
        };
        let (x, y, _, _) = win((origin.0, origin.1, CONTAINER.0, CONTAINER.1));
        p.skin(&self.art.container, x, y);
        let current = self.state.tab[side.index()];
        for (tab, skins) in self.art.tabs.iter().enumerate() {
            let (tx, ty, _, _) = tab_area(side, tab);
            let empty = !view.rows(side).iter().any(|r| r.tab == tab);
            let skin = if tab == current {
                &skins[1]
            } else if empty {
                &skins[2]
            } else {
                &skins[0]
            };
            p.skin(skin, tx, ty);
            if tab == current {
                p.skin(&self.art.tab_selected, tx, ty);
            }
        }
        for cell in 0..PER_PAGE {
            let Some(row) = self.state.row_in_cell(view, side, cell) else {
                continue;
            };
            let area = cell_area(side, cell);
            // The slot frame stays visible under the red tile.
            if invalid_tile(side, row) {
                p.skin_in(&self.art.invalid, inset(area, TILE_INSET));
            }
            // The merchant's pages fill their slots with the inventory's slot filler (0x009C5B50
            // calls 0x00979560 per slot): type 1, 2 and 10 goods are scaled uniformly into the
            // slot less 4 a side, everything else (a spell scroll's roll) covers the slot, and a
            // spell or plan layer takes its own rectangle of the slot (UI-01-90).
            items.draw_in_slot(p, row.item, area);
            if self.state.is_picked(side, row.entry) {
                p.skin_in(&self.art.selection, area);
            }
            if row.count > 1 {
                p.text(
                    FONT,
                    area.0 + area.2 as i32 - 3,
                    area.1 + area.3 as i32 - 13,
                    &row.count.to_string(),
                    WHITE,
                    TextAlign::Right,
                );
            }
        }
        // The pager.
        let pages = self.state.page_count(view, side);
        let page = self.state.page[side.index()];
        let (back, forward) = pager_areas(side);
        p.skin(&self.art.pager_left[usize::from(page == 0)], back.0, back.1);
        p.skin(
            &self.art.pager_right[usize::from(page + 1 >= pages)],
            forward.0,
            forward.1,
        );
        p.text(
            FONT,
            back.0 + 63,
            back.1 + 15,
            &(page + 1).to_string(),
            WHITE,
            TextAlign::Left,
        );
        // The backpack's sort button (the inventory window's `<>btSort`), not the goods side.
        if side == Side::Backpack {
            let (sx, sy, _, _) = win(SORT);
            if self.held(win(SORT)) {
                p.skin(&self.art.sort_pressed, sx, sy);
            } else {
                p.skin(&self.art.sort, sx, sy);
            }
        }
    }

    fn draw_deal(&self, p: &mut Paint, view: &TradeView) {
        let selected = self.state.selected_row(view);
        let (x, y, _, _) = win(PRICE_BOX);
        p.skin(&self.art.price, x, y);
        let (tx, ty, _, _) = win(TOTAL_BOX);
        p.skin(&self.art.price, tx, ty);
        // The purse, left of the merchant's goods tabs' neighbour: above the price window. Its
        // digits are grouped (0x009B2D00, UI-01-290), those of the prices below are not.
        self.draw_coins(
            p,
            (WINDOW_POS.0 + 391, WINDOW_POS.1 + 150),
            view.copper,
            WHITE,
            crate::numbers::grouped,
        );
        match selected {
            Some((side, row)) => {
                let caption = match side {
                    Side::Merchant => &self.texts.merchant_demands,
                    Side::Backpack => &self.texts.merchant_offers,
                };
                p.text(FONT, x + 10, y + 8, &row.name, GOLD, TextAlign::Left);
                if row.unit == 0 {
                    p.text(
                        FONT,
                        x + 10,
                        y + 28,
                        &self.texts.not_for_sale,
                        RED,
                        TextAlign::Left,
                    );
                } else {
                    p.text(FONT, x + 10, y + 28, caption, BEIGE, TextAlign::Left);
                    self.draw_money(p, x + 10, y + 46, row.unit, WHITE);
                    p.text(
                        FONT,
                        x + 177,
                        y + 64,
                        &self.texts.per_item,
                        BEIGE,
                        TextAlign::Right,
                    );
                }
                // The pieces of the whole selection (the current stack's quantity for one pick).
                let q = self.state.picked_pieces(view);
                p.text(
                    FONT,
                    tx + 93,
                    ty + 8,
                    &format!("{} {q}", self.texts.total),
                    BEIGE,
                    TextAlign::Centre,
                );
                // A buy the purse cannot pay shows its total in red (the refusal itself, code 7
                // "Sorry, not enough money" 0x1156, comes with the press; the colour is ours).
                let short = self.state.short_of_money(view);
                self.draw_money(
                    p,
                    tx + 38,
                    ty + 52,
                    self.state.total(view),
                    if short { RED } else { GREEN },
                );
            }
            None => {
                p.text(
                    FONT,
                    x + 10,
                    y + 8,
                    &self.texts.buy_sell,
                    BEIGE,
                    TextAlign::Left,
                );
            }
        }
        // The quantity arrows.
        let more = selected.is_some_and(|(_, r)| self.state.quantity(view) < r.count.min(255));
        let less = selected.is_some() && self.state.quantity(view) > 1;
        let (lx, ly, lw, lh) = win(ARROW_LESS);
        p.skin_in(&self.art.arrow_left[usize::from(!less)], (lx, ly, lw, lh));
        let (mx, my, mw, mh) = win(ARROW_MORE);
        p.skin_in(&self.art.arrow_right[usize::from(!more)], (mx, my, mw, mh));
        // The trade button.
        let bg = win((TRADE_BG.0, TRADE_BG.1, 0, 0));
        p.skin(&self.art.trade_bg, bg.0, bg.1);
        let button = win(TRADE_BUTTON);
        let deal = self.state.button_action(view);
        let affordable = deal.is_some() && !self.state.short_of_money(view);
        let skin = if deal.is_none() || !affordable {
            &self.art.trade_button[2]
        } else if self.held(button) {
            &self.art.trade_button[1]
        } else {
            &self.art.trade_button[0]
        };
        p.skin(skin, button.0, button.1);
        let caption = match selected {
            Some((Side::Merchant, _)) => format!("<< {}", self.texts.buy),
            Some((Side::Backpack, _)) => format!("{} >>", self.texts.sell),
            None => self.texts.buy_sell.clone(),
        };
        p.text(
            FONT,
            button.0 + button.2 as i32 / 2,
            button.1 + 10,
            &caption,
            if deal.is_some() && affordable {
                WHITE
            } else {
                BEIGE
            },
            TextAlign::Centre,
        );
        if !view.notice.is_empty() {
            p.text(
                FONT,
                WINDOW_POS.0 + 487,
                WINDOW_POS.1 + 410,
                &view.notice,
                RED,
                TextAlign::Centre,
            );
        }
    }

    /// An amount of copper as gold, silver and copper with their coins, from `x` rightwards.
    fn draw_money(&self, p: &mut Paint, x: i32, y: i32, copper: u32, colour: [u8; 3]) {
        self.draw_coins(p, (x, y), copper, colour, |n| n.to_string());
    }

    /// [`Self::draw_money`] with the counts written by `number`.
    fn draw_coins(
        &self,
        p: &mut Paint,
        (x, y): (i32, i32),
        copper: u32,
        colour: [u8; 3],
        number: impl Fn(u32) -> String,
    ) {
        let (g, s, c) = split(copper);
        let mut at = x;
        for (n, coin) in [g, s, c].into_iter().zip(&self.art.coins) {
            if n == 0 && copper != 0 {
                continue;
            }
            let text = number(n);
            p.text(FONT, at, y, &text, colour, TextAlign::Left);
            at += i32::try_from(p.text_width(FONT, &text)).unwrap_or(0) + 3;
            p.skin(coin, at, y);
            at += 15 + 7;
        }
    }
}

/// Where the player's purse is drawn.
fn purse_origin() -> (i32, i32) {
    (WINDOW_POS.0 + 391, WINDOW_POS.1 + 150)
}

/// The purse's coin `i` (gold, silver, copper) with its number, as [`TradeWindow`] draws them side
/// by side; `None` for a coin that is not drawn. A digit counts as 7 pixels (ours: the drawn width
/// is the font's, and a tooltip's edge may be a pixel or two off).
fn purse_area(copper: u32, i: usize) -> Option<Area> {
    const DIGIT: i32 = 7;
    const COIN: i32 = 15;
    let (g, s, c) = split(copper);
    let (mut at, y) = purse_origin();
    for (n, count) in [g, s, c].into_iter().enumerate() {
        if count == 0 && copper != 0 {
            continue;
        }
        let digits = i32::try_from(count.to_string().len()).unwrap_or(1);
        let width = digits * DIGIT + 3 + COIN;
        if n == i {
            return Some((at, y, u32::try_from(width).unwrap_or(0), 16));
        }
        at += width + 7;
    }
    None
}

/// Copper as (gold, silver, copper).
pub fn split(copper: u32) -> (u32, u32, u32) {
    (copper / 10_000, copper / 100 % 100, copper % 100)
}

/// The area an icon of `size` pixels takes in the cell of a side, for the held-item drawing and
/// tests.
pub fn icon_area(side: Side, cell: usize, size: (u32, u32)) -> Area {
    fit_icon(cell_area(side, cell), size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(item: u16, count: u16, unit: u32, tab: usize, entry: usize) -> TradeRow {
        TradeRow {
            item,
            count,
            name: format!("item {item}"),
            unit,
            usable: true,
            locked: false,
            tab,
            entry,
            tip: None,
        }
    }

    const PLAIN: ClickKeys = ClickKeys {
        shift: false,
        ctrl: false,
        alt: false,
    };
    const SHIFT: ClickKeys = ClickKeys {
        shift: true,
        ..PLAIN
    };
    const CTRL: ClickKeys = ClickKeys {
        ctrl: true,
        ..PLAIN
    };

    fn view() -> TradeView {
        TradeView {
            merchant: "Garth".into(),
            goods: vec![
                row(10, 3, 500, 0, 0),
                row(11, 1, 0, 0, 1),
                row(12, 5, 90, 1, 2),
            ],
            backpack: vec![row(20, 2, 40, 0, 0), row(21, 1, 70, 4, 1)],
            copper: 1000,
            notice: String::new(),
            cells: Some(((10, 10), (10, 10))),
        }
    }

    /// UI-01-128b, corrected 0x009C11D0: max + 13/32 x min < 14 cells keeps the trade window's
    /// button enabled, whatever tab the merchant side shows. (The earlier test
    /// `the_plans_pages_trade_button_needs_the_merchant_within_reach` is retired under rule 7:
    /// its "the other tabs keep their button" assertion came from reading page 5 as the plans
    /// tab; page 5 is the trade mode, 0x009EB2D0 / 0x009C97A0.)
    #[test]
    fn the_trade_button_needs_the_merchant_within_reach() {
        assert!(merchant_reach((10, 10), (10, 10)));
        assert!(merchant_reach((10, 10), (23, 10)), "13 cells on one axis");
        assert!(!merchant_reach((10, 10), (24, 10)), "14 cells on one axis");
        // 13 on one axis and 2 on the other: 13 + (2 * 13) / 32 = 13 (still inside); 13 and 4:
        // 13 + 1 = 14 (outside).
        assert!(merchant_reach((10, 10), (23, 12)));
        assert!(!merchant_reach((10, 10), (23, 14)));
        // A diagonal pair of 10 and 10: 10 + 4 = 14, refused.
        assert!(!merchant_reach((10, 10), (20, 20)));
        // 10 and 9: 10 + 3 = 13, allowed.
        assert!(merchant_reach((10, 10), (20, 19)));

        let v = view();
        let far = TradeView {
            cells: Some(((10, 10), (30, 10))),
            ..view()
        };
        let unknown = TradeView {
            cells: None,
            ..view()
        };
        let mut s = TradeState::default();
        for tab in 0..TABS {
            s.tab(Side::Merchant, tab);
            s.click(&v, Side::Merchant, 0, PLAIN);
            assert!(s.button_action(&v).is_some(), "in reach, tab {tab}");
            assert!(
                s.button_action(&far).is_none(),
                "beyond reach the trade button makes nothing, tab {tab}"
            );
            assert!(
                s.button_action(&unknown).is_some(),
                "unknown cells (no world figure) do not gate, tab {tab}"
            );
        }
    }

    /// UI-01-379: 0x9C1860's page-5 branch (left table) marks a quest item red on the backpack
    /// side besides an unusable item; 0x9C1C90 (right table) marks only what the hero cannot use.
    #[test]
    fn the_trade_left_cells_mark_quest_items_with_the_invalid_tile() {
        let row = TradeRow {
            item: 1,
            count: 1,
            name: "Quest item".into(),
            unit: 0,
            usable: true,
            locked: true,
            tab: 0,
            entry: 7,
            tip: None,
        };
        assert!(
            invalid_tile(Side::Backpack, &row),
            "quest item, backpack side"
        );
        assert!(
            !invalid_tile(Side::Merchant, &row),
            "goods side tests no flag"
        );
        let unusable = TradeRow {
            usable: false,
            locked: false,
            ..row.clone()
        };
        assert!(invalid_tile(Side::Backpack, &unusable));
        assert!(invalid_tile(Side::Merchant, &unusable));
        let usable = TradeRow {
            usable: true,
            locked: false,
            ..row
        };
        assert!(!invalid_tile(Side::Backpack, &usable));
        assert!(!invalid_tile(Side::Merchant, &usable));
    }

    /// 0x009C0080, the merchant's side: one piece, back with the second click, nothing with a
    /// modifier.
    #[test]
    fn a_click_on_goods_takes_one_piece_and_the_second_puts_it_back() {
        let v = view();
        let mut s = TradeState::default();
        assert!(s.button_action(&v).is_none(), "nothing picked");
        s.click(&v, Side::Merchant, 0, PLAIN);
        assert_eq!(
            s.button_action(&v),
            Some(TradeAction::Buy { item: 10, count: 1 })
        );
        for keys in [SHIFT, CTRL, ClickKeys { alt: true, ..PLAIN }] {
            s.click(&v, Side::Merchant, 0, keys);
            assert_eq!(s.quantity(&v), 1, "{keys:?}");
        }
        s.click(&v, Side::Merchant, 0, PLAIN);
        assert!(s.selected_row(&v).is_none());
    }

    /// 0x009C0080, the backpack's side.
    #[test]
    fn a_click_on_the_backpack_takes_the_stack_and_shift_and_ctrl_count() {
        let mut v = view();
        v.backpack.push(row(22, 5, 30, 0, 2));
        let mut s = TradeState::default();
        s.click(&v, Side::Backpack, 2, PLAIN);
        assert_eq!(s.quantity(&v), 5);
        s.click(&v, Side::Backpack, 2, SHIFT);
        assert_eq!(s.quantity(&v), 5, "stops at the stack");
        s.click(&v, Side::Backpack, 2, CTRL);
        assert_eq!(s.quantity(&v), 4);
        s.click(
            &v,
            Side::Backpack,
            2,
            ClickKeys {
                shift: true,
                ctrl: true,
                alt: false,
            },
        );
        assert_eq!(s.quantity(&v), 4, "both together do nothing");
        // A plain click on a part of a stack puts all of it back.
        s.click(&v, Side::Backpack, 2, PLAIN);
        assert_eq!(s.quantity(&v), 0);
        // Ctrl on an unpicked stack does nothing, Shift takes the first piece, Ctrl it back.
        s.click(&v, Side::Backpack, 2, CTRL);
        assert_eq!(s.quantity(&v), 0);
        s.click(&v, Side::Backpack, 2, SHIFT);
        assert_eq!(s.quantity(&v), 1);
        s.click(&v, Side::Backpack, 2, CTRL);
        assert!(s.selected_row(&v).is_none());
    }

    #[test]
    fn the_picks_are_of_one_side_and_never_a_quest_item() {
        let mut v = view();
        v.goods.push(row(13, 1, 60, 0, 3));
        v.backpack.push(TradeRow {
            locked: true,
            ..row(23, 1, 5, 0, 2)
        });
        let mut s = TradeState::default();
        s.click(&v, Side::Merchant, 0, PLAIN);
        s.click(&v, Side::Merchant, 3, PLAIN);
        assert_eq!(s.picks(&v).len(), 2);
        assert_eq!(s.total(&v), 560);
        // The other side drops them, and so does a quest item there, which stays unpicked.
        s.click(&v, Side::Backpack, 0, PLAIN);
        assert_eq!(s.picks(&v).len(), 1);
        assert_eq!(s.total(&v), 80);
        s.click(&v, Side::Merchant, 0, PLAIN);
        s.click(&v, Side::Backpack, 2, PLAIN);
        assert!(s.picks(&v).is_empty());
    }

    #[test]
    fn a_change_of_tab_or_page_drops_the_picks() {
        let mut v = view();
        v.goods
            .extend((0..PER_PAGE).map(|n| row(100, 1, 1, 0, 10 + n)));
        let mut s = TradeState::default();
        s.click(&v, Side::Merchant, 0, PLAIN);
        s.tab(Side::Merchant, 0);
        s.flip(&v, Side::Merchant, false);
        s.flip(&v, Side::Backpack, true);
        assert_eq!(s.picks(&v).len(), 1, "nothing turned");
        s.flip(&v, Side::Merchant, true);
        assert!(s.picks(&v).is_empty());
        s.click(&v, Side::Merchant, 0, PLAIN);
        s.tab(Side::Backpack, 4);
        assert!(s.picks(&v).is_empty());
    }

    #[test]
    fn a_buy_beyond_the_purse_is_short_of_money_and_a_sale_never_is() {
        // Q6: the 3 pieces cost 1500 against a purse of 1000; one costs 500 and is fine.
        let v = view();
        let mut s = TradeState::default();
        assert!(!s.short_of_money(&v), "nothing selected");
        s.click(&v, Side::Merchant, 0, PLAIN);
        assert!(!s.short_of_money(&v), "500 of 1000");
        s.step(&v, 2);
        assert!(s.short_of_money(&v), "1500 of 1000");
        assert_eq!(
            s.button_action(&v),
            Some(TradeAction::Buy { item: 10, count: 3 }),
            "the server refuses it, not the window"
        );
        let mut sale = TradeState::default();
        sale.click(&v, Side::Backpack, 0, PLAIN);
        assert!(!sale.short_of_money(&v));
    }

    #[test]
    fn the_arrows_change_the_quantity_within_the_stack() {
        let v = view();
        let mut s = TradeState::default();
        s.click(&v, Side::Backpack, 0, PLAIN);
        s.step(&v, -5);
        assert_eq!(s.quantity(&v), 1);
        s.step(&v, 5);
        assert_eq!(s.quantity(&v), 2);
        assert_eq!(
            s.button_action(&v),
            Some(TradeAction::Sell { entry: 0, count: 2 })
        );
    }

    #[test]
    fn an_item_that_is_not_for_sale_makes_no_deal() {
        let v = view();
        let mut s = TradeState::default();
        s.click(&v, Side::Merchant, 1, PLAIN);
        assert!(s.button_action(&v).is_none());
    }

    #[test]
    fn tabs_filter_the_stacks_and_pages_stay_in_range() {
        let v = view();
        let mut s = TradeState::default();
        assert_eq!(s.listed(&v, Side::Merchant).len(), 2);
        s.tab(Side::Merchant, 1);
        assert_eq!(s.listed(&v, Side::Merchant).len(), 1);
        assert_eq!(
            s.row_in_cell(&v, Side::Merchant, 0).map(|r| r.item),
            Some(12)
        );
        s.flip(&v, Side::Merchant, true);
        assert_eq!(s.page_count(&v, Side::Merchant), 1);
        s.settle(&v);
        assert_eq!(
            s.row_in_cell(&v, Side::Merchant, 0).map(|r| r.item),
            Some(12)
        );
    }

    #[test]
    fn a_selection_whose_stack_is_gone_is_dropped() {
        let mut v = view();
        let mut s = TradeState::default();
        s.click(&v, Side::Merchant, 0, PLAIN);
        v.goods.remove(0);
        s.settle(&v);
        assert!(s.selected_row(&v).is_none());
        assert_eq!(s.quantity(&v), 0);
    }

    #[test]
    fn two_stacks_of_one_item_select_separately() {
        // The goods hold the same item twice (distinct entries): selecting the first marks
        // only the first (the owner's round-63 merchant row).
        let mut v = view();
        v.goods.push(row(10, 2, 500, 0, 1));
        let mut s = TradeState::default();
        s.click(&v, Side::Merchant, 0, PLAIN);
        assert_eq!(s.selected_row(&v).map(|(_, r)| r.entry), Some(0));
        assert_eq!(
            s.row_in_cell(&v, Side::Merchant, 2).map(|r| r.entry),
            Some(1),
            "the second stack keeps its own entry"
        );
        s.click(&v, Side::Merchant, 1, PLAIN);
        assert_eq!(s.selected_row(&v).map(|(_, r)| r.entry), Some(1));
        assert_eq!(s.quantity(&v), 1, "a new stack starts at one piece again");
    }

    #[test]
    fn the_button_runs_every_pick_of_the_side() {
        let mut v = view();
        v.goods.push(row(13, 1, 60, 0, 3));
        v.backpack.push(row(22, 5, 30, 0, 2));
        let mut s = TradeState::default();
        s.click(&v, Side::Backpack, 0, PLAIN);
        s.click(&v, Side::Backpack, 2, PLAIN);
        assert_eq!(
            s.button_action(&v),
            Some(TradeAction::Many(vec![
                TradeAction::Sell { entry: 2, count: 5 },
                TradeAction::Sell { entry: 0, count: 2 },
            ]))
        );
        assert_eq!(s.picked_pieces(&v), 7);
        s.click(&v, Side::Merchant, 3, PLAIN);
        s.click(&v, Side::Merchant, 0, PLAIN);
        assert_eq!(
            s.button_action(&v),
            Some(TradeAction::Many(vec![
                TradeAction::Buy { item: 10, count: 1 },
                TradeAction::Buy { item: 13, count: 1 },
            ]))
        );
    }

    #[test]
    fn a_picked_stack_that_is_gone_leaves_the_selection() {
        let mut v = view();
        v.backpack.push(row(22, 5, 30, 0, 2));
        let mut s = TradeState::default();
        s.click(&v, Side::Backpack, 0, PLAIN);
        s.click(&v, Side::Backpack, 2, PLAIN);
        v.backpack.pop();
        s.settle(&v);
        assert_eq!(s.selected_row(&v).map(|(_, r)| r.entry), Some(0));
    }

    #[test]
    fn copper_splits_into_the_coins() {
        assert_eq!(split(123_456), (12, 34, 56));
    }

    #[test]
    fn the_cells_sit_in_the_containers() {
        let (x, y, w, h) = cell_area(Side::Backpack, 0);
        assert_eq!((x, y, w, h), (34 + 67 + 6, 91 + 49 + 9, 57, 56));
        let (gx, _, _, _) = cell_area(Side::Merchant, 0);
        assert_eq!(gx - x, 572);
        assert!(contains(x, y));
    }
}

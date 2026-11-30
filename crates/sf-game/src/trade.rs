// SPDX-License-Identifier: GPL-3.0-or-later
//! Merchants and trade (ITEM-01-1..4).
//!
//! The data: chunk 2041 names the unit of each merchant, 2042 the goods a merchant holds (item and
//! count) and 2047 his rate per item category. The goods are part of the player database
//! (`DB 0x07FA`), so what a merchant holds changes with every trade and is saved.
//!
//! The rules, read from the buy handler (command 0x1F61, 0x00625550), the sell handler (0x1F63,
//! 0x0062A610) and the window's price function (0x009C0820, 0x00975670, 0x009755A0):
//!
//! - the price of one item is its table price times the merchant's rate for the item's category,
//!   then the hero's Charisma;
//! - buying removes the goods from the merchant, selling adds the item to his goods;
//! - a merchant keeps no stock timer: nothing restocks.

use std::collections::BTreeMap;
use std::sync::Arc;

use sf_data::Database;

use crate::figure::figure_flags;
use crate::items::{flags, ItemCatalog, ItemRow};
use crate::stats::AttributeId;
use crate::world::World;

/// The hero must be closer than this many steps to open a merchant's window (the merchant
/// mouse behaviour's test, 0x006F9FA1: `distance < 8`; the step distance is the loot one,
/// 0x00699EB0).
pub const REACH: u32 = 8;

/// Charisma up to this adds nothing to a price; above it every point is worth 0.2 percent, at
/// most 10 percent (0x0062A610: `(charisma - 30) * 20` per 10,000, capped at 1,000).
pub const CHARISMA_FREE: u16 = 30;

/// The merchant and goods tables of an install, with the item rows the prices come from.
#[derive(Clone, Debug, Default)]
pub struct TradeCatalog {
    /// Merchant unit -> merchant id (chunk 2041).
    merchants: BTreeMap<u16, u16>,
    /// Merchant -> `(category, rate in percent)` rows (chunk 2047), in table order.
    rates: BTreeMap<u16, Vec<(u8, u16)>>,
    /// The goods a new game starts with (chunk 2042): merchant -> item -> count.
    goods: BTreeMap<u16, BTreeMap<u16, u16>>,
    /// The item rows (prices, flags, sets, requirements).
    pub items: ItemCatalog,
}

impl TradeCatalog {
    /// Read chunks 2041, 2042, 2047 and the item rules ([`ItemCatalog::from_database`]).
    pub fn from_database(db: &Database) -> Self {
        let mut c = TradeCatalog {
            items: ItemCatalog::from_database(db),
            ..TradeCatalog::default()
        };
        if let Some(t) = db.table(2041) {
            for r in t.iter() {
                if let (Some(m), Some(u)) = (r.u16("MerchantID"), r.u16("UnitID")) {
                    c.merchants.insert(u, m);
                }
            }
        }
        if let Some(t) = db.table(2042) {
            for r in t.iter() {
                if let (Some(m), Some(i), Some(n)) =
                    (r.u16("MerchantID"), r.u16("ItemID"), r.u16("Count"))
                {
                    c.goods.entry(m).or_default().insert(i, n);
                }
            }
        }
        if let Some(t) = db.table(2047) {
            for r in t.iter() {
                if let (Some(m), Some(k), Some(p)) = (
                    r.u16("MerchantID"),
                    r.u8("ItemCategory"),
                    r.u16("PriceModifier"),
                ) {
                    c.rates.entry(m).or_default().push((k, p));
                }
            }
        }
        c
    }

    pub fn insert_merchant(&mut self, unit: u16, merchant: u16) {
        self.merchants.insert(unit, merchant);
    }

    pub fn insert_rate(&mut self, merchant: u16, kind: u8, percent: u16) {
        self.rates
            .entry(merchant)
            .or_default()
            .push((kind, percent));
    }

    pub fn insert_goods(&mut self, merchant: u16, item: u16, count: u16) {
        self.goods.entry(merchant).or_default().insert(item, count);
    }

    /// The merchant id of a unit, if the unit is a merchant.
    pub fn merchant_of_unit(&self, unit: u16) -> Option<u16> {
        self.merchants.get(&unit).copied()
    }

    /// The unit of a merchant.
    pub fn unit_of_merchant(&self, merchant: u16) -> Option<u16> {
        self.merchants
            .iter()
            .find(|(_, m)| **m == merchant)
            .map(|(u, _)| *u)
    }

    /// The merchant's rate in percent for items of category `kind`: the first row of that
    /// category (0x00975670); `None` leaves the price as it is.
    pub fn rate(&self, merchant: u16, kind: u8) -> Option<u16> {
        self.rates
            .get(&merchant)?
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, p)| *p)
    }

    /// The goods a new game gives every merchant.
    pub fn initial_goods(&self) -> &BTreeMap<u16, BTreeMap<u16, u16>> {
        &self.goods
    }
}

/// The percent per 10,000 Charisma above [`CHARISMA_FREE`] takes off a price or adds to a payout.
fn charisma_share(charisma: u16) -> u64 {
    if charisma <= CHARISMA_FREE {
        return 0;
    }
    ((u64::from(charisma) - u64::from(CHARISMA_FREE)) * 20).min(1000)
}

/// What a merchant asks for one `item` (the player buys): the table's sales price times his
/// rate, less the Charisma share (0x009755A0, 0x00625550; ITEM-01-2).
pub fn price_asked(row: &ItemRow, rate: Option<u16>, charisma: u16) -> u32 {
    let mut p = u64::from(row.asked);
    if let Some(rate) = rate {
        p = p * u64::from(rate) / 100;
    }
    let share = charisma_share(charisma);
    if share > 0 {
        p = (p * 100 - p * share / 100) / 100;
    }
    u32::try_from(p).unwrap_or(u32::MAX)
}

/// What a merchant pays for one `item` (the player sells): the table's purchase price times
/// `200 - rate` percent, plus the Charisma share (0x00975670, 0x0062A610; ITEM-01-2).
pub fn price_paid(row: &ItemRow, rate: Option<u16>, charisma: u16) -> u32 {
    let mut p = u64::from(row.paid);
    if let Some(rate) = rate {
        p = p * 200u64.saturating_sub(u64::from(rate)) / 100;
    }
    let share = charisma_share(charisma);
    if share > 0 {
        p = (share * p / 100 + p * 100) / 100;
    }
    u32::try_from(p).unwrap_or(u32::MAX)
}

/// Why a trade did not happen. The numbers are the result codes of the engine's answer messages
/// (0x1F62 for a purchase, 0x1F64 for a sale).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TradeError {
    /// The merchant does not exist, the stack is not there or the item has no row (code 6).
    Invalid,
    /// The merchant holds none of the item (code 5).
    NotStocked,
    /// A second lore item (code 9; no row of the shipped table is a lore item).
    LoreOwned,
    /// The purse cannot pay for one piece (code 7).
    TooPoor,
    /// The backpack cannot take the item (code 8).
    NoRoom,
    /// The player has no record (code 0xC).
    NoPlayer,
    /// The price is 0: the window shows "This item is not for sale" and offers no trade
    /// (0x009C3270; the engine's handlers themselves do not check).
    NotForSale,
    /// A sale of more pieces than the stack holds (answer without code).
    TooMany,
}

impl TradeError {
    /// The engine's result code (1 is success).
    pub fn code(self) -> u8 {
        match self {
            TradeError::Invalid => 6,
            TradeError::NotStocked => 5,
            TradeError::LoreOwned => 9,
            TradeError::TooPoor => 7,
            TradeError::NoRoom => 8,
            TradeError::NoPlayer => 0x0C,
            TradeError::NotForSale | TradeError::TooMany => 0,
        }
    }
}

/// A completed trade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deal {
    pub item: u16,
    pub count: u8,
    /// Copper for one piece.
    pub unit: u32,
    /// Copper paid (a purchase) or received (a sale) in all.
    pub total: u32,
}

/// What a trade did, for the UI and tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TradeEvent {
    Bought {
        owner: u16,
        merchant: u16,
        deal: Deal,
    },
    Sold {
        owner: u16,
        merchant: u16,
        deal: Deal,
    },
}

/// The trade side of a world: the tables and what every merchant holds now.
#[derive(Clone, Debug, Default)]
pub struct TradeState {
    pub catalog: Option<Arc<TradeCatalog>>,
    stock: BTreeMap<u16, BTreeMap<u16, u16>>,
    /// Whether the goods were set (a loaded save) rather than taken from the tables.
    stock_set: bool,
    events: Vec<TradeEvent>,
}

impl crate::sync::SyncHash for TradeState {
    fn sync_hash(&self, h: &mut crate::sync::SyncHasher) {
        let TradeState {
            // The merchants' goods tables of the install.
            catalog: _catalog,
            stock,
            // Load bookkeeping, not state: "a save set these goods" only keeps the catalogue's
            // `install` from overwriting them once, at load; the goods themselves are hashed and
            // decide the future (SAVE-01-T16).
            stock_set: _stock_set,
            // Output buffer (Subsystem::Outputs).
            events: _events,
        } = self;
        h.debug(stock);
    }

    fn sync_outputs(&self, h: &mut crate::sync::SyncHasher) {
        h.debug(&self.events);
    }
}

impl TradeState {
    /// Give the world its tables; the merchants hold their starting goods unless a loaded save
    /// set them already.
    pub fn install(&mut self, catalog: Arc<TradeCatalog>) {
        if !self.stock_set {
            self.stock = catalog.goods.clone();
        }
        self.catalog = Some(catalog);
    }

    /// The goods a merchant holds, by item.
    pub fn goods(&self, merchant: u16) -> impl Iterator<Item = (u16, u16)> + '_ {
        self.stock
            .get(&merchant)
            .into_iter()
            .flat_map(|g| g.iter().map(|(i, n)| (*i, *n)))
    }

    /// How many of `item` the merchant holds.
    pub fn count(&self, merchant: u16, item: u16) -> u16 {
        self.stock
            .get(&merchant)
            .and_then(|g| g.get(&item))
            .copied()
            .unwrap_or(0)
    }

    /// Every merchant with goods, as the save keeps them.
    pub fn all_goods(&self) -> &BTreeMap<u16, BTreeMap<u16, u16>> {
        &self.stock
    }

    /// Replace what every merchant holds (loading a save).
    pub fn set_goods(&mut self, goods: BTreeMap<u16, BTreeMap<u16, u16>>) {
        self.stock = goods;
        self.stock_set = true;
    }

    /// Whether the goods are the tables' own (no trade, no save loaded).
    pub fn is_pristine(&self) -> bool {
        !self.stock_set
            && self
                .catalog
                .as_ref()
                .is_none_or(|c| *c.initial_goods() == self.stock)
    }

    pub fn take_events(&mut self) -> Vec<TradeEvent> {
        std::mem::take(&mut self.events)
    }

    /// Take `n` of `item` from a merchant's goods; the row goes when the count reaches 0
    /// (0x0064E6D0).
    fn remove(&mut self, merchant: u16, item: u16, n: u16) -> bool {
        let Some(goods) = self.stock.get_mut(&merchant) else {
            return false;
        };
        let Some(held) = goods.get_mut(&item) else {
            return false;
        };
        *held = held.saturating_sub(n);
        if *held == 0 {
            goods.remove(&item);
        }
        true
    }

    /// Add `n` of `item` to a merchant's goods: onto the row when there is one (the count stops
    /// at 65,535, 0x0064EB20), else a new row (0x0064E660).
    fn add(&mut self, merchant: u16, item: u16, n: u8) {
        let goods = self.stock.entry(merchant).or_default();
        let held = goods.entry(item).or_default();
        *held = held.saturating_add(u16::from(n));
    }
}

/// Which entries of the item rows a merchant window lists on its tab `tab` (0 equipment,
/// 1 magic, 2 runes, 3 plans, 4 quest and valuables; the tab strings 0x113C, 0x1B02, 0x1B01,
/// 0x113E, 0x1B00; the grouping by item category is draft).
pub fn tab_of_kind(kind: u8) -> usize {
    match kind {
        1 => 0,
        4 | 5 => 1,
        2 | 3 => 2,
        6..=9 => 3,
        _ => 4,
    }
}

/// The merchant window's tab that lists items of the inventory page `page`, `None` when no tab
/// shows that page, so the window never lists the item (ITEM-01-17): the five tabs are exactly the
/// pages 0x01 (equipment), 0x08 (scrolls), 0x10 (runes), 0x19 (plan scrolls) and 0x26 (quest
/// items). The learned spells (page 9) and the race boards' entries (0x1A..0x25) have none.
pub fn tab_of_page(page: u8) -> Option<usize> {
    match page {
        0x01 => Some(0),
        0x08 => Some(1),
        0x10 => Some(2),
        0x19 => Some(3),
        0x26 => Some(4),
        _ => None,
    }
}

/// The inventory page the merchant window's tab `tab` lists: [`tab_of_page`] the other way.
pub fn page_of_tab(tab: usize) -> Option<u8> {
    [0x01, 0x08, 0x10, 0x19, 0x26].get(tab).copied()
}

impl World {
    /// The merchant id of the figure in `slot`, if it is a merchant (a unit of chunk 2041).
    pub fn merchant_of_figure(&self, slot: u16) -> Option<u16> {
        let f = self.figure(slot)?;
        if f.is_free() || f.has_flag(figure_flags::DEAD) {
            return None;
        }
        self.trade.catalog.as_ref()?.merchant_of_unit(f.unit_id)
    }

    /// The hero's Charisma as the prices read it: the base word of the player's hero block.
    fn charisma_of(&self, hero: u16) -> u16 {
        self.figure(hero)
            .map_or(0, |f| f.stats.get(AttributeId::Charisma).base)
    }

    /// What `hero` pays a merchant for one `item` now, `None` for an unknown item.
    pub fn buy_price(&self, hero: u16, merchant: u16, item: u16) -> Option<u32> {
        let catalog = self.trade.catalog.as_ref()?;
        let row = catalog.items.row(item)?;
        Some(price_asked(
            row,
            catalog.rate(merchant, row.kind),
            self.charisma_of(hero),
        ))
    }

    /// What a merchant pays `hero` for one `item` now.
    pub fn sell_price(&self, hero: u16, merchant: u16, item: u16) -> Option<u32> {
        let catalog = self.trade.catalog.as_ref()?;
        let row = catalog.items.row(item)?;
        Some(price_paid(
            row,
            catalog.rate(merchant, row.kind),
            self.charisma_of(hero),
        ))
    }

    /// The hero's player buys up to `count` of `item` from `merchant` (command 0x1F61, ITEM-01-3).
    ///
    /// The order of the checks is the handler's: the merchant exists, holds the item, the item
    /// has a row, a lore item is not owned; the count is cut to the goods and then to what the
    /// purse pays for; the backpack must take the pieces. The goods leave the merchant, the
    /// copper the purse.
    pub fn trade_buy(
        &mut self,
        hero: u16,
        merchant: u16,
        item: u16,
        count: u8,
    ) -> Result<Deal, TradeError> {
        let Some(owner) = self.figure(hero).map(|f| f.owner) else {
            return Err(TradeError::NoPlayer);
        };
        let Some(catalog) = self.trade.catalog.clone() else {
            return Err(TradeError::Invalid);
        };
        if catalog.unit_of_merchant(merchant).is_none() {
            return Err(TradeError::Invalid);
        }
        let held = self.trade.count(merchant, item);
        if held == 0 {
            return Err(TradeError::NotStocked);
        }
        let Some(row) = catalog.items.row(item).copied() else {
            return Err(TradeError::Invalid);
        };
        if row.flags & flags::LORE != 0 && self.owns(hero, owner, item) {
            return Err(TradeError::LoreOwned);
        }
        let mut count = u16::from(count).min(held);
        let unit = price_asked(
            &row,
            catalog.rate(merchant, row.kind),
            self.charisma_of(hero),
        );
        if unit == 0 {
            return Err(TradeError::NotForSale);
        }
        let purse = self.loot.copper(owner);
        if purse < unit {
            return Err(TradeError::TooPoor);
        }
        if u64::from(purse) < u64::from(count) * u64::from(unit) {
            count = u16::try_from(purse / unit).unwrap_or(u16::MAX);
        }
        let count = u8::try_from(count).unwrap_or(u8::MAX);
        // The add refuses when the item's page cannot take the pieces (code 8, 0x0062AD1B's
        // 0xFFF test; the check itself is vt+0x150, LOOT-01-12).
        let page = crate::loot::item_page(row.kind, row.kind2);
        let stackable = row.flags & flags::STACKABLE != 0;
        let loot_catalog = self.loot.catalog.clone();
        let page_of = |i: u16| {
            loot_catalog
                .as_ref()
                .and_then(|c| c.item(i))
                .map_or(0, |i| i.page())
        };
        let mut bag = self.loot.inventory(owner).cloned().unwrap_or_default();
        if !bag.room_for(item, u16::from(count), stackable, page, page_of) {
            return Err(TradeError::NoRoom);
        }
        bag.add_on_page(item, u16::from(count), stackable, page, page_of);
        self.loot.set_inventory(owner, bag);
        self.trade.remove(merchant, item, u16::from(count));
        let total = unit.saturating_mul(u32::from(count));
        self.loot.set_copper(owner, purse - total);
        let deal = Deal {
            item,
            count,
            unit,
            total,
        };
        self.trade.events.push(TradeEvent::Bought {
            owner,
            merchant,
            deal,
        });
        Ok(deal)
    }

    /// The hero's player sells `count` of the backpack entry `entry` (an index of
    /// [`crate::Inventory::entries`]) to `merchant` (command 0x1F63, ITEM-01-3). The pieces go
    /// into the merchant's goods and the copper into the purse.
    pub fn trade_sell(
        &mut self,
        hero: u16,
        merchant: u16,
        entry: usize,
        count: u8,
    ) -> Result<Deal, TradeError> {
        let Some(owner) = self.figure(hero).map(|f| f.owner) else {
            return Err(TradeError::NoPlayer);
        };
        let Some(catalog) = self.trade.catalog.clone() else {
            return Err(TradeError::Invalid);
        };
        let Some(mut bag) = self.loot.inventory(owner).cloned() else {
            return Err(TradeError::Invalid);
        };
        let Some(stack) = bag.entries.get(entry).copied() else {
            return Err(TradeError::Invalid);
        };
        let Some(row) = catalog.items.row(stack.item).copied() else {
            return Err(TradeError::Invalid);
        };
        if catalog.unit_of_merchant(merchant).is_none() {
            return Err(TradeError::Invalid);
        }
        if u16::from(count) > stack.count || count == 0 {
            return Err(TradeError::TooMany);
        }
        let unit = price_paid(
            &row,
            catalog.rate(merchant, row.kind),
            self.charisma_of(hero),
        );
        if unit == 0 {
            return Err(TradeError::NotForSale);
        }
        if let Some(e) = bag.entries.get_mut(entry) {
            e.count -= u16::from(count);
        }
        bag.entries.retain(|e| e.count > 0);
        self.loot.set_inventory(owner, bag);
        self.trade.add(merchant, stack.item, count);
        let total = unit.saturating_mul(u32::from(count));
        let purse = self.loot.copper(owner);
        self.loot.set_copper(owner, purse.saturating_add(total));
        let deal = Deal {
            item: stack.item,
            count,
            unit,
            total,
        };
        self.trade.events.push(TradeEvent::Sold {
            owner,
            merchant,
            deal,
        });
        Ok(deal)
    }

    /// Whether the player owns `item`, in the backpack or on the hero (0x00650240).
    fn owns(&self, hero: u16, owner: u16, item: u16) -> bool {
        self.loot
            .inventory(owner)
            .is_some_and(|b| b.count(item) > 0)
            || self
                .figure(hero)
                .is_some_and(|f| f.equipment.contains(&item))
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::figure::{Cell, Figure};
    use crate::job::JobTable;
    use crate::loot::Inventory;
    use crate::map::MapGrid;

    fn row(paid: u32, asked: u32) -> ItemRow {
        ItemRow {
            kind: 1,
            paid,
            asked,
            ..ItemRow::default()
        }
    }

    #[test]
    fn a_merchants_rate_moves_both_prices_the_same_way() {
        // Rate 110: he asks 10 % more and pays 10 % less.
        let r = row(1000, 20_000);
        assert_eq!(price_asked(&r, Some(110), 0), 22_000);
        assert_eq!(price_paid(&r, Some(110), 0), 900);
        // Rate 90: the other way round.
        assert_eq!(price_asked(&r, Some(90), 0), 18_000);
        assert_eq!(price_paid(&r, Some(90), 0), 1100);
        // No row for the category: the table price.
        assert_eq!(price_asked(&r, None, 0), 20_000);
        assert_eq!(price_paid(&r, None, 0), 1000);
    }

    #[test]
    fn charisma_above_thirty_improves_both_prices_up_to_ten_percent() {
        let r = row(10_000, 10_000);
        assert_eq!(price_asked(&r, None, 30), 10_000);
        // 40 Charisma: 200 per 10,000 = 2 %.
        assert_eq!(price_asked(&r, None, 40), 9800);
        assert_eq!(price_paid(&r, None, 40), 10_200);
        // The share stops at 1,000 (10 %) from 80 on.
        assert_eq!(price_asked(&r, None, 80), 9000);
        assert_eq!(price_asked(&r, None, 200), 9000);
        assert_eq!(price_paid(&r, None, 200), 11_000);
    }

    #[test]
    fn prices_round_down_step_by_step() {
        // 99 * 107 / 100 = 105, then 105 * 1.02 -> (105*100 + 105*200/100)/100 = 107.
        let r = row(99, 99);
        assert_eq!(price_asked(&r, Some(107), 0), 105);
        assert_eq!(
            price_paid(&r, Some(107), 40),
            (92 * 100 + 92 * 200 / 100) / 100
        );
    }

    fn market() -> (World, u16) {
        let mut world = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        let mut hero = Figure {
            owner: 1,
            cell: Cell::new(5, 5),
            ..Figure::default()
        };
        hero.stats.get_mut(AttributeId::Charisma).base = 30;
        world.insert(1, hero);
        let mut catalog = TradeCatalog::default();
        catalog.insert_merchant(928, 16);
        catalog.insert_rate(16, 1, 110);
        catalog.insert_goods(16, 10, 2);
        catalog.insert_goods(16, 11, 1);
        catalog.items.insert_item(10, row(1000, 20_000));
        catalog.items.insert_item(11, row(0, 0));
        catalog.items.insert_item(12, row(500, 5000));
        world.trade.install(Arc::new(catalog));
        world.loot.set_copper(1, 50_000);
        (world, 1)
    }

    #[test]
    fn buying_moves_goods_and_copper() {
        let (mut w, hero) = market();
        let deal = w.trade_buy(hero, 16, 10, 2).unwrap();
        assert_eq!((deal.count, deal.unit, deal.total), (2, 22_000, 44_000));
        assert_eq!(w.loot.copper(1), 6000);
        assert_eq!(w.loot.inventory(1).unwrap().count(10), 2);
        assert_eq!(w.trade.count(16, 10), 0, "a sold-out row is gone");
        assert!(w.trade.goods(16).all(|(i, _)| i != 10));
    }

    #[test]
    fn a_purchase_is_cut_to_the_stock_and_then_to_the_purse() {
        let (mut w, hero) = market();
        let deal = w.trade_buy(hero, 16, 10, 9).unwrap();
        assert_eq!(deal.count, 2, "only two are held");
        let (mut w, hero) = market();
        w.loot.set_copper(1, 30_000);
        let deal = w.trade_buy(hero, 16, 10, 2).unwrap();
        assert_eq!(deal.count, 1, "the purse pays for one");
        assert_eq!(w.loot.copper(1), 8000);
        let (mut w, hero) = market();
        w.loot.set_copper(1, 21_999);
        assert_eq!(w.trade_buy(hero, 16, 10, 1), Err(TradeError::TooPoor));
    }

    #[test]
    fn the_refusals_follow_the_handlers_order() {
        let (mut w, hero) = market();
        assert_eq!(w.trade_buy(hero, 99, 10, 1), Err(TradeError::Invalid));
        assert_eq!(w.trade_buy(hero, 16, 12, 1), Err(TradeError::NotStocked));
        assert_eq!(
            w.trade_buy(hero, 16, 11, 1),
            Err(TradeError::NotForSale),
            "price 0"
        );
        assert_eq!(TradeError::TooPoor.code(), 7);
        assert_eq!(TradeError::NotStocked.code(), 5);
    }

    #[test]
    fn selling_adds_to_the_goods_and_pays_the_purse() {
        let (mut w, hero) = market();
        let mut bag = Inventory::default();
        bag.add(12, 1, false);
        bag.add(12, 1, false);
        w.loot.set_inventory(1, bag);
        // 500 * (200 - 110) / 100 = 450.
        let deal = w.trade_sell(hero, 16, 0, 1).unwrap();
        assert_eq!((deal.unit, deal.total), (450, 450));
        assert_eq!(w.loot.copper(1), 50_450);
        assert_eq!(w.trade.count(16, 12), 1, "a new row");
        w.trade_sell(hero, 16, 0, 1).unwrap();
        assert_eq!(w.trade.count(16, 12), 2, "added onto the row");
        assert!(w.loot.inventory(1).unwrap().entries.is_empty());
    }

    #[test]
    fn selling_what_is_not_there_or_not_for_sale_is_refused() {
        let (mut w, hero) = market();
        let mut bag = Inventory::default();
        bag.add(11, 1, false);
        w.loot.set_inventory(1, bag);
        assert_eq!(w.trade_sell(hero, 16, 0, 1), Err(TradeError::NotForSale));
        assert_eq!(w.trade_sell(hero, 16, 3, 1), Err(TradeError::Invalid));
        assert_eq!(w.trade_sell(hero, 16, 0, 2), Err(TradeError::TooMany));
    }

    #[test]
    fn a_purchase_without_room_on_the_page_is_refused() {
        let (mut w, hero) = market();
        // The equipment page (0x01, 2000 slots) is full; the goods are of category 1.
        let mut inv = Inventory::default();
        for s in 0..2000u16 {
            inv.entries.push(crate::loot::InventoryEntry {
                slot: s,
                item: 50,
                count: 1,
                page: 1,
            });
        }
        w.loot.set_inventory(1, inv);
        assert_eq!(w.trade_buy(hero, 16, 10, 1), Err(TradeError::NoRoom));
        assert_eq!(w.loot.copper(1), 50_000, "nothing was paid");
        assert_eq!(w.trade.count(16, 10), 2, "the goods stay");
    }

    #[test]
    fn the_goods_are_the_tables_until_a_trade_or_a_load() {
        let (mut w, hero) = market();
        assert!(w.trade.is_pristine());
        w.trade_buy(hero, 16, 10, 1).unwrap();
        assert!(!w.trade.is_pristine());
    }

    #[test]
    fn a_loaded_stock_survives_installing_the_tables() {
        let mut state = TradeState::default();
        state.set_goods(BTreeMap::from([(16, BTreeMap::from([(5, 3)]))]));
        let mut catalog = TradeCatalog::default();
        catalog.insert_goods(16, 10, 2);
        state.install(Arc::new(catalog));
        assert_eq!(state.count(16, 5), 3);
        assert_eq!(state.count(16, 10), 0);
    }

    #[test]
    fn only_the_five_window_pages_have_a_tab() {
        use crate::loot::item_page;
        // Equipment, scrolls, runes, plan scrolls and quest items; a learned spell (category 5)
        // and a race board's entry (category 8 or 9) have none.
        assert_eq!(tab_of_page(item_page(1, 0)), Some(0));
        assert_eq!(tab_of_page(item_page(4, 0)), Some(1));
        assert_eq!(tab_of_page(item_page(2, 0)), Some(2));
        assert_eq!(tab_of_page(item_page(6, 0)), Some(3));
        assert_eq!(tab_of_page(item_page(10, 0)), Some(4));
        assert_eq!(tab_of_page(item_page(5, 0)), None);
        assert_eq!(tab_of_page(item_page(8, 1)), None);
        assert_eq!(tab_of_page(item_page(9, 2)), None);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The merchant window in the game: opening it on a merchant, the deal on screen, the clicks and
//! the notices (ITEM-01-8, `docs/spec/ITEM-01.md`).

use sf_game::trade::{TradeError, REACH};
use sf_ui::{TradeAction, TradeRow, TradeView, TradeWindow};

use super::*;

/// Item flag 0x04, quest: the merchant's slot click ignores such an item (0x009C0080, UI-01-90).
const QUEST_FLAG: u8 = 0x04;

/// The merchant whose window is open.
#[derive(Clone, Debug)]
pub(super) struct Session {
    /// The merchant's figure slot.
    figure: u16,
    /// The merchant id of chunks 2041/2042.
    merchant: u16,
}

/// The merchant window and what it shows.
#[derive(Default)]
pub(super) struct TradeUi {
    window: Option<TradeWindow>,
    session: Option<Session>,
    view: TradeView,
    /// What the item tooltips ask of the hero, as the last refresh saw them (the tooltips' marks).
    user: ItemUser,
    /// Every completed or refused deal, for the smoke runs and the scenarios.
    log: Vec<String>,
}

impl GameUi {
    /// Give the UI the merchant window (built with the install's art).
    pub fn set_trade_window(&mut self, window: Option<TradeWindow>) {
        self.trade.window = window;
    }

    /// The descriptions of the item sets (chunk 2072), for item tooltips.
    pub fn set_set_texts(&mut self, texts: BTreeMap<u8, String>) {
        self.set_texts = texts;
    }

    /// Whether a merchant window is open.
    pub fn trade_open(&self) -> bool {
        self.trade.session.is_some()
    }

    /// The stacks the open window lists, for the scenario probes.
    pub fn trade_view(&self) -> &TradeView {
        &self.trade.view
    }

    /// The inventory page the sort button on screen acts on: the merchant window's backpack tab
    /// while it is open, else the page of the character window's item container (`None` on the
    /// character page, which has no container).
    pub fn sort_page(&self) -> Option<u8> {
        match self.trade.window.as_ref() {
            Some(window) => window.state().backpack_page(),
            None => self
                .window
                .as_ref()
                .and_then(|w| sf_ui::charwin::left_page(w.page())),
        }
    }

    /// The `(page, slot)` every entry of `owner`'s bag has after the sort of the shown page
    /// (UI-01-372): the window computes it on a copy and the command carries it (MP-01-17).
    /// `None` when the sort writes nothing.
    pub(super) fn sorted_places(&self, world: &World, owner: u16) -> Option<Vec<(u8, u16)>> {
        let shown = self.sort_page()?;
        let mut entries = world.loot.inventory(owner)?.entries.clone();
        let catalog = world.loot.catalog.as_ref()?;
        sf_ui::itemsort::sort_inventory(
            &mut entries,
            shown,
            |item| catalog.item(item).map_or(0, |row| row.page()),
            |item| sort_key(world, item),
        )
        .then(|| entries.iter().map(|e| (e.page, e.slot)).collect())
    }

    /// The cell of the stack of `item` on `side`'s page, for a scenario that names an item
    /// instead of a cell (items are game data, cells depend on the bag's order).
    pub fn trade_cell_of(&self, side: sf_ui::TradeSide, item: u16) -> Option<usize> {
        (0..sf_ui::trade::PER_PAGE).find(|cell| self.trade_cell_item(side, *cell) == Some(item))
    }

    /// The item of one cell of the open window's page (for the probes).
    pub fn trade_cell_item(&self, side: sf_ui::TradeSide, cell: usize) -> Option<u16> {
        let window = self.trade.window.as_ref()?;
        window
            .state()
            .row_in_cell(&self.trade.view, side, cell)
            .map(|row| row.item)
    }

    /// What the deals so far said, oldest first.
    pub fn trade_log(&self) -> &[String] {
        &self.trade.log
    }

    /// The merchant of the open window (`None` when closed).
    pub fn trade_merchant(&self) -> Option<u16> {
        self.trade.session.as_ref().map(|s| s.merchant)
    }

    /// Open the window of the merchant in figure slot `figure` for `hero`. False when the figure
    /// is no merchant, is too far (the engine's merchant click needs the hero closer than
    /// [`REACH`] steps, 0x006F9FA1) or the install has no window art.
    pub fn open_trade(&mut self, world: &World, hero: u16, figure: u16) -> bool {
        let Some(merchant) = world.merchant_of_figure(figure) else {
            return false;
        };
        let (Some(me), Some(them)) = (world.figure(hero), world.figure(figure)) else {
            return false;
        };
        if crate::looting::octile(me.cell, them.cell) >= REACH || self.trade.window.is_none() {
            return false;
        }
        if self.loot_open() {
            self.loot = None;
            self.chest_open = None;
        }
        self.inventory_open = false;
        self.trade.session = Some(Session { figure, merchant });
        if let Some(w) = self.trade.window.as_mut() {
            *w.state_mut() = sf_ui::trade::TradeState::default();
        }
        self.trade.view = TradeView::default();
        self.refresh_trade(world, hero);
        self.play_sound(sf_sound::UiCue::MenuOpen);
        // The merchant is one of the windows ([`GameUi::windows_key`]): its rectangle repaints.
        self.touch_windows();
        eprintln!("spellforce: merchant {merchant} (figure {figure}) opens");
        true
    }

    /// A click on merchant `figure`: a window that is open for another merchant goes away at
    /// once, so a new talk (a walk up to a farther merchant, a refused open) never shows the
    /// stock and name of the old one (G2-1).
    pub fn close_trade_for_other(&mut self, figure: u16) {
        if window_is_for_other(self.trade.session.as_ref().map(|s| s.figure), figure) {
            self.close_trade();
        }
    }

    /// Close the merchant window.
    pub fn close_trade(&mut self) {
        if self.trade.session.take().is_some() {
            self.trade.view = TradeView::default();
            self.play_sound(sf_sound::UiCue::MenuClose);
            self.touch_windows();
        }
    }

    /// The deal on screen from the world: the merchant's goods and the backpack with their prices
    /// for this hero. The window closes when the hero walks out of reach (draft: the engine's
    /// window rule was not read) or the merchant is gone.
    pub(super) fn refresh_trade(&mut self, world: &World, hero: u16) {
        let Some(session) = self.trade.session.clone() else {
            return;
        };
        let near = match (world.figure(hero), world.figure(session.figure)) {
            (Some(me), Some(them)) => {
                crate::looting::octile(me.cell, them.cell) < REACH + 4
                    && world.merchant_of_figure(session.figure) == Some(session.merchant)
            }
            _ => false,
        };
        if !near {
            self.close_trade();
            return;
        }
        let Some(me) = world.figure(hero) else {
            return;
        };
        let Some(catalog) = world.trade.catalog.clone() else {
            return;
        };
        let slots = world
            .xp
            .abilities(me.owner)
            .unwrap_or(&self.abilities)
            .to_vec();
        let user = ItemUser::of_figure(me, slots, self.equip_mode_of(world, hero));
        self.trade.user = user.clone();
        // Only what a tab shows is listed (ITEM-01-17): the page of the item picks the tab.
        let row = |item: u16, count: u16, unit: u32, entry: usize| {
            let r = catalog.items.row(item)?;
            let tab = sf_game::trade::tab_of_page(sf_game::loot::item_page(r.kind, r.kind2))?;
            Some(TradeRow {
                item,
                count,
                name: self.item_name(item),
                unit,
                usable: self.can_use(item, &user),
                locked: r.flags & QUEST_FLAG != 0,
                tab,
                entry,
                tip: self.trade_item_tip(world, hero, item),
            })
        };
        let mut goods: Vec<TradeRow> = world
            .trade
            .goods(session.merchant)
            .filter_map(|(item, count)| {
                row(
                    item,
                    count,
                    world.buy_price(hero, session.merchant, item).unwrap_or(0),
                    0,
                )
            })
            .collect();
        goods.sort_by(|a, b| a.name.cmp(&b.name).then(a.item.cmp(&b.item)));
        // A goods row's `entry` is its place in the view (the selection is keyed per stack,
        // and the same item may sit in the stock twice).
        for (i, r) in goods.iter_mut().enumerate() {
            r.entry = i;
        }
        let mut backpack = Vec::new();
        let mut bag_slots = Vec::new();
        if let Some(bag) = world.loot.inventory(me.owner) {
            bag_slots = bag.entries.iter().map(|e| e.slot).collect();
            for (index, e) in bag.entries.iter().enumerate() {
                backpack.extend(row(
                    e.item,
                    e.count,
                    world
                        .sell_price(hero, session.merchant, e.item)
                        .unwrap_or(0),
                    index,
                ));
            }
        }
        // The list follows the backpack's slots, so the sort button's result shows here too.
        backpack.sort_by_key(|r| {
            (
                r.tab,
                bag_slots.get(r.entry).copied().unwrap_or(u16::MAX),
                r.entry,
            )
        });
        let name = world
            .figure(session.figure)
            .map(|f| self.figure_name(f.unit_id, f.race, false, session.figure, None))
            .unwrap_or_default();
        let view = TradeView {
            merchant: name,
            goods,
            backpack,
            copper: world.loot.copper(me.owner),
            notice: self.trade.view.notice.clone(),
            cells: world.figure(session.figure).map(|them| {
                (
                    (i32::from(me.cell.x), i32::from(me.cell.y)),
                    (i32::from(them.cell.x), i32::from(them.cell.y)),
                )
            }),
        };
        if view != self.trade.view {
            self.trade.view = view;
            self.touch_windows();
        }
        let view = self.trade.view.clone();
        if let Some(w) = self.trade.window.as_mut() {
            w.settle(&view);
        }
    }

    /// The modifier keys of the next click on a merchant's stack (UI-01-180).
    pub fn set_click_keys(&mut self, keys: sf_ui::ClickKeys) {
        self.click_keys = keys;
    }

    /// The primary button over the merchant window. Returns whether the window took it.
    pub(super) fn trade_button(&mut self, pressed: bool, world: &mut World, hero: u16) -> bool {
        let Some(session) = self.trade.session.clone() else {
            return false;
        };
        let Some((x, y)) = self.pointer else {
            return false;
        };
        if !sf_ui::trade::contains(x, y) {
            return false;
        }
        self.touch_windows();
        if !pressed {
            if let Some(w) = self.trade.window.as_mut() {
                w.release();
            }
            return true;
        }
        let view = self.trade.view.clone();
        let keys = self.click_keys;
        let Some(action) = self
            .trade
            .window
            .as_mut()
            .and_then(|w| w.press(x, y, &view, keys))
        else {
            self.trade.view.notice.clear();
            return true;
        };
        // One deal or the several the picks made, each its own command.
        let deals = match action {
            TradeAction::Many(deals) => deals,
            other => vec![other],
        };
        for action in deals {
            match action {
                TradeAction::Buy { item, count } => {
                    self.pending.push(sf_game::Command::TradeBuy {
                        hero,
                        merchant: session.merchant,
                        item,
                        count,
                    });
                }
                TradeAction::Sell { entry, count } => {
                    self.pending.push(sf_game::Command::TradeSell {
                        hero,
                        merchant: session.merchant,
                        entry: u16::try_from(entry).unwrap_or(u16::MAX),
                        count,
                    });
                }
                other => self.trade_other_action(other, world, hero),
            }
        }
        true
    }

    /// The trade window's actions that are no deal: close and sort.
    fn trade_other_action(&mut self, action: TradeAction, world: &mut World, hero: u16) {
        match action {
            TradeAction::Close => self.close_trade(),
            TradeAction::Buy { .. } | TradeAction::Sell { .. } | TradeAction::Many(_) => {}
            TradeAction::Sort => {
                // The inventory window's sort button over the trade page: the backpack page the
                // shown tab lists, and only that one (0x0062A9C0; the goods side has no sort in
                // the engine).
                if let Some(owner) = world.figure(hero).map(|f| f.owner) {
                    if let Some(places) = self.sorted_places(world, owner) {
                        self.pending
                            .push(sf_game::Command::SortInventory { owner, places });
                    }
                }
                self.refresh_trade(world, hero);
            }
        }
    }

    /// The trade's answer, absorbed by the game when the command's result comes back: the
    /// engine's refusal lines and the deal's log row (the window's view re-reads the world
    /// per tick, so the purse and the stacks follow on their own).
    pub(crate) fn finish_deal(
        &mut self,
        world: &World,
        hero: u16,
        result: Result<sf_game::trade::Deal, TradeError>,
        buying: bool,
    ) {
        let say = |id: u16| self.hud.strings().get(id);
        let refusal = match &result {
            Err(TradeError::TooPoor) => say(0x1156),
            Err(TradeError::LoreOwned) => say(0x1157),
            Err(TradeError::NoRoom) => say(0x1158),
            Err(TradeError::NotForSale) => say(0x1B9D),
            _ => String::new(),
        };
        match result {
            Ok(deal) => {
                self.play_sound(sf_sound::UiCue::TradeSuccess);
                let verb = if buying { "bought" } else { "sold" };
                let line = format!(
                    "{verb} {} x{} for {} copper",
                    self.item_name(deal.item),
                    deal.count,
                    deal.total
                );
                eprintln!("spellforce: {line}");
                self.trade.log.push(line);
                self.trade.view.notice.clear();
            }
            Err(e) => {
                self.play_sound(sf_sound::UiCue::Error);
                // The engine's answer codes name the notice: 7 not enough money, 9 a lore item
                // owned, 8 no room (UI strings 0x1156..0x1158).
                eprintln!("spellforce: trade refused ({e:?}, code {})", e.code());
                self.trade.log.push(format!("refused: {e:?}"));
                self.trade.view.notice = refusal;
            }
        }
        // Every answer, a refusal too, drops the picks (0x009CACE0).
        if let Some(w) = self.trade.window.as_mut() {
            w.state_mut().clear();
        }
        self.refresh_trade(world, hero);
        self.touch_windows();
    }

    /// The tooltip a merchant row carries (TradeRow::tip): a scroll's spell tip, a rune's name
    /// over the rune page's text (UI-01-135), else none (the stat table is built on hover).
    pub(super) fn trade_item_tip(&self, world: &World, hero: u16, item: u16) -> Option<sf_ui::Tip> {
        let owner = world.figure(hero).map_or(1, |f| f.owner);
        self.item_spell_tips
            .get(&item)
            .cloned()
            .or_else(|| self.rune_tip(item, self.rune_usable(world, owner, item)))
            .or_else(|| self.plan_tip(world, hero, item))
    }

    /// The tooltip of what the pointer is over in the open merchant window.
    pub(super) fn trade_tip(&self) -> Option<sf_ui::Tip> {
        self.trade.session.as_ref()?;
        let win = self.trade.window.as_ref()?;
        let char_win = self.window.as_ref()?;
        let words = char_win.tip_words();
        if let Some((title, id)) = win.control_ext(&self.trade.view) {
            let (head, body) = self.ext_text(id).unwrap_or_default();
            let title = if title.is_empty() { head } else { title };
            return Some(sf_ui::Tip::new(title, body)).filter(|t| !t.is_empty());
        }
        win.hover_tip(&self.trade.view, &|item| {
            let stats = self.item_stats_for(item, &self.trade.user)?;
            Some(sf_ui::itemtip::tip(
                &self.item_name(item),
                &stats,
                None,
                &words,
            ))
        })
    }

    /// Draw the open merchant window over a surface of any size.
    /// Whether a trade is running, so its windows may be drawn over the HUD (the minimap's zone
    /// then takes the full replay, see `hud_minimap`).
    pub(super) fn trade_overlays_hud(&self) -> bool {
        self.trade.session.is_some()
    }

    pub(super) fn draw_trade(&self, surface: &mut Surface, fonts: &FontSet) {
        if self.trade.session.is_none() {
            return;
        }
        let (Some(win), Some(char_win)) = (self.trade.window.as_ref(), self.window.as_ref()) else {
            return;
        };
        // The window's big skins are sampled once per window size (UI-TREE-17), not on every repaint.
        let mut paint = sf_ui::Paint::filling(surface, &self.fonts, fonts)
            .with_skin_cache(sf_ui::SkinCache::shared());
        win.draw_with(
            &mut paint,
            &|p| char_win.draw_frame_only(p),
            char_win.item_art(),
            &self.trade.view,
        );
    }

    /// Draw the open merchant window onto a canvas-sized surface (captures and tests).
    pub(super) fn draw_trade_canvas(&self, canvas: &mut Surface) {
        if self.trade.session.is_none() {
            return;
        }
        let (Some(win), Some(char_win)) = (self.trade.window.as_ref(), self.window.as_ref()) else {
            return;
        };
        let mut paint = sf_ui::Paint::canvas(canvas, &self.fonts);
        win.draw_with(
            &mut paint,
            &|p| char_win.draw_frame_only(p),
            char_win.item_art(),
            &self.trade.view,
        );
    }

    /// What the merchant window changes in the HUD picture: the view, the window's own state
    /// (tabs, pages, selection) and the pressed face its buttons show, hashed into the window
    /// key. The press is drawn only while the pointer holds the button (`TradeWindow::held`), so
    /// dragging off it must repaint the window too (A5's rule; the trade window's hover state was
    /// outside the key).
    pub(super) fn trade_key(&self) -> Option<u64> {
        self.trade.session.as_ref()?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.trade.view.hash(&mut hasher);
        self.trade
            .window
            .as_ref()
            .map(|w| (w.state().clone(), w.drawn_press()))
            .hash(&mut hasher);
        Some(hasher.finish())
    }

    /// Whether the pointer is over the merchant window.
    pub(super) fn trade_contains_pointer(&self) -> bool {
        self.trade.session.is_some()
            && self
                .pointer
                .is_some_and(|(x, y)| sf_ui::trade::contains(x, y))
    }

    /// The pointer moved (canvas pixels).
    pub(super) fn trade_pointer(&mut self, at: Option<(i32, i32)>) {
        if let Some(w) = self.trade.window.as_mut() {
            w.pointer_move(at);
        }
    }
}

/// What the bag's sorters read of `item` (UI-01-372); `None` for an item without a row.
pub(crate) fn sort_key(world: &World, item: u16) -> Option<sf_ui::itemsort::SortKey> {
    let rules = world.units.as_ref()?.item_rules();
    let row = rules.row(item)?;
    let spells = &world.handlers.spells;
    Some(sf_ui::itemsort::SortKey {
        kind2: row.kind2,
        price: row.paid,
        quest: row.flags & QUEST_FLAG != 0,
        requirement: rules
            .requirements(item)
            .first()
            .map(|r| [r.skill, r.sub, r.level]),
        spell: world
            .item_effects(item)
            .and_then(|e| spells.row(e[0]))
            .map(|s| s.requirements[0]),
        race: world.plan_race(item),
    })
}

/// Whether an open merchant window (the figure it is for, if any) belongs to another merchant
/// than the one just clicked.
fn window_is_for_other(open: Option<u16>, clicked: u16) -> bool {
    open.is_some_and(|figure| figure != clicked)
}

/// The text of every item set (chunk 2072 `StringID`, English): the set's name and what three
/// pieces give.
pub fn set_texts(db: &sf_data::Database, language: u8) -> BTreeMap<u8, String> {
    let texts = db.text_map(language);
    let mut out = BTreeMap::new();
    if let Some(sets) = db.table(2072) {
        for r in sets.iter() {
            let (Some(set), Some(id)) = (r.u8("SetID"), r.u16("StringID")) else {
                continue;
            };
            if let Some(text) = texts.get(&id) {
                // The data writes a percent sign as three.
                out.insert(set, sf_ui::spelltip::plain(text));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::window_is_for_other;

    #[test]
    fn a_click_on_another_merchant_takes_the_old_window_away() {
        assert!(window_is_for_other(Some(95), 129), "another merchant");
        assert!(!window_is_for_other(Some(95), 95), "the same one keeps it");
        assert!(!window_is_for_other(None, 129), "nothing open");
    }
}

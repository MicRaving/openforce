// SPDX-License-Identifier: GPL-3.0-or-later
//! Building and unit plans (RTS-01-17): which buildings a player's workers may put up and which
//! units the monument offers.
//!
//! A plan is an item. The item table (chunk 2003) holds two items per building and per unit:
//! the plan **scroll** (`ItemType1` 7 building, 6 unit; inventory page `0x19`, the left grid of
//! the plans page) that is found, bought or given, and the plan **board** entry (`ItemType1` 9
//! building, 8 unit) that sits on the race's row of the plans page: page `0x1A + race - 1` for
//! buildings, `0x20 + race - 1` for units, `race` the item table's race (`ItemType2`: 1 human,
//! 2 elf, 3 dwarf, 4 orc, 5 troll, 6 dark elf; [`crate::loot::item_page`]). Both carry the
//! building (`BuildingID`) or unit (`UnitID`) they unlock.
//!
//! What is unlocked is what the board holds: a worker's command row lists the building plans on
//! the board page of the worker's race, in board order, and the monument the unit plans of its
//! race. A new campaign's board comes from the starter kit `SK_ALL.des` (`[Plans] [Building]
//! [RaceN] DataK = item`, the preset reader 0x0059F930 called from 0x0058FC90 by the game start
//! 0x00599040): item K of kit race N goes to slot K of page `0x1A + T[N]` (units `0x20 + T[N]`)
//! with `T` = `{0, 2, 1, 3, 4, 5}` (0x00B93C24: the kit's races are human, dwarf, elf, orc,
//! troll, dark elf). The T-001 start save holds the board items (280, 264, 276, 272, 167, 262,
//! 270 and units 1270, 1272) where the kit names scrolls (279, 263, 275, 271, 167, 262, 269 and
//! 1271, 1273): a scroll is entered as the board item of the same building or unit.
//! Scripts give plans with `TransferItem{GiveItem}`; a board item lands on its page by its type.

use std::collections::BTreeMap;

use sf_assets::DesDocument;
use sf_data::Database;

use crate::loot::InventoryEntry;
use crate::world::World;

/// The first building plan page (human); the race's page is this + item race - 1.
pub const BUILDING_PLAN_PAGE: u8 = 0x1A;
/// The first unit plan page (human).
pub const UNIT_PLAN_PAGE: u8 = 0x20;
/// The page of the plan scrolls found or given (the left grid of the plans page).
pub const SCROLL_PAGE: u8 = 0x19;
/// The page offset of each starter-kit race `RaceN` (0x00B93C24).
pub const KIT_RACE_PAGE: [u8; 6] = [0, 2, 1, 3, 4, 5];

/// What [`World::learn_plan`] did with a plan scroll (the answer of 0x0062AB90 through
/// `0x1F4D`; the client 0x009786C0 plays the page's sample on code 1, the error sound else).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LearnPlan {
    /// Code 1: the scroll was used up and the board item holds its place on `page`, the page
    /// the answer names (its sample plays).
    Learned { item: u16, page: u8 },
    /// The board holds the plan already; the scroll stays. The body answers 0x13 for a building
    /// plan (pages 0x1A..0x1F) and 4 for a unit plan (0x20..0x25); the client does the same on
    /// both.
    AlreadyHeld,
    /// Ours: the item is no scroll the player holds, a move the original's window never sends.
    Refused,
}

/// `ItemType1` of the plan items (`kGtItemCatUnitPlan` 6, `kGtItemCatBuildingPlan` 7, and the
/// board entries 8 and 9).
pub mod item_kind {
    pub const UNIT_SCROLL: u8 = 6;
    pub const BUILDING_SCROLL: u8 = 7;
    pub const UNIT_BOARD: u8 = 8;
    pub const BUILDING_BOARD: u8 = 9;
}

/// What a plan item unlocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanTarget {
    Building(u8),
    Unit(u16),
}

/// One plan item of chunk 2003.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanItem {
    pub target: PlanTarget,
    /// `ItemType1` (6..=9).
    pub kind: u8,
    /// `ItemType2`: the item table's race.
    pub race: u8,
}

/// The plan items of the item table.
#[derive(Clone, Debug, Default)]
pub struct PlanTable {
    pub items: BTreeMap<u16, PlanItem>,
    /// The board item of each building and unit (the first `ItemType1` 9 / 8 row).
    board_building: BTreeMap<u8, u16>,
    board_unit: BTreeMap<u16, u16>,
    /// The item race of each engine race (2029 `RaceID` of the buildings the race's board items
    /// unlock: 1 human -> 1, 2 dwarf -> 3, 3 elf -> 2, ...).
    item_race: BTreeMap<u8, u8>,
}

impl PlanTable {
    /// Read chunk 2003; `building_race` gives each building's engine race (2029 `RaceID`) for a
    /// building type that exists, else `None`; `unit_known` says whether a unit exists (2024).
    ///
    /// A board item whose building or unit does not exist is an orphan of removed shipped data
    /// (building 105 `ui_oth_dummy`, building 35's elf item): it stays in `items` for an old
    /// scroll, but it never claims the board slot of a building or unit a mod added under that id.
    pub fn from_database(
        db: &Database,
        building_race: &dyn Fn(u8) -> Option<u8>,
        unit_known: &dyn Fn(u16) -> bool,
    ) -> PlanTable {
        let mut t = PlanTable::default();
        let Some(table) = db.table(2003) else {
            return t;
        };
        for r in table.iter() {
            let (Some(item), Some(kind)) = (r.u16("ItemID"), r.u8("ItemType1")) else {
                continue;
            };
            let race = r.u8("ItemType2").unwrap_or(0);
            let target = match kind {
                item_kind::BUILDING_SCROLL | item_kind::BUILDING_BOARD => r
                    .u16("BuildingID")
                    .filter(|b| *b != 0)
                    .map(|b| PlanTarget::Building(b.to_le_bytes()[0])),
                item_kind::UNIT_SCROLL | item_kind::UNIT_BOARD => {
                    r.u16("UnitID").filter(|u| *u != 0).map(PlanTarget::Unit)
                }
                _ => None,
            };
            let Some(target) = target else { continue };
            t.items.insert(item, PlanItem { target, kind, race });
            match (kind, target) {
                (item_kind::BUILDING_BOARD, PlanTarget::Building(b)) => {
                    if let Some(engine) = building_race(b) {
                        // A real building's board item: the later row (a mod's own item for the
                        // new building) wins over an orphan shipped row for the same id.
                        t.board_building.insert(b, item);
                        t.item_race.entry(engine).or_insert(race);
                    }
                }
                (item_kind::UNIT_BOARD, PlanTarget::Unit(u)) if unit_known(u) => {
                    t.board_unit.insert(u, item);
                }
                _ => {}
            }
        }
        t
    }

    /// The board item for a plan item: a scroll becomes the board item of its building or unit;
    /// a board item stays itself.
    pub fn board_item(&self, item: u16) -> Option<u16> {
        let p = self.items.get(&item)?;
        match (p.kind, p.target) {
            (item_kind::BUILDING_BOARD | item_kind::UNIT_BOARD, _) => Some(item),
            (_, PlanTarget::Building(b)) => self.board_building.get(&b).copied(),
            (_, PlanTarget::Unit(u)) => self.board_unit.get(&u).copied(),
        }
    }

    /// The board item of a building type (its icon on the plans page and the command row).
    pub fn building_board(&self, building: u8) -> Option<u16> {
        self.board_building.get(&building).copied()
    }

    /// The board item of a unit.
    pub fn unit_board(&self, unit: u16) -> Option<u16> {
        self.board_unit.get(&unit).copied()
    }

    /// The item table's race of an engine race (1 when unknown).
    pub fn item_race(&self, engine_race: u8) -> u8 {
        self.item_race.get(&engine_race).copied().unwrap_or(1)
    }
}

/// The `[Plans]` block of a starter kit: per kit race, the plan items in slot order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanKit {
    pub buildings: Vec<(u8, Vec<u16>)>,
    pub units: Vec<(u8, Vec<u16>)>,
}

impl PlanKit {
    pub fn from_des(doc: &DesDocument) -> PlanKit {
        let plans = doc.root.child("Plans");
        let read = |name: &str| -> Vec<(u8, Vec<u16>)> {
            let Some(block) = plans.and_then(|p| p.child(name)) else {
                return Vec::new();
            };
            (0..KIT_RACE_PAGE.len() as u8)
                .filter_map(|n| {
                    let race = block.child(&format!("Race{n}"))?;
                    let items: Vec<u16> = race
                        .all_records()
                        .filter_map(|r| r.as_u32_list())
                        .filter_map(|l| l.first().and_then(|v| u16::try_from(*v).ok()))
                        .collect();
                    Some((n, items))
                })
                .collect()
        };
        PlanKit {
            buildings: read("Building"),
            units: read("Unit"),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.buildings.is_empty() && self.units.is_empty()
    }
}

impl World {
    fn plan_table(&self) -> Option<&PlanTable> {
        self.rts.catalog.as_deref().map(|c| &c.plans)
    }

    /// The race of what a plan item unlocks: the building's (2029 `RaceID`), else the unit's
    /// (its creature's `Race`). `None` for an item that unlocks nothing, race 0 for a building or
    /// unit without a row (0x0062ED80).
    pub fn plan_race(&self, item: u16) -> Option<u8> {
        let catalog = self.rts.catalog.as_deref()?;
        Some(match catalog.plans.items.get(&item)?.target {
            PlanTarget::Building(b) => catalog.buildings.get(&b).map_or(0, |r| r.race),
            PlanTarget::Unit(u) => self
                .units
                .as_ref()
                .and_then(|c| c.unit(u))
                .map_or(0, |d| d.race),
        })
    }

    /// Put a starter kit's plans on the player's plan board (the game start, RTS-01-17).
    pub fn apply_plan_kit(&mut self, player: u16, kit: &PlanKit) {
        let mut bag = self.loot.inventory(player).cloned().unwrap_or_default();
        let rows = [
            (BUILDING_PLAN_PAGE, &kit.buildings),
            (UNIT_PLAN_PAGE, &kit.units),
        ];
        for (base, races) in rows {
            for (n, items) in races {
                let Some(offset) = KIT_RACE_PAGE.get(usize::from(*n)) else {
                    continue;
                };
                let page = base + offset;
                for (k, item) in items.iter().enumerate() {
                    let board = self
                        .plan_table()
                        .and_then(|t| t.board_item(*item))
                        .unwrap_or(*item);
                    let slot = u16::try_from(k).unwrap_or(u16::MAX);
                    // A plan is on the board once, whatever the row that already carries it: an
                    // entry the loot rules or a script added has **no page** (`0`, resolved through
                    // the catalog, SAVE-01-T4) and may name the scroll of the plan instead of its
                    // board item. Comparing the raw row against the kit's page and item missed both
                    // and put the same plan on the board twice (r63, item 17).
                    let held_at = bag.entries.iter().position(|e| {
                        let held_item = self
                            .plan_table()
                            .and_then(|t| t.board_item(e.item))
                            .unwrap_or(e.item);
                        let held_on = if e.page != 0 {
                            Some(e.page)
                        } else {
                            self.loot
                                .catalog
                                .as_ref()
                                .and_then(|c| c.item(e.item))
                                .map(|i| i.page())
                        };
                        match held_on {
                            Some(held_page) => {
                                held_page == page && (e.slot == slot || held_item == board)
                            }
                            // A row with no page (a script's or the loot rules') holds the plan
                            // itself, wherever the save will resolve it.
                            None => held_item == board,
                        }
                    });
                    match held_at {
                        // The plan was already there, as a row the loot rules or a script added:
                        // it becomes the board row of its page and slot, so the plans page shows
                        // it where the kit would have put it.
                        Some(at) => {
                            let old_slot = bag.entries.get(at).map(|e| e.slot);
                            if let Some(e) = bag.entries.get_mut(at) {
                                e.item = board;
                                e.page = page;
                                e.slot = slot;
                            }
                            // Slot K belongs to the kit's item K: another plan of the page that
                            // sat there takes the slot this one left, so no two plans share a
                            // cell and the board reads in the kit's order (UI-01-182).
                            if let Some(old) = old_slot.filter(|o| *o != slot) {
                                let other =
                                    bag.entries.iter().enumerate().position(|(i, e)| {
                                        i != at && e.slot == slot && e.page == page
                                    });
                                if let Some(o) = other.and_then(|i| bag.entries.get_mut(i)) {
                                    o.slot = old;
                                }
                            }
                        }
                        None => bag.entries.push(InventoryEntry {
                            slot,
                            item: board,
                            count: 1,
                            page,
                        }),
                    }
                }
            }
        }
        self.loot.set_inventory(player, bag);
    }

    /// Learn a plan scroll the player holds (page `0x19`): the scroll is used up and the board
    /// item of its building or unit goes onto its race's board page at the first free slot,
    /// so the plan is offered at once. The engine's equip command (0x1F4C, 0x0062AB90) looks
    /// for the plan on the destination page first: when it is there, the scroll stays in the bag
    /// and the client plays its error sound (0x009786C0).
    pub fn learn_plan(&mut self, player: u16, scroll: u16) -> LearnPlan {
        let Some(table) = self.plan_table() else {
            return LearnPlan::Refused;
        };
        let Some(plan) = table.items.get(&scroll).copied() else {
            return LearnPlan::Refused;
        };
        let base = match plan.kind {
            item_kind::BUILDING_SCROLL => BUILDING_PLAN_PAGE,
            item_kind::UNIT_SCROLL => UNIT_PLAN_PAGE,
            _ => return LearnPlan::Refused,
        };
        let Some(board) = table.board_item(scroll) else {
            return LearnPlan::Refused;
        };
        let shelf = self.plan_shelf(plan.race);
        let page = base + shelf.clamp(1, 6) - 1;
        let Some(mut bag) = self.loot.inventory(player).cloned() else {
            return LearnPlan::Refused;
        };
        let Some(at) = bag
            .entries
            .iter()
            .position(|e| e.item == scroll && (e.page == SCROLL_PAGE || e.page == 0))
        else {
            return LearnPlan::Refused;
        };
        // 0x0062AB90: the board page holds the plan already, the scroll stays.
        if bag
            .entries
            .iter()
            .any(|e| e.page == page && e.item == board)
        {
            return LearnPlan::AlreadyHeld;
        }
        if let Some(e) = bag.entries.get_mut(at) {
            e.count = e.count.saturating_sub(1);
        }
        bag.entries.retain(|e| e.count > 0 || e.item != scroll);
        let slot = (0..u16::MAX)
            .find(|s| !bag.entries.iter().any(|e| e.page == page && e.slot == *s))
            .unwrap_or(0);
        bag.entries.push(InventoryEntry {
            slot,
            item: board,
            count: 1,
            page,
        });
        self.loot.set_inventory(player, bag);
        LearnPlan::Learned { item: board, page }
    }

    /// The plan items a player holds on a page, by slot (`(slot, item)`).
    fn board(&self, player: u16, page: u8) -> Vec<(u16, u16)> {
        let Some(inv) = self.loot.inventory(player) else {
            return Vec::new();
        };
        let catalog = self.loot.catalog.as_ref();
        let mut rows: Vec<(u16, u16)> = inv
            .entries
            .iter()
            .filter(|e| {
                let p = if e.page != 0 {
                    e.page
                } else {
                    match catalog.and_then(|c| c.item(e.item)).map_or(0, |i| i.page()) {
                        // A faction's plan item (a rune race the engine's page table does not
                        // know) sits on its engine race's shelf (FACTION-01).
                        0 => self.faction_plan_page(e.item).unwrap_or(0),
                        p => p,
                    }
                };
                p == page
            })
            .map(|e| (e.slot, e.item))
            .collect();
        rows.sort_unstable();
        rows
    }

    /// The building types whose plans the player holds for an engine race, in board order: what a
    /// worker of that race offers.
    pub fn building_plans(&self, player: u16, engine_race: u8) -> Vec<u8> {
        let Some(table) = self.plan_table() else {
            return Vec::new();
        };
        let own = self.own_rune_race(table, engine_race);
        let page = BUILDING_PLAN_PAGE + self.plan_shelf(own).saturating_sub(1);
        let mut out = Vec::new();
        for (_, item) in self.board(player, page) {
            let Some(plan) = table.items.get(&item).filter(|p| self.plan_of(p.race, own)) else {
                continue;
            };
            if let PlanTarget::Building(b) = plan.target {
                if !out.contains(&b) {
                    out.push(b);
                }
            }
        }
        out
    }

    /// The units whose plans the player holds for an engine race, in board order.
    pub fn unit_plans(&self, player: u16, engine_race: u8) -> Vec<u16> {
        let Some(table) = self.plan_table() else {
            return Vec::new();
        };
        let own = self.own_rune_race(table, engine_race);
        let page = UNIT_PLAN_PAGE + self.plan_shelf(own).saturating_sub(1);
        let mut out = Vec::new();
        for (_, item) in self.board(player, page) {
            let Some(plan) = table.items.get(&item).filter(|p| self.plan_of(p.race, own)) else {
                continue;
            };
            if let PlanTarget::Unit(u) = plan.target {
                if !out.contains(&u) {
                    out.push(u);
                }
            }
        }
        out
    }

    /// The item race whose board pages a plan of item race `rune_race` sits on: its own for a
    /// shipped race; a faction that plays another race's tables shares that race's shelf
    /// (FACTION-01: the engine has exactly six plan pages per kind, `0x1A..` and `0x20..`).
    fn plan_shelf(&self, rune_race: u8) -> u8 {
        self.rts
            .catalog
            .as_ref()
            .map_or(rune_race, |c| c.engine_rune_race(rune_race))
    }

    /// The item race of a race's plans: a faction that plays another race's tables names it in
    /// its race-extension row (`RuneRace`, FACTION-01); every other race takes the one the item
    /// table's board items give its buildings ([`PlanTable::item_race`], as before). The row
    /// wins because a shipped board item may name a building id the shipped table lacks, which a
    /// faction's copy can then take (an elf board item names building 35).
    fn own_rune_race(&self, table: &PlanTable, race: u8) -> u8 {
        self.rts
            .catalog
            .as_ref()
            .filter(|c| c.is_mod_faction(race))
            .and_then(|c| c.race_def(race))
            .map(|d| d.rune_race)
            .filter(|r| *r != 0)
            .unwrap_or_else(|| table.item_race(race))
    }

    /// Whether a rune race is a faction's that shelves its plans on another race's page.
    fn is_faction_rune_race(&self, rune_race: u8) -> bool {
        self.plan_shelf(rune_race) != rune_race
    }

    /// Whether a plan of item race `plan_race` belongs to the row of item race `own`: on a shared
    /// shelf a faction reads only its own plans and the shelf's race none of the faction's. On
    /// an unshared shelf (every shipped game) every plan of the page counts, as in the engine.
    fn plan_of(&self, plan_race: u8, own: u8) -> bool {
        if self.is_faction_rune_race(own) {
            plan_race == own
        } else {
            !self.is_faction_rune_race(plan_race)
        }
    }

    /// The board page of a faction's board item (its engine race's shelf), `None` for any other
    /// item.
    pub(crate) fn faction_plan_page(&self, item: u16) -> Option<u8> {
        let plan = self.plan_table()?.items.get(&item)?;
        if !self.is_faction_rune_race(plan.race) {
            return None;
        }
        let base = match plan.kind {
            item_kind::BUILDING_BOARD => BUILDING_PLAN_PAGE,
            item_kind::UNIT_BOARD => UNIT_PLAN_PAGE,
            _ => return None,
        };
        Some(base + self.plan_shelf(plan.race).clamp(1, 6) - 1)
    }

    /// Put every faction's plans on the player's board (FACTION-01, ours): for each race the race
    /// table names that plays another race's tables, all board items (2003 `ItemType1` 8 and 9) of
    /// its rune race, in item order, on its engine race's shelf after the plans already there.
    /// The free game gives its players the six races' complete boards from the templates
    /// (`predefined\pdm_*` `[Plans]`); a faction has no template row, so it gets its complete
    /// board from the item table. Nothing happens without such a faction.
    pub fn give_faction_plans(&mut self, player: u16) {
        let Some(catalog) = self.rts.catalog.clone() else {
            return;
        };
        let factions: Vec<u8> = catalog
            .factions()
            .iter()
            .filter(|f| !f.is_shipped() && f.engine_race != 0)
            .map(|f| f.rune_race)
            .collect();
        if factions.is_empty() {
            return;
        }
        let mut bag = self.loot.inventory(player).cloned().unwrap_or_default();
        for (item, plan) in &catalog.plans.items {
            if !factions.contains(&plan.race) {
                continue;
            }
            let Some(page) = self.faction_plan_page(*item) else {
                continue;
            };
            if bag
                .entries
                .iter()
                .any(|e| e.page == page && e.item == *item)
            {
                continue;
            }
            let slot = (0..u16::MAX)
                .find(|s| !bag.entries.iter().any(|e| e.page == page && e.slot == *s))
                .unwrap_or(0);
            bag.entries.push(InventoryEntry {
                slot,
                item: *item,
                count: 1,
                page,
            });
        }
        self.loot.set_inventory(player, bag);
    }

    /// Whether the building's requirement (2029 `DependentBuildingID`, RTS-01-10) is met for the
    /// player: what makes a plan's button usable besides its cost.
    pub fn building_requirement_met(&self, player: u16, kind: u8) -> bool {
        !matches!(
            self.can_afford_building(player, kind),
            Err(super::PlaceError::MissingBuilding | super::PlaceError::UnknownBuilding)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> PlanTable {
        let mut t = PlanTable::default();
        t.items.insert(
            279,
            PlanItem {
                target: PlanTarget::Building(4),
                kind: item_kind::BUILDING_SCROLL,
                race: 1,
            },
        );
        t.items.insert(
            280,
            PlanItem {
                target: PlanTarget::Building(4),
                kind: item_kind::BUILDING_BOARD,
                race: 1,
            },
        );
        t.board_building.insert(4, 280);
        t
    }

    #[test]
    fn a_scroll_is_entered_as_the_board_item() {
        let t = table();
        assert_eq!(t.board_item(279), Some(280));
        assert_eq!(t.board_item(280), Some(280));
        assert_eq!(t.board_item(1), None);
    }

    #[test]
    fn a_scroll_found_later_is_learned_onto_the_board() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        let catalog = crate::rts::RtsCatalog {
            plans: table(),
            ..crate::rts::RtsCatalog::default()
        };
        w.rts.catalog = Some(std::sync::Arc::new(catalog));
        let mut bag = crate::loot::Inventory::default();
        bag.entries.push(InventoryEntry {
            slot: 0,
            item: 279,
            count: 1,
            page: SCROLL_PAGE,
        });
        w.loot.set_inventory(1, bag);
        assert!(w.building_plans(1, 1).is_empty());
        let learned = LearnPlan::Learned {
            item: 280,
            page: BUILDING_PLAN_PAGE,
        };
        assert_eq!(w.learn_plan(1, 279), learned);
        assert_eq!(w.building_plans(1, 1), vec![4]);
        assert_eq!(
            w.learn_plan(1, 279),
            LearnPlan::Refused,
            "the scroll is used up"
        );
    }

    /// 0x0062AB90's code 0x13 and 0x009786C0's error sound: a plan the board holds already
    /// leaves the second scroll in the bag and the board as it was.
    #[test]
    fn a_plan_the_board_holds_already_keeps_the_scroll() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        let catalog = crate::rts::RtsCatalog {
            plans: table(),
            ..crate::rts::RtsCatalog::default()
        };
        w.rts.catalog = Some(std::sync::Arc::new(catalog));
        let mut bag = crate::loot::Inventory::default();
        for slot in 0..2 {
            bag.entries.push(InventoryEntry {
                slot,
                item: 279,
                count: 1,
                page: SCROLL_PAGE,
            });
        }
        w.loot.set_inventory(1, bag);
        let learned = LearnPlan::Learned {
            item: 280,
            page: BUILDING_PLAN_PAGE,
        };
        assert_eq!(w.learn_plan(1, 279), learned);
        assert_eq!(w.building_plans(1, 1), vec![4]);
        assert_eq!(w.learn_plan(1, 279), LearnPlan::AlreadyHeld);
        let bag = w.loot.inventory(1).cloned().unwrap_or_default();
        assert_eq!(
            bag.entries
                .iter()
                .filter(|e| e.item == 279)
                .map(|e| e.count)
                .sum::<u16>(),
            1,
            "the second scroll stays"
        );
        assert_eq!(w.building_plans(1, 1), vec![4], "the board is unchanged");
        assert_eq!(w.learn_plan(1, 1), LearnPlan::Refused, "not a scroll");
        assert_eq!(w.learn_plan(1, 281), LearnPlan::Refused, "not held");
    }

    #[test]
    fn a_kit_does_not_double_a_plan_the_bag_already_holds() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        let catalog = crate::rts::RtsCatalog {
            plans: table(),
            ..crate::rts::RtsCatalog::default()
        };
        w.rts.catalog = Some(std::sync::Arc::new(catalog));
        // The same plan, added by a script or the loot rules: no page (resolved through the item
        // table later, SAVE-01-T4) and the scroll's number, not the board item's.
        let mut bag = crate::loot::Inventory::default();
        bag.entries.push(InventoryEntry {
            slot: 3,
            item: 279,
            count: 1,
            page: 0,
        });
        w.loot.set_inventory(1, bag);
        let kit = PlanKit {
            buildings: vec![(0, vec![279])],
            units: Vec::new(),
        };
        w.apply_plan_kit(1, &kit);
        let rows = w
            .loot
            .inventory(1)
            .map(|i| i.entries.clone())
            .unwrap_or_default();
        assert_eq!(rows.len(), 1, "the plan is on the board once: {rows:?}");
        assert_eq!(w.building_plans(1, 1), vec![4]);
    }

    /// O5-16: the command row lists the plans in the board's slot order, and moving a board plan
    /// to another slot (the inventory's drag, `Command::MoveInventoryItem`) reorders the row.
    #[test]
    fn moving_a_board_plan_reorders_the_workers_plan_row() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        let mut t = table();
        t.items.insert(
            264,
            PlanItem {
                target: PlanTarget::Building(5),
                kind: item_kind::BUILDING_BOARD,
                race: 1,
            },
        );
        t.board_building.insert(5, 264);
        let catalog = crate::rts::RtsCatalog {
            plans: t,
            ..crate::rts::RtsCatalog::default()
        };
        w.rts.catalog = Some(std::sync::Arc::new(catalog));
        let mut bag = crate::loot::Inventory::default();
        for (slot, item) in [(0u16, 280u16), (1, 264)] {
            bag.entries.push(InventoryEntry {
                slot,
                item,
                count: 1,
                page: BUILDING_PLAN_PAGE,
            });
        }
        w.loot.set_inventory(1, bag);
        assert_eq!(w.building_plans(1, 1), vec![4, 5]);
        // The first plan dropped on the empty slot 3: the row follows the slots, not the
        // order the entries were added in.
        w.move_inventory_item(1, 0, 3);
        assert_eq!(w.building_plans(1, 1), vec![5, 4]);
        // Dropped on an occupied slot the two swap.
        w.move_inventory_item(1, 0, 1);
        assert_eq!(w.building_plans(1, 1), vec![4, 5]);
        let rows = w
            .loot
            .inventory(1)
            .map(|i| i.entries.clone())
            .unwrap_or_default();
        assert!(
            rows.iter().all(|e| e.page == BUILDING_PLAN_PAGE),
            "{rows:?}"
        );
    }

    /// A world whose catalogs know six human building plans (board items 281..=286 of buildings
    /// 21..=26) and whose bag also fills the low slots of the other pages, as a played hero's does.
    fn world_with_plans_and_a_full_backpack() -> World {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        let mut t = PlanTable::default();
        let mut loot = crate::loot::LootCatalog::default();
        for n in 0..6u16 {
            let (item, building) = (281 + n, 21 + n as u8);
            t.items.insert(
                item,
                PlanItem {
                    target: PlanTarget::Building(building),
                    kind: item_kind::BUILDING_BOARD,
                    race: 1,
                },
            );
            t.board_building.insert(building, item);
            loot.insert_item(
                item,
                crate::loot::ItemInfo {
                    kind: item_kind::BUILDING_BOARD,
                    kind2: 1,
                    flags: 0,
                    set_id: 0,
                },
            );
        }
        loot.insert_item(
            900,
            crate::loot::ItemInfo {
                kind: 1,
                kind2: 0,
                flags: 0,
                set_id: 0,
            },
        );
        t.item_race.insert(1, 1);
        let catalog = crate::rts::RtsCatalog {
            plans: t,
            ..crate::rts::RtsCatalog::default()
        };
        w.rts.catalog = Some(std::sync::Arc::new(catalog));
        w.loot.catalog = Some(loot);
        // Twelve backpack pieces on page 1: slots 0..=11 of another page are taken.
        let mut bag = crate::loot::Inventory::default();
        for slot in 0..12u16 {
            bag.entries.push(InventoryEntry {
                slot,
                item: 900,
                count: 1,
                page: 1,
            });
        }
        w.loot.set_inventory(1, bag);
        w
    }

    /// UI-01-182: plans a script gives land on their board in the order they were given, at the
    /// board's lowest free slot (the engine's add, 0x0064F1C0), whatever the other pages hold.
    /// The page-less add took the lowest slot free in the whole bag: after the backpack's low
    /// slots were taken, the first plan went to slot 12 and, once a backpack piece was sold, the
    /// next one to slot 3 - ahead of the plan given before it.
    #[test]
    fn plans_a_script_gives_follow_the_order_given_on_their_board() {
        let mut w = world_with_plans_and_a_full_backpack();
        let kit = PlanKit {
            buildings: vec![(0, vec![281, 282])],
            units: Vec::new(),
        };
        w.apply_plan_kit(1, &kit);
        // A later plan, given with the backpack's slot 3 sold in between.
        let mut bag = w.loot.inventory(1).cloned().unwrap_or_default();
        w.give_to_bag(&mut bag, 283, 1, false);
        bag.entries.retain(|e| !(e.page == 1 && e.slot == 3));
        w.give_to_bag(&mut bag, 284, 1, false);
        w.give_to_bag(&mut bag, 285, 1, false);
        w.loot.set_inventory(1, bag);
        assert_eq!(
            w.building_plans(1, 1),
            vec![21, 22, 23, 24, 25],
            "board order is the order the plans were acquired"
        );
        let slots: Vec<u16> = w
            .loot
            .inventory(1)
            .map(|b| {
                let mut s: Vec<u16> = b
                    .entries
                    .iter()
                    .filter(|e| e.page == BUILDING_PLAN_PAGE)
                    .map(|e| e.slot)
                    .collect();
                s.sort_unstable();
                s
            })
            .unwrap_or_default();
        assert_eq!(slots, vec![0, 1, 2, 3, 4], "no gaps, no shared cell");
    }

    /// A kit over a board that already holds some of its plans puts each at the kit's slot, and
    /// no two plans share a cell (the board reads in the kit's order).
    #[test]
    fn a_kit_puts_a_held_plan_at_its_slot_and_shares_no_cell() {
        let mut w = world_with_plans_and_a_full_backpack();
        let mut bag = w.loot.inventory(1).cloned().unwrap_or_default();
        for (slot, item) in [(0u16, 283u16), (1, 281)] {
            bag.entries.push(InventoryEntry {
                slot,
                item,
                count: 1,
                page: BUILDING_PLAN_PAGE,
            });
        }
        w.loot.set_inventory(1, bag);
        let kit = PlanKit {
            buildings: vec![(0, vec![281, 282, 283])],
            units: Vec::new(),
        };
        w.apply_plan_kit(1, &kit);
        assert_eq!(w.building_plans(1, 1), vec![21, 22, 23]);
        let rows: Vec<(u16, u16)> = w.board(1, BUILDING_PLAN_PAGE);
        assert_eq!(rows, vec![(0, 281), (1, 282), (2, 283)]);
    }

    #[test]
    fn the_kit_reads_its_races() {
        let doc = DesDocument::parse(
            b"[Plans]\n{\n[Building]\n{\n[Race0]\n{\nData0 = 279\nData1 = 263\n}\n}\n[Unit]\n{\n[Race0]\n{\nData0 = 1271\n}\n}\n}\n",
        )
        .unwrap_or_default();
        let kit = PlanKit::from_des(&doc);
        assert_eq!(kit.buildings, vec![(0, vec![279, 263])]);
        assert_eq!(kit.units, vec![(0, vec![1271])]);
    }

    /// The owner's "the plan order gets scrambled on a map transition" (buildq20): a board the
    /// player reordered himself (a drag on the plans page, UI-01-182) crosses a map change
    /// **exactly as it stands**. The carry copies the rows with their slots and the arrival
    /// writes them back; nothing runs the starter kit over them again - `apply_plan_kit` pulls
    /// every held plan to its kit slot and would turn a user order back into the kit order.
    #[test]
    fn a_reordered_board_crosses_a_map_change_unchanged() {
        let mut w = world_with_plans_and_a_full_backpack();
        let catalog = w.rts.catalog.clone();
        assert!(catalog.is_some(), "the fixture's plan catalog");
        let Some(catalog) = catalog else { return };
        let kit = PlanKit {
            buildings: vec![(0, vec![281, 282, 283])],
            units: Vec::new(),
        };
        w.apply_plan_kit(1, &kit);
        assert_eq!(w.building_plans(1, 1), vec![21, 22, 23]);
        // The player drags the first plan onto the third cell: the two swap, the row follows.
        let first = w.loot.inventory(1).and_then(|inv| {
            inv.entries
                .iter()
                .position(|e| e.page == BUILDING_PLAN_PAGE && e.slot == 0)
        });
        assert!(first.is_some(), "the board's first cell");
        let Some(first) = first else { return };
        w.move_inventory_item(1, first, 2);
        assert_eq!(w.building_plans(1, 1), vec![23, 22, 21]);
        let rows_before = w.board(1, BUILDING_PLAN_PAGE);
        let hero = w.spawn_figure(0, crate::figure::Cell::new(5, 5), 1);
        assert!(hero.is_some(), "a free figure slot for the avatar");
        let carry = w.take_player_carry(1);
        assert!(carry.is_some(), "the player has an avatar to carry");
        let Some(carry) = carry else { return };
        let mut next = World::new(
            crate::map::MapGrid::flat(16),
            crate::job::JobTable::from_millis(&[]),
        );
        next.rts.catalog = Some(catalog);
        let arrival = next.give_player_carry(carry, crate::figure::Cell::new(6, 6));
        assert!(arrival.is_some(), "a free figure slot on the arrival map");
        assert_eq!(
            next.board(1, BUILDING_PLAN_PAGE),
            rows_before,
            "the board's rows (slot, item) are the player's own order, not the kit's"
        );
        assert_eq!(
            next.building_plans(1, 1),
            vec![23, 22, 21],
            "the worker's row reads the same order on the arrival map"
        );
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The character window: the inventory window `<Cont>Inventory` with all its pages (`UI-01-37`,
//! `UI-01-39`).
//!
//! In the original the inventory is one window (972 x 434 at (34, 91)) with six pages picked by
//! the toggle column on its left: equipment, spell book, rune board, plans, quest book and
//! character info. The **item container** on the left (`<>cntSlottableL`, 266 x 329 at (67, 49))
//! is shown on every page but character info, and each page lists only the items of its own
//! category: the item pages of the player database (`SAVE-01-T4`, `LOOT-01-6`): equipment 1,
//! spell scrolls 8 (the spell book's own spells are page 9), creature runes 0x10, plan scrolls
//! 0x19, quest items 0x26 ([`left_page`]). Four columns by five rows, 20 items a page, paged with
//! the arrows under it.
//!
//! The window is drawn with a [`Paint`], so it is sharp at any window size: skins stretch per
//! axis, text is drawn with the face of the window's height.
//!
//! # Exact and draft
//!
//! Exact (read from the executable, `CUiCInventory` ctor `0x009B4870`, the spell book ctor
//! `0x009BA7C0`, the rune board ctor `0x009B9410`, the character info ctor `0x009A4610`, the
//! equipment page Init `0x009B43D0`): the container rectangles, the pager groups (`navLeft`
//! (144, 375), `navMiddle` (619, 375), `navUpper` (552, 163), arrows 53 x 40 at 0 and 73, number
//! at (63, 15)), sort (285, 374), trash (29, 378), the hero buttons (902, 68 + 45 i, 38 x 38),
//! the spell book's 24 slots (47 x 47, pitch 56, left page shifted 20 px) and ten memory slots
//! (43 x 43, pitch 53), the rune board's five rune slots and six creature slots, the character
//! info labels' x positions, the equipment doll's container (333, 44, 299 x 334), the seven doll
//! slots and their order (slot 4 is the right-hand ring, 6 the left-hand one), the seven doll slot
//! backgrounds and their red (cannot use) and blue (valid target) variants, the items' icons
//! (chunk 2012). Draft: the grid cell origin and pitch inside the item container, the text rows'
//! y (measured from the reference screenshots), the colours, the red rule ([`ItemRow::usable`]),
//! the plan page layout, the rune board contents, the hero's 3D model (a portrait frame stands
//! in).

// The window's tables are fixed-size and indexed by enums of the same size; the lint is relaxed
// for this UI module (CLAUDE.md: UI crates may warn on indexing).
#![allow(clippy::indexing_slicing, clippy::type_complexity)]

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use sf_data::Database;
use sf_render::hud::Surface;
use sf_render::R;

use crate::assets::AssetLoader;
use crate::hud::Area;
use crate::itemtip::{ItemStats, TipWords};
use crate::paint::{Paint, TextAlign};
use crate::questbook::{
    toggle_area, Page, QuestWindow, QuestbookData, Tab, WindowClick, CLOSE_AREA, WINDOW_POS,
    WINDOW_SIZE,
};
use crate::skin::{Skin, SkinCache};
use crate::text::{FontSet, UiStrings};
use crate::tipdata;
use crate::UiScale;

/// Item columns and rows of the container, items per page.
pub const COLUMNS: usize = 4;
pub const ROWS: usize = 5;
pub const PER_PAGE: usize = COLUMNS * ROWS;
/// The item container (exact), window-local.
const LEFT: Area = (67, 49, 266, 329);
/// The level bar's rectangle in its frame's own pixels: the bar (662, 343) less the frame's
/// origin (629, 54), 198 x 30.
const XP_BAR_IN_FRAME: (u32, u32, u32, u32) = (33, 289, 198, 30);
/// First cell and pitch inside the container (draft).
const CELL_ORIGIN: (i32, i32) = (73, 58);
const CELL_PITCH: (i32, i32) = (63, 60);
const CELL: (u32, u32) = (57, 56);
const NAV_LEFT: (i32, i32) = (144, 375);
const NAV_MIDDLE: (i32, i32) = (619, 375);
const NAV_UPPER: (i32, i32) = (552, 163);
const SORT: Area = (285, 374, 40, 35);
const TRASH: Area = (29, 378, 32, 33);
const HERO_BTN: (i32, i32) = (902, 68);
const HERO_STEP: i32 = 45;
/// The page title `<>lbMode` (0x009B4870): x 482.0, baseline 27.0 through slot 0x2C, font 6,
/// palette 0x100, centred, upper-cased by the mode switch (`0x009C97A0`).
const TITLE_X: i32 = 482;
const TITLE_BASELINE: i32 = 27;
const TITLE_FONT: u8 = 6;
const TITLE_INK: [u8; 3] = [232, 186, 76];
/// The equipment page's hero name `<Ctrl>lbFigureName` (0x009B4870): x 696.0, baseline 65.0
/// through slot 0x2C, font 6, palette 0x100, centred; shown on the equipment page alone and
/// filled as-is from the character record's name (`0x009BF480`, no upper-casing).
const FIGURE_NAME_X: i32 = 696;
const FIGURE_NAME_BASELINE: i32 = 65;
const FONT: u8 = 7;
const FONT_NEG: u8 = 7;

/// Colours (draft, sampled from the reference screenshots).
const WHITE: [u8; 3] = [236, 232, 220];
const GREEN: [u8; 3] = [76, 190, 112];
const GOLD: [u8; 3] = [255, 180, 0];
const BEIGE: [u8; 3] = [170, 160, 125];
const NAME: [u8; 3] = [214, 176, 84];
const RED_CELL: [u8; 4] = [168, 18, 22, 255];
/// An unbought ability line's grey (the quest book's solved grey, draft).
const SOLVED_COLOUR: [u8; 3] = [180, 180, 180];

/// The equipment doll's container `ui_cnt_equipment_t2_border` (299 x 334 at (333, 44)),
/// window-local (exact, `CUiCInventory` Init 0x009B4870): the seven doll slots' rectangles are
/// local to this page.
const DOLL_POS: (i32, i32) = (333, 44);

/// The doll's seven slots: equipment slot and its rectangle inside the doll container, doll-local
/// `(x, y, w, h)` (exact: the equipment page's Init `0x009B43D0` creates each slot as
/// `CMnuNetSlot <Ctrl>slotEquipment%u` with these floats). The engine's order is 0 helm,
/// 1 right weapon, 2 chest, 3 left weapon, 4 ring, 5 legs, 6 ring; slot 4 is the **right-hand**
/// ring and slot 6 the left-hand one. Both rings share the `ring` background art
/// (`Eng_Menu_LoadEquipmentGfx` 0x009BD0A0).
const DOLL: [(u8, Area); 7] = [
    (0, (113, 26, 68, 63)),  // helm
    (1, (34, 89, 63, 105)),  // right weapon
    (2, (113, 103, 68, 98)), // chest
    (3, (197, 89, 63, 105)), // left weapon
    (4, (198, 208, 45, 47)), // ring, right hand
    (5, (112, 214, 71, 91)), // legs
    (6, (52, 208, 45, 47)),  // ring, left hand
];

/// The database page an item container shows on window page `page` (`None`: no container).
pub fn left_page(page: Page) -> Option<u8> {
    match page {
        Page::Equipment => Some(0x01),
        Page::Spellbook => Some(0x08),
        Page::Runeboard => Some(0x10),
        Page::Plans => Some(0x19),
        Page::Questbook => Some(0x26),
        Page::CharInfo => None,
    }
}

/// Move the entry `index` to `slot` on its page (a drop on another backpack cell). An empty
/// cell takes the item; an occupied one swaps places with it. `page_of` gives an entry's page
/// when the entry does not carry one. Returns false when nothing changed (no such entry, the
/// slot it already has, or the slot lies beyond the page's cells).
pub fn move_item(
    entries: &mut [sf_game::loot::InventoryEntry],
    index: usize,
    slot: u16,
    page_of: impl Fn(u16) -> u8,
) -> bool {
    let Some(moved) = entries.get(index) else {
        return false;
    };
    let page = if moved.page == 0 {
        page_of(moved.item)
    } else {
        moved.page
    };
    let from = moved.slot;
    if from == slot {
        return false;
    }
    let other = entries.iter().position(|e| {
        let p = if e.page == 0 { page_of(e.item) } else { e.page };
        p == page && e.slot == slot
    });
    if let Some(other) = other {
        if let Some(e) = entries.get_mut(other) {
            e.page = page;
            e.slot = from;
        }
    }
    if let Some(e) = entries.get_mut(index) {
        e.page = page;
        e.slot = slot;
    }
    true
}

/// The loot window `<Cont>Loot` (`CUiLoot` Init 0x009CB4D0, placed in `CUiMain` 0x009E7550):
/// `ui_cnt_loot_border`, 64 x 540 at (0, 76) on the left edge, six slots 57 x 57 at (3, 85 + 61 i)
/// inside it, the cancel button at (17, 48) and the loot-all button at (17, 456), both 29 x 29
/// (exact; the art of the loot-all button is the one the code names, `ui_btn_round_closewindow`).
pub const LOOT_AREA: Area = (0, 76, 64, 540);
/// Slots of the loot window.
pub const LOOT_SLOTS: usize = 6;
const LOOT_CANCEL: Area = (17, 76 + 48, 29, 29);
const LOOT_ALL: Area = (17, 76 + 456, 29, 29);

/// A slot of the loot window, canvas pixels.
pub fn loot_slot(i: usize) -> Area {
    (3, 76 + 85 + 61 * i32::try_from(i).unwrap_or(0), 57, 57)
}

/// What a click on the loot window meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LootClick {
    /// Take the item in slot `n`.
    Take(usize),
    /// Take everything (`<>btLootAll`).
    All,
    /// Close the window (`<>btCancel`).
    Close,
    /// On the window, on nothing.
    Nothing,
}

/// The spell book's own page (spells, category 5).
pub const SPELL_PAGE: u8 = 0x09;
/// The building plan pages by race (0x1A..) and the unit pages (0x20..).
pub const BUILDING_PAGE: u8 = 0x1A;
pub const UNIT_PAGE: u8 = 0x20;
/// The races of the plan page, in button order, with their art stems and the race number
/// (the sub-category of the item).
const RACES: [(&str, u8); 6] = [
    ("human", 1),
    ("dwarf", 3),
    ("elf", 2),
    ("orc", 4),
    ("troll", 5),
    ("darkelf", 6),
];

/// One item the container lists.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ItemRow {
    /// Position in the player's entry list (what an order refers to).
    pub index: usize,
    /// The slot on its page.
    pub slot: u16,
    pub item: u16,
    pub count: u16,
    pub name: String,
    /// Draft rule: false when the hero lacks a skill the item requires (chunk 2017); the cell
    /// is then drawn red, as in the original.
    pub usable: bool,
    /// The equipment slots the item may be worn in.
    pub wear: Vec<u8>,
    /// The item's bonuses and weapon row, for its tooltip.
    pub stats: Option<ItemStats>,
    /// A tooltip that replaces the item's own (a spell scroll shows its spell).
    pub tip: Option<crate::tooltip::Tip>,
}

/// One value of the sheet: base and current.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StatLine {
    pub base: i32,
    pub current: i32,
}

/// What stands between an ability line and its next level: the detail lines of the original's
/// ability tooltip (0x009A95D0). The avatar's lines alone have it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct AbilityAsk {
    /// The line sits at the hero level's cap: the first level whose cap is another (the walk up
    /// chunk 2048); `None` below the cap.
    pub next_cap_level: Option<u8>,
    /// Every base attribute the next level of the school asks for, met or not, with the needed
    /// and the current value (chunk 2062, 0x009A8490: rows of 0 are left out).
    pub attributes: Vec<(sf_game::stats::AttributeId, u16, u16)>,
    /// The school's level is above the specialisation's (a specialisation only).
    pub school_leads: bool,
}

/// One ability line of the character info page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct AbilityLine {
    pub name: String,
    /// The name of its school (the line's own name for a school).
    pub school: String,
    pub points: u8,
    /// A specialisation is drawn indented under its school.
    pub sub: bool,
    /// The ability slot (0..10) of the hero's table the line shows, for the `+` button.
    pub slot: usize,
    /// The ability table's `(ability, specialisation)`, for the tooltip.
    pub ability: (u8, u8),
    /// What its next level asks for; `None` for a summoned or waiting hero, whose tooltip has
    /// no detail lines (the window's `+0xE368` is not the avatar).
    pub ask: Option<AbilityAsk>,
    /// The raise is refused for any reason (points, cap, school, attributes): the `+` is not
    /// drawn and a click spends nothing.
    pub blocked: bool,
    /// The hero owns the line (a raise), else the line is the table's unbought one and the
    /// `+` learns it (0x0062FFD0; r63 e761b9f8).
    pub owned: bool,
    /// A point of the line can be taken back (the down arrow; r63 a58d2bc4's rule).
    pub lowerable: bool,
}

/// Everything the window shows of the hero and the player.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CharView {
    pub name: String,
    pub level: u8,
    pub armor: i32,
    pub life: (i32, i32),
    pub mana: (i32, i32),
    /// Strength, Stamina, Dexterity, Agility, Intelligence, Wisdom, Charisma.
    pub stats: [StatLine; 7],
    /// Fire, Ice, Black, Mind.
    pub resist: [StatLine; 4],
    /// Run, Fight, Cast.
    pub speed: [StatLine; 3],
    /// Worn items by equipment slot 0..=6 (0 = empty).
    pub worn: [u16; 7],
    /// The worn items' `SetID` (chunk 2003), 0 for none: three or more pieces of one set mark
    /// their slots blue (0x009BD7F0, ITEM-01-13).
    pub worn_sets: [u16; 7],
    /// The `EquipMode` of the shown character's creature (0x009C06B0; the avatar 1): 3 grounds
    /// every slot of the doll red, 2 the helm, chest and leg slots (0x009C5350).
    pub equip_mode: u8,
    /// How many specialisation lines of each school the hero has learned (index = the ability id
    /// 1..7). The new-ability picker greys a school once its count reaches the table 0x00BFFD2E
    /// (4, 4, 2, 3, 3, 3, 3; 0x009AA020) - FIG-STAT-T10.
    pub school_specs: [u8; 8],
    /// The names and bonuses of the worn items (for their tooltips and the compare).
    pub worn_names: [String; 7],
    pub worn_stats: [Option<ItemStats>; 7],
    /// Item rows by database page.
    pub pages: BTreeMap<u8, Vec<ItemRow>>,
    pub copper: u32,
    /// The hero's owned ability lines (the page lists these only, as the original does).
    pub abilities: Vec<AbilityLine>,
    /// Every named line of the ability table with the hero's state of it: the new-ability
    /// picker's rows (`btNewAbility`, 0x009A4610); the page lists them only while the picker is
    /// open.
    pub learnable: Vec<AbilityLine>,
    /// Which of the seven attributes a point can be taken back from (the down arrows;
    /// the base is above the creation floor 25, `World::BASE_ATTRIBUTE`).
    pub lowerable_stats: [bool; 7],
    /// The points of this hero are spent by the auto-set alone (UI-01-312: a predefined
    /// hero outside Shadow of the Phoenix and the tutorial): no `+`/`-` arrows and no
    /// new-ability button, and `btAutoSet` shows while a point is left. Everyone else has the
    /// arrows and the picker and no auto-set.
    pub autoset_only: bool,
    /// The game is in the tutorial: the mode byte `+0xE64B` is set, so the page lists only the
    /// first ability line and draws no ability arrows until the hero owns a school-1 line
    /// (0x009AA960, UI-01-312).
    pub tutorial: bool,
    /// A free ability point and a free slot: the unbought lines are listed (the picker);
    /// without one the page shows the owned lines only, as the original does.
    pub learn_open: bool,
    /// Attribute points to spend (the hero block's `+0xBF`).
    pub stat_points: u16,
    /// Ability points to spend (`+0xBD`).
    pub ability_points: u16,
    /// The experience bar: (done, span) inside the current level (FIG-STAT-T6).
    pub xp: (u32, u32),
    /// The rune board page (HERO-01-01).
    pub runeboard: RuneBoardView,
    /// The memorised spell items, slot by slot (0 = empty; the spell book page's top row and the
    /// HUD's command row, SPELL-01-25).
    pub memory: [u16; 10],
    /// A hero is the shown character: only its three memory places exist, the rest are the
    /// blocked slots (`0x009B2EC0`, text 0x19; UI-01-365).
    pub hero_memory: bool,
    /// The tooltips of the runes that sit on the rune board, by board item id (O3-2): an occupied
    /// place shows its rune's tip, not the empty place's.
    pub rune_tips: BTreeMap<u16, crate::tooltip::Tip>,
}

/// What the rune board page shows (HERO-01-01): the board items of the five hero slots and the
/// six worker race slots (pages `0x11`, `0x12..=0x17`), how many hero slots the avatar's level
/// opens (the others are drawn disabled, 0x009C12C0) and which heroes are summoned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RuneBoardView {
    pub heroes: [u16; 5],
    pub workers: [u16; 6],
    pub open: usize,
    pub summoned: [bool; 5],
    /// Per worker place: whether a special of the player holds its place code
    /// (`World::places_holding`, 0x006BDE30). The board's drop refuses such a place with message
    /// 0x1B9C (0x009C3E70, HERO-01-19), so its rune does not come off.
    pub held: [bool; 6],
}

/// The rune board's hero slots, 70 x 90, from the board's corner (0x009B9410, exact).
pub const RUNE_HERO_SLOTS: [(i32, i32); 5] =
    [(150, 11), (250, 11), (350, 11), (200, 110), (300, 110)];
/// The rune board's worker race slots `slotRuneRace0..5`, 75 x 75 (0x009B9410, exact): human,
/// dwarf, elf, orc, troll, dark elf.
pub const RUNE_RACE_SLOTS: [(i32, i32); 6] = [
    (25, 220),
    (67, 141),
    (108, 220),
    (384, 220),
    (425, 141),
    (467, 220),
];
/// The rune board's corner in the window (`ui_cnt_runeboard` 568 x 315 at (341, 52)).
const RUNE_BOARD: (i32, i32) = (341, 52);

/// The window rectangle of a board place.
pub fn rune_slot_area(slot: sf_game::heroes::BoardSlot) -> Area {
    use sf_game::heroes::BoardSlot;
    let (ox, oy) = RUNE_BOARD;
    match slot {
        BoardSlot::Hero(i) => {
            let (sx, sy) = RUNE_HERO_SLOTS[usize::from(i).min(4)];
            win((ox + sx, oy + sy, 70, 90))
        }
        BoardSlot::Worker(i) => {
            let (sx, sy) = RUNE_RACE_SLOTS[usize::from(i).min(5)];
            win((ox + sx, oy + sy, 75, 75))
        }
    }
}

/// The drop of a board rune, the engine's 0x009C3E70 with its guards (HERO-01-19). Dropped on the
/// container it is the pick-up (`TakeRune`); dropped back on its own place, nothing. Dropped out
/// of the window, a worker place whose code a special of the player holds is refused (0x1B9C), and
/// a hero place whose hero lives is refused (0x1BAA): the rune stays on the board. Otherwise the
/// board posts the slot's place code (`0xFBF`, 0x0069FE60 `push 0xfbf`) and the rune returns to
/// the page; the sim's own test then refuses a place no special holds (0x006B9570).
fn board_drop(
    view: &CharView,
    slot: sf_game::heroes::BoardSlot,
    x: i32,
    y: i32,
) -> Option<CharEvent> {
    if inside(win(LEFT), x, y) {
        return Some(CharEvent::TakeRune { slot });
    }
    if rune_slot_at(x, y) == Some(slot) || CharWindow::contains(x, y) {
        return None;
    }
    let place = match slot {
        sf_game::heroes::BoardSlot::Hero(i) => {
            // 0x1BAA: the place's hero still lives. The window posts the message and the rune
            // stays on the board (HERO-01-19).
            if view.runeboard.summoned[usize::from(i).min(4)] {
                return Some(CharEvent::BoardMessage(0x1BAA));
            }
            sf_game::rts::monument::hero_place(i)
        }
        sf_game::heroes::BoardSlot::Worker(i) => {
            // 0x1B9C: the player's specials hold the place.
            if view
                .runeboard
                .held
                .get(usize::from(i))
                .copied()
                .unwrap_or(true)
            {
                return Some(CharEvent::BoardMessage(0x1B9C));
            }
            sf_game::heroes::worker_place_code(i)
        }
    };
    Some(CharEvent::UnbindPlace { place })
}

/// The rune board's place at a window point (its slot, for the double click).
fn rune_slot_at(x: i32, y: i32) -> Option<sf_game::heroes::BoardSlot> {
    use sf_game::heroes::BoardSlot;
    (0..5u8)
        .map(BoardSlot::Hero)
        .chain((0..6u8).map(BoardSlot::Worker))
        .find(|s| inside(rune_slot_area(*s), x, y))
}

/// The fixed words of the window (UI strings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharTexts {
    pub titles: [String; 6],
    pub armour: String,
    pub life: String,
    pub mana: String,
    pub stats: String,
    pub stat_names: [String; 7],
    pub resistance: String,
    pub resist_names: [String; 4],
    pub speed: String,
    pub speed_names: [String; 3],
    pub level: String,
    pub ability: String,
    pub points: String,
    pub base: String,
    pub current: String,
    /// The caption of the points still to spend.
    pub free_points: String,
    /// The new-ability button and the picker's heading (string 0x119E).
    pub new_ability: String,
    /// The picker's train button (string 0x11A0).
    pub train_ability: String,
    /// The auto-set button's caption (string 0x119F, `btAutoSet` 0x009A4610).
    pub auto_set: String,
    pub unit_plan: [String; 6],
    pub building_plan: [String; 6],
}

impl Default for CharTexts {
    fn default() -> Self {
        let s = |t: &str| t.to_string();
        Self {
            titles: [
                s("Character Info"),
                s("Equipment"),
                s("Spellbook"),
                s("Runeboard"),
                s("Plans"),
                s("Questbook"),
            ],
            armour: s("Armourclass"),
            life: s("Life"),
            mana: s("Mana"),
            stats: s("Stats"),
            stat_names: [
                s("Strength"),
                s("Stamina"),
                s("Dexterity"),
                s("Agility"),
                s("Intelligence"),
                s("Wisdom"),
                s("Charisma"),
            ],
            resistance: s("Resistance"),
            resist_names: [
                s("Fire Magic"),
                s("Ice Magic"),
                s("Black Magic"),
                s("Mind Magic"),
            ],
            speed: s("Speed"),
            speed_names: [s("Run"), s("Fight"), s("Cast")],
            level: s("Level"),
            ability: s("Ability"),
            points: s("Points"),
            base: s("Base"),
            current: s("Current"),
            free_points: s("Points"),
            new_ability: s("New Ability"),
            train_ability: s("Train"),
            auto_set: s("Auto"),
            unit_plan: [
                s("Human Unitplan"),
                s("Elf Unitplan"),
                s("Dwarf Unitplan"),
                s("Orc Unitplan"),
                s("Troll Unitplan"),
                s("Darkelf Unitplan"),
            ],
            building_plan: [
                s("Human Buildingplan"),
                s("Elf Buildingplan"),
                s("Dwarf Buildingplan"),
                s("Orc Buildingplan"),
                s("Troll Buildingplan"),
                s("Darkelf Buildingplan"),
            ],
        }
    }
}

impl CharTexts {
    /// The words of the install's language (UI string ids, exact).
    pub fn from_strings(strings: &UiStrings) -> Self {
        let d = Self::default();
        let get = |id: u16, fallback: &String| {
            strings.resolve(id).map_or(fallback.clone(), str::to_string)
        };
        let arr = |first: u16, from: &[String]| -> Vec<String> {
            from.iter()
                .enumerate()
                .map(|(i, f)| get(first + u16::try_from(i).unwrap_or(0), f))
                .collect()
        };
        let to6 = |v: Vec<String>| -> [String; 6] { std::array::from_fn(|i| v[i].clone()) };
        let titles = [0x1141, 0x113c, 0x113d, 0x1140, 0x113e, 0x113f]
            .iter()
            .zip(&d.titles)
            .map(|(id, f)| get(*id, f))
            .collect::<Vec<_>>();
        let stat_ids = [0x112f, 0x1132, 0x1131, 0x1130, 0x112e, 0x112d, 0x1133];
        let stat_names: Vec<String> = stat_ids
            .iter()
            .zip(&d.stat_names)
            .map(|(id, f)| get(*id, f))
            .collect();
        let resist: Vec<String> = arr(0x118f, &d.resist_names);
        let speed: Vec<String> = arr(0x118c, &d.speed_names);
        Self {
            titles: to6(titles),
            armour: get(0x1136, &d.armour),
            life: get(0x1137, &d.life),
            mana: get(0x1138, &d.mana),
            stats: get(0x112a, &d.stats),
            stat_names: std::array::from_fn(|i| stat_names[i].clone()),
            resistance: get(0x1135, &d.resistance),
            resist_names: std::array::from_fn(|i| resist[i].clone()),
            speed: get(0x1134, &d.speed),
            speed_names: std::array::from_fn(|i| speed[i].clone()),
            level: get(0x1149, &d.level),
            ability: get(0x1193, &d.ability),
            points: get(0x119d, &d.points),
            base: get(0x112c, &d.base),
            current: get(0x112b, &d.current),
            free_points: get(0x1146, &d.free_points),
            new_ability: get(0x119e, &d.new_ability),
            train_ability: get(0x11a0, &d.train_ability),
            auto_set: get(0x119f, &d.auto_set),
            unit_plan: to6(arr(0x125a, &d.unit_plan)),
            building_plan: to6(arr(0x1260, &d.building_plan)),
        }
    }
}

/// An item's picture (chunk 2012, `ItemGfx2D`): the icon mesh and, for a scroll, the smaller
/// picture drawn on it.
#[derive(Clone, Debug, Default)]
struct Icon {
    base: Option<Skin>,
    overlay: Option<Skin>,
    /// The overlay is a spell's picture (`DisplayMode` 1): drawn whole and cut to the scroll's
    /// spell mask instead of colour-keyed (UI-01-90).
    spell: bool,
    /// The overlay's `DisplayMode` (chunk 2012): 1 a spell (the spell layer rect), 3 a plan (the
    /// plan layer rect, 9, 11, 38 x 38 of 0x00543480); any other mode keeps our roll-window rule.
    mode: u8,
    /// The item's `ItemType1` (chunk 2003 byte 2) is 1, 2 or 10: the slot filler 0x00979560 gives
    /// such a record scale mode 2 with the default layer rect (4, 4, -4, -4, 0x00543450), so its
    /// picture is scaled **uniformly** into the slot less four units a side and centred. Every
    /// other type keeps scale mode 1 with an empty rect: the picture is stretched over the whole
    /// slot (UI-01-90, 0x008F7910).
    fitted: bool,
}

/// `ui_item_spellicon_alpha.msb`: a 28 x 28 quad at u 0.8281, v 0.7734 (file rows 198..226; the loader stores the rows flipped, so 30..58 here) of the 256 x 256 atlas
/// page `ui_item4`; the shape is the colour, a square with cut corners.
const SPELL_MASK: (&str, (u32, u32, u32, u32)) = ("ui_item4", (212, 30, 28, 28));

/// The icons of every item, loaded once.
#[derive(Default)]
pub struct ItemArt {
    icons: HashMap<u16, Icon>,
    spell_mask: Option<crate::skin::AlphaMask>,
    /// The last spell picture drawn on a scroll, relative to its slot (for the probes).
    last_spell: std::sync::Mutex<Option<Area>>,
    /// The last spell scroll's roll, relative to its slot (for the probes).
    last_roll: std::sync::Mutex<Option<Area>>,
}

impl ItemArt {
    /// Read chunk 2012 and load every mesh it names (873 meshes; a missing one is skipped).
    pub fn from_database(db: &Database, loader: &mut AssetLoader) -> ItemArt {
        let mut meshes: HashMap<String, Option<Skin>> = HashMap::new();
        let mut icons: HashMap<u16, Icon> = HashMap::new();
        let mut types: HashMap<u16, u8> = HashMap::new();
        // The spell items (chunk 2003 `ItemType1` 5: the spell book's and the memory's
        // pictures) have one layer each, a `ui_spell_*` square in display mode 0; the slot
        // filler 0x00979560 gives mode 0 neither a mask nor a rect and no layer of any mode a
        // colour key, so the picture is drawn whole - our edge key cut the dark borders of
        // pictures like the fire spells' out (owner's spellicon_cutouts.png, UI-01-107).
        let spell_items: std::collections::HashSet<u16> = db
            .table(2003)
            .map(|t| {
                t.iter()
                    .filter(|r| r.u8("ItemType1") == Some(5))
                    .filter_map(|r| r.u16("ItemID"))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(table) = db.table(2003) {
            for r in table.iter() {
                if let Some(id) = r.u16("ItemID") {
                    if let Some(kind) = r.u8("ItemType1") {
                        types.insert(id, kind);
                    }
                }
            }
        }
        if let Some(table) = db.table(2012) {
            for r in table.iter() {
                let (Some(item), Some(count), Some(mesh)) =
                    (r.u16("ItemID"), r.u8("Count"), r.string_display("MeshName"))
                else {
                    continue;
                };
                // A spell's picture on a scroll is kept whole (the mask cuts it); every other
                // picture keeps its colour key.
                let mode = r.u8("DisplayMode").unwrap_or(0);
                let spell = count == 2 && mode == 1;
                let whole = spell || spell_items.contains(&item);
                let skin = meshes
                    .entry(format!("{}{mesh}", if whole { "spell:" } else { "" }))
                    .or_insert_with(|| {
                        Skin::load(loader, &mesh)
                            .ok()
                            .map(|s| if whole { s } else { s.cropped() })
                    })
                    .clone();
                let icon = icons.entry(item).or_default();
                match count {
                    1 => icon.base = skin,
                    2 => {
                        icon.overlay = skin;
                        icon.spell = spell;
                        icon.mode = mode;
                    }
                    _ => {}
                }
            }
        }
        for (item, icon) in icons.iter_mut() {
            icon.fitted = matches!(types.get(item).copied().unwrap_or(0), 1 | 2 | 10);
        }
        // The spell picture blends softly into the scroll's parchment (the owner's round-47
        // addition, item 9): the shipped mask is hard 0/255.
        let spell_mask = crate::skin::AlphaMask::load_region(loader, SPELL_MASK.0, SPELL_MASK.1)
            .map(|m| m.feathered());
        ItemArt {
            icons,
            spell_mask,
            last_spell: std::sync::Mutex::new(None),
            last_roll: std::sync::Mutex::new(None),
        }
    }

    /// The pictures of a caller's own items, for a game without SpellForce 1's database. Each
    /// entry is `(item, art name, fitted)`: the art name is loaded with [`Skin::load`] (so the
    /// loader's theme answers it first) and cut to its own texels; `fitted` draws it scaled
    /// uniformly into the slot less four units a side instead of stretched over the slot
    /// ([`ItemArt::draw_in_slot`]). An item without an art name, or whose art does not load, has
    /// no picture. A later entry for the same item replaces an earlier one.
    pub fn from_pictures(
        loader: &mut AssetLoader,
        items: impl Iterator<Item = (u16, Option<String>, bool)>,
    ) -> ItemArt {
        let mut loaded: HashMap<String, Option<Skin>> = HashMap::new();
        let mut icons: HashMap<u16, Icon> = HashMap::new();
        for (item, art, fitted) in items {
            let base = art.and_then(|art| {
                loaded
                    .entry(art)
                    .or_insert_with_key(|art| Skin::load(loader, art).ok().map(|s| s.cropped()))
                    .clone()
            });
            match base {
                Some(base) => {
                    icons.insert(
                        item,
                        Icon {
                            base: Some(base),
                            fitted,
                            ..Icon::default()
                        },
                    );
                }
                None => {
                    icons.remove(&item);
                }
            }
        }
        ItemArt {
            icons,
            ..ItemArt::default()
        }
    }

    /// The last spell scroll's roll, relative to its slot `(dx, dy, w, h)`.
    pub fn last_roll_rect(&self) -> Option<Area> {
        self.last_roll.lock().ok().and_then(|l| *l)
    }

    /// The last spell picture drawn on a scroll, relative to its slot `(dx, dy, w, h)`.
    pub fn last_spell_rect(&self) -> Option<Area> {
        self.last_spell.lock().ok().and_then(|l| *l)
    }

    /// How many items have a picture.
    pub fn len(&self) -> usize {
        self.icons.len()
    }

    pub fn is_empty(&self) -> bool {
        self.icons.is_empty()
    }

    /// Draw an item's picture in `area` (see [`ItemArt::draw`]); `false` when it has none.
    pub fn draw_item(&self, p: &mut Paint, item: u16, area: Area) -> bool {
        let has = self.icons.get(&item).is_some_and(|i| i.base.is_some());
        if has {
            self.draw(p, item, area);
        }
        has
    }

    /// Draw what an item shows rather than what it is: a scroll's picture (the building or unit
    /// of a plan scroll, chunk 2012 `Count` 2) without the roll, else the item's icon. The RTS
    /// command row and the plan board show buildings and units this way (RTS-01-17).
    pub fn draw_picture(&self, p: &mut Paint, item: u16, area: Area) -> bool {
        self.draw_picture_masked(p, item, area, None)
    }

    /// As [`ItemArt::draw_picture`], but the picture is **enlarged** to fill `area` (aspect kept,
    /// centred): the detail view's building portrait, a 64 x 64 plan tile shown over a 166-px
    /// window. The enlargement is the skin's own bilinear sampling.
    pub fn draw_picture_filled(&self, p: &mut Paint, item: u16, area: Area) -> bool {
        let Some(icon) = self.icons.get(&item) else {
            return false;
        };
        let Some(skin) = icon.overlay.as_ref().or(icon.base.as_ref()) else {
            return false;
        };
        let (bw, bh) = skin.size();
        let scale = (area.2 as f32 / bw.max(1) as f32).min(area.3 as f32 / bh.max(1) as f32);
        let (fw, fh) = (
            ((bw as f32 * scale).round() as u32).max(1),
            ((bh as f32 * scale).round() as u32).max(1),
        );
        p.skin_in(
            skin,
            (
                area.0 + (area.2 as i32 - fw as i32) / 2,
                area.1 + (area.3 as i32 - fh as i32) / 2,
                fw,
                fh,
            ),
        );
        true
    }

    /// As [`ItemArt::draw_picture`], cut to a shipped shape mask (I3, UI-01-78): the picture is
    /// fitted and centred as usual and only the part the mask covers is laid over, so the plan and
    /// unit buttons show the rounded-square frame the original cuts them to
    /// (`ui_btn_alpha_actionspell`).
    pub fn draw_picture_masked(
        &self,
        p: &mut Paint,
        item: u16,
        area: Area,
        mask: Option<&crate::skin::AlphaMask>,
    ) -> bool {
        self.draw_picture_tinted(p, item, area, mask, [255; 3])
    }

    /// [`ItemArt::draw_picture_masked`] with the picture's colour multiplied by `tint`: the
    /// blocked picture of a command-row button (`UI-01-121`, see [`crate::skin::BLOCKED_PICTURE`]).
    pub fn draw_picture_tinted(
        &self,
        p: &mut Paint,
        item: u16,
        area: Area,
        mask: Option<&crate::skin::AlphaMask>,
        tint: [u8; 3],
    ) -> bool {
        let Some(icon) = self.icons.get(&item) else {
            return false;
        };
        let Some(skin) = icon.overlay.as_ref().or(icon.base.as_ref()) else {
            return false;
        };
        let fitted = fit_icon(area, skin.size());
        let Some(mask) = mask else {
            p.skin_in_tinted(skin, fitted, tint);
            return true;
        };
        let area_rect = p.surface_rect(area);
        let fit_rect = p.surface_rect(fitted);
        let dx = fit_rect.x - area_rect.x;
        let dy = fit_rect.y - area_rect.y;
        mask.paint(
            p.surface,
            (
                area_rect.x,
                area_rect.y,
                i32::try_from(area_rect.w).unwrap_or(0),
                i32::try_from(area_rect.h).unwrap_or(0),
            ),
            &|scratch| {
                skin.draw_into_tinted(
                    scratch,
                    (
                        dx,
                        dy,
                        i32::try_from(fit_rect.w).unwrap_or(0),
                        i32::try_from(fit_rect.h).unwrap_or(0),
                    ),
                    255,
                    tint,
                );
            },
        );
        true
    }

    /// Draw an item's picture in an item slot `area` (the backpack's, the spell book's and the
    /// loot window's cells; `ItemArt::draw_in_slot` carries the engine's two shapes).
    fn draw(&self, p: &mut Paint, item: u16, area: Area) {
        self.draw_in_slot(p, item, area);
    }

    /// Draw a worn item's picture in an equipment doll slot: the engine's default slot layer,
    /// scaled uniformly into the slot less 4 units a side and centred (scale mode 2 of `0x008F7910`
    /// with the `4, 4, -4, -4` rect 0x00543450, which the slot filler `0x00979560` applies to a
    /// record whose type byte - chunk 2003 byte 2, 1 for equipment - is 1, 2 or 10). The scale has
    /// no native-size cap, so an icon smaller than its slot is enlarged. Equipment icons carry no
    /// display layer (chunk 2012's mode byte is 0 for every `ui_item_equip_*`), so only the base
    /// picture is drawn.
    pub fn draw_in_doll(&self, p: &mut Paint, item: u16, slot: Area) {
        let Some(icon) = self.icons.get(&item) else {
            return;
        };
        let Some(base) = &icon.base else {
            return;
        };
        p.skin_in(base, doll_icon_rect(slot, base.size()));
    }

    /// Whether the item has a picture. A rune creature's natural weapon and armour have none.
    pub fn has_picture(&self, item: u16) -> bool {
        self.icons.get(&item).is_some_and(|i| i.base.is_some())
    }

    /// Draw an item's picture in the item slot `slot` (the backpack's and the merchant's cells):
    /// the slot filler 0x00979560's own two shapes. An item of type 1, 2 or 10 takes scale mode 2
    /// with the default layer rect (4, 4, -4, -4 of 0x00543450): scaled **uniformly** into the
    /// slot less four units a side, centred, with no native-size cap. Every other type keeps scale
    /// mode 1 and an empty rect (0x008F6660): the picture is stretched over the whole slot (a
    /// spell scroll's roll covers it, UI-01-90). A display layer of mode 1 takes the spell
    /// rectangle, one of mode 3 the plan rectangle (9, 11, 38 x 38 of 0x00543480).
    pub fn draw_in_slot(&self, p: &mut Paint, item: u16, slot: Area) {
        let Some(icon) = self.icons.get(&item) else {
            return;
        };
        let Some(base) = &icon.base else {
            return;
        };
        let rect = if icon.fitted {
            doll_icon_rect(slot, base.size())
        } else {
            if icon.spell && icon.overlay.is_some() {
                if let Ok(mut last) = self.last_roll.lock() {
                    *last = Some((0, 0, slot.2, slot.3));
                }
            }
            slot
        };
        p.skin_in(base, rect);
        if let Some(over) = &icon.overlay {
            // A spell's picture takes the engine's spell layer rectangle of the slot
            // (`spell_rect`), a plan's the plan rectangle (`plan_rect`). Any other display mode
            // keeps our roll-window rule (a mode the engine's rect table has not been read for).
            let place = match icon.mode {
                1 => {
                    let place = spell_rect(slot);
                    if let Ok(mut last) = self.last_spell.lock() {
                        *last = Some((place.0 - slot.0, place.1 - slot.1, place.2, place.3));
                    }
                    place
                }
                3 => plan_rect(slot),
                _ => overlay_rect(rect),
            };
            match (&self.spell_mask, icon.mode) {
                (Some(mask), 1) => {
                    let r = p.surface_rect(place);
                    let (w, h) = (
                        i32::try_from(r.w).unwrap_or(0),
                        i32::try_from(r.h).unwrap_or(0),
                    );
                    mask.paint(p.surface, (r.x, r.y, w, h), &|s| {
                        over.draw_into(s, 0, 0, w, h);
                    });
                }
                _ => {
                    p.skin_in(over, place);
                }
            }
        }
    }
}

/// The rectangle the spell or building picture takes on an icon's own rectangle: a square at 4/5
/// of a landscape roll's height or 3/5 of a portrait roll's width, **centred** (see
/// `ItemArt::draw`). Our rule for the display modes the engine's rect table has not been read for
/// (mode 0's overlay); modes 1 and 3 have their own rectangles (`spell_rect`, `plan_rect`).
pub fn overlay_rect(rect: Area) -> Area {
    let (x, y, w, h) = rect;
    let side = if w > h { h * 4 / 5 } else { w * 3 / 5 };
    (
        x + (w as i32 - side as i32) / 2,
        y + (h as i32 - side as i32) / 2,
        side,
        side,
    )
}

/// The engine's slot side in UI units: the drag carrier that mirrors an item slot is sized 58 x 58
/// (0x005B4A60).
const ENGINE_SLOT: f32 = 58.0;

/// The rectangle of a spell layer in an item slot, in the slot's UI units: x 14, y 12, 28 x 28.
/// The static initialiser 0x005434B0 writes it to the global the slot filler 0x00979560 reads for
/// a layer of display mode 1 (the spell); a plan layer (mode 3) has 9, 11, 38 x 38 (0x00543480).
const SPELL_LAYER: (f32, f32, f32, f32) = (14.0, 12.0, 28.0, 28.0);

/// The rectangle of a plan layer in an item slot, in the slot's UI units: x 9, y 11, 38 x 38. The
/// static initialiser 0x00543480 writes it to the global 0x00D7E7B8 that the slot filler 0x00979560
/// reads for a layer of display mode 3 (a plan scroll's building or unit picture).
const PLAN_LAYER: (f32, f32, f32, f32) = (9.0, 11.0, 38.0, 38.0);

/// Where a spell's picture sits on a spell scroll in the item slot `slot`: the engine's spell
/// layer rectangle (14, 12, 28 x 28 of the 58-unit slot, 0x005434B0 read by 0x00979560), placed in
/// the slot - not in the drawn scroll - so the picture is 28/58 of the slot and sits a little
/// above and left of its centre (centre 28, 26), as `Screenshots/scrolls.png` shows. A slot of
/// another size scales the rectangle per axis (ours: the engine's spell book and loot slots were
/// not read).
pub fn spell_rect(slot: Area) -> Area {
    layer_rect(slot, SPELL_LAYER)
}

/// Where a plan scroll's building or unit picture sits in the item slot `slot`: the engine's plan
/// layer rectangle (9, 11, 38 x 38 of the 58-unit slot, 0x00543480 read by 0x00979560), so the
/// picture is 38/58 of the slot and its bottom right corner is 47, 49 (the layer's 9 + 38, 11 + 38).
pub fn plan_rect(slot: Area) -> Area {
    layer_rect(slot, PLAN_LAYER)
}

/// A layer rectangle given in the engine's 58-unit slot, placed in `slot` (per-axis scale, ours).
fn layer_rect(slot: Area, layer: (f32, f32, f32, f32)) -> Area {
    let (sx, sy) = (slot.2 as f32 / ENGINE_SLOT, slot.3 as f32 / ENGINE_SLOT);
    let (x, y, w, h) = layer;
    (
        slot.0 + (x * sx).round() as i32,
        slot.1 + (y * sy).round() as i32,
        ((w * sx).round() as u32).max(1),
        ((h * sy).round() as u32).max(1),
    )
}

/// The rectangle a picture of `size` pixels takes in `area`: scaled to fit, aspect kept, at most
/// native size, centred.
pub fn fit_icon(area: Area, size: (u32, u32)) -> Area {
    let (x, y, w, h) = area;
    let (bw, bh) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let scale = (w as f32 / bw).min(h as f32 / bh).min(1.0);
    let (fw, fh) = ((bw * scale).round() as u32, (bh * scale).round() as u32);
    (
        x + (w as i32 - fw as i32) / 2,
        y + (h as i32 - fh as i32) / 2,
        fw.max(1),
        fh.max(1),
    )
}

/// The engine's default item layer rect in a slot: `4, 4, -4, -4` slot units, the static
/// initialiser `0x00543450` that the slot filler `0x00979560` uses for a record whose type byte
/// (chunk 2003 byte 2) is 1, 2 or 10. Negative sides are insets, so the layer area is the slot
/// less four units on every side.
const ITEM_SLOT_MARGIN: i32 = 4;

/// The rectangle an equipment icon takes in a doll slot: its picture scaled **uniformly** into
/// the slot less 4 units a side and centred, the engine's scale mode 2 with the default rect
/// (`0x00543450`, applied by `0x008F7910`). Unlike [`fit_icon`] the engine's scale has no
/// native-size cap: an icon smaller than its slot is enlarged to it.
pub fn doll_icon_rect(slot: Area, size: (u32, u32)) -> Area {
    let (x, y, w, h) = slot;
    let margin = ITEM_SLOT_MARGIN;
    let (iw, ih) = (
        w.saturating_sub(2 * margin as u32).max(1),
        h.saturating_sub(2 * margin as u32).max(1),
    );
    let (bw, bh) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let scale = (iw as f32 / bw).min(ih as f32 / bh);
    let (fw, fh) = (
        ((bw * scale).round() as u32).clamp(1, iw),
        ((bh * scale).round() as u32).clamp(1, ih),
    );
    (
        x + margin + (iw as i32 - fw as i32) / 2,
        y + margin + (ih as i32 - fh as i32) / 2,
        fw,
        fh,
    )
}

/// What the app must do after a pointer event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharEvent {
    /// Put the entry at `index` on, in equipment slot `slot`.
    Equip { index: usize, slot: u8 },
    /// Take the item in equipment slot `slot` off.
    Unequip { slot: u8 },
    /// A character button was clicked: show character `0` (the avatar) or `k` (hero place k - 1).
    SelectCharacter(usize),
    /// Destroy the entry at `index` (the trash button).
    Destroy { index: usize },
    /// Spend an attribute point on the stat at `stat` (0..7, the sheet's order).
    SpendStat { stat: usize },
    /// Spend an ability point on the ability slot `slot`.
    SpendAbility { slot: usize },
    /// Take an attribute point back (the stat row's down arrow): the base drops one, the
    /// point returns, never below the creation base (`World::lower_stat`).
    LowerStat { stat: usize },
    /// Take an ability point back (the ability line's down arrow): the level drops one, the
    /// point returns; a line at 1 is unlearned (`World::lower_ability`).
    LowerAbility { slot: usize },
    /// Learn the ability line `(school, specialisation)` with a free point and slot
    /// (`World::spend_ability_point_learning`, 0x0062FFD0).
    LearnAbility { school: u8, spec: u8 },
    /// Learn the plan scroll `item` (the plans page: a scroll of the left grid dropped on the
    /// board or clicked; RTS-01-17).
    LearnPlan { item: u16 },
    /// Put the rune `item` on the rune board: on `slot`, or (a click) on the first place it fits
    /// (HERO-01-01).
    PlaceRune {
        item: u16,
        slot: Option<sf_game::heroes::BoardSlot>,
    },
    /// Take the board item of `slot` back into the rune page.
    TakeRune { slot: sf_game::heroes::BoardSlot },
    /// A rune dragged off the board and out of the window posts its place (`0xFBF`, the board's
    /// drop 0x009C3E70 -> 0x0069FE60, HERO-01-19 / RTS-01-137): the shell sends
    /// `Command::UnbindMonumentPlace` with that place.
    UnbindPlace { place: u8 },
    /// The board's drop refused the rune and posts a UI string (chunk 2058): `0x1BAA` for a hero
    /// place whose hero lives, `0x1B9C` for a worker place a special of the player holds. The
    /// window shows the string and the rune stays on the board (0x009C3E70, HERO-01-19).
    BoardMessage(u16),
    /// Move the spell scroll at `index` of the entries into the spell book (ITEM-01-9).
    LearnSpell { index: usize },
    /// Memorise the known spell item `item`: on memory slot `slot`, or (a click) the first free
    /// one (SPELL-01-25).
    Memorise { item: u16, slot: Option<usize> },
    /// Exchange two memory slots.
    MoveMemory { from: usize, to: usize },
    /// Take the spell out of memory slot `slot`.
    Forget { slot: usize },
    /// Move the entry at `index` to the container cell `slot` of its page; an item already
    /// there takes the moved item's old slot (swap).
    MoveItem { index: usize, slot: u16 },
    /// The sort button (ours; the engine's `<>btSort`, command 0x1FC7): sort the player's
    /// backpack by item category and name, filling each page's slots from the first.
    SortInventory,
    /// The auto-set button (`btAutoSet`, 0x009AA210): spend every attribute and ability point
    /// towards the level's recommended sheet (`World::auto_set_points`).
    AutoSetPoints,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Held {
    /// An entry of the container (index into the player's entries).
    Entry(usize),
    /// The item worn in an equipment slot.
    Worn(u8),
    /// The `+` button of a stat row (character info page).
    Stat(usize),
    /// The `+` button of an ability line (the ability slot).
    Ability(usize),
    /// The sort button (not a drag; a click starts the sort).
    Sort,
    /// A character button (pressed; the release on it selects the character).
    Character(usize),
    /// A board item of the rune board.
    Board(sf_game::heroes::BoardSlot),
    /// A spell of the spell book (its item).
    Book(u16),
    /// The spell of a memory slot.
    Memory(usize),
    /// The down arrow of a stat row (the point goes back).
    StatDown(usize),
    /// The down arrow of an ability line.
    AbilityDown(usize),
    /// The `+` of an ability line the hero does not own yet (a learn, not a raise).
    Learn((u8, u8)),
    /// The new-ability button (a toggle of the picker).
    NewAbility,
    /// The picker's train button.
    Train,
    /// The auto-set button (`btAutoSet`, 0x009AA210).
    AutoSet,
    /// A school row of the picker.
    PickSchool(u8),
    /// A specialisation row of the picker.
    PickSpec(u8),
}

/// The new-ability picker's state (`btNewAbility` toggles it; the school and specialisation
/// boxes are the engine's radio groups `cbAbility%u` / `cbSpec%u`, 0x009A4610).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Picker {
    open: bool,
    school: Option<u8>,
    spec: Option<u8>,
}

struct Art {
    left: Skin,
    /// `ui_btn_inv_invalid_item`: the red tile under an item the hero cannot use.
    invalid: Skin,
    equip_frame: Skin,
    slot_normal: Vec<Skin>,
    slot_red: Vec<Skin>,
    slot_blue: Vec<Skin>,
    arrow_left: [Skin; 2],
    arrow_right: [Skin; 2],
    sort: Skin,
    sort_pressed: Skin,
    trash: Skin,
    hero_back: Skin,
    hero_border_on: Skin,
    /// The shape of the character buttons (`ui_btn_alpha_actionspell`) and of the race buttons.
    mask_button: Option<crate::skin::AlphaMask>,
    mask_race: Option<crate::skin::AlphaMask>,
    /// The rounded pocket of the level bar's frame, the shape its fill is cut to.
    xp_trough: Option<crate::skin::AlphaMask>,
    hero_border: Skin,
    spell_border: Skin,
    spell_slots: Skin,
    plans_border: Skin,
    rune_bg: Skin,
    rune_slot_hero: Skin,
    charinfo_border: Skin,
    xp_border: Skin,
    xp_bar: Skin,
    plus: Skin,
    /// `ui_btn_arrowdown_gold_small`: the down arrow beside an up arrow (the creation
    /// screen's art; the in-game stats page builds only up arrows, 0x009A4610).
    minus: Skin,
    races: Vec<Skin>,
    coins: [Skin; 3],
    loot_border: Skin,
    /// `ui_cnt_loot_transparency`: the loot container's alpha pass (CUiMain 0x009E7550 places
    /// the container with both meshes through the shared layout 0x0090FD30), drawn under the
    /// border as authored: its material is mode 6 (`ONE_INVSRCALPHA`, RENDER-01-03) at opacity
    /// 249 (material +0x0B, measured), and its texels are the black slot grounds. Without it
    /// the scene shows through the slots.
    loot_shade: Skin,
    loot_cancel: Skin,
    loot_all: Skin,
    /// `ui_btn_standardgold_*`: the new-ability and train buttons.
    gold: Arc<crate::widget::ButtonSkins>,
    /// `ui_btn_minibullet_{empty,activated}`: the picker's radio boxes.
    bullet_empty: Skin,
    bullet_full: Skin,
}

/// The character window.
pub struct CharWindow {
    quest: QuestWindow,
    art: Art,
    items: ItemArt,
    /// The faces by screen height class; the set for the canvas height is the layout set.
    faces: Vec<(u32, FontSet)>,
    texts: CharTexts,
    /// The install's words and extended tooltips (chunk 2059).
    strings: UiStrings,
    /// The container's page per window page.
    left_pages: [usize; 6],
    book_page: usize,
    plan_page: usize,
    race: usize,
    picker: Picker,
    held: Option<(Held, (i32, i32))>,
    /// The item attached to the mouse between clicks (UI-01-102, ours; the engine's
    /// screen-level `<>DragMouseSlot` control is CMnuScreen+0x798, built by 0x009100E0, its
    /// item role unread): the first left click on an item puts it here, the second click
    /// drops it on the target under the pointer, the right button applies the direct action
    /// instead. Cleared by a page switch.
    carried: Option<Held>,
    pointer: Option<(i32, i32)>,
    dirty: Cell<bool>,
    /// The dressed hero for the equipment page's detail view, rendered by the app at
    /// [`hero_pixels_of`].
    hero_picture: Option<Surface>,
    /// The hero's face in the avatar button at the window's top right (equipment and
    /// character info pages only), sized by [`hero_avatar_pixels`].
    char_faces: Vec<Option<Surface>>,
    /// Which of the six character buttons exist (the avatar and the summoned heroes).
    characters: [bool; CHARACTER_BUTTONS],
    /// The character the window shows.
    subject: usize,
    /// The window's painted rectangle of the last paint and what it was painted for. A HUD
    /// repaint (any UI change, the pointer entering the window) redraws the whole picture, and
    /// the window's skins and text alone cost the frame ~280 ms on the CPU path (the owner's
    /// round-47 finding: opening the inventory froze the game). So a paint is kept and laid
    /// back over later repaints while what it shows stays equal; the dressed hero's picture
    /// and the character buttons' faces arrive later (they render on the bust worker) and are
    /// drawn over the laid-back picture every time.
    paint_cache: std::cell::RefCell<Option<PaintCache>>,
    /// Whether the running paint fills the kept picture: it leaves the late-arriving pictures
    /// out (they are overlaid), so their arrival need not invalidate the kept one.
    cache_paint: std::cell::Cell<bool>,
    /// Where the last paint drew the carried item (the probe of UI-01-108).
    carried_drawn: std::cell::Cell<Option<(i32, i32)>>,
    /// The scratch the window's paint is drawn on before it is laid over the HUD
    /// ([`CharWindow::paint_layer`]): kept between paints, one viewport-size surface.
    layer_scratch: std::cell::RefCell<Option<Surface>>,
    /// The window's leather, border and close button, painted once per surface size: their
    /// draw costs the frame ~220 ms (the owner's round-47 stall), and they show whatever the
    /// page and the hero do not change. Warmed while the world loads, laid back when the
    /// window paints.
    frame_cache: std::cell::RefCell<Option<FrameCache>>,
}

/// The warm frame: the surface size it was painted for and the rectangle's pixels, painted on a
/// transparent ground.
struct FrameCache {
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    pic_width: u32,
    texels: Vec<[u8; 4]>,
}

/// The kept paint of the window: what it was drawn for and the window's own pixels of the
/// rectangle (a pixel the paint left unchanged is transparent, so laying it back shows the
/// HUD drawn under it on the later frame, not the frame it was kept from).
struct PaintCache {
    key: u64,
    height: u32,
    x: i32,
    y: i32,
    width: u32,
    texels: Vec<[u8; 4]>,
}

/// Blend a kept picture (`width` texels a row, premultiplied) back over `surface` with its
/// top-left at `(x, y)`, inside the clip. The window's art lies over the HUD; where the art is
/// transparent the HUD under the window rectangle (the top bar's hero buttons, the left
/// quick-spell button) stays visible - a plain copy of the rectangle wiped them
/// (`Screenshots/inventory_quickspell.png`).
fn blend_back(surface: &mut Surface, x: i32, y: i32, width: u32, texels: &[[u8; 4]]) {
    let width = width as usize;
    if width == 0 {
        return;
    }
    let skip = usize::try_from(-x).unwrap_or(0);
    let dx = u32::try_from(x.max(0)).unwrap_or(0);
    for (row, line) in texels.chunks(width).enumerate() {
        let Ok(dy) = u32::try_from(i64::from(y) + row as i64) else {
            continue;
        };
        if let Some(run) = line.get(skip..) {
            surface.blend_premultiplied_span(dy, dx, run);
        }
    }
}

/// The texels of a surface's rows, four bytes each.
fn surface_texels(pic: &Surface) -> Vec<[u8; 4]> {
    let mut out = Vec::with_capacity(pic.width() as usize * pic.height() as usize);
    for y in 0..pic.height() {
        if let Some(row) = pic.row(y) {
            let (px, _) = row.as_chunks::<4>();
            out.extend_from_slice(px);
        }
    }
    out
}

/// The equipment page's detail view `<>dvDetailViewInventory` (596, 92, 200 x 200), window-local
/// (exact, `CUiCInventory` Init 0x009B4870), in canvas pixels.
pub fn hero_view_area() -> Area {
    win((596, 92, 200, 200))
}

/// The character info page's detail view `<>dvDetailViewCharInfo` (629, 90, 267 x 245),
/// window-local (exact, `CUiCCharInfo` 0x009A4610: the frame's x and width, 36 below its top,
/// 245 high), in canvas pixels. It ends at 335, above the experience bar (343..373), so the
/// figure never covers the bar or its level label. Round 62 drew the hero into the whole frame
/// `ui_cnt_charinfo_xpbar_border` (629, 54, 267 x 329), and the boots hid the level (uifix27).
pub fn hero_frame_area() -> Area {
    win((629, 90, 267, 245))
}

/// The hero view of `page`: the equipment page's detail view, the character info page's view.
/// The other pages have no hero view.
pub fn hero_area_of(page: Page) -> Option<Area> {
    match page {
        Page::Equipment => Some(hero_view_area()),
        Page::CharInfo => Some(hero_frame_area()),
        _ => None,
    }
}

/// The hero view of `page` with the rows the doll's picture holds above it
/// ([`crate::bust::DOLL_HEADROOM`]): where the picture is drawn.
pub fn hero_picture_area(page: Page) -> Option<Area> {
    let (x, y, w, h) = hero_area_of(page)?;
    let above = i32::try_from(crate::bust::DOLL_HEADROOM).unwrap_or(0);
    Some((x, y - above, w, h + crate::bust::DOLL_HEADROOM))
}

/// The hero picture's size in pixels on a surface the canvas is stretched over by `scale`, for
/// the page's view ([`hero_picture_area`]).
pub fn hero_pixels_of(page: Page, scale: crate::skin::UiScale) -> Option<(u32, u32)> {
    let (x, y, w, h) = hero_picture_area(page)?;
    let span = |a: i32, b: i32| u32::try_from((b - a).max(1)).unwrap_or(1);
    Some((
        span(scale.x(x), scale.x(x + w as i32)),
        span(scale.y(y), scale.y(y + h as i32)),
    ))
}

/// The face inside the avatar button: the 38 x 38 button less a 3-pixel frame (draft: measured
/// on `inventory_original.png`, where the portrait fills the button inside its border).
const AVATAR_INSET: i32 = 3;

/// The avatar button's picture area in canvas pixels.
pub fn hero_avatar_area() -> Area {
    let (x, y, w, h) = hero_btn(0);
    (
        x + AVATAR_INSET,
        y + AVATAR_INSET,
        w - 2 * AVATAR_INSET as u32,
        h - 2 * AVATAR_INSET as u32,
    )
}

/// The avatar picture's size in pixels on a surface the canvas is stretched over by `scale`.
pub fn hero_avatar_pixels(scale: crate::skin::UiScale) -> (u32, u32) {
    let (x, y, w, h) = hero_avatar_area();
    let span = |a: i32, b: i32| u32::try_from((b - a).max(1)).unwrap_or(1);
    (
        span(scale.x(x), scale.x(x + w as i32)),
        span(scale.y(y), scale.y(y + h as i32)),
    )
}

fn inside(a: Area, x: i32, y: i32) -> bool {
    x >= a.0 && y >= a.1 && x < a.0 + a.2 as i32 && y < a.1 + a.3 as i32
}

fn win(a: Area) -> Area {
    (a.0 + WINDOW_POS.0, a.1 + WINDOW_POS.1, a.2, a.3)
}

/// Window-local x of the `+` buttons of the stat rows (between the Base and Current columns) and
/// of the ability lines (right of the Points column), and their size [draft: the original's
/// `btStat%u` / `btAbility%u` arrows, art `ui_btn_arrowup_gold_small`, are not measured].
const PLUS_STAT_X: i32 = 520;
const PLUS_ABILITY_X: i32 = 300;
const PLUS_SIZE: u32 = 16;
/// First stat row's y (window-local) and the row pitch; ability lines start at 124 with the same
/// pitch of 13.
const STAT_ROW_Y: i32 = 123;
const ROW_PITCH: i32 = 13;

/// The `+` button of a stat row.
fn stat_plus(stat: usize) -> Area {
    win((
        PLUS_STAT_X,
        STAT_ROW_Y + ROW_PITCH * i32::try_from(stat).unwrap_or(0) + 3,
        PLUS_SIZE,
        PLUS_SIZE,
    ))
}

/// The `+` button of the `n`-th ability line.
fn ability_plus(n: usize) -> Area {
    win((
        PLUS_ABILITY_X,
        124 + ROW_PITCH * i32::try_from(n).unwrap_or(0) + 3,
        PLUS_SIZE,
        PLUS_SIZE,
    ))
}

/// The down arrow beside a stat row's `+` (ours: the in-game page builds only up arrows; the
/// art is the creation screen's).
fn stat_minus(stat: usize) -> Area {
    win((
        PLUS_STAT_X + PLUS_SIZE as i32 + 2,
        STAT_ROW_Y + ROW_PITCH * i32::try_from(stat).unwrap_or(0) + 3,
        PLUS_SIZE,
        PLUS_SIZE,
    ))
}

/// The down arrow beside an ability line's `+`.
fn ability_minus(n: usize) -> Area {
    win((
        PLUS_ABILITY_X + PLUS_SIZE as i32 + 2,
        124 + ROW_PITCH * i32::try_from(n).unwrap_or(0) + 3,
        PLUS_SIZE,
        PLUS_SIZE,
    ))
}

/// The `+` of the `n`-th ability line on the character info page (for the harness's clicks).
pub fn ability_plus_area(n: usize) -> Area {
    ability_plus(n)
}

/// The new-ability button, the train button and the picker's `k`-th school and
/// specialisation rows (for the harness's clicks).
pub fn new_ability_area() -> Area {
    win(NEW_ABILITY_BTN)
}
pub fn train_area() -> Area {
    win(TRAIN_BTN)
}
/// Whether `btAutoSet` is on the page (`0x009A8960`): the hero's points are the auto-set's
/// (UI-01-312) and a point is left.
fn auto_set_shown(view: &CharView) -> bool {
    view.autoset_only && (view.stat_points > 0 || view.ability_points > 0)
}

/// The tutorial's ability limit is in force (`0x009AA960`): the mode byte `+0xE64B` is set and
/// the hero owns no school-1 line yet (UI-01-312).
fn tutorial_ability_limit(view: &CharView) -> bool {
    view.tutorial && !view.abilities.iter().any(|a| a.owned && a.ability.0 == 1)
}

/// How many ability lines the page lists: one under the tutorial's limit, else every line.
fn listed_ability_lines(view: &CharView) -> usize {
    if tutorial_ability_limit(view) {
        1
    } else {
        view.abilities.len()
    }
}

/// The auto-set button's rectangle (`btAutoSet`, 0x009A4610; for the harness's clicks).
pub fn auto_set_area() -> Area {
    win(AUTO_SET_BTN)
}
pub fn pick_school_row(k: usize) -> Area {
    pick_school_area(k)
}
pub fn pick_spec_row(k: usize) -> Area {
    pick_spec_area(k)
}

/// The row of the `n`-th ability line on the character info page (for the harness's hover).
pub fn ability_row_area(n: usize) -> Area {
    win((
        103,
        124 + ROW_PITCH * i32::try_from(n).unwrap_or(0),
        260,
        ROW_PITCH as u32,
    ))
}

/// The new-ability button (`btNewAbility`: 154 x 32 at (144, 335), 0x009A4610) and the picker's
/// train button (`btTrainAbility`; the engine places it at (686, 322), over the hero frame, so
/// the spot beside the first button is ours).
const NEW_ABILITY_BTN: Area = (144, 335, 154, 32);
const TRAIN_BTN: Area = (144, 295, 154, 32);
/// The auto-set button (`btAutoSet`: 154 x 32 at (466, 380), the floats 0x43E90000, 0x43BE0000,
/// 0x431A0000, 0x42000000 of 0x009A4610; skins `ui_btn_standardgold_{disabled,pressed,default}`,
/// font 6).
const AUTO_SET_BTN: Area = (466, 380, 154, 32);
/// The picker's radio rows: the seven school boxes `cbAbility%u` sit 13 px apart from y 108,
/// the four specialisation boxes `cbSpec%u` from y 225 (`(k + 9) * 13 + 108`, 0x009A4610); the
/// x and width are ours (the ability column's).
const PICK_X: i32 = 103;
const PICK_W: u32 = 200;

fn pick_school_area(k: usize) -> Area {
    win((PICK_X, 108 + 13 * i32::try_from(k).unwrap_or(0), PICK_W, 13))
}

fn pick_spec_area(k: usize) -> Area {
    win((PICK_X, 225 + 13 * i32::try_from(k).unwrap_or(0), PICK_W, 13))
}

/// The window's rectangle on the canvas (for the harness's bounds check).
pub fn window_area() -> Area {
    (WINDOW_POS.0, WINDOW_POS.1, WINDOW_SIZE.0, WINDOW_SIZE.1)
}

/// How many specialisations each school has in the engine's table 0x00BFFD2E (byte pairs, index 1
/// to 7): 4, 4, 2, 3, 3, 3, 3. The state test 0x009AA020 counts the hero's learned
/// specialisations of a school and compares the count with this entry, so a school whose count
/// reaches it is complete (`Archetype::specs` carries the same numbers).
pub const SCHOOL_SPECS: [u8; 8] = [0, 4, 4, 2, 3, 3, 3, 3];

/// The seven school rows of the new-ability picker, in the engine's fixed order 1..7
/// (0x009AA960 refreshes seven widgets, one per ability index; the line's text is the ability
/// name of its index). A row is enabled while the school is not complete (`SCHOOL_SPECS`).
pub fn picker_schools(view: &CharView) -> Vec<(u8, String, bool)> {
    let mut rows: Vec<(u8, String, bool)> = Vec::with_capacity(7);
    for school in 1u8..=7 {
        let name = view
            .learnable
            .iter()
            .find(|a| a.ability == (school, 0))
            .map(|a| a.name.clone())
            .unwrap_or_default();
        let done = view
            .school_specs
            .get(usize::from(school))
            .copied()
            .unwrap_or(0)
            >= SCHOOL_SPECS[usize::from(school)];
        rows.push((school, name, !done));
    }
    rows
}

/// The specialisation rows of a school: the four boxes show the school's learnable lines with
/// specialisation 1..=4 (at most four, in table order). A specialisation the table has no line
/// for yields no row, so its box is not drawn (the engine hides a box whose string is empty).
fn picker_specs(view: &CharView, school: Option<u8>) -> Vec<&AbilityLine> {
    let Some(school) = school else {
        return Vec::new();
    };
    view.learnable
        .iter()
        .filter(|a| a.ability.0 == school && (1..=4).contains(&a.ability.1))
        .take(4)
        .collect()
}

/// The `+` button under a point, when its points can be spent. An owned line raises, an
/// unbought one learns (the picker: the page lists the table's lines, the engine's 17
/// `btAbility%u` arrows, 0x009A4610).
fn plus_at(view: &CharView, x: i32, y: i32) -> Option<Held> {
    if view.autoset_only {
        return None;
    }
    if view.stat_points > 0 {
        for stat in 0..7 {
            if inside(stat_plus(stat), x, y) {
                return Some(Held::Stat(stat));
            }
        }
    }
    if view.ability_points > 0 && !tutorial_ability_limit(view) {
        for (n, a) in view
            .abilities
            .iter()
            .enumerate()
            .take(listed_ability_lines(view))
        {
            if a.blocked {
                continue;
            }
            if inside(ability_plus(n), x, y) {
                return Some(if a.owned {
                    Held::Ability(a.slot)
                } else {
                    Held::Learn(a.ability)
                });
            }
        }
    }
    None
}

/// The down arrow under a point that can be taken back.
fn minus_at(view: &CharView, x: i32, y: i32) -> Option<Held> {
    for stat in 0..7 {
        if view.lowerable_stats.get(stat).copied().unwrap_or(false)
            && inside(stat_minus(stat), x, y)
        {
            return Some(Held::StatDown(stat));
        }
    }
    for (n, a) in view.abilities.iter().enumerate() {
        if a.lowerable && inside(ability_minus(n), x, y) {
            return Some(Held::AbilityDown(a.slot));
        }
    }
    None
}

/// Cell `i` (0..20) of the container, canvas pixels.
/// The sort button's rectangle on the canvas (for the scenario harness).
pub fn sort_area() -> Area {
    win(SORT)
}

pub fn cell_area(i: usize) -> Area {
    let (c, r) = (
        i32::try_from(i % COLUMNS).unwrap_or(0),
        i32::try_from(i / COLUMNS).unwrap_or(0),
    );
    win((
        CELL_ORIGIN.0 + CELL_PITCH.0 * c,
        CELL_ORIGIN.1 + CELL_PITCH.1 * r,
        CELL.0,
        CELL.1,
    ))
}

/// The doll slot rectangle, canvas pixels (the engine's doll-local rectangle moved by the doll
/// container's own place in the window).
pub fn doll_area(slot: u8) -> Option<Area> {
    DOLL.iter()
        .find(|d| d.0 == slot)
        .map(|(_, a)| win((DOLL_POS.0 + a.0, DOLL_POS.1 + a.1, a.2, a.3)))
}

/// The item set the hero wears **three or more** pieces of, or `None` while no set is complete.
/// src: 0x009BD7F0 counts the seven worn slots' `SetID`s (chunk 2003 `SetID`, 0 = no set) and
/// keeps the last set of the counted ones whose count passes 2; the walk climbs the set table, so
/// the highest such id wins. The slots of that set draw the blue `ui_bgr_equipment_t2_<slot>_blue`
/// ground (`ui_bgr_equipment_t2_rightweapon_blue.msb` is the mesh the function sets), ITEM-01-13.
pub fn completed_set(worn: &[u16; 7], sets: &[u16; 7]) -> Option<u16> {
    let mut best: Option<(u16, usize)> = None;
    let mut ids: Vec<u16> = sets.iter().copied().filter(|s| *s != 0).collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        let count = sets
            .iter()
            .zip(worn.iter())
            .filter(|(set, item)| **set == id && **item != 0)
            .count();
        if count >= 3 {
            best = Some((id, count));
        }
    }
    best.map(|(id, _)| id)
}

/// A spell book slot (0..24), canvas pixels.
pub fn book_area(i: usize) -> Area {
    let (c, r) = (
        i32::try_from(i % 6).unwrap_or(0),
        i32::try_from(i / 6).unwrap_or(0),
    );
    let x = if c < 3 { 165 + 56 * c } else { 185 + 56 * c };
    win((339 + x, 51 + 73 + 56 * r, 47, 47))
}

/// Memory slots in the row (the HUD's command row has as many).
const MEMORY_COUNT: usize = 10;
/// The spell book's slots on one page (2 x 12; the engine's record for tab 9, `0x009C5FE0`).
const BOOK_COUNT: usize = 24;
/// The plan slots of one row of the plans page (the engine's records for the tabs
/// `race base + 0x1A` and `+ 0x20` each ask for eight, `0x009C61A0`).
const PLAN_COUNT: usize = 8;

/// The HUD command slot under a canvas position (the spell bar, outside the window), for a
/// spell dropped on it.
fn command_slot_at(x: i32, y: i32) -> Option<usize> {
    use crate::hud::{
        BOTTOM_Y, BUTTON_ROW_Y, COMMAND_COUNT, COMMAND_PITCH, COMMAND_SIZE, COMMAND_X0,
    };
    let size = i32::try_from(COMMAND_SIZE).unwrap_or(46);
    let top = BOTTOM_Y + BUTTON_ROW_Y;
    (0..COMMAND_COUNT).find(|i| {
        let left = COMMAND_X0 + COMMAND_PITCH * i32::try_from(*i).unwrap_or(0);
        x >= left && x < left + size && y >= top && y < top + size
    })
}

/// A memory slot (0..10) of the spell book page, canvas pixels.
pub fn memory_area(i: usize) -> Area {
    win((
        339 + 14 + 53 * i32::try_from(i).unwrap_or(0),
        51 + 9,
        43,
        43,
    ))
}

/// How many memory places a summoned hero has (the rest are blocked, `0x009B2EC0`).
pub const HERO_MEMORY_SLOTS: usize = 3;

/// A plan slot (0..8) of the buildings (`row` 0) or units (`row` 1).
fn plan_area(i: usize, row: usize) -> Area {
    win((
        361 + 64 * i32::try_from(i).unwrap_or(0),
        if row == 0 { 93 } else { 267 },
        58,
        58,
    ))
}

/// Cell `i` (0..8) of the plans page's race board: row 0 the building plans, row 1 the units'.
pub fn plan_board_area(i: usize, row: usize) -> Area {
    plan_area(i, row)
}

/// The character buttons of the equipment and character info pages (avatar + five heroes).
pub const CHARACTER_BUTTONS: usize = 6;

/// `inset` canvas pixels of a button `size` wide, as pixels of a surface `px` wide.
fn p_scale_x(inset: i32, size: u32, px: u32) -> i32 {
    let size = i64::from(size.max(1));
    i32::try_from(i64::from(inset) * i64::from(px) / size).unwrap_or(0)
}

/// Character button `i` (0 the avatar), canvas pixels.
pub fn character_button_area(i: usize) -> Area {
    hero_btn(i)
}

fn hero_btn(i: usize) -> Area {
    win((
        HERO_BTN.0,
        HERO_BTN.1 + HERO_STEP * i32::try_from(i).unwrap_or(0),
        38,
        38,
    ))
}

/// Whether a character whose creature has `equip_mode` can never fill the worn slot (0 helm,
/// 1 right weapon, 2 chest, 3 left weapon, 4 ring, 5 legs, 6 ring): the slots 0x009C5350 loads
/// the `_red` ground for (UI-01-39).
pub fn slot_refused(equip_mode: u8, slot: u8) -> bool {
    match equip_mode {
        3 => true,
        2 => matches!(slot, 0 | 2 | 5),
        _ => false,
    }
}

impl CharWindow {
    /// Load the window's art, the item icons and the faces of every height class.
    pub fn build(
        loader: &mut AssetLoader,
        db: Option<&Database>,
        strings: &UiStrings,
        font_indices: &[u8],
    ) -> R<CharWindow> {
        let mut sp = crate::spans::Spans::new(
            "character window",
            &["quest book", "frames", "item pictures", "faces"],
        );
        sp.once();
        let quest = QuestWindow::build(loader)?;
        sp.lap(0);
        let mask_button = crate::skin::AlphaMask::load(loader, "ui_btn_alpha_actionspell");
        let mask_race = crate::skin::AlphaMask::load(loader, "ui_btn_qs_action_alpha");
        // The level bar's trough, read from its frame at the bar's place in it (UI-01-T6b).
        let xp_trough = Skin::load(loader, "ui_cnt_charinfo_xpbar_border")
            .ok()
            .and_then(|frame| {
                let size = frame.size();
                crate::barfill::trough_of_skin(&frame, size, XP_BAR_IN_FRAME)
            });
        let gold = crate::charcreate::trio(loader, "ui_btn_standardgold")?;
        let mut load = |n: &str| Skin::load(loader, n);
        let slot_names = [
            "helm",
            "rightweapon",
            "breast",
            "leftweapon",
            "ring",
            "legs",
            "ring",
        ];
        let doll = |suffix: &str, load: &mut dyn FnMut(&str) -> R<Skin>| -> R<Vec<Skin>> {
            DOLL.iter()
                .map(|(s, _)| {
                    load(&format!(
                        "ui_bgr_equipment_t2_{}{suffix}",
                        slot_names[usize::from(*s)]
                    ))
                })
                .collect()
        };
        let art = Art {
            left: load("ui_cnt_inventory_t1_border")?,
            invalid: load("ui_btn_inv_invalid_item")?,
            equip_frame: load("ui_cnt_equipment_t2_border")?,
            slot_normal: doll("", &mut load)?,
            slot_red: doll("_red", &mut load)?,
            slot_blue: doll("_blue", &mut load)?,
            arrow_left: [
                load("ui_btn_togglearrow_left_default")?,
                load("ui_btn_togglearrow_left_disabled")?,
            ],
            arrow_right: [
                load("ui_btn_togglearrow_right_default")?,
                load("ui_btn_togglearrow_right_disabled")?,
            ],
            sort: load("ui_btn_inv_sort_default")?,
            sort_pressed: load("ui_btn_inv_sort_pressed")?,
            trash: load("ui_btn_inv_delete_default")?,
            hero_back: load("ui_btn_qs_bg_heroavatar_blue")?,
            hero_border_on: load("ui_btn_qs_herorace_border_green")?,
            mask_button,
            mask_race,
            xp_trough,
            hero_border: load("ui_btn_qs_herorace_border")?,
            spell_border: load("ui_cnt_spellbook_t2_border")?,
            spell_slots: load("ui_cnt_spellbook_t2_spellslots_2x12")?,
            plans_border: load("ui_cnt_plans_t2t3_border")?,
            rune_bg: load("ui_cnt_runeboard")?,
            rune_slot_hero: load("ui_item_rune_hero_slot_disabled")?,
            charinfo_border: load("ui_cnt_charinfo_t1t2_border")?,
            xp_border: load("ui_cnt_charinfo_xpbar_border")?,
            xp_bar: load("ui_cnt_charinfo_xpbar_bar")?,
            plus: load("ui_btn_arrowup_gold_small")?,
            minus: load("ui_btn_arrowdown_gold_small")?,
            races: RACES
                .iter()
                .map(|(stem, _)| load(&format!("ui_btn_race_{stem}")))
                .collect::<R<Vec<_>>>()?,
            loot_border: load("ui_cnt_loot_border")?,
            loot_shade: load("ui_cnt_loot_transparency")?,
            loot_cancel: load("ui_btn_round_cancelwindow")?,
            loot_all: load("ui_btn_round_closewindow")?,
            gold,
            bullet_empty: load("ui_btn_minibullet_empty")?,
            bullet_full: load("ui_btn_minibullet_activated")?,
            coins: [
                load("ui_btn_inv_coin_gold_15x15")?,
                load("ui_btn_inv_coin_silver_15x15")?,
                load("ui_btn_inv_coin_copper_15x15")?,
            ],
        };
        sp.lap(1);
        let items = db.map_or_else(ItemArt::default, |db| ItemArt::from_database(db, loader));
        sp.lap(2);
        // One face set per height class of the engine's size table (`text::face_stem`).
        let mut faces = Vec::new();
        for h in [480u32, 600, 768, 1024, 1200, 1440, 2160] {
            if let Ok(set) = FontSet::load(loader, h, font_indices) {
                faces.push((h, set));
            }
        }
        sp.lap(3);
        Ok(CharWindow {
            quest,
            art,
            items,
            faces,
            texts: CharTexts::from_strings(strings),
            strings: strings.clone(),
            left_pages: [0; 6],
            book_page: 0,
            plan_page: 0,
            race: 0,
            picker: Picker::default(),
            held: None,
            carried: None,
            pointer: None,
            dirty: Cell::new(true),
            hero_picture: None,
            char_faces: Vec::new(),
            paint_cache: std::cell::RefCell::new(None),
            cache_paint: std::cell::Cell::new(false),
            carried_drawn: std::cell::Cell::new(None),
            layer_scratch: std::cell::RefCell::new(None),
            frame_cache: std::cell::RefCell::new(None),
            characters: [true, false, false, false, false, false],
            subject: 0,
        })
    }

    /// Set the picture the equipment page draws in its detail view (`None`: leave it empty).
    /// Which character buttons exist and which one the window shows (UI-01-79).
    pub fn set_characters(&mut self, present: [bool; CHARACTER_BUTTONS], subject: usize) {
        if self.characters != present || self.subject != subject {
            self.characters = present;
            self.subject = subject;
            self.dirty.set(true);
        }
    }

    /// The faces of the six character buttons, sized by [`hero_avatar_pixels`].
    pub fn set_character_faces(&mut self, faces: Vec<Option<Surface>>) {
        self.char_faces = faces;
    }

    /// The hero picture as last set ([`hero_pixels_of`]).
    pub fn hero_picture(&self) -> Option<&Surface> {
        self.hero_picture.as_ref()
    }

    /// Replace the hero picture ([`hero_pixels_of`]).
    pub fn set_hero_picture(&mut self, picture: Option<Surface>) {
        self.hero_picture = picture;
        self.dirty.set(true);
    }

    // ----- the quest window's surface, passed through ------------------------------------------

    pub fn page(&self) -> Page {
        self.quest.page()
    }

    pub fn set_page(&mut self, page: Page) {
        self.quest.set_page(page);
        self.held = None;
        // An item riding the mouse goes back where it came from (no move; the sim never saw
        // the pick-up).
        self.carried = None;
    }

    /// The attached item goes back where it came from (the window closed around it).
    pub fn drop_carried(&mut self) {
        self.carried = None;
    }

    /// The item id the pick-up carries, if it carries one (the scenario probe; the same
    /// mapping the cursor's picture uses).
    pub fn carried_item(&self, view: &CharView) -> Option<u16> {
        match self.carried? {
            Held::Entry(i) => self.row_by_index(view, i).map(|r| r.item),
            Held::Worn(s) => view.worn.get(usize::from(s)).copied().filter(|&i| i != 0),
            Held::Board(sf_game::heroes::BoardSlot::Hero(i)) => view
                .runeboard
                .heroes
                .get(usize::from(i).min(4))
                .copied()
                .filter(|&i| i != 0),
            Held::Board(sf_game::heroes::BoardSlot::Worker(i)) => view
                .runeboard
                .workers
                .get(usize::from(i).min(5))
                .copied()
                .filter(|&i| i != 0),
            Held::Book(item) => Some(item),
            Held::Memory(i) => view.memory.get(i).copied().filter(|&i| i != 0),
            Held::Stat(_)
            | Held::Ability(_)
            | Held::Sort
            | Held::Character(_)
            | Held::StatDown(_)
            | Held::AbilityDown(_)
            | Held::Learn(_)
            | Held::NewAbility
            | Held::Train
            | Held::AutoSet
            | Held::PickSchool(_)
            | Held::PickSpec(_) => None,
        }
    }

    /// The plans page's board page index (for the scenario probes, UI-01-39's pager).
    pub fn plan_page(&self) -> usize {
        self.plan_page
    }

    pub fn tab(&self) -> Tab {
        self.quest.tab()
    }

    pub fn set_tab(&mut self, tab: Tab) {
        self.quest.set_tab(tab);
    }

    pub fn chosen(&self) -> Option<u32> {
        self.quest.chosen()
    }

    pub fn choose(&mut self, quest: Option<u32>) {
        self.quest.choose(quest);
    }

    pub fn contains(x: i32, y: i32) -> bool {
        QuestWindow::contains(x, y)
    }

    /// The state the window's picture depends on besides the data (for the frame cache key).
    pub fn state_key(&self) -> (Page, usize, usize, usize, usize, Option<(i32, i32)>, bool) {
        (
            self.quest.page(),
            self.quest.paint_key().1.unwrap_or(0) as usize,
            self.book_page,
            self.plan_page,
            self.race,
            self.pointer,
            self.held.is_some() || self.carried.is_some(),
        )
    }

    fn page_index(&self) -> usize {
        Page::ALL
            .iter()
            .position(|p| *p == self.quest.page())
            .unwrap_or(0)
    }

    /// The quest step whose text the quest page shows under the pointer ([`QuestWindow::hover_step`]).
    pub fn hover_step(&self, data: &QuestbookData, fonts: &FontSet) -> Option<u32> {
        self.quest.hover_step(data, fonts)
    }

    /// A visible line of the quest page's list or detail column ([`QuestWindow::row_area`]).
    pub fn quest_row_area(&self, detail: bool, row: usize, fonts: &FontSet) -> Option<Area> {
        self.quest.row_area(detail, row, fonts)
    }

    /// What the last press holds (the scenario's diagnostic; the variants' names).
    pub fn held_name(&self) -> Option<&'static str> {
        Some(match self.held?.0 {
            Held::Entry(_) => "entry",
            Held::Worn(_) => "worn",
            Held::Stat(_) => "stat",
            Held::Ability(_) => "ability",
            Held::Sort => "sort",
            Held::Character(_) => "character",
            Held::Board(_) => "board",
            Held::Book(_) => "book",
            Held::Memory(_) => "memory",
            Held::StatDown(_) => "stat_down",
            Held::AbilityDown(_) => "ability_down",
            Held::Learn(_) => "learn",
            Held::NewAbility => "new_ability",
            Held::Train => "train",
            Held::AutoSet => "auto_set",
            Held::PickSchool(_) => "pick_school",
            Held::PickSpec(_) => "pick_spec",
        })
    }

    pub fn pointer_move(&mut self, at: Option<(i32, i32)>) {
        self.pointer = at;
        self.quest.pointer_move(at);
        if let Some((_, y)) = at {
            self.quest.drag_to(y);
        }
    }

    pub fn wheel(&mut self, x: i32, y: i32, notches: i32, data: &QuestbookData, fonts: &FontSet) {
        self.quest.wheel(x, y, notches, data, fonts);
    }

    // ----- pointer -------------------------------------------------------------------------------

    fn pager(&self, which: (i32, i32), x: i32, y: i32) -> Option<i32> {
        let l = win((which.0, which.1, 53, 40));
        let r = win((which.0 + 73, which.1, 53, 40));
        if inside(l, x, y) {
            Some(-1)
        } else if inside(r, x, y) {
            Some(1)
        } else {
            None
        }
    }

    /// Whether `(x, y)` is on the arrows that turn the spell book's or the plans' pages. The
    /// item container's own arrows are not among them: they click like any button.
    pub fn turns_page(&self, x: i32, y: i32) -> bool {
        match self.page() {
            Page::Spellbook => self.pager(NAV_MIDDLE, x, y).is_some(),
            Page::Plans => self.pager(NAV_UPPER, x, y).is_some(),
            _ => false,
        }
    }

    fn rows_on<'a>(&self, view: &'a CharView, page: u8) -> &'a [ItemRow] {
        view.pages.get(&page).map_or(&[], Vec::as_slice)
    }

    /// The entry under a canvas position in the container.
    fn entry_at(&self, view: &CharView, x: i32, y: i32) -> Option<usize> {
        let page = left_page(self.page())?;
        let first = self.left_pages[self.page_index()] * PER_PAGE;
        for i in 0..PER_PAGE {
            if inside(cell_area(i), x, y) {
                let slot = u16::try_from(first + i).ok()?;
                return self
                    .rows_on(view, page)
                    .iter()
                    .find(|r| r.slot == slot)
                    .map(|r| r.index);
            }
        }
        None
    }

    /// The container cell under a canvas position as its slot on the page (empty or not).
    fn cell_slot_at(&self, x: i32, y: i32) -> Option<u16> {
        left_page(self.page())?;
        let first = self.left_pages[self.page_index()] * PER_PAGE;
        (0..PER_PAGE)
            .find(|i| inside(cell_area(*i), x, y))
            .and_then(|i| u16::try_from(first + i).ok())
    }

    /// The plan board cell under a canvas position: its row (0 buildings, 1 units) and the slot
    /// it stands for on the board page (the page of eight, `plan_page`).
    fn plan_cell_at(&self, x: i32, y: i32) -> Option<(usize, u16)> {
        (0..2usize).find_map(|row| {
            (0..PLAN_COUNT).find_map(|i| {
                inside(plan_area(i, row), x, y)
                    .then(|| u16::try_from(self.plan_page * PLAN_COUNT + i).ok())
                    .flatten()
                    .map(|slot| (row, slot))
            })
        })
    }

    /// The board page a plans-page row stands on for the shown race.
    fn plan_board_page(&self, row: usize) -> Option<u8> {
        let race = RACES.get(self.race)?.1.checked_sub(1)?;
        Some(if row == 0 { BUILDING_PAGE } else { UNIT_PAGE } + race)
    }

    /// The board plan under a canvas position (a row of a board page, never a scroll).
    fn board_plan_at<'a>(
        &self,
        view: &'a CharView,
        x: i32,
        y: i32,
    ) -> Option<(usize, &'a ItemRow)> {
        let (row, slot) = self.plan_cell_at(x, y)?;
        let page = self.plan_board_page(row)?;
        view.pages
            .get(&page)?
            .iter()
            .find(|r| r.slot == slot)
            .map(|r| (row, r))
    }

    /// The plans-page row (0 buildings, 1 units) whose board holds the bag entry `index`, when
    /// it is a board plan of the shown race (the left grid's scrolls are no board plan).
    fn board_row_of(&self, view: &CharView, index: usize) -> Option<usize> {
        (0..2usize).find(|row| {
            self.plan_board_page(*row)
                .and_then(|page| view.pages.get(&page))
                .is_some_and(|rows| rows.iter().any(|r| r.index == index))
        })
    }

    /// The reorder of a board plan (O5-16): the plan moves to the board slot under the pointer
    /// of its own row, an occupied slot swapping places (the sim's `move_inventory_item`).
    /// `None` on its own slot, on another row or off the board.
    fn plan_reorder(&self, view: &CharView, index: usize, x: i32, y: i32) -> Option<CharEvent> {
        let from = self.board_row_of(view, index)?;
        let (row, slot) = self.plan_cell_at(x, y)?;
        if row != from {
            return None;
        }
        let own = self.row_by_index(view, index)?.slot;
        (own != slot).then_some(CharEvent::MoveItem { index, slot })
    }

    /// The extended tooltip `id` as a tip.
    fn ext(&self, id: u16) -> Option<crate::tooltip::Tip> {
        self.strings.ext_tip(id)
    }

    /// The tooltip of what is under the pointer in the window: an item (name and stat table with
    /// the difference to the worn one, `crate::itemtip`, under the original's sentence), a spell (`crate::spelltip`), or else the control or area under it with the
    /// extended tooltip the original gives it (`crate::tipdata::window`, UI-01-44).
    pub fn hover_tip(&self, view: &CharView) -> Option<crate::tooltip::Tip> {
        let (x, y) = self.pointer?;
        if !Self::contains(x, y) || self.held.is_some() {
            return None;
        }
        let page = self.page();
        let row_tip = |i: usize| {
            self.row_by_index(view, i)
                .map(|r| self.row_tip(view, r, page))
        };
        let item_tip = match page {
            Page::Equipment => {
                let worn = DOLL.iter().find_map(|(slot, _)| {
                    let at = usize::from(*slot);
                    let item = *view.worn.get(at)?;
                    (item != 0 && doll_area(*slot).is_some_and(|a| inside(a, x, y))).then_some(at)
                });
                match worn {
                    Some(at) => {
                        let name = view.worn_names.get(at).cloned().unwrap_or_default();
                        Some(match view.worn_stats.get(at).and_then(Option::as_ref) {
                            Some(stats) => {
                                crate::itemtip::tip(&name, stats, None, &self.tip_words())
                            }
                            None => crate::tooltip::Tip::new(name, ""),
                        })
                    }
                    None => self.entry_at(view, x, y).and_then(row_tip),
                }
            }
            Page::Spellbook => (0..MEMORY_COUNT)
                .find(|i| inside(memory_area(*i), x, y))
                .and_then(|i| {
                    let item = *view.memory.get(i)?;
                    view.pages
                        .get(&SPELL_PAGE)?
                        .iter()
                        .find(|r| r.item == item)
                        .map(|r| self.book_tip(r, tipdata::window::MEMORY_USED))
                })
                .or_else(|| {
                    (0..BOOK_COUNT)
                        .find(|i| inside(book_area(*i), x, y))
                        .and_then(|i| {
                            let slot = u16::try_from(self.book_page * BOOK_COUNT + i).ok()?;
                            view.pages
                                .get(&SPELL_PAGE)?
                                .iter()
                                .find(|r| r.slot == slot)
                                .map(|r| {
                                    // 0x009C2A10: the veiled spell says why.
                                    let id = if r.usable {
                                        tipdata::window::BOOK_SPELL
                                    } else {
                                        tipdata::window::BOOK_SPELL_UNUSABLE
                                    };
                                    self.book_tip(r, id)
                                })
                        })
                })
                .or_else(|| self.entry_at(view, x, y).and_then(row_tip)),
            Page::Runeboard | Page::CharInfo | Page::Plans | Page::Questbook => {
                self.entry_at(view, x, y).and_then(row_tip)
            }
        };
        item_tip
            .or_else(|| self.plan_item_tip(view, x, y))
            .or_else(|| self.control_tip(view, x, y))
            .filter(|t| !t.is_empty())
    }

    /// A spell of the spell book page: the spell's own tooltip, then what can be done with it
    /// there (0x009C2A10).
    fn book_tip(&self, row: &ItemRow, place: u16) -> crate::tooltip::Tip {
        let mut tip = row
            .tip
            .clone()
            .unwrap_or_else(|| crate::tooltip::Tip::new(row.name.clone(), ""));
        let text = self.strings.ext_tooltip(place).map_or("", |(_, b)| b);
        if !text.is_empty() {
            if !tip.body.is_empty() {
                tip.body.push('\n');
            }
            tip.body.push_str(text);
        }
        tip
    }

    /// The plan or the free board slot under the pointer on the plans page.
    fn plan_item_tip(&self, view: &CharView, x: i32, y: i32) -> Option<crate::tooltip::Tip> {
        use tipdata::window as w;
        if self.page() != Page::Plans {
            return None;
        }
        let race_idx = RACES.get(self.race)?.1.checked_sub(1)?;
        for (row, base, item_ext, empty_ext) in [
            (
                0usize,
                BUILDING_PAGE,
                w::BUILDING_PLAN,
                w::BUILDING_BOARD_EMPTY,
            ),
            (1usize, UNIT_PAGE, w::UNIT_PLAN, w::UNIT_BOARD_EMPTY),
        ] {
            for i in 0..PLAN_COUNT {
                if !inside(plan_area(i, row), x, y) {
                    continue;
                }
                let slot = u16::try_from(self.plan_page * PLAN_COUNT + i).ok()?;
                let found = view
                    .pages
                    .get(&(base + race_idx))
                    .and_then(|rows| rows.iter().find(|r| r.slot == slot));
                return match found {
                    Some(r) => {
                        // The plan's own tooltip (G5-NEW-1): the row carries the one the app
                        // built from the world's tables (name, level, stat rows, cost, the
                        // buildings it needs, the description); the window's generic board text
                        // only stands in for a row the app gave none.
                        r.tip.clone().or_else(|| {
                            let body = self.ext(item_ext).map(|t| t.body).unwrap_or_default();
                            Some(crate::tooltip::Tip::new(r.name.clone(), body))
                        })
                    }
                    None => self.ext(empty_ext),
                };
            }
        }
        None
    }

    /// The tooltip of a control or area of the window (no item under the pointer).
    fn control_tip(&self, view: &CharView, x: i32, y: i32) -> Option<crate::tooltip::Tip> {
        use tipdata::window as w;
        let page = self.page();
        let ext = |id: u16| self.ext(id);
        // A control with a short hint (a UI string) over its extended tooltip.
        let hinted = |id: u16, hint: u16| {
            let mut tip = self.ext(id).unwrap_or_default();
            if let Some(h) = self.strings.resolve(hint) {
                tip.title = h.to_string();
            }
            Some(tip)
        };
        if inside(CLOSE_AREA, x, y) {
            return hinted(w::CLOSE, 0x113b);
        }
        for p in Page::ALL {
            if inside(toggle_area(p), x, y) {
                return ext(w::toggle(p));
            }
        }
        if inside(win(TRASH), x, y) {
            // On the quest page the same button deletes the chosen quest. The table has 0x1155
            // "Delete Quest" (the lane's word; no code reference was found for it), while the
            // inventory's own tip body 0x0C is the item-destroy sentence. Show the quest word
            // alone there, so the item text does not sit under it (UIG-10).
            if page == Page::Questbook {
                let mut tip = crate::tooltip::Tip::default();
                if let Some(h) = self.strings.resolve(0x1155) {
                    tip.title = h.to_string();
                }
                return Some(tip);
            }
            return hinted(w::TRASH, 0x1147);
        }
        if left_page(page).is_some() && inside(win(SORT), x, y) {
            return hinted(0, 0x1bf1);
        }
        if page == Page::Questbook {
            let [active, solved] = crate::questbook::tab_areas();
            for (area, tab) in [(active, Tab::Active), (solved, Tab::Solved)] {
                if inside(area, x, y) {
                    let (ext, hint) = crate::questbook::tab_tip(tab);
                    return hinted(ext, hint);
                }
            }
        }
        if page == Page::Plans {
            if let Some(i) = (0..RACES.len()).find(|i| inside(hero_btn(*i), x, y)) {
                return ext(*w::PLAN_RACES.get(i)?);
            }
        } else if matches!(page, Page::Equipment | Page::CharInfo) {
            let shown = |i: &usize| self.characters.get(*i).copied().unwrap_or(*i == 0);
            if let Some(i) = (0..CHARACTER_BUTTONS).find(|i| shown(i) && inside(hero_btn(*i), x, y))
            {
                return ext(match (page, i) {
                    (Page::Equipment, 0) => w::INVENTORY_AVATAR,
                    (Page::Equipment, _) => w::INVENTORY_HERO,
                    (_, 0) => w::SELECT_AVATAR,
                    _ => w::SELECT_HERO,
                });
            }
        }
        if left_page(page).is_some() {
            if self.pager(NAV_LEFT, x, y).is_some() {
                return w::container_pager(page).and_then(ext);
            }
            if inside(win(LEFT), x, y) {
                return w::container(page).and_then(ext);
            }
        }
        match page {
            Page::Equipment => DOLL
                .iter()
                .find(|(slot, _)| doll_area(*slot).is_some_and(|a| inside(a, x, y)))
                .and_then(|(slot, _)| {
                    // 0x009BD9B0: a two-handed weapon closes the left hand, a robe the legs.
                    let worn = |at: usize| view.worn_stats.get(at).and_then(Option::as_ref);
                    let id = match *slot {
                        3 if worn(1).is_some_and(|s| s.two_handed) => w::HAND_CLOSED,
                        5 if worn(2).is_some_and(|s| s.robe) => w::LEGS_COVERED,
                        s => *w::DOLL_SLOTS.get(usize::from(s))?,
                    };
                    ext(id)
                }),
            Page::Spellbook => {
                if self.pager(NAV_MIDDLE, x, y).is_some() {
                    return ext(w::BOOK_PAGER);
                }
                if let Some(i) = (0..MEMORY_COUNT).find(|i| inside(memory_area(*i), x, y)) {
                    if view.hero_memory && i >= HERO_MEMORY_SLOTS {
                        return ext(w::MEMORY_DISABLED);
                    }
                    return ext(if view.memory.get(i).is_some_and(|m| *m != 0) {
                        w::MEMORY_USED
                    } else {
                        w::MEMORY_FREE
                    });
                }
                (0..BOOK_COUNT)
                    .any(|i| inside(book_area(i), x, y))
                    .then(|| ext(w::BOOK_EMPTY))
                    .flatten()
            }
            Page::Plans => self.pager(NAV_UPPER, x, y).and_then(|_| ext(w::PLAN_PAGER)),
            Page::Runeboard => {
                let place = rune_slot_at(x, y)?;
                let placed = match place {
                    sf_game::heroes::BoardSlot::Hero(i) => {
                        view.runeboard.heroes.get(usize::from(i))
                    }
                    sf_game::heroes::BoardSlot::Worker(i) => {
                        view.runeboard.workers.get(usize::from(i))
                    }
                }
                .copied()
                .filter(|item| *item != 0);
                // A place that holds a rune tells about the rune (O3-2); an empty one says what
                // may be put there.
                if let Some(tip) = placed.and_then(|item| view.rune_tips.get(&item)) {
                    return Some(tip.clone());
                }
                match place {
                    sf_game::heroes::BoardSlot::Hero(i)
                        if usize::from(i) >= view.runeboard.open =>
                    {
                        ext(w::RUNE_SHAFT_LOCKED)
                    }
                    sf_game::heroes::BoardSlot::Hero(_) => ext(w::RUNE_HERO_SLOT),
                    sf_game::heroes::BoardSlot::Worker(i) => {
                        ext(*w::RUNE_RACE_SLOTS.get(usize::from(i))?)
                    }
                }
            }
            Page::CharInfo => self.sheet_tip(view, x, y),
            Page::Questbook => None,
        }
    }

    /// The tooltip of a part of the character sheet (the page `CUiCStats` and its siblings).
    fn sheet_tip(&self, view: &CharView, x: i32, y: i32) -> Option<crate::tooltip::Tip> {
        use tipdata::window as w;
        let ext = |id: u16| self.ext(id);
        if let Some(tip) = self.picker_tip(view, x, y) {
            return Some(tip);
        }
        if view.stat_points > 0 && !view.autoset_only {
            for stat in 0..7 {
                if inside(stat_plus(stat), x, y) {
                    return ext(w::STAT_ARROWS);
                }
            }
        }
        if view.ability_points > 0 && !view.autoset_only && !tutorial_ability_limit(view) {
            for n in 0..listed_ability_lines(view) {
                if !view.abilities.get(n).is_some_and(|a| a.blocked)
                    && inside(ability_plus(n), x, y)
                {
                    return ext(w::ABILITY_ARROWS);
                }
            }
        }
        for n in 0..view.abilities.len() {
            if view
                .abilities
                .get(n)
                .is_some_and(|a| a.lowerable && inside(ability_minus(n), x, y))
            {
                return ext(w::ABILITY_ARROWS);
            }
        }
        // The head line: armour, life and mana in thirds of its span (draft areas).
        let head = win((150, 62, 380, 18));
        if inside(head, x, y) {
            let third = (x - head.0) * 3 / i32::try_from(head.2).unwrap_or(1);
            let (id, text) = match third {
                0 => (w::ARMOUR, format!("{}: {}", self.texts.armour, view.armor)),
                1 => (
                    w::LIFE,
                    format!("{}: {}/{}", self.texts.life, view.life.0, view.life.1),
                ),
                _ => (
                    w::MANA,
                    format!("{}: {}/{}", self.texts.mana, view.mana.0, view.mana.1),
                ),
            };
            return ext(id).map(|t| crate::tooltip::Tip::new(text, t.body));
        }
        let col = |a: i32, b: i32| x >= WINDOW_POS.0 + a && x < WINDOW_POS.0 + b;
        let row_y = |y0: i32, n: i32| {
            let top = WINDOW_POS.1 + y0 + ROW_PITCH * n;
            y >= top && y < top + ROW_PITCH
        };
        // Column headings and the points still to spend.
        if row_y(97, 0) {
            if col(103, 260) {
                return ext(w::HEAD_ABILITIES);
            }
            if view.stat_points > 0 && col(326, 470) {
                return ext(w::STAT_POINTS);
            }
            if col(482, 550) {
                return ext(w::COL_BASE);
            }
            if col(558, 640) {
                return ext(w::COL_CURRENT);
            }
        }
        if view.ability_points > 0 && row_y(110, 0) && col(103, 260) {
            return ext(w::ABILITY_POINTS);
        }
        // The abilities.
        if col(103, 300) {
            for (n, a) in view.abilities.iter().enumerate() {
                if row_y(124, i32::try_from(n).unwrap_or(0)) {
                    return self.ability_tip(view, a);
                }
            }
        }
        // The three blocks: a heading row, then one row per value.
        if col(326, 610) {
            let blocks: [(i32, u16, &[u16]); 3] = [
                (110, w::HEAD_STATS, &w::STATS),
                (227, w::HEAD_RESIST, &w::RESISTS),
                (304, w::HEAD_SPEED, &w::SPEEDS),
            ];
            for (y0, head_id, ids) in blocks {
                if row_y(y0, 0) {
                    return ext(head_id);
                }
                for (n, id) in ids.iter().enumerate() {
                    if row_y(y0 + ROW_PITCH, i32::try_from(n).unwrap_or(0)) {
                        return self.stat_tip(view, y0, n, *id);
                    }
                }
            }
        }
        if inside(win((662, 343, 198, 30)), x, y) {
            let (done, span) = view.xp;
            let mut tip = ext(w::LEVEL_BAR)?;
            tip.title = format!("{} {}", self.texts.level, view.level);
            tip.body = format!("{}\n{done} / {span}", tip.body);
            return Some(tip);
        }
        None
    }

    /// An ability line's tooltip as 0x009A95D0 writes it: a school is its name, what it does,
    /// then what its next level asks for (the cap's hero level, or the attributes, a short one
    /// red); a specialisation is "school - name", whether its school lets it rise, then what it
    /// does. With no point left the extended tooltips say so. The picker's rows (0x009AA960,
    /// 0x009AAB70) have no such lines.
    fn ability_tip(&self, view: &CharView, a: &AbilityLine) -> Option<crate::tooltip::Tip> {
        use crate::tooltip::{Fact, StatRow};
        let mut tip = self.ext(tipdata::window::ability(a.ability.0, a.ability.1)?)?;
        tip.title = if a.sub {
            format!("{} - {}", a.school, a.name)
        } else {
            a.name.clone()
        };
        let word = |id: u16| self.strings.resolve(id).unwrap_or_default().to_string();
        let mut lines = Vec::new();
        if let Some(ask) = &a.ask {
            if a.sub {
                let id = if ask.school_leads { 0x1186 } else { 0x1187 };
                lines.push(Fact::gold("", word(id).replace("%s", &a.school)));
            } else if a.points >= 20 {
                lines.push(Fact::gold("", word(0x1184)));
            } else if let Some(level) = ask.next_cap_level {
                let level = format!("{} {level}", word(0x117c));
                lines.push(Fact::gold("", word(0x117d).replace("%s", &level)));
            } else if !ask.attributes.is_empty() {
                let mut runs = vec![(format!("{} ", word(0x1183)), false)];
                for (i, (id, need, have)) in ask.attributes.iter().enumerate() {
                    if i > 0 {
                        runs.push((format!(" {} ", word(0x1182)), false));
                    }
                    let name = sf_game::experience::ABILITY_ATTRIBUTES
                        .iter()
                        .position(|a| a == id)
                        .and_then(|n| self.texts.stat_names.get(n))
                        .cloned()
                        .unwrap_or_default();
                    runs.push((format!("{name} "), false));
                    runs.push((need.to_string(), have < need));
                }
                lines.push(Fact {
                    runs,
                    ..Fact::default()
                });
            }
            if view.ability_points == 0 && self.strings.extended_tooltips() {
                lines.push(Fact::gold("", word(0x1185)));
            }
        }
        if a.sub {
            tip.facts = lines;
        } else {
            tip.rows = lines.into_iter().map(StatRow::flow).collect();
        }
        Some(tip)
    }

    /// The tooltip of a school or specialisation box of the open new-ability picker.
    fn picker_tip(&self, view: &CharView, x: i32, y: i32) -> Option<crate::tooltip::Tip> {
        if !(self.picker.open && view.learn_open) {
            return None;
        }
        let school = (0..7usize).find(|k| inside(pick_school_area(*k), x, y));
        let line = match school {
            Some(k) => view
                .learnable
                .iter()
                .find(|a| usize::from(a.ability.0) == k + 1 && a.ability.1 == 0)?,
            None => picker_specs(view, self.picker.school)
                .into_iter()
                .enumerate()
                .find(|(k, _)| inside(pick_spec_area(*k), x, y))
                .map(|(_, a)| a)?,
        };
        let plain = AbilityLine {
            ask: None,
            ..line.clone()
        };
        self.ability_tip(view, &plain)
    }

    /// One stat row's tooltip: the name with its current value, then the description.
    fn stat_tip(
        &self,
        view: &CharView,
        block_y: i32,
        n: usize,
        id: u16,
    ) -> Option<crate::tooltip::Tip> {
        let (name, line) = match block_y {
            110 => (self.texts.stat_names.get(n)?, view.stats.get(n)?),
            227 => (self.texts.resist_names.get(n)?, view.resist.get(n)?),
            _ => (self.texts.speed_names.get(n)?, view.speed.get(n)?),
        };
        let mut tip = self.ext(id)?;
        tip.title = format!("{name}: {}", line.current);
        tip.body = tip
            .body
            .replace("%i%%", &line.current.to_string())
            .replace("%i", &line.current.to_string());
        Some(tip)
    }

    /// The word for a hero level (the requirement lines of the item tooltips use it).
    pub fn level_word(&self) -> &str {
        &self.texts.level
    }

    /// The window's own words for the stat table.
    pub fn tip_words(&self) -> TipWords {
        let t = &self.texts;
        let word = |id: u16, fallback: &str| {
            self.strings
                .resolve(id)
                .map_or_else(|| fallback.to_string(), str::to_string)
        };
        TipWords {
            conditions: word(0x11b1, "Conditions"),
            and: word(0x1bfd, "and"),
            or: word(0x1994, "or"),
            damage: word(0x11b3, "Damage"),
            range: word(0x11b4, "Range"),
            weapon_speed: word(0x11b5, "Speed"),
            effect: word(0x1996, "Effect"),
            set: word(0x1c84, "Part of the set:"),
            armour: t.armour.clone(),
            life: t.life.clone(),
            mana: t.mana.clone(),
            stats: t.stat_names.clone(),
            resist: t.resist_names.clone(),
            speed: t.speed_names.clone(),
        }
    }

    /// The tooltip of a container entry. The compare rule (draft): a piece of equipment is held
    /// against the item worn in the first of its slots that has one.
    fn row_tip(&self, view: &CharView, row: &ItemRow, page: Page) -> crate::tooltip::Tip {
        // What the original says of an item cell by its page (0x009BEE50, UI-01-365): runes and
        // plans carry their sentence already, a spell scroll gets it under its spell's text.
        if page == Page::Spellbook {
            if let Some(id) = tipdata::window::item(page) {
                return self.book_tip(row, id);
            }
        }
        if let Some(tip) = &row.tip {
            return tip.clone();
        }
        // Only the equipment page asks whether the character can wear it.
        let id = if row.usable || page != Page::Equipment {
            tipdata::window::item(page)
        } else {
            Some(tipdata::window::UNUSABLE_ITEM)
        };
        let body = id
            .and_then(|i| self.ext(i))
            .map(|t| t.body)
            .unwrap_or_default();
        let Some(stats) = &row.stats else {
            return crate::tooltip::Tip::new(row.name.clone(), body);
        };
        let worn = row.wear.iter().find_map(|s| {
            view.worn_stats
                .get(usize::from(*s))
                .and_then(Option::as_ref)
        });
        let mut tip = crate::itemtip::tip(&row.name, stats, worn, &self.tip_words());
        tip.body = body;
        tip
    }

    fn row_by_index<'a>(&self, view: &'a CharView, index: usize) -> Option<&'a ItemRow> {
        view.pages.values().flatten().find(|r| r.index == index)
    }

    /// A press. Frame, toggles, close and the quest page are the quest window's; the
    /// container's pager, the trash and the items start a pick-up.
    pub fn press(
        &mut self,
        x: i32,
        y: i32,
        view: &CharView,
        data: &QuestbookData,
        fonts: &FontSet,
    ) -> WindowClick {
        self.dirty.set(true);
        if self.picker.open && !view.learn_open {
            self.picker = Picker::default();
        }
        let result = self.quest.click(x, y, data, fonts);
        if result != WindowClick::Inside {
            return result;
        }
        // While an item rides the mouse its drop click is decided at the release; the
        // window's other controls still act (the item stays attached). Nothing new attaches.
        self.held = None;
        let page = self.page();
        let idx = self.page_index();
        if left_page(page).is_some() {
            if let Some(d) = self.pager(NAV_LEFT, x, y) {
                let max = self.page_count(view);
                let cur = self.left_pages[idx];
                self.left_pages[idx] = if d < 0 {
                    cur.saturating_sub(1)
                } else {
                    (cur + 1).min(max.saturating_sub(1))
                };
                return WindowClick::Inside;
            }
            if inside(win(SORT), x, y) {
                self.held = Some((Held::Sort, (x, y)));
                return WindowClick::Inside;
            }
            if self.carried.is_none() {
                if let Some(entry) = self.entry_at(view, x, y) {
                    self.held = Some((Held::Entry(entry), (x, y)));
                    return WindowClick::Inside;
                }
            }
        }
        if matches!(page, Page::Equipment | Page::CharInfo) {
            if let Some(i) = (0..CHARACTER_BUTTONS).find(|i| {
                self.characters.get(*i).copied().unwrap_or(*i == 0) && inside(hero_btn(*i), x, y)
            }) {
                self.held = Some((Held::Character(i), (x, y)));
                return WindowClick::Inside;
            }
        }
        match page {
            Page::Equipment => {
                for (slot, _) in DOLL {
                    if self.carried.is_none()
                        && doll_area(slot).is_some_and(|a| inside(a, x, y))
                        && view.worn[usize::from(slot)] != 0
                    {
                        self.held = Some((Held::Worn(slot), (x, y)));
                    }
                }
            }
            Page::Spellbook => {
                if let Some(i) = (0..MEMORY_COUNT).find(|i| inside(memory_area(*i), x, y)) {
                    if self.carried.is_none() && view.memory.get(i).is_some_and(|m| *m != 0) {
                        self.held = Some((Held::Memory(i), (x, y)));
                    }
                }
                if let Some(row) = (0..BOOK_COUNT).find_map(|i| {
                    let slot = u16::try_from(self.book_page * BOOK_COUNT + i).ok()?;
                    inside(book_area(i), x, y)
                        .then(|| {
                            self.rows_on(view, SPELL_PAGE)
                                .iter()
                                .find(|r| r.slot == slot)
                        })
                        .flatten()
                }) {
                    if self.carried.is_none() {
                        self.held = Some((Held::Book(row.item), (x, y)));
                    }
                }
                if let Some(d) = self.pager(NAV_MIDDLE, x, y) {
                    let max = view.pages.get(&SPELL_PAGE).map_or(1, |r| {
                        r.iter()
                            .map(|r| usize::from(r.slot) / BOOK_COUNT + 1)
                            .max()
                            .unwrap_or(1)
                    });
                    self.book_page = if d < 0 {
                        self.book_page.saturating_sub(1)
                    } else {
                        (self.book_page + 1).min(max - 1)
                    };
                }
            }
            Page::CharInfo => {
                let picking = self.picker.open && view.learn_open;
                let held = if picking {
                    None
                } else {
                    plus_at(view, x, y).or_else(|| minus_at(view, x, y))
                };
                let held = held.or_else(|| self.picker_at(view, x, y)).or_else(|| {
                    // The auto-set button (0x009AA210): a click while it is shown.
                    (inside(win(AUTO_SET_BTN), x, y) && auto_set_shown(view))
                        .then_some(Held::AutoSet)
                });
                if let Some(held) = held {
                    self.held = Some((held, (x, y)));
                }
            }
            Page::Runeboard => {
                let filled = |slot| match slot {
                    sf_game::heroes::BoardSlot::Hero(i) => view.runeboard.heroes[usize::from(i)],
                    sf_game::heroes::BoardSlot::Worker(i) => view.runeboard.workers[usize::from(i)],
                };
                if let Some(slot) = rune_slot_at(x, y).filter(|s| filled(*s) != 0) {
                    if self.carried.is_none() {
                        self.held = Some((Held::Board(slot), (x, y)));
                    }
                }
            }
            Page::Plans => {
                if let Some(d) = self.pager(NAV_UPPER, x, y) {
                    self.plan_page = if d < 0 {
                        self.plan_page.saturating_sub(1)
                    } else {
                        let page = BUILDING_PAGE + RACES[self.race].1 - 1;
                        let pages = view.pages.get(&page).map_or(1, |r| {
                            r.iter()
                                .map(|r| usize::from(r.slot) / 8 + 1)
                                .max()
                                .unwrap_or(1)
                        });
                        (self.plan_page + 1).min(pages - 1)
                    };
                }
                for i in 0..RACES.len() {
                    if inside(hero_btn(i), x, y) {
                        self.race = i;
                        self.plan_page = 0;
                    }
                }
                // A board plan starts the pick-up that reorders the board (O5-16).
                if self.carried.is_none() && self.held.is_none() {
                    if let Some((_, r)) = self.board_plan_at(view, x, y) {
                        self.held = Some((Held::Entry(r.index), (x, y)));
                    }
                }
            }
            _ => {}
        }
        WindowClick::Inside
    }

    /// The picker's control under a point: the toggle (while a point and a slot are free), then,
    /// while it is open, the train button and the school and specialisation boxes.
    fn picker_at(&self, view: &CharView, x: i32, y: i32) -> Option<Held> {
        if !view.learn_open && !self.picker.open {
            return None;
        }
        if inside(win(NEW_ABILITY_BTN), x, y) {
            return Some(Held::NewAbility);
        }
        if !(self.picker.open && view.learn_open) {
            return None;
        }
        if inside(win(TRAIN_BTN), x, y) && self.train_target(view).is_some() {
            return Some(Held::Train);
        }
        for (k, (school, _, live)) in picker_schools(view).into_iter().enumerate() {
            if live && inside(pick_school_area(k), x, y) {
                return Some(Held::PickSchool(school));
            }
        }
        for (k, a) in picker_specs(view, self.picker.school)
            .into_iter()
            .enumerate()
        {
            if !a.blocked && !a.owned && inside(pick_spec_area(k), x, y) {
                return Some(Held::PickSpec(a.ability.1));
            }
        }
        None
    }

    /// The line the train button learns: the picked specialisation, or the school itself when
    /// none is picked (the engine's train handler reads `-1` as the school line, 0x009AA640);
    /// it must be a line the hero can learn now.
    fn train_target(&self, view: &CharView) -> Option<(u8, u8)> {
        let school = self.picker.school?;
        let spec = self.picker.spec.unwrap_or(0);
        view.learnable
            .iter()
            .find(|a| a.ability == (school, spec) && !a.owned && !a.blocked)
            .map(|a| a.ability)
    }

    /// The rows and buttons the picker draws, with their canvas areas (for the harness): the
    /// seven schools, the picked school's specialisations and the two buttons. Empty while the
    /// picker is closed.
    pub fn picker_rows(&self, view: &CharView) -> Vec<(String, Area)> {
        if !self.picker.open || !view.learn_open {
            return Vec::new();
        }
        let mut rows: Vec<(String, Area)> = picker_schools(view)
            .into_iter()
            .enumerate()
            .map(|(k, (_, name, _))| (name, pick_school_area(k)))
            .collect();
        rows.extend(
            picker_specs(view, self.picker.school)
                .into_iter()
                .enumerate()
                .map(|(k, a)| (a.name.clone(), pick_spec_area(k))),
        );
        rows.push((self.texts.new_ability.clone(), win(NEW_ABILITY_BTN)));
        rows.push((self.texts.train_ability.clone(), win(TRAIN_BTN)));
        rows
    }

    /// The picker's open state and picks (for the harness).
    pub fn picker_state(&self) -> (bool, Option<u8>, Option<u8>) {
        (self.picker.open, self.picker.school, self.picker.spec)
    }

    fn page_count(&self, view: &CharView) -> usize {
        left_page(self.page()).map_or(1, |p| {
            self.rows_on(view, p)
                .iter()
                .map(|r| usize::from(r.slot) / PER_PAGE + 1)
                .max()
                .unwrap_or(1)
        })
    }

    /// A release: the pick-up model (UI-01, the engine's `<>DragMouseSlot`). The first left
    /// click on an item **attaches** it to the mouse (the click's release keeps the pick-up,
    /// it does not apply it); the second left click drops it into the target under the
    /// pointer, or takes it back where it came from when that is the target, or leaves it
    /// attached when the click lands on nothing. A drag from the press straight onto a target
    /// still applies the move at the release. The right button does what the left click did
    /// before the pick-up model: the direct action ([`CharWindow::right_click`]).
    pub fn release(&mut self, x: i32, y: i32, view: &CharView) -> Option<CharEvent> {
        self.dirty.set(true);
        // A scroll bar's thumb that was dragged ends here (the release selects nothing).
        self.quest.pointer_up();
        // The item riding the mouse drops on an item area (or leaves the window: a spell
        // dropped out of it is forgotten); a click on a control acts and keeps the item.
        if self.carried.is_some() && (self.item_area_at(x, y) || !CharWindow::contains(x, y)) {
            let carried = self
                .carried
                .unwrap_or(self.held.map_or(Held::Sort, |(h, _)| h));
            if self.held.is_none() {
                return self.release_carried(x, y, view, carried);
            }
        }
        let (held, from) = self.held.take()?;
        let on_trash = inside(win(TRASH), x, y);
        let moved = (x - from.0).abs() + (y - from.1).abs() > 6;
        match held {
            Held::Entry(index) => {
                if on_trash {
                    return Some(CharEvent::Destroy { index });
                }
                let row = self.row_by_index(view, index)?;
                if self.page() == Page::Runeboard {
                    // A rune of the left grid onto a board place; a click attaches it.
                    let slot = rune_slot_at(x, y);
                    if let Some(slot) = slot {
                        return Some(CharEvent::PlaceRune {
                            item: row.item,
                            slot: Some(slot),
                        });
                    }
                    if !moved {
                        self.attach(held);
                    }
                    return None;
                }
                if self.page() == Page::Plans && self.board_row_of(view, index).is_some() {
                    // A board plan: dropped on a cell of its row it moves there (O5-16); a
                    // click attaches it.
                    if let Some(event) = self.plan_reorder(view, index, x, y) {
                        return Some(event);
                    }
                    if !moved {
                        self.attach(held);
                    }
                    return None;
                }
                if self.page() == Page::Plans {
                    // A scroll of the left grid onto the board learns it; a click attaches it.
                    let on_board = (0..PLAN_COUNT)
                        .any(|i| inside(plan_area(i, 0), x, y) || inside(plan_area(i, 1), x, y));
                    if on_board {
                        return Some(CharEvent::LearnPlan { item: row.item });
                    }
                    if !moved {
                        self.attach(held);
                    }
                    return None;
                }
                if self.page() == Page::Spellbook {
                    // A scroll of the left grid onto the book is learned (the equip command
                    // moves it without a check, ITEM-01-9); a click attaches it.
                    let on_book = (0..BOOK_COUNT).any(|i| inside(book_area(i), x, y))
                        || (0..MEMORY_COUNT).any(|i| inside(memory_area(i), x, y));
                    if on_book {
                        return Some(CharEvent::LearnSpell { index });
                    }
                    if !moved {
                        self.attach(held);
                    }
                    return None;
                }
                if !row.usable || row.wear.is_empty() || self.page() != Page::Equipment {
                    return None;
                }
                if moved {
                    let on_doll = DOLL.iter().map(|d| d.0).find(|s| {
                        doll_area(*s).is_some_and(|a| inside(a, x, y)) && row.wear.contains(s)
                    });
                    if let Some(slot) = on_doll {
                        return Some(CharEvent::Equip { index, slot });
                    }
                    if self.entry_at(view, x, y) != Some(index) {
                        if let Some(slot) = self.cell_slot_at(x, y) {
                            return Some(CharEvent::MoveItem { index, slot });
                        }
                    }
                    return None;
                }
                // A click: the item rides the mouse until its drop click.
                self.attach(held);
                None
            }
            Held::Character(i) => {
                inside(hero_btn(i), x, y).then_some(CharEvent::SelectCharacter(i))
            }
            Held::Sort => {
                // The button is a click, not a drag; releasing on it (or where it was pressed)
                // runs the sort.
                (inside(win(SORT), x, y) || !moved).then_some(CharEvent::SortInventory)
            }
            Held::NewAbility => {
                if inside(win(NEW_ABILITY_BTN), x, y) {
                    self.picker = Picker {
                        open: !self.picker.open,
                        ..Picker::default()
                    };
                }
                None
            }
            Held::Train => {
                if inside(win(TRAIN_BTN), x, y) {
                    if let Some((school, spec)) = self.train_target(view) {
                        self.picker = Picker::default();
                        return Some(CharEvent::LearnAbility { school, spec });
                    }
                }
                None
            }
            Held::AutoSet => (inside(win(AUTO_SET_BTN), x, y) && auto_set_shown(view))
                .then_some(CharEvent::AutoSetPoints),
            Held::PickSchool(school) => {
                if self.picker_at(view, x, y) == Some(held) {
                    self.picker.school = Some(school);
                    // A school pick resets the four specialisation boxes (`0x009AA710`) and
                    // marks the lowest enabled one (`0x009AAB70`), so Train works at once: it
                    // learns that specialisation, or the school line when the school has no
                    // enabled box (not learned yet, all learned, no slot).
                    self.picker.spec = picker_specs(view, Some(school))
                        .into_iter()
                        .find(|a| !a.blocked && !a.owned)
                        .map(|a| a.ability.1);
                }
                None
            }
            Held::PickSpec(spec) => {
                if self.picker_at(view, x, y) == Some(held) {
                    self.picker.spec = Some(spec);
                }
                None
            }
            Held::Stat(_) | Held::Ability(_) | Held::Learn(_) => {
                // A click on the same button (the press already found it).
                (plus_at(view, x, y) == Some(held)).then_some(match held {
                    Held::Stat(stat) => CharEvent::SpendStat { stat },
                    Held::Ability(slot) => CharEvent::SpendAbility { slot },
                    Held::Learn((school, spec)) => CharEvent::LearnAbility { school, spec },
                    _ => return None,
                })
            }
            Held::StatDown(_) | Held::AbilityDown(_) => {
                // A click on the same down arrow (the press already found it).
                (minus_at(view, x, y) == Some(held)).then_some(match held {
                    Held::StatDown(stat) => CharEvent::LowerStat { stat },
                    Held::AbilityDown(slot) => CharEvent::LowerAbility { slot },
                    _ => return None,
                })
            }
            Held::Book(item) => {
                // A known spell onto a memory slot (or the HUD's command row); a click
                // attaches it and the next click memorises it.
                let slot = (0..MEMORY_COUNT)
                    .find(|i| inside(memory_area(*i), x, y))
                    .or_else(|| command_slot_at(x, y));
                if let Some(slot) = slot {
                    return Some(CharEvent::Memorise {
                        item,
                        slot: Some(slot),
                    });
                }
                if !moved {
                    self.attach(held);
                }
                None
            }
            Held::Memory(from) => {
                if !moved {
                    // A click: the spell rides the mouse.
                    self.attach(held);
                    return None;
                }
                let to = (0..MEMORY_COUNT)
                    .find(|i| inside(memory_area(*i), x, y))
                    .or_else(|| command_slot_at(x, y));
                match to {
                    Some(to) if to == from => None,
                    Some(to) => Some(CharEvent::MoveMemory { from, to }),
                    // Dragged out of the row: the spell leaves the memory.
                    None => Some(CharEvent::Forget { slot: from }),
                }
            }
            Held::Board(slot) => {
                // A click attaches the board item; a drag onto the container takes it back, one out
                // of the window is the board's drop (`board_drop`, 0x009C3E70, HERO-01-19).
                if !moved {
                    self.attach(held);
                    return None;
                }
                board_drop(view, slot, x, y)
            }
            Held::Worn(slot) => {
                // A click attaches the worn item; a drag onto the container takes it off.
                if !moved {
                    self.attach(held);
                    return None;
                }
                inside(win(LEFT), x, y).then_some(CharEvent::Unequip { slot })
            }
        }
    }

    /// Keep the pick-up alive after its click: the item is attached to the mouse (the
    /// engine's `<>DragMouseSlot`).
    fn attach(&mut self, held: Held) {
        self.carried = Some(held);
    }

    /// Whether the point is on an area that takes a dropped item: the container, the doll
    /// slots, the trash, the page's own board areas and the spell book's slots.
    fn item_area_at(&self, x: i32, y: i32) -> bool {
        if inside(win(LEFT), x, y) || inside(win(TRASH), x, y) {
            return true;
        }
        if DOLL
            .iter()
            .any(|(slot, _)| doll_area(*slot).is_some_and(|a| inside(a, x, y)))
        {
            return true;
        }
        match self.page() {
            Page::Spellbook => {
                (0..MEMORY_COUNT).any(|i| inside(memory_area(i), x, y))
                    || (0..BOOK_COUNT).any(|i| inside(book_area(i), x, y))
                    || command_slot_at(x, y).is_some()
            }
            Page::Runeboard => rune_slot_at(x, y).is_some(),
            Page::Plans => (0..PLAN_COUNT)
                .any(|i| inside(plan_area(i, 0), x, y) || inside(plan_area(i, 1), x, y)),
            _ => false,
        }
    }

    /// The drop click: the item attached to the mouse goes to the target under the pointer,
    /// back where it came from (no move), or stays attached when the click lands on nothing
    /// that takes it.
    fn release_carried(
        &mut self,
        x: i32,
        y: i32,
        view: &CharView,
        carried: Held,
    ) -> Option<CharEvent> {
        self.carried = None;
        match carried {
            Held::Entry(index) => {
                if inside(win(TRASH), x, y) {
                    return Some(CharEvent::Destroy { index });
                }
                let row = self.row_by_index(view, index)?;
                if self.page() == Page::Runeboard {
                    let slot = rune_slot_at(x, y);
                    if slot.is_some() {
                        return Some(CharEvent::PlaceRune {
                            item: row.item,
                            slot,
                        });
                    }
                } else if self.page() == Page::Plans && self.board_row_of(view, index).is_some() {
                    // A board plan on the board: its row's cell moves it (O5-16); on its own
                    // cell it goes back; anywhere else it stays attached.
                    if let Some(event) = self.plan_reorder(view, index, x, y) {
                        return Some(event);
                    }
                    if self.plan_cell_at(x, y).is_some() {
                        return None;
                    }
                    self.attach(carried);
                    return None;
                } else if self.page() == Page::Plans {
                    if (0..PLAN_COUNT)
                        .any(|i| inside(plan_area(i, 0), x, y) || inside(plan_area(i, 1), x, y))
                    {
                        return Some(CharEvent::LearnPlan { item: row.item });
                    }
                } else if self.page() == Page::Spellbook {
                    if (0..BOOK_COUNT).any(|i| inside(book_area(i), x, y))
                        || (0..MEMORY_COUNT).any(|i| inside(memory_area(i), x, y))
                    {
                        return Some(CharEvent::LearnSpell { index });
                    }
                } else if self.page() == Page::Equipment {
                    if let Some(slot) = DOLL.iter().map(|d| d.0).find(|s| {
                        doll_area(*s).is_some_and(|a| inside(a, x, y)) && row.wear.contains(s)
                    }) {
                        return Some(CharEvent::Equip { index, slot });
                    }
                }
                // On the container cell it came from: back where it was. On another cell of
                // the bag: the item moves there (an occupied cell swaps). Anywhere else it
                // stays attached.
                if self.entry_at(view, x, y) == Some(index) {
                    return None;
                }
                if let Some(slot) = self.cell_slot_at(x, y) {
                    return Some(CharEvent::MoveItem { index, slot });
                }
                self.attach(carried);
                None
            }
            Held::Worn(slot) => {
                if inside(win(LEFT), x, y) {
                    return Some(CharEvent::Unequip { slot });
                }
                if doll_area(slot).is_some_and(|a| inside(a, x, y)) {
                    // Back on its own slot.
                    return None;
                }
                self.attach(carried);
                None
            }
            Held::Book(item) => {
                let slot = (0..MEMORY_COUNT)
                    .find(|i| inside(memory_area(*i), x, y))
                    .or_else(|| command_slot_at(x, y));
                if let Some(slot) = slot {
                    return Some(CharEvent::Memorise {
                        item,
                        slot: Some(slot),
                    });
                }
                if (0..BOOK_COUNT).any(|i| inside(book_area(i), x, y)) {
                    // Back on the book.
                    return None;
                }
                self.attach(carried);
                None
            }
            Held::Memory(from) => {
                let to = (0..MEMORY_COUNT)
                    .find(|i| inside(memory_area(*i), x, y))
                    .or_else(|| command_slot_at(x, y));
                if to == Some(from) {
                    return None;
                }
                if let Some(to) = to {
                    return Some(CharEvent::MoveMemory { from, to });
                }
                if !CharWindow::contains(x, y) {
                    // Dropped outside the window: the spell leaves the memory.
                    return Some(CharEvent::Forget { slot: from });
                }
                self.attach(carried);
                None
            }
            Held::Board(slot) => board_drop(view, slot, x, y),
            // The buttons are not items; they never attach.
            Held::Sort | Held::Character(_) | Held::Stat(_) | Held::Ability(_) | Held::AutoSet => {
                None
            }
            Held::StatDown(_)
            | Held::AbilityDown(_)
            | Held::Learn(_)
            | Held::NewAbility
            | Held::Train
            | Held::PickSchool(_)
            | Held::PickSpec(_) => None,
        }
    }

    /// The right button's release over the window: the direct action the primary click made
    /// before the pick-up model - put an item on (its first slot), take a worn one off,
    /// learn a scroll, memorise a spell, take a rune back. With an item attached to the mouse
    /// it acts on that item; else on what is under the pointer. `None` when nothing is there.
    pub fn right_click(&mut self, x: i32, y: i32, view: &CharView) -> Option<CharEvent> {
        self.dirty.set(true);
        // The item riding the mouse: put it on / take it back directly.
        if let Some(carried) = self.carried.take() {
            return match carried {
                Held::Entry(index) => {
                    let row = self.row_by_index(view, index)?;
                    match self.page() {
                        Page::Runeboard => Some(CharEvent::PlaceRune {
                            item: row.item,
                            slot: None,
                        }),
                        // A board plan has nothing to learn: the right click puts it down.
                        Page::Plans if self.board_row_of(view, index).is_some() => None,
                        Page::Plans => Some(CharEvent::LearnPlan { item: row.item }),
                        Page::Spellbook => Some(CharEvent::LearnSpell { index }),
                        _ => {
                            // The first slot the item fits (the old click's rule).
                            let slot = row
                                .wear
                                .iter()
                                .copied()
                                .find(|s| view.worn.get(usize::from(*s)).copied() == Some(0))
                                .or_else(|| row.wear.first().copied())?;
                            Some(CharEvent::Equip { index, slot })
                        }
                    }
                }
                Held::Worn(slot) => Some(CharEvent::Unequip { slot }),
                Held::Book(item) => Some(CharEvent::Memorise { item, slot: None }),
                Held::Board(slot) => Some(CharEvent::TakeRune { slot }),
                // A memorised spell riding the mouse: the right click puts it away, out of the
                // memory (the drag-out rule, as `release` does outside the row).
                Held::Memory(slot) => Some(CharEvent::Forget { slot }),
                Held::Sort | Held::Character(_) | Held::Stat(_) | Held::Ability(_) => None,
                Held::StatDown(_)
                | Held::AbilityDown(_)
                | Held::Learn(_)
                | Held::NewAbility
                | Held::Train
                | Held::AutoSet
                | Held::PickSchool(_)
                | Held::PickSpec(_) => None,
            };
        }
        let page = self.page();
        // An item of the container under the pointer.
        if let Some(index) = self.entry_at(view, x, y) {
            let row = self.row_by_index(view, index)?;
            return match page {
                Page::Runeboard => Some(CharEvent::PlaceRune {
                    item: row.item,
                    slot: None,
                }),
                Page::Plans => Some(CharEvent::LearnPlan { item: row.item }),
                Page::Spellbook => Some(CharEvent::LearnSpell { index }),
                Page::Equipment => {
                    if !row.usable || row.wear.is_empty() {
                        return None;
                    }
                    let slot = row
                        .wear
                        .iter()
                        .copied()
                        .find(|s| view.worn.get(usize::from(*s)).copied() == Some(0))
                        .or_else(|| row.wear.first().copied())?;
                    Some(CharEvent::Equip { index, slot })
                }
                _ => None,
            };
        }
        // A worn item, a memorised spell, a board rune.
        for (slot, _) in DOLL {
            if doll_area(slot).is_some_and(|a| inside(a, x, y))
                && view.worn.get(usize::from(slot)).copied().unwrap_or(0) != 0
            {
                return Some(CharEvent::Unequip { slot });
            }
        }
        if page == Page::Spellbook {
            if let Some(i) = (0..MEMORY_COUNT).find(|i| inside(memory_area(*i), x, y)) {
                // The memory row's direct action is the same one the equipment doll has: the
                // spell leaves its slot and stays in the book (`forget_spell`, SPELL-01
                // "Memorising"; the owner's row "the spellbar in the inventory lacks the remove
                // action"). Before, this sent a re-memorise of an already memorised spell.
                let item = *view.memory.get(i)?;
                return (item != 0).then_some(CharEvent::Forget { slot: i });
            }
        }
        if page == Page::Runeboard {
            if let Some(slot) = rune_slot_at(x, y) {
                let filled = match slot {
                    sf_game::heroes::BoardSlot::Hero(i) => view
                        .runeboard
                        .heroes
                        .get(usize::from(i))
                        .copied()
                        .unwrap_or(0),
                    sf_game::heroes::BoardSlot::Worker(i) => view
                        .runeboard
                        .workers
                        .get(usize::from(i))
                        .copied()
                        .unwrap_or(0),
                };
                return (filled != 0).then_some(CharEvent::TakeRune { slot });
            }
        }
        None
    }

    /// A click on the loot window with `count` items in it; `None` when the position is not on
    /// the window.
    pub fn loot_click(x: i32, y: i32, count: usize) -> Option<LootClick> {
        if !inside(LOOT_AREA, x, y) {
            return None;
        }
        if inside(LOOT_CANCEL, x, y) {
            return Some(LootClick::Close);
        }
        if inside(LOOT_ALL, x, y) {
            return Some(LootClick::All);
        }
        Some(
            (0..count.min(LOOT_SLOTS))
                .find(|i| inside(loot_slot(*i), x, y))
                .map_or(LootClick::Nothing, LootClick::Take),
        )
    }

    /// The tooltip of what is under the pointer in the loot window: an item (name and stat table)
    /// or the cancel and loot-all buttons (their UI strings, `CUiLoot` Init `0x009CB4D0`).
    pub fn loot_tip(
        &self,
        at: (i32, i32),
        items: &[u16],
        name: &dyn Fn(u16) -> String,
        stats: &dyn Fn(u16) -> Option<ItemStats>,
        own_tip: &dyn Fn(u16) -> Option<crate::tooltip::Tip>,
    ) -> Option<crate::tooltip::Tip> {
        let word = |id: u16| {
            self.strings
                .resolve(id)
                .map(|t| crate::tooltip::Tip::new(t, ""))
        };
        match Self::loot_click(at.0, at.1, items.len())? {
            LootClick::Take(n) => {
                let item = *items.get(n)?;
                // An item with a tooltip of its own (a rune, O3-2) shows that.
                if let Some(tip) = own_tip(item) {
                    return Some(tip);
                }
                let name = name(item);
                Some(match stats(item) {
                    Some(s) => crate::itemtip::tip(&name, &s, None, &self.tip_words()),
                    None => crate::tooltip::Tip::new(name, ""),
                })
            }
            LootClick::All => word(0x1162),
            LootClick::Close => word(0x1139),
            LootClick::Nothing => None,
        }
    }

    /// Draw the loot window with the items on the corpse onto a surface of any size.
    pub fn draw_loot(&self, surface: &mut Surface, items: &[u16]) {
        let Some(layout) = self.glyphs_for(768) else {
            return;
        };
        let glyphs = self.glyphs_for(surface.height()).unwrap_or(layout);
        let mut p = Paint::filling(surface, layout, glyphs).with_skin_cache(SkinCache::shared());
        self.draw_loot_with(&mut p, items);
    }

    /// Draw the loot window with an explicit painter.
    pub fn draw_loot_with(&self, p: &mut Paint, items: &[u16]) {
        // The container's alpha pass under its border, as authored (CUiMain 0x009E7550;
        // mode 6 at opacity 249, RENDER-01-03): without it the scene shows through the slots.
        p.skin_veiled(&self.art.loot_shade, LOOT_AREA.0, LOOT_AREA.1, 249);
        p.skin(&self.art.loot_border, LOOT_AREA.0, LOOT_AREA.1);
        p.skin(&self.art.loot_cancel, LOOT_CANCEL.0, LOOT_CANCEL.1);
        p.skin(&self.art.loot_all, LOOT_ALL.0, LOOT_ALL.1);
        for (i, item) in items.iter().take(LOOT_SLOTS).enumerate() {
            self.items.draw(p, *item, loot_slot(i));
        }
    }

    // ----- drawing -------------------------------------------------------------------------------

    /// The item pictures (the RTS panel draws plans with them).
    pub fn item_art(&self) -> &ItemArt {
        &self.items
    }

    /// Replace the item pictures ([`ItemArt::from_pictures`]); a window built without a database
    /// has none until then. The kept paint holds the old pictures and is dropped.
    pub fn set_item_art(&mut self, items: ItemArt) {
        self.items = items;
        *self.paint_cache.get_mut() = None;
        self.dirty.set(true);
    }

    fn glyphs_for(&self, height: u32) -> Option<&FontSet> {
        let want = match height {
            0..=480 => 480,
            481..=600 => 600,
            601..=768 => 768,
            769..=1024 => 1024,
            1025..=1200 => 1200,
            1201..=1440 => 1440,
            _ => 2160,
        };
        self.faces.iter().find(|(h, _)| *h == want).map(|(_, f)| f)
    }

    /// The face set of the canvas height (for measuring and the click logic).
    pub fn layout_fonts(&self) -> Option<&FontSet> {
        self.glyphs_for(768)
    }

    /// The key of what the window's paint shows. The pointer is not part of it: the page draws
    /// read it only while an item is dragged, and the drag (`held`) is part of the key.
    fn paint_key(&self, view: &CharView, data: &QuestbookData, height: u32) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.quest.page().hash(&mut h);
        self.quest.paint_key().hash(&mut h);
        self.left_pages.get(self.page_index()).hash(&mut h);
        self.book_page.hash(&mut h);
        self.plan_page.hash(&mut h);
        self.race.hash(&mut h);
        self.picker.hash(&mut h);
        (self.held.is_some() || self.carried.is_some()).hash(&mut h);
        self.carried.hash(&mut h);
        self.characters.hash(&mut h);
        self.subject.hash(&mut h);
        view.hash(&mut h);
        data.hash(&mut h);
        height.hash(&mut h);
        Some(h.finish())
    }

    /// Paint the window's frame once for a surface of this size (the HUD calls it every frame;
    /// the first call is the world-load frame, where a slow paint costs nothing). The frame
    /// shows whatever the page and the hero do not change, so the window's own paint lays it
    /// back instead of drawing the two big skins again.
    pub fn warm_frame(&self, width: u32, height: u32) {
        let done = self
            .frame_cache
            .borrow()
            .as_ref()
            .is_some_and(|c| c.width == width && c.height == height);
        if done {
            return;
        }
        let Some(layout) = self.glyphs_for(768) else {
            return;
        };
        let Ok(mut temp) = Surface::new(width, height) else {
            return;
        };
        // A transparent ground: the kept frame is blended back, so what its art leaves open
        // shows the HUD under it.
        temp.clear_rect(sf_render::hud::Rect::new(0, 0, width, height));
        {
            let mut p = Paint::filling(&mut temp, layout, layout);
            if !self.lay_warm_frame(&mut p) {
                self.quest.draw_frame_bare(&mut p);
            }
        }
        let scale = UiScale::filling(width, height);
        let (x0, x1) = (
            scale.x(WINDOW_POS.0),
            scale.x(WINDOW_POS.0 + WINDOW_SIZE.0 as i32),
        );
        let (y0, y1) = (
            scale.y(WINDOW_POS.1),
            scale.y(WINDOW_POS.1 + WINDOW_SIZE.1 as i32),
        );
        // The exact window rectangle: the frame's art fills it, and laying it back must not
        // touch the layer outside it (the rect's top rows overlap the top bar's).
        let (x, y) = (x0, y0);
        let Some(pic) = temp.rect_surface(x, y, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
        else {
            return;
        };
        *self.frame_cache.borrow_mut() = Some(FrameCache {
            width,
            height,
            x,
            y,
            pic_width: pic.width(),
            texels: surface_texels(&pic),
        });
    }

    /// Paint the window once, for nothing, on a scratch surface of this size (the world-load
    /// frame, O5-5): the first paint at a size scales every item picture, skin and face it shows
    /// into the shared caches - 380-410 ms at 1080p with a full backpack, spent on the frame the
    /// player pressed the Inventory button. The kept paint is dropped again: it was laid over
    /// nothing, not over the HUD it will be laid back on.
    pub fn warm_paint(&self, width: u32, height: u32, view: &CharView, data: &QuestbookData) {
        let Ok(mut scratch) = Surface::new(width, height) else {
            return;
        };
        self.draw(&mut scratch, view, data);
        *self.paint_cache.borrow_mut() = None;
    }

    /// The warm frame laid back over this paint's surface, `false` without one for the size.
    fn lay_warm_frame(&self, p: &mut Paint) -> bool {
        let (w, h) = (p.surface.width(), p.surface.height());
        let cache = self.frame_cache.borrow();
        let Some(c) = cache.as_ref().filter(|c| c.width == w && c.height == h) else {
            return false;
        };
        blend_back(p.surface, c.x, c.y, c.pic_width, &c.texels);
        true
    }

    /// The window's frame: the warm rectangle laid back where it exists, drawn otherwise; the
    /// page toggles go over it either way (their pressed state follows the page).
    fn draw_frame(&self, p: &mut Paint) {
        if !self.lay_warm_frame(p) {
            self.quest.draw_frame_bare(p);
        }
        self.quest.draw_toggles(p);
    }

    /// Draw the window onto `surface`, which may be any size (the layout fills it).
    pub fn draw(&self, surface: &mut Surface, view: &CharView, data: &QuestbookData) {
        let Some(layout) = self.glyphs_for(768) else {
            return;
        };
        let Some(glyphs) = self.glyphs_for(surface.height()).or(Some(layout)) else {
            return;
        };
        let scale = UiScale::filling(surface.width(), surface.height());
        let (x0, x1) = (
            scale.x(WINDOW_POS.0),
            scale.x(WINDOW_POS.0 + WINDOW_SIZE.0 as i32),
        );
        let (y0, y1) = (
            scale.y(WINDOW_POS.1),
            scale.y(WINDOW_POS.1 + WINDOW_SIZE.1 as i32),
        );
        let (wx, wy) = (x0 - 8, y0 - 8);
        let (ww, wh) = (
            (x1 - x0 + 16).clamp(0, surface.width() as i32 - wx.max(0)) as u32,
            (y1 - y0 + 16).clamp(0, surface.height() as i32 - wy.max(0)) as u32,
        );
        let key = self.paint_key(view, data, surface.height());
        if let (Some(key), Some(kept)) = (key, self.paint_cache.borrow().as_ref()) {
            if kept.key == key && kept.height == surface.height() {
                blend_back(surface, kept.x, kept.y, kept.width, &kept.texels);
                self.draw_late_pictures(surface, layout, glyphs);
                self.draw_carried(&mut Paint::filling(surface, layout, glyphs), view);
                return;
            }
        }
        // The window's paint is its own **layer**: drawn onto a transparent ground and laid over
        // the HUD, never drawn straight onto it. A direct draw rounds every layer of the art
        // against the HUD's pixels, the layer rounds once; two pictures built by the two routes
        // differ by a level at the art's soft edges (292 px at 4K, the frame's ornament over the
        // quick bar's cell, PERF-01-80). With one route every paint holds the same texels.
        let layer = self.paint_layer(surface, layout, glyphs, view, data, (wx, wy, ww, wh));
        if let Some((texels, pic_width)) = layer {
            blend_back(surface, wx, wy, pic_width, &texels);
            if let Some(key) = key {
                *self.paint_cache.borrow_mut() = Some(PaintCache {
                    key,
                    height: surface.height(),
                    x: wx,
                    y: wy,
                    width: pic_width,
                    texels,
                });
            }
        }
        // The late pictures go over a fresh paint too. The kept paint holds none of them (they
        // are overlaid every frame), and the hero's life and mana change the view hash nearly
        // every tick while they regenerate - on the old hit-path-only drawing the dressed hero
        // and the character faces were drawn on no frame while anything regenerated, and came
        // back only once the values had settled (the owner's round-63 vanish row).
        self.draw_late_pictures(surface, layout, glyphs);
        self.draw_carried(&mut Paint::filling(surface, layout, glyphs), view);
    }

    /// The window's paint as a layer of its own: the `rect`'s texels as the art leaves them on a
    /// transparent ground (premultiplied, the HUD showing through its holes when it is laid
    /// back), and the layer's width. The scratch is kept between paints: a page, a hover or a
    /// carried item's move asks for a new layer, and a fresh surface of the viewport's size each
    /// time would be 33 MB at 4K.
    fn paint_layer(
        &self,
        surface: &Surface,
        layout: &FontSet,
        glyphs: &FontSet,
        view: &CharView,
        data: &QuestbookData,
        rect: (i32, i32, u32, u32),
    ) -> Option<(Vec<[u8; 4]>, u32)> {
        let (wx, wy, ww, wh) = rect;
        let mut slot = self.layer_scratch.borrow_mut();
        let reuse = slot
            .as_ref()
            .is_some_and(|s| s.width() == surface.width() && s.height() == surface.height());
        if !reuse {
            *slot = Some(Surface::new(surface.width(), surface.height()).ok()?);
        }
        let scratch = slot.as_mut()?;
        scratch.set_clip(None);
        scratch.clear_rect(sf_render::hud::Rect::new(wx, wy, ww, wh));
        // The late pictures and the carried item are laid over the paint every frame: the layer
        // holds neither (they would be drawn twice).
        self.cache_paint.set(true);
        {
            let mut p =
                Paint::filling(scratch, layout, glyphs).with_skin_cache(SkinCache::shared());
            self.draw_with(&mut p, view, data);
        }
        self.cache_paint.set(false);
        let pic = scratch.rect_surface(wx, wy, ww, wh)?;
        Some((surface_texels(&pic), pic.width()))
    }

    /// The pictures that arrive after the paint (the bust worker's): the character buttons'
    /// faces and the equipment page's dressed hero, drawn over the kept paint every time.
    fn draw_late_pictures(&self, surface: &mut Surface, layout: &FontSet, glyphs: &FontSet) {
        // Both pictures belong to the equipment and character info pages: the rune board, the
        // spell book and the others have no hero view and no character buttons (the owner's
        // 11-08 finding: the dressed avatar showed over the rune board after a rune change).
        if !matches!(self.page(), Page::Equipment | Page::CharInfo) {
            return;
        }
        let mut p = Paint::filling(surface, layout, glyphs);
        for i in 0..CHARACTER_BUTTONS {
            if !self.characters.get(i).copied().unwrap_or(i == 0) {
                continue;
            }
            let Some(pic) = self.char_faces.get(i).and_then(Option::as_ref) else {
                continue;
            };
            let button = hero_btn(i);
            let face = hero_avatar_area();
            let inset = (face.0 - hero_btn(0).0, face.1 - hero_btn(0).1);
            let draw = |s: &mut Surface, w: u32, h: u32| {
                let ox = p_scale_x(inset.0, button.2, w);
                let oy = p_scale_x(inset.1, button.3, h);
                for py in 0..pic.height() {
                    for px in 0..pic.width() {
                        if let Some(texel) = pic.pixel(px, py) {
                            if texel[3] != 0 {
                                s.blend_premultiplied(
                                    u32::try_from(ox).unwrap_or(0) + px,
                                    u32::try_from(oy).unwrap_or(0) + py,
                                    texel,
                                );
                            }
                        }
                    }
                }
            };
            match self.art.mask_button.as_ref() {
                Some(mask) => p.masked(mask, button, &draw),
                None => p.masked_plain(button, &draw),
            }
        }
        if let Some(pic) = self
            .hero_picture
            .as_ref()
            .filter(|_| matches!(self.page(), Page::Equipment | Page::CharInfo))
        {
            let (x, y, _, _) = hero_picture_area(self.page()).unwrap_or_else(hero_view_area);
            let (ox, oy) = (p.scale.x(x), p.scale.y(y));
            for py in 0..pic.height() {
                for px in 0..pic.width() {
                    if let Some(texel) = pic.pixel(px, py) {
                        if texel[3] != 0 {
                            p.surface.blend_premultiplied(
                                u32::try_from(ox).unwrap_or(0) + px,
                                u32::try_from(oy).unwrap_or(0) + py,
                                texel,
                            );
                        }
                    }
                }
            }
        }
    }

    /// The window's frame alone (leather, border, close button and page toggles): the merchant
    /// window draws its own content over it ([`crate::trade`]).
    pub fn draw_frame_only(&self, p: &mut Paint) {
        if !self.lay_warm_frame(p) {
            self.quest.draw_frame_bare(p);
        }
    }

    /// Draw with an explicit painter (tests draw on the canvas).
    pub fn draw_with(&self, p: &mut Paint, view: &CharView, data: &QuestbookData) {
        let page = self.page();
        self.draw_frame(p);
        let title = &self.texts.titles[self.page_index()];
        p.text_baseline(
            TITLE_FONT,
            WINDOW_POS.0 + TITLE_X,
            WINDOW_POS.1 + TITLE_BASELINE,
            &title.to_uppercase(),
            TITLE_INK,
            TextAlign::Centre,
        );
        if let Some(lp) = left_page(page) {
            self.draw_container(p, view, lp);
        }
        match page {
            Page::Equipment => self.draw_equipment(p, view),
            Page::Spellbook => self.draw_spellbook(p, view),
            Page::Runeboard => self.draw_runeboard(p, view),
            Page::Plans => self.draw_plans(p, view),
            Page::Questbook => self.quest.draw_page(p, data),
            Page::CharInfo => self.draw_charinfo(p, view),
        }

        if matches!(page, Page::Equipment | Page::CharInfo) {
            // The avatar button exists on these two pages only (the original's spell book, rune
            // board and quest book pages have none; the plans page has the race buttons).
            // The six character buttons (`<Ctrl>pbtChar0..5`, 38 x 38 at x 902, y 68 + 45 i,
            // mask `ui_btn_alpha_actionspell`; UI-01-79): the avatar and the summoned heroes.
            // The face is on the knot-work ground, the button cut to its rounded shape.
            for i in 0..CHARACTER_BUTTONS {
                if !self.characters.get(i).copied().unwrap_or(i == 0) {
                    continue;
                }
                let (x, y, _, _) = hero_btn(i);
                let button = hero_btn(i);
                let face = hero_avatar_area();
                let inset = (face.0 - hero_btn(0).0, face.1 - hero_btn(0).1);
                let picture = self
                    .char_faces
                    .get(i)
                    .and_then(Option::as_ref)
                    .filter(|_| !self.cache_paint.get());
                let draw = |s: &mut Surface, w: u32, h: u32| {
                    let ox = p_scale_x(inset.0, button.2, w);
                    let oy = p_scale_x(inset.1, button.3, h);
                    let (iw, ih) = (
                        w.saturating_sub(2 * ox.unsigned_abs()),
                        h.saturating_sub(2 * oy.unsigned_abs()),
                    );
                    self.art.hero_back.draw_into(
                        s,
                        ox,
                        oy,
                        i32::try_from(iw).unwrap_or(0),
                        i32::try_from(ih).unwrap_or(0),
                    );
                    if let Some(pic) = picture {
                        for py in 0..pic.height() {
                            for px in 0..pic.width() {
                                if let Some(texel) = pic.pixel(px, py) {
                                    if texel[3] != 0 {
                                        s.blend_premultiplied(
                                            u32::try_from(ox).unwrap_or(0) + px,
                                            u32::try_from(oy).unwrap_or(0) + py,
                                            texel,
                                        );
                                    }
                                }
                            }
                        }
                    }
                };
                match self.art.mask_button.as_ref() {
                    Some(mask) => p.masked(mask, button, &draw),
                    None => p.masked_plain(button, &draw),
                }
                if i == self.subject {
                    p.skin(&self.art.hero_border_on, x, y);
                } else {
                    p.skin(&self.art.hero_border, x, y);
                }
            }
        } else if page == Page::Plans {
            for (i, skin) in self.art.races.iter().enumerate() {
                // The race buttons are cut to `ui_btn_qs_action_alpha` (UI-01-78).
                match self.art.mask_race.as_ref() {
                    Some(mask) => p.masked(mask, hero_btn(i), &|s, w, h| {
                        skin.draw_into(
                            s,
                            0,
                            0,
                            i32::try_from(w).unwrap_or(0),
                            i32::try_from(h).unwrap_or(0),
                        );
                    }),
                    None => {
                        p.skin_in(skin, hero_btn(i));
                    }
                }
                let (x, y, _, _) = hero_btn(i);
                if i == self.race {
                    p.skin(&self.art.hero_border, x, y);
                }
            }
        }
        let (tx, ty, _, _) = win(TRASH);
        p.skin(&self.art.trash, tx, ty);
        // The check-mark close button is part of the frame. The held or attached item follows
        // the pointer: a paint that is kept leaves it out (the pointer is not in the kept
        // paint's key, so it stood where it was picked up), `draw` lays it over every frame.
        if !self.cache_paint.get() {
            self.draw_carried(p, view);
        }
        let _ = (WINDOW_SIZE, CLOSE_AREA, toggle_area(Page::Equipment));
    }

    /// The held or attached item at the pointer, the size of the slot it left (the engine's
    /// `<>DragMouseSlot` takes the source slot's rectangle, 0x009267F0 / 0x00922FC0, and
    /// follows the cursor at scale 1, 0x0090B250; UI-01-108).
    fn draw_carried(&self, p: &mut Paint, view: &CharView) {
        let drag = self
            .held
            .as_ref()
            .map(|(held, _)| *held)
            .or(self.carried)
            .zip(self.pointer);
        if let Some((held, (px, py))) = drag {
            let item = match held {
                Held::Entry(i) => self.row_by_index(view, i).map(|r| r.item),
                Held::Worn(s) => Some(view.worn[usize::from(s)]),
                Held::Board(sf_game::heroes::BoardSlot::Hero(i)) => {
                    Some(view.runeboard.heroes[usize::from(i).min(4)])
                }
                Held::Board(sf_game::heroes::BoardSlot::Worker(i)) => {
                    Some(view.runeboard.workers[usize::from(i).min(5)])
                }
                Held::Book(item) => Some(item),
                Held::Memory(i) => view.memory.get(i).copied(),
                // The buttons carry no item.
                Held::Stat(_)
                | Held::Ability(_)
                | Held::Sort
                | Held::Character(_)
                | Held::AutoSet => None,
                Held::StatDown(_)
                | Held::AbilityDown(_)
                | Held::Learn(_)
                | Held::NewAbility
                | Held::Train
                | Held::PickSchool(_)
                | Held::PickSpec(_) => None,
            };
            if let Some(item) = item {
                self.items.draw(p, item, (px - 28, py - 28, 56, 56));
                self.carried_drawn.set(Some((px, py)));
                return;
            }
        }
        self.carried_drawn.set(None);
    }

    /// Where the last paint drew the held or attached item (its centre), if it drew one.
    pub fn carried_drawn_at(&self) -> Option<(i32, i32)> {
        self.carried_drawn.get()
    }

    fn pager_draw(
        &self,
        p: &mut Paint,
        at: (i32, i32),
        number: usize,
        can_back: bool,
        can_fwd: bool,
    ) {
        let (x, y, _, _) = win((at.0, at.1, 0, 0));
        p.skin(&self.art.arrow_left[usize::from(!can_back)], x, y);
        p.skin(&self.art.arrow_right[usize::from(!can_fwd)], x + 73, y);
        p.text(
            FONT_NEG,
            x + 63,
            y + 15,
            &number.to_string(),
            WHITE,
            TextAlign::Left,
        );
    }

    fn draw_container(&self, p: &mut Paint, view: &CharView, page: u8) {
        let (x, y, _, _) = win((LEFT.0, LEFT.1, 0, 0));
        p.skin(&self.art.left, x, y);
        let first = self.left_pages[self.page_index()] * PER_PAGE;
        for row in self.rows_on(view, page) {
            let slot = usize::from(row.slot);
            if slot < first || slot >= first + PER_PAGE {
                continue;
            }
            // The item attached to the mouse has left its cell (the engine's DragMouseSlot).
            if self.carried == Some(Held::Entry(row.index)) {
                continue;
            }
            let area = cell_area(slot - first);
            if !row.usable {
                p.skin_in(&self.art.invalid, area);
            }
            self.items.draw(p, row.item, area);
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
        let count = self.page_count(view);
        let cur = self.left_pages[self.page_index()];
        self.pager_draw(p, NAV_LEFT, cur + 1, cur > 0, cur + 1 < count);
        let (sx, sy, _, _) = win(SORT);
        // The pressed face only while the button is held down with the pointer still on it
        // (the init loads three faces: `ui_btn_inv_sort_{default,pressed,disabled}`; the
        // button's face follows its state, not the hover, 0x00A4AEE0 family UI-01-106).
        if self.sort_pressed() {
            p.skin(&self.art.sort_pressed, sx, sy);
        } else {
            p.skin(&self.art.sort, sx, sy);
        }
    }

    /// Whether the sort button draws its pressed face: held down with the pointer still on it.
    pub fn sort_pressed(&self) -> bool {
        matches!(self.held, Some((Held::Sort, _)))
            && self
                .pointer
                .is_some_and(|(px, py)| inside(win(SORT), px, py))
    }

    /// Whether the equipment page draws the grey slot ground for `slot`: only an empty slot
    /// keeps it (the owner's seventh playtest).
    pub fn equipment_placeholder(&self, view: &CharView, slot: u8) -> bool {
        view.worn.get(usize::from(slot)).copied().unwrap_or(0) == 0
    }

    fn draw_equipment(&self, p: &mut Paint, view: &CharView) {
        let (fx, fy, _, _) = win((DOLL_POS.0, DOLL_POS.1, 0, 0));
        p.skin(&self.art.equip_frame, fx, fy);
        // Slot backgrounds: red while the held item cannot go there, blue when it can.
        let held_row = match self.held.as_ref().map(|(h, _)| *h).or(self.carried) {
            Some(Held::Entry(i)) => self.row_by_index(view, i),
            _ => None,
        };
        for (n, (slot, _)) in DOLL.iter().enumerate() {
            let Some(area) = doll_area(*slot) else {
                continue;
            };
            let worn = view.worn[usize::from(*slot)];
            let hidden = matches!(
                self.held.as_ref().map(|(h, _)| *h).or(self.carried),
                Some(Held::Worn(s)) if s == *slot
            );
            // The grey/blue/red ground only shows for an empty slot (owner's seventh playtest:
            // a used slot keeps no placeholder behind the item); a held item still highlights
            // the slots it fits.
            // A worn item without a picture (a creature's own blade) covers nothing: its slot
            // keeps the ground 0x009C5350 shows, red when the creature may never fill it.
            if worn == 0 || hidden || held_row.is_some() || !self.items.has_picture(worn) {
                let skin = match held_row {
                    Some(r) if r.wear.contains(slot) && r.usable => &self.art.slot_blue[n],
                    Some(_) => &self.art.slot_red[n],
                    None if slot_refused(view.equip_mode, *slot) => &self.art.slot_red[n],
                    None => &self.art.slot_normal[n],
                };
                p.skin_in(skin, area);
            }
            // A completed set: three or more worn pieces of one set paint their slots' ground
            // blue under the item (0x009BD7F0), so the frame around the icon stays visible
            // (ITEM-01-13).
            let worn_set = completed_set(&view.worn, &view.worn_sets);
            if worn != 0 && !hidden && worn_set == Some(view.worn_sets[usize::from(*slot)]) {
                p.skin_in(&self.art.slot_blue[n], area);
            }
            if worn != 0 && !hidden {
                self.items.draw_in_doll(p, worn, area);
            }
        }
        // The dressed hero in the character info page's frame (drawn over the kept paint when
        // it arrives); the frame is the page's own, bigger than the equipment detail view.
        if let Some(pic) = self
            .hero_picture
            .as_ref()
            .filter(|_| !self.cache_paint.get())
        {
            let (x, y, _, _) = hero_picture_area(Page::CharInfo).unwrap_or_else(hero_frame_area);
            let (ox, oy) = (p.scale.x(x), p.scale.y(y));
            for py in 0..pic.height() {
                for px in 0..pic.width() {
                    if let Some(texel) = pic.pixel(px, py) {
                        if texel[3] != 0 {
                            p.surface.blend_premultiplied(
                                u32::try_from(ox).unwrap_or(0) + px,
                                u32::try_from(oy).unwrap_or(0) + py,
                                texel,
                            );
                        }
                    }
                }
            }
        }
        // Name, level and the short sheet.
        p.text_baseline(
            TITLE_FONT,
            WINDOW_POS.0 + FIGURE_NAME_X,
            WINDOW_POS.1 + FIGURE_NAME_BASELINE,
            &view.name,
            TITLE_INK,
            TextAlign::Centre,
        );
        p.text(
            FONT,
            WINDOW_POS.0 + 697,
            WINDOW_POS.1 + 63,
            &format!("{} ", self.texts.level),
            BEIGE,
            TextAlign::Right,
        );
        p.text(
            FONT,
            WINDOW_POS.0 + 697,
            WINDOW_POS.1 + 63,
            &view.level.to_string(),
            GREEN,
            TextAlign::Left,
        );
        let row = |p: &mut Paint, y: i32, label: &str, value: Option<i32>, colour: [u8; 3]| {
            p.text(
                FONT,
                WINDOW_POS.0 + 773,
                WINDOW_POS.1 + y,
                label,
                colour,
                TextAlign::Left,
            );
            if let Some(v) = value {
                p.text(
                    FONT,
                    WINDOW_POS.0 + 884,
                    WINDOW_POS.1 + y,
                    &v.to_string(),
                    GREEN,
                    TextAlign::Right,
                );
            }
        };
        row(p, 47, &self.texts.armour, Some(view.armor), WHITE);
        row(p, 63, &self.texts.life, Some(view.life.1), WHITE);
        row(p, 79, &self.texts.mana, Some(view.mana.1), WHITE);
        row(p, 123, &self.texts.stats, None, BEIGE);
        for (i, n) in self.texts.stat_names.iter().enumerate() {
            row(
                p,
                139 + 16 * i32::try_from(i).unwrap_or(0),
                n,
                Some(view.stats[i].current),
                WHITE,
            );
        }
        row(p, 286, &self.texts.resistance, None, BEIGE);
        for (i, n) in self.texts.resist_names.iter().enumerate() {
            row(
                p,
                302 + 16 * i32::try_from(i).unwrap_or(0),
                n,
                Some(view.resist[i].current),
                WHITE,
            );
        }
        p.text(
            FONT,
            WINDOW_POS.0 + 653,
            WINDOW_POS.1 + 302,
            &self.texts.speed,
            BEIGE,
            TextAlign::Left,
        );
        for (i, n) in self.texts.speed_names.iter().enumerate() {
            let y = WINDOW_POS.1 + 318 + 16 * i32::try_from(i).unwrap_or(0);
            p.text(FONT, WINDOW_POS.0 + 653, y, n, WHITE, TextAlign::Left);
            p.text(
                FONT,
                WINDOW_POS.0 + 750,
                y,
                &format!("{}%", view.speed[i].current),
                WHITE,
                TextAlign::Right,
            );
        }
        // The purse under the container.
        let (g, s, c) = split_copper(view.copper);
        for (i, (coin, n)) in self.art.coins.iter().zip([g, s, c]).enumerate() {
            let x = WINDOW_POS.0 + [343, 450, 550][i];
            p.skin(coin, x, WINDOW_POS.1 + 388);
            p.text(
                FONT,
                x + 19,
                WINDOW_POS.1 + 388,
                &crate::numbers::grouped(n),
                WHITE,
                TextAlign::Left,
            );
        }
    }

    fn draw_spellbook(&self, p: &mut Paint, view: &CharView) {
        let (x, y, _, _) = win((339, 51, 0, 0));
        p.skin(&self.art.spell_border, x, y);
        p.skin(&self.art.spell_slots, x, y);
        let spells = view.pages.get(&SPELL_PAGE).map_or(&[][..], Vec::as_slice);
        // The memory row: the memorised spells; the held one leaves its place.
        for (i, item) in view.memory.iter().enumerate() {
            let held_memory = match self.held.as_ref().map(|(h, _)| *h).or(self.carried) {
                Some(Held::Memory(h)) => Some(h),
                _ => None,
            };
            let hidden = held_memory == Some(i)
                && self.pointer.is_some_and(|(px, py)| {
                    (px - memory_area(i).0).abs() + (py - memory_area(i).1).abs() > 6
                });
            if *item != 0 && !hidden {
                self.items.draw(p, *item, memory_area(i));
            }
        }
        for row in spells {
            let slot = usize::from(row.slot);
            if slot / BOOK_COUNT != self.book_page {
                continue;
            }
            // The spell attached to the mouse has left its book cell.
            if self.carried == Some(Held::Book(row.item)) {
                continue;
            }
            let area = book_area(slot % BOOK_COUNT);
            self.items.draw(p, row.item, area);
            if !row.usable {
                // The hero lacks the school levels (the equip check, ITEM-01-5): a red veil over
                // the icon (draft: the original's marking of a book cell was not captured).
                p.fill(
                    (area.0, area.1, area.2, area.3),
                    [RED_CELL[0], RED_CELL[1], RED_CELL[2], 150],
                );
            }
            if row.count > 1 {
                p.text(
                    FONT,
                    area.0 + 45,
                    area.1 + 34,
                    &row.count.to_string(),
                    WHITE,
                    TextAlign::Right,
                );
            }
        }
        self.pager_draw(p, NAV_MIDDLE, self.book_page + 1, self.book_page > 0, false);
    }

    fn draw_runeboard(&self, p: &mut Paint, view: &CharView) {
        use sf_game::heroes::BoardSlot;
        let (x, y, _, _) = win((RUNE_BOARD.0, RUNE_BOARD.1, 0, 0));
        p.skin(&self.art.rune_bg, x, y);
        let board = &view.runeboard;
        // The hero slots: a rune's picture where one lies; the places the avatar's level does
        // not open yet are drawn disabled (0x009C12C0); an open empty place shows the board.
        for (i, item) in board.heroes.iter().enumerate() {
            let area = rune_slot_area(BoardSlot::Hero(i as u8));
            if i >= board.open {
                p.skin_in(&self.art.rune_slot_hero, area);
            } else if *item != 0 && self.carried != Some(Held::Board(BoardSlot::Hero(i as u8))) {
                self.items.draw(p, *item, area);
            }
        }
        // The worker race slots: the race's rune where one lies; an empty place shows the
        // board's own engraved face (the `ui_btn_rune_slot_<race>_*` art is the monument
        // window's buttons, not the board's: the reference screenshot shows neither).
        for (i, item) in board.workers.iter().enumerate() {
            if *item != 0 && self.carried != Some(Held::Board(BoardSlot::Worker(i as u8))) {
                self.items
                    .draw(p, *item, rune_slot_area(BoardSlot::Worker(i as u8)));
            }
        }
    }

    fn draw_plans(&self, p: &mut Paint, view: &CharView) {
        let (x, y, _, _) = win((339, 51, 0, 0));
        p.skin(&self.art.plans_border, x, y);
        let (race_art, race_no) = (&self.art.races, RACES[self.race].1);
        let _ = race_art;
        let slot_of = |page: u8, i: usize, p: &mut Paint, row: usize| {
            let first = self.plan_page * PLAN_COUNT;
            let slot = u16::try_from(first + i).unwrap_or(0);
            if let Some(r) = view
                .pages
                .get(&page)
                .and_then(|rows| rows.iter().find(|r| r.slot == slot))
            {
                // The plan riding the mouse leaves its cell (O5-16).
                let lifted = self.carried == Some(Held::Entry(r.index))
                    || self.held.as_ref().map(|(h, _)| *h) == Some(Held::Entry(r.index));
                if !lifted {
                    self.items.draw_picture(p, r.item, plan_area(i, row));
                }
            }
        };
        let race_idx = usize::from(race_no) - 1;
        for i in 0..PLAN_COUNT {
            slot_of(BUILDING_PAGE + u8::try_from(race_idx).unwrap_or(0), i, p, 0);
            slot_of(UNIT_PAGE + u8::try_from(race_idx).unwrap_or(0), i, p, 1);
        }
        p.text(
            FONT,
            WINDOW_POS.0 + 613,
            WINDOW_POS.1 + 73,
            &self.texts.building_plan[race_idx],
            WHITE,
            TextAlign::Centre,
        );
        p.text(
            FONT,
            WINDOW_POS.0 + 613,
            WINDOW_POS.1 + 249,
            &self.texts.unit_plan[race_idx],
            WHITE,
            TextAlign::Centre,
        );
        // The right arrow turns when either grid of this race holds a slot beyond the eight the
        // page shows: the board's rows are the model's, so the state comes from them (r63, item
        // 17).
        let next_first = (self.plan_page + 1) * PLAN_COUNT;
        let more = |page: u8| {
            view.pages
                .get(&page)
                .is_some_and(|rows| rows.iter().any(|r| usize::from(r.slot) >= next_first))
        };
        let can_fwd = more(BUILDING_PAGE + u8::try_from(race_idx).unwrap_or(0))
            || more(UNIT_PAGE + u8::try_from(race_idx).unwrap_or(0));
        self.pager_draw(
            p,
            NAV_UPPER,
            self.plan_page + 1,
            self.plan_page > 0,
            can_fwd,
        );
    }

    /// A gold button of the page (`ui_btn_standardgold_*`) with its caption.
    fn draw_picker_button(&self, p: &mut Paint, label: &str, area: Area, pressed: bool, on: bool) {
        let skin = if !on {
            &self.art.gold.disabled
        } else if pressed {
            &self.art.gold.pressed
        } else {
            &self.art.gold.normal
        };
        p.skin_in(skin, area);
        let colour = if on { GOLD } else { SOLVED_COLOUR };
        p.text(
            FONT,
            area.0 + area.2 as i32 / 2,
            area.1 + (area.3 as i32 - 13) / 2,
            label,
            colour,
            TextAlign::Centre,
        );
    }

    /// The picker: seven school boxes, the picked school's specialisation boxes (bullet
    /// `ui_btn_minibullet_*` and the line's name) and the train button.
    fn draw_picker(&self, p: &mut Paint, view: &CharView) {
        let row = |p: &mut Paint, name: &str, area: Area, picked: bool, live: bool| {
            let bullet = if picked {
                &self.art.bullet_full
            } else {
                &self.art.bullet_empty
            };
            p.skin(bullet, area.0, area.1);
            let colour = if live { NAME } else { SOLVED_COLOUR };
            p.text(FONT, area.0 + 14, area.1, name, colour, TextAlign::Left);
        };
        // The seven schools are fixed widgets (0x009AA960 refreshes index 1..7): a complete school
        // stays listed, greyed (its own name only, its specialisation boxes hidden).
        for (k, (school, name, live)) in picker_schools(view).into_iter().enumerate() {
            let picked = self.picker.school == Some(school);
            row(p, &name, pick_school_area(k), picked, live);
        }
        for (k, a) in picker_specs(view, self.picker.school)
            .into_iter()
            .enumerate()
        {
            let picked = self.picker.spec == Some(a.ability.1);
            row(
                p,
                &a.name,
                pick_spec_area(k),
                picked,
                !a.blocked && !a.owned,
            );
        }
        let on = self.train_target(view).is_some();
        self.draw_picker_button(p, &self.texts.train_ability, win(TRAIN_BTN), false, on);
    }

    fn draw_charinfo(&self, p: &mut Paint, view: &CharView) {
        let (bx, by, _, _) = win((629, 54, 0, 0));
        p.skin(&self.art.xp_border, bx, by);
        // The experience bar (`ui_cnt_charinfo_xpbar_bar`, 198 x 30 at (662, 343)) fills from the
        // left with the progress through the level (FIG-STAT-T6).
        let _ = &self.art.charinfo_border;
        // The fill is cut to the frame's rounded trough (`barfill`), not squared off.
        let (done, span) = view.xp;
        if let Some(trough) = &self.art.xp_trough {
            crate::barfill::draw_fill(
                p,
                trough,
                &self.art.xp_bar,
                win((662, 343, 198, 30)),
                done,
                span,
            );
        }
        let w = |x: i32| WINDOW_POS.0 + x;
        let h = |y: i32| WINDOW_POS.1 + y;
        let t = &self.texts;
        p.text(FONT, w(766), h(71), &view.name, WHITE, TextAlign::Centre);
        p.text(
            FONT,
            w(762),
            h(347),
            &format!("{} {}", t.level.to_uppercase(), view.level),
            WHITE,
            TextAlign::Centre,
        );
        let head = format!(
            "{}: {}    {}: {}/{}    {}: {}/{}",
            t.armour.to_uppercase(),
            view.armor,
            t.life.to_uppercase(),
            view.life.0,
            view.life.1,
            t.mana.to_uppercase(),
            view.mana.0,
            view.mana.1
        );
        p.text(FONT, w(340), h(71), &head, GOLD, TextAlign::Centre);
        // While the new-ability picker is open its heading replaces the list's (the engine
        // shows `lbHeadNewAbility` and hides the list's container, 0x009A8960).
        let picking = self.picker.open && view.learn_open;
        p.text(
            FONT,
            w(103),
            h(97),
            &if picking { &t.new_ability } else { &t.ability }.to_uppercase(),
            GOLD,
            TextAlign::Left,
        );
        if !picking {
            p.text(
                FONT,
                w(266),
                h(97),
                &t.points.to_uppercase(),
                GOLD,
                TextAlign::Left,
            );
        }
        p.text(
            FONT,
            w(482),
            h(97),
            &t.base.to_uppercase(),
            GOLD,
            TextAlign::Left,
        );
        p.text(
            FONT,
            w(558),
            h(97),
            &t.current.to_uppercase(),
            GOLD,
            TextAlign::Left,
        );
        // The points still to spend, in the gold of the headings (UI string 0x1146 [draft]).
        for (points, x, y) in [
            (if picking { 0 } else { view.ability_points }, 103, 110),
            (view.stat_points, 326, 97),
        ] {
            if points > 0 {
                p.text(
                    FONT,
                    w(x),
                    h(y),
                    &format!("{}: {points}", t.free_points),
                    GREEN,
                    TextAlign::Left,
                );
            }
        }
        if view.stat_points > 0 && !view.autoset_only {
            for stat in 0..7 {
                let (ax, ay, _, _) = stat_plus(stat);
                p.skin(&self.art.plus, ax, ay);
            }
        }
        // The point that can go back: the down arrow beside the up one (ours; the rule is
        // `World::lower_stat` / `lower_ability`, r63 a58d2bc4).
        for stat in 0..7 {
            if view.lowerable_stats.get(stat).copied().unwrap_or(false) {
                let (ax, ay, _, _) = stat_minus(stat);
                p.skin(&self.art.minus, ax, ay);
            }
        }
        if view.learn_open || picking {
            self.draw_picker_button(p, &t.new_ability, win(NEW_ABILITY_BTN), picking, true);
        }
        // The auto-set button (`btAutoSet`, 0x009A4610) spends the points; the engine shows it
        // only to the heroes it spends for, while a point is left (0x009A8960).
        if auto_set_shown(view) {
            let down = matches!(self.held, Some((Held::AutoSet, _)));
            self.draw_picker_button(p, &t.auto_set, win(AUTO_SET_BTN), down, true);
        }
        if picking {
            self.draw_picker(p, view);
        }
        let y = 124;
        let limited = tutorial_ability_limit(view);
        for (i, a) in view
            .abilities
            .iter()
            .enumerate()
            .take(listed_ability_lines(view))
            .filter(|_| !picking)
        {
            if view.ability_points > 0 && !a.blocked && !view.autoset_only && !limited {
                let (ax, ay, _, _) = ability_plus(i);
                p.skin(&self.art.plus, ax, ay);
            }
            if a.lowerable {
                let (ax, ay, _, _) = ability_minus(i);
                p.skin(&self.art.minus, ax, ay);
            }
            let yy = h(y + 13 * i32::try_from(i).unwrap_or(0));
            // An unbought line of the table is listed in the solved grey (ours; the engine's
            // row look was not captured) and shows no points.
            let (colour, points) = if a.owned {
                (NAME, a.points.to_string())
            } else {
                (SOLVED_COLOUR, String::new())
            };
            p.text(
                FONT,
                w(103 + if a.sub { 12 } else { 0 }),
                yy,
                &a.name,
                colour,
                TextAlign::Left,
            );
            if !points.is_empty() {
                p.text(FONT, w(274), yy, &points, colour, TextAlign::Left);
            }
        }
        let block = |p: &mut Paint,
                     y0: &mut i32,
                     head: &str,
                     names: &[String],
                     lines: &[StatLine],
                     pct: bool| {
            p.text(FONT, w(326), h(*y0), head, GOLD, TextAlign::Left);
            for (n, (name, l)) in names.iter().zip(lines).enumerate() {
                let yy = h(*y0 + 13 + 13 * i32::try_from(n).unwrap_or(0));
                p.text(FONT, w(336), yy, name, WHITE, TextAlign::Left);
                let suffix = "";
                p.text(
                    FONT,
                    w(490),
                    yy,
                    &format!("{}{suffix}", l.base),
                    WHITE,
                    TextAlign::Centre,
                );
                if !pct || l.current != l.base || true {
                    let colour = if l.current != l.base { GREEN } else { WHITE };
                    p.text(
                        FONT,
                        w(566),
                        yy,
                        &l.current.to_string(),
                        colour,
                        TextAlign::Centre,
                    );
                }
            }
            *y0 += 13 * i32::try_from(names.len() + 2).unwrap_or(0) + 3;
        };
        let mut y0 = 110;
        block(
            p,
            &mut y0,
            &t.stats.to_uppercase(),
            &t.stat_names,
            &view.stats,
            false,
        );
        let mut y0 = 227;
        block(
            p,
            &mut y0,
            &t.resistance.to_uppercase(),
            &t.resist_names,
            &view.resist,
            false,
        );
        let mut y0 = 304;
        let head = format!("{}(%)", t.speed.to_uppercase());
        block(p, &mut y0, &head, &t.speed_names, &view.speed, true);
    }
}

/// Split copper into (gold, silver, copper).
fn split_copper(copper: u32) -> (u32, u32, u32) {
    (copper / 10_000, copper / 100 % 100, copper % 100)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_equipment_doll_slots_are_the_engine_rectangles() {
        // UI-01-39, equipment page Init 0x009B43D0: the engine's doll-local (x, y, w, h) are
        // helm 113,26,68,63; right weapon 34,89,63,105; chest 113,103,68,98; left weapon
        // 197,89,63,105; ring 198,208,45,47; legs 112,214,71,91; ring 2 52,208,45,47. The doll
        // container is at (333, 44) of the window (`CUiCInventory` Init 0x009B4870) and the window
        // at (34, 91), so the canvas rectangles are the engine's plus (367, 135).
        let engine_canvas = [
            (0u8, (480, 161, 68, 63)),
            (1, (401, 224, 63, 105)),
            (2, (480, 238, 68, 98)),
            (3, (564, 224, 63, 105)),
            (4, (565, 343, 45, 47)),
            (5, (479, 349, 71, 91)),
            (6, (419, 343, 45, 47)),
        ];
        for (slot, want) in engine_canvas {
            assert_eq!(super::doll_area(slot), Some(want), "slot {slot}");
        }
        // The engine's order, not a mirrored one: slot 4's item is the right-hand ring and
        // slot 6's the left-hand one.
        let (left, right) = (super::doll_area(6).unwrap(), super::doll_area(4).unwrap());
        assert!(
            right.0 > left.0 + left.2 as i32,
            "slot 4 (x {}) must be right of slot 6 (x {})",
            right.0,
            left.0
        );
        assert!(super::doll_area(7).is_none(), "seven slots, 0..=6");
    }

    /// A caller without SpellForce 1's database gives its items' pictures by art name: they are
    /// drawn fitted or stretched as asked, an item whose art is absent has none, and a window
    /// built without a database takes them.
    #[test]
    fn item_pictures_from_art_names_are_drawn_and_set_on_a_window() {
        use crate::skin::theme_tests::{meshes, Flat};
        let red = [0, 0, 255];
        let mut loader = AssetLoader::new(meshes(20.0, &[("ui_ring", red)]));
        let items = [
            (1u16, Some("ui_ring".to_string()), false),
            (2, Some("ui_ring".to_string()), true),
            (3, Some("ui_absent".to_string()), false),
            (4, None, false),
            (5, Some("ui_ring".to_string()), false),
            (5, None, false),
        ];
        let art = super::ItemArt::from_pictures(&mut loader, items.into_iter());
        assert_eq!(art.len(), 2);
        let layout = crate::FontSet::new();
        let draw = |item: u16| {
            let mut surface = sf_render::hud::Surface::new(1024, 768).unwrap();
            let mut p = crate::Paint::filling(&mut surface, &layout, &layout);
            art.draw_in_slot(&mut p, item, (100, 100, 40, 40));
            surface
        };
        let (stretched, fitted) = (draw(1), draw(2));
        assert_eq!(stretched.pixel(101, 101), Some([255, 0, 0, 255]));
        assert_eq!(stretched.pixel(120, 120), Some([255, 0, 0, 255]));
        assert_ne!(fitted.pixel(101, 101), Some([255, 0, 0, 255]));
        assert_eq!(fitted.pixel(120, 120), Some([255, 0, 0, 255]));
        assert_ne!(draw(3).pixel(120, 120), Some([255, 0, 0, 255]));

        // The window's own art comes from a theme: no SpellForce 1 file is read.
        let mut themed = AssetLoader::new(meshes(20.0, &[]))
            .with_theme(std::rc::Rc::new(Flat(None, [0, 255, 0, 255])));
        let mut win = CharWindow::build(
            &mut themed,
            None,
            &crate::text::UiStrings::default(),
            &[6, 7],
        )
        .unwrap();
        assert!(win.item_art().is_empty());
        win.dirty.set(false);
        win.set_item_art(super::ItemArt::from_pictures(
            &mut themed,
            [(7u16, Some("anything".to_string()), false)].into_iter(),
        ));
        assert_eq!(win.item_art().len(), 1);
        assert!(win.dirty.get(), "the window asks for a new paint");
        let mut surface = sf_render::hud::Surface::new(1024, 768).unwrap();
        let mut p = crate::Paint::filling(&mut surface, &layout, &layout);
        assert!(win.item_art().draw_item(&mut p, 7, super::loot_slot(0)));
    }

    #[test]
    fn a_doll_icon_is_scaled_uniformly_into_the_slot_less_four_a_side() {
        // A 64 x 64 ring in a 45 x 47 ring slot: the layer box is 37 x 39, so the ring is
        // 37 x 37, centred (one pixel of margin above).
        assert_eq!(
            super::doll_icon_rect((0, 0, 45, 47), (64, 64)),
            (4, 5, 37, 37)
        );
        // A 64 x 172 sword in a 63 x 105 weapon slot keeps its aspect: the fit box is 55 x 97,
        // the height binds, so it is 36 x 97, centred sideways.
        assert_eq!(
            super::doll_icon_rect((0, 0, 63, 105), (64, 172)),
            (13, 4, 36, 97)
        );
        // The engine's fit has no native-size cap: a 32 x 32 icon in a 68 x 63 helmet slot is
        // enlarged to the 55-pixel height of the box (the 60 first, so the height binds).
        assert_eq!(
            super::doll_icon_rect((0, 0, 68, 63), (32, 32)),
            (6, 4, 55, 55)
        );
        // The picture never leaves the box: every slot of the doll keeps 4 units of margin.
        for (_, slot) in super::DOLL {
            let (x, y, w, h) = slot;
            let icon = super::doll_icon_rect(slot, (64, 172));
            assert!(icon.0 >= x + 4 && icon.1 >= y + 4, "slot {slot:?}");
            assert!(
                icon.0 + icon.2 as i32 <= x + w as i32 - 4
                    && icon.1 + icon.3 as i32 <= y + h as i32 - 4,
                "slot {slot:?}"
            );
        }
    }

    #[test]
    fn the_auto_set_button_sits_where_the_engine_puts_it() {
        // btAutoSet 0x009A4610: the floats 0x43E90000, 0x43BE0000, 0x431A0000, 0x42000000 are
        // 466, 380, 154, 32 in the window's units.
        let (x, y, w, h) = super::auto_set_area();
        assert_eq!((w, h), (154, 32));
        assert_eq!(
            (x, y),
            (super::WINDOW_POS.0 + 466, super::WINDOW_POS.1 + 380)
        );
        // The ability picker's seven school rows are the fixed widgets of 0x009AA960.
        let mut view = super::CharView::default();
        for school in 1u8..=7 {
            view.learnable.push(super::AbilityLine {
                name: format!("school {school}"),
                points: 0,
                sub: false,
                slot: usize::MAX,
                ability: (school, 0),
                ..super::AbilityLine::default()
            });
        }
        view.school_specs = [0, 4, 4, 2, 1, 3, 3, 3];
        let rows = super::picker_schools(&view);
        assert_eq!(rows.len(), 7, "seven fixed school rows");
        assert_eq!(
            rows[0],
            (1, "school 1".to_string(), false),
            "school 1 has all its specialisations"
        );
        assert_eq!(
            rows[3],
            (4, "school 4".to_string(), true),
            "school 4 still has a line"
        );
        assert!(rows.iter().filter(|(_, _, live)| !live).count() == 6);
    }

    #[test]
    fn three_pieces_of_a_set_mark_their_slots_and_a_plan_takes_the_plan_rect() {
        // 0x009BD7F0: the highest set id with three or more worn pieces wins.
        let worn = [11u16, 12, 13, 21, 22, 0, 0];
        let sets = [7u16, 7, 7, 9, 9, 0, 0];
        assert_eq!(super::completed_set(&worn, &sets), Some(7));
        let sets = [7u16, 7, 0, 9, 9, 0, 0];
        assert_eq!(
            super::completed_set(&worn, &sets),
            None,
            "two pieces are no set"
        );
        let sets = [7u16, 7, 7, 9, 9, 9, 0];
        assert_eq!(
            super::completed_set(&worn, &sets),
            Some(7),
            "the worn set 9 has only two pieces"
        );
        let worn = [11u16, 12, 13, 21, 22, 23, 0];
        assert_eq!(
            super::completed_set(&worn, &sets),
            Some(9),
            "the higher id wins"
        );
        // A plan scroll's picture: 9, 11, 38 x 38 of the 58-unit slot (0x00543480).
        assert_eq!(super::plan_rect((100, 200, 58, 58)), (109, 211, 38, 38));
        // Item types 1, 2 and 10 are scaled into the slot less 4 a side with no native cap
        // (0x00543450 at scale mode 2): a 32 x 32 icon in a 58 x 58 slot becomes 50 x 50.
        assert_eq!(
            super::doll_icon_rect((0, 0, 58, 58), (32, 32)),
            (4, 4, 50, 50)
        );
    }

    #[test]
    fn an_icon_keeps_its_aspect_and_is_never_enlarged() {
        // A 64 x 152 dagger in a 55 x 54 cell: as tall as the cell, thin, centred.
        let (x, y, w, h) = super::fit_icon((100, 200, 55, 54), (64, 152));
        assert_eq!(h, 54);
        assert!((i64::from(w) - 23).abs() <= 1, "width {w}");
        assert_eq!(y, 200);
        assert_eq!(x, 100 + (55 - w as i32) / 2);
        // A 64 x 64 icon in a 70 x 65 slot stays 64 x 64.
        let (_, _, w, h) = super::fit_icon((0, 0, 70, 65), (64, 64));
        assert_eq!((w, h), (64, 64));
    }

    #[test]
    fn dragging_a_board_rune_out_of_the_window_posts_its_place() {
        // HERO-01-19: the board's drop 0x009C3E70 runs its guards first (0x1B9C for a worker place
        // the player's specials hold, 0x1BAA for a hero place whose hero lives) and posts the place
        // code (0xFBF) only past them. A drop on the container takes the rune back, a drop back on
        // its own place does nothing.
        let (Ok(install), Ok(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skip: no install/corpus");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            eprintln!("skip: no GameData.cff");
            return;
        };
        let strings = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
        let mut loader = AssetLoader::new(crate::DirSource::new(corpus));
        let mut win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
        win.set_page(super::Page::Runeboard);
        let view = super::CharView {
            runeboard: super::RuneBoardView {
                heroes: [701, 0, 0, 0, 0],
                workers: [702, 702, 703, 0, 0, 0],
                open: 5,
                summoned: [false; 5],
                held: [true, false, false, false, false, false],
            },
            ..super::CharView::default()
        };
        let fonts = FontSet::default();
        let data = crate::QuestbookData::default();
        let centre = |slot: sf_game::heroes::BoardSlot| {
            let (x, y, w, h) = super::rune_slot_area(slot);
            (x + w as i32 / 2, y + h as i32 / 2)
        };
        // The pick-up: a click on the place attaches it to the mouse (the engine's
        // `<>DragMouseSlot`). The drop is the next release.
        let (wx, wy) = centre(sf_game::heroes::BoardSlot::Worker(1));
        let (lx, ly, lw, lh) = super::win(super::LEFT);
        let (cx, cy) = (lx + lw as i32 / 2, ly + lh as i32 / 2);
        let pick = |win: &mut CharWindow, slot: sf_game::heroes::BoardSlot| {
            let (x, y) = centre(slot);
            win.press(x, y, &view, &data, &fonts);
            assert_eq!(win.release(x, y, &view), None, "a click only attaches");
        };
        // A hero place with no hero on it: the drop posts its place code.
        pick(&mut win, sf_game::heroes::BoardSlot::Hero(0));
        assert_eq!(
            win.release(4, 660, &view),
            Some(super::CharEvent::UnbindPlace {
                place: sf_game::rts::monument::hero_place(0)
            }),
            "an empty hero place dragged out posts the hero's place code"
        );
        // A worker place no special of the player holds: the race's place code.
        pick(&mut win, sf_game::heroes::BoardSlot::Worker(1));
        assert_eq!(
            win.release(4, 660, &view),
            Some(super::CharEvent::UnbindPlace {
                place: sf_game::heroes::worker_place_code(1)
            }),
            "an unheld worker place posts category * 16 + index + 1"
        );
        // 0x1B9C: a worker place the player's specials hold does not come off.
        pick(&mut win, sf_game::heroes::BoardSlot::Worker(0));
        assert_eq!(
            win.release(4, 660, &view),
            Some(super::CharEvent::BoardMessage(0x1B9C)),
            "0x1B9C: a held worker place stays on the board and the window posts the message"
        );
        // 0x1BAA: a hero place whose hero lives does not come off either.
        let living = super::CharView {
            runeboard: super::RuneBoardView {
                heroes: [701, 0, 0, 0, 0],
                workers: [702, 702, 703, 0, 0, 0],
                open: 5,
                summoned: [true, false, false, false, false],
                held: [true, false, false, false, false, false],
            },
            ..super::CharView::default()
        };
        win.press(
            centre(sf_game::heroes::BoardSlot::Hero(0)).0,
            centre(sf_game::heroes::BoardSlot::Hero(0)).1,
            &living,
            &data,
            &fonts,
        );
        assert_eq!(
            win.release(4, 660, &living),
            Some(super::CharEvent::BoardMessage(0x1BAA)),
            "0x1BAA: a living hero's place stays on the board and the window posts the message"
        );
        // Dropped back on its own place: nothing happens.
        pick(&mut win, sf_game::heroes::BoardSlot::Worker(1));
        assert_eq!(win.release(wx, wy, &view), None);
        // Dropped on the container: the rune goes back to the bag (TakeRune, not the unbind).
        pick(&mut win, sf_game::heroes::BoardSlot::Worker(1));
        assert_eq!(
            win.release(cx, cy, &view),
            Some(super::CharEvent::TakeRune {
                slot: sf_game::heroes::BoardSlot::Worker(1)
            })
        );
    }

    #[test]
    fn a_click_on_the_auto_set_button_asks_the_world_to_spend_the_points() {
        // 0x009AA210: btAutoSet is a click, not a drag; the release on it asks for the auto-set.
        let (Ok(install), Ok(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skip: no install/corpus");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            eprintln!("skip: no GameData.cff");
            return;
        };
        let strings = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
        let mut loader = AssetLoader::new(crate::DirSource::new(corpus));
        let mut win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
        win.set_page(super::Page::CharInfo);
        let mut view = super::CharView {
            stat_points: 5,
            autoset_only: true,
            ..super::CharView::default()
        };
        let fonts = FontSet::default();
        let data = crate::QuestbookData::default();
        let (x, y, w, h) = super::auto_set_area();
        let (cx, cy) = (x + w as i32 / 2, y + h as i32 / 2);
        let click = win.press(cx, cy, &view, &data, &fonts);
        assert_eq!(click, super::WindowClick::Inside);
        assert_eq!(
            win.release(cx, cy, &view),
            Some(super::CharEvent::AutoSetPoints),
            "the release on btAutoSet asks the world"
        );
        // A created hero has no auto-set button (0x009A8960).
        view.autoset_only = false;
        let _ = win.press(cx, cy, &view, &data, &fonts);
        assert_eq!(win.release(cx, cy, &view), None);
        // The auto-set hero has no `+` arrows; the created one has (0x009A8960, 0x009A8C10).
        assert!(super::plus_at(&view, super::stat_plus(0).0, super::stat_plus(0).1).is_some());
        view.autoset_only = true;
        assert!(super::plus_at(&view, super::stat_plus(0).0, super::stat_plus(0).1).is_none());
        // Without a point left the button does nothing.
        view.stat_points = 0;
        view.ability_points = 0;
        let _ = win.press(cx, cy, &view, &data, &fonts);
        assert_eq!(win.release(cx, cy, &view), None);
    }

    /// FIG-STAT-T10: the ability tooltip's lines (0x009A95D0) over the install's own words.
    #[test]
    fn an_ability_tooltip_says_what_the_next_level_asks_for() {
        use sf_game::stats::AttributeId::{Dexterity, Strength};
        let (Some(install), Some(corpus)) = (
            std::env::var_os("SPELLFORCE_INSTALL"),
            std::env::var_os("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skip: no install/corpus");
            return;
        };
        let db = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        )
        .unwrap();
        let strings = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
        let mut loader = AssetLoader::new(crate::DirSource::new(corpus));
        let win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
        let school = |ask: Option<super::AbilityAsk>, points: u8| super::AbilityLine {
            name: "Light Combat Arts".into(),
            school: "Light Combat Arts".into(),
            points,
            ability: (1, 0),
            ask,
            owned: true,
            ..super::AbilityLine::default()
        };
        let mut view = super::CharView {
            ability_points: 1,
            ..super::CharView::default()
        };
        let line = |tip: &crate::tooltip::Tip, n: usize| tip.rows[n].line.clone().unwrap();
        let ask = super::AbilityAsk {
            attributes: vec![(Strength, 30, 35), (Dexterity, 40, 35)],
            ..super::AbilityAsk::default()
        };
        // Below the cap: the attributes, the short one red.
        let tip = win
            .ability_tip(&view, &school(Some(ask.clone()), 3))
            .unwrap();
        assert_eq!(tip.title, "Light Combat Arts");
        assert!(!tip.body.is_empty() && tip.facts.is_empty());
        assert_eq!(tip.rows.len(), 1);
        let runs = line(&tip, 0).runs;
        let text: String = runs.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(
            text,
            "In order to increase this ability, you must meet the following requirements \
             (base values) Strength 30 and Dexterity 40"
        );
        let red: Vec<&str> = runs.iter().filter(|r| r.1).map(|r| r.0.as_str()).collect();
        assert_eq!(red, ["40"]);
        // At the cap: the hero level that lifts it. No point left: the closing line.
        view.ability_points = 0;
        let capped = super::AbilityAsk {
            next_cap_level: Some(12),
            ..ask.clone()
        };
        let tip = win.ability_tip(&view, &school(Some(capped), 5)).unwrap();
        assert_eq!(
            line(&tip, 0).value,
            "You must reach Minimum Level 12 to increase this ability any further."
        );
        assert_eq!(line(&tip, 1).value, strings.resolve(0x1185).unwrap());
        // Level 20 is the end; another hero's page has no detail line.
        let tip = win.ability_tip(&view, &school(Some(ask), 20)).unwrap();
        assert_eq!(line(&tip, 0).value, strings.resolve(0x1184).unwrap());
        assert!(win
            .ability_tip(&view, &school(None, 3))
            .unwrap()
            .rows
            .is_empty());
        // A specialisation: "school - name", its school's word first, then what it does.
        view.ability_points = 2;
        for (leads, id) in [(true, 0x1186), (false, 0x1187)] {
            let tip = win
                .ability_tip(
                    &view,
                    &super::AbilityLine {
                        name: "Piercing Weapons".into(),
                        sub: true,
                        ability: (1, 1),
                        ..school(
                            Some(super::AbilityAsk {
                                school_leads: leads,
                                ..super::AbilityAsk::default()
                            }),
                            2,
                        )
                    },
                )
                .unwrap();
            assert_eq!(tip.title, "Light Combat Arts - Piercing Weapons");
            assert_eq!(tip.facts.len(), 1);
            assert_eq!(
                tip.facts[0].value,
                strings
                    .resolve(id)
                    .unwrap()
                    .replace("%s", "Light Combat Arts")
            );
        }
    }

    /// 0x009C5350's red ground follows the creature's EquipMode (0x009C06B0).
    #[test]
    fn a_creature_that_cannot_wear_a_slot_has_its_ground_red() {
        let refused = |mode: u8| {
            (0..7)
                .filter(|s| slot_refused(mode, *s))
                .collect::<Vec<_>>()
        };
        assert!(refused(0).is_empty() && refused(1).is_empty());
        assert_eq!(refused(2), [0, 2, 5]);
        assert_eq!(refused(3), [0, 1, 2, 3, 4, 5, 6]);
    }

    /// UI-01-312: the tutorial lists one ability line and draws no arrows until the hero owns a
    /// school-1 line (+0xE64B, 0x009AA960).
    #[test]
    fn the_tutorial_lists_one_ability_line_until_a_school_1_line_is_owned() {
        let line = |school: u8, owned: bool| super::AbilityLine {
            name: format!("s{school}"),
            points: 0,
            sub: false,
            slot: 0,
            ability: (school, 1),
            owned,
            ..super::AbilityLine::default()
        };
        let mut view = super::CharView {
            tutorial: true,
            abilities: vec![line(2, false), line(2, false), line(3, false)],
            ..super::CharView::default()
        };
        assert!(super::tutorial_ability_limit(&view));
        assert_eq!(super::listed_ability_lines(&view), 1);
        // An owned school-1 line lifts the limit; so does leaving the tutorial.
        view.abilities.push(line(1, true));
        assert!(!super::tutorial_ability_limit(&view));
        assert_eq!(super::listed_ability_lines(&view), 4);
        view.abilities.pop();
        view.tutorial = false;
        assert!(!super::tutorial_ability_limit(&view));
        assert_eq!(super::listed_ability_lines(&view), 3);
        // An unowned school-1 line does not lift it.
        view.tutorial = true;
        view.abilities.push(line(1, false));
        assert!(super::tutorial_ability_limit(&view));
        assert_eq!(super::listed_ability_lines(&view), 1);
        // No arrow is hit under the limit; with it lifted line 1's arrow works.
        view.ability_points = 5;
        let hit = |view: &super::CharView, n: usize| {
            let (x, y, _, _) = super::ability_plus(n);
            super::plus_at(view, x, y)
        };
        assert!(hit(&view, 0).is_none());
        assert!(hit(&view, 1).is_none());
        view.tutorial = false;
        assert!(hit(&view, 0).is_some());
    }

    #[test]
    fn a_kept_window_paint_leaves_the_hud_under_its_rectangle_alive() {
        // inventory_quickspell.png: the kept window picture, laid back by a plain copy, wiped
        // the HUD drawn under the window's rectangle (the quick-spell button, the hero buttons'
        // lower edge). A HUD pixel in the rectangle's margin changes between two frames; the
        // kept paint must show the new one.
        let (Ok(install), Ok(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skip: no install/corpus");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            eprintln!("skip: no GameData.cff");
            return;
        };
        let strings = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
        let mut loader = AssetLoader::new(crate::DirSource::new(corpus));
        let win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
        let view = CharView::default();
        let data = crate::QuestbookData::default();
        let (w, h) = (1920u32, 1080u32);
        win.warm_frame(w, h);
        let scale = UiScale::filling(w, h);
        let (mx, my) = (
            u32::try_from(scale.x(WINDOW_POS.0) - 4).unwrap(),
            u32::try_from(scale.y(WINDOW_POS.1) - 4).unwrap(),
        );
        let frame = |hud: [u8; 4]| {
            let mut s = Surface::new(w, h).unwrap();
            s.clear_rect(sf_render::hud::Rect::new(0, 0, w, h));
            s.fill_rect(sf_render::hud::Rect::new(mx as i32, my as i32, 1, 1), hud);
            s
        };
        let mut first = frame([200, 0, 0, 255]);
        win.draw(&mut first, &view, &data);
        assert!(win.paint_cache.borrow().is_some(), "the paint is kept");
        let mut second = frame([0, 0, 200, 255]);
        win.draw(&mut second, &view, &data);
        assert_eq!(second.pixel(mx, my), Some([0, 0, 200, 255]));
    }

    /// UI-01-103 (0x009AA530 -> 0x009AAB70, 0x009AA640): a school pick resets the specialisation
    /// boxes and marks the lowest enabled one, so Train learns it at once; a school without an
    /// enabled box (none learned yet, all owned or blocked) trains the school line itself.
    #[test]
    fn a_school_pick_marks_the_lowest_enabled_specialisation() {
        let (Ok(install), Ok(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skip: no install/corpus");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            eprintln!("skip: no GameData.cff");
            return;
        };
        let strings = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
        let mut loader = AssetLoader::new(crate::DirSource::new(corpus));
        let mut win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
        win.set_page(super::Page::CharInfo);
        let line = |school: u8, spec: u8, owned: bool, blocked: bool| super::AbilityLine {
            name: format!("line {school}.{spec}"),
            ability: (school, spec),
            owned,
            blocked,
            ..super::AbilityLine::default()
        };
        let mut view = super::CharView {
            learn_open: true,
            ability_points: 1,
            ..super::CharView::default()
        };
        view.learnable = vec![
            line(1, 0, false, false),
            line(1, 1, false, false),
            line(1, 2, false, true),
            line(1, 3, true, false),
            line(2, 0, false, false),
            line(2, 1, true, false),
            line(2, 2, false, false),
            line(3, 0, false, false),
        ];
        let fonts = FontSet::default();
        let data = crate::QuestbookData::default();
        let centre = |(x, y, w, h): super::Area| (x + w as i32 / 2, y + h as i32 / 2);
        let click = |win: &mut CharWindow, at: (i32, i32)| {
            win.press(at.0, at.1, &view, &data, &fonts);
            win.release(at.0, at.1, &view)
        };
        assert_eq!(
            click(&mut win, centre(super::win(super::NEW_ABILITY_BTN))),
            None
        );
        assert!(
            win.picker_state().0,
            "the new-ability button opens the picker"
        );
        // School 1: specialisation 1 is the lowest enabled box (2 is blocked, 3 owned).
        assert_eq!(click(&mut win, centre(super::pick_school_area(0))), None);
        assert_eq!(win.picker_state(), (true, Some(1), Some(1)));
        assert_eq!(
            click(&mut win, centre(super::win(super::TRAIN_BTN))),
            Some(super::CharEvent::LearnAbility { school: 1, spec: 1 }),
            "Train learns the marked specialisation with one click on the school"
        );
        // School 2: specialisation 1 is owned, 2 is the lowest enabled box.
        win.picker = super::Picker {
            open: true,
            ..super::Picker::default()
        };
        assert_eq!(click(&mut win, centre(super::pick_school_area(1))), None);
        assert_eq!(win.picker_state(), (true, Some(2), Some(2)));
        // School 3 has no line at all: the school line itself is what Train learns.
        win.picker = super::Picker {
            open: true,
            ..super::Picker::default()
        };
        assert_eq!(click(&mut win, centre(super::pick_school_area(2))), None);
        assert_eq!(win.picker_state(), (true, Some(3), None));
        assert_eq!(
            click(&mut win, centre(super::win(super::TRAIN_BTN))),
            Some(super::CharEvent::LearnAbility { school: 3, spec: 0 })
        );
    }

    /// RACE-013 (UI-01-163): a plan scroll is learned by dropping it on a board slot (the
    /// engine's pick-up model, `<>DragMouseSlot`), not by a click: a click only attaches it.
    #[test]
    fn a_plan_scroll_is_learned_by_dropping_it_on_the_board_not_by_a_click() {
        let (Ok(install), Ok(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skip: no install/corpus");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            return;
        };
        let strings = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
        let mut loader = AssetLoader::new(crate::DirSource::new(corpus));
        let mut win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
        win.set_page(Page::Plans);
        let mut view = CharView::default();
        view.pages.insert(
            0x19,
            vec![ItemRow {
                index: 0,
                slot: 0,
                item: 279,
                count: 1,
                name: "Plan".to_string(),
                usable: true,
                wear: vec![],
                stats: None,
                tip: None,
            }],
        );
        let data = crate::QuestbookData::default();
        let fonts = FontSet::new();
        let centre = |a: Area| (a.0 + a.2 as i32 / 2, a.1 + a.3 as i32 / 2);
        let scroll = centre(cell_area(0));
        let board = centre(plan_area(0, 0));
        // A click on the scroll attaches it and learns nothing.
        win.press(scroll.0, scroll.1, &view, &data, &fonts);
        assert_eq!(win.release(scroll.0, scroll.1, &view), None);
        assert!(win.carried.is_some(), "the click attached the scroll");
        // The next click on a board slot drops it there: learned.
        win.press(board.0, board.1, &view, &data, &fonts);
        assert_eq!(
            win.release(board.0, board.1, &view),
            Some(CharEvent::LearnPlan { item: 279 })
        );
        // A drag from the scroll straight onto a board slot learns it at the release.
        win.carried = None;
        win.press(scroll.0, scroll.1, &view, &data, &fonts);
        assert_eq!(
            win.release(board.0, board.1, &view),
            Some(CharEvent::LearnPlan { item: 279 })
        );
        // A drag onto nothing learns nothing.
        win.carried = None;
        win.press(scroll.0, scroll.1, &view, &data, &fonts);
        assert_eq!(win.release(scroll.0 + 150, scroll.1 + 300, &view), None);
    }

    /// polish12 hud12 (b): the right click on a filled memory slot of the spell book page takes
    /// the spell out of the memory (it stays in the book); an empty slot does nothing.
    #[test]
    fn a_right_click_on_a_memory_slot_forgets_the_spell() {
        let (Ok(install), Ok(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skip: no install/corpus");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            return;
        };
        let strings = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
        let mut loader = AssetLoader::new(crate::DirSource::new(corpus));
        let mut win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
        win.set_page(Page::Spellbook);
        let mut view = CharView::default();
        view.memory[2] = 1578;
        let centre = |a: Area| (a.0 + a.2 as i32 / 2, a.1 + a.3 as i32 / 2);
        let full = centre(memory_area(2));
        let empty = centre(memory_area(3));
        assert_eq!(
            win.right_click(full.0, full.1, &view),
            Some(CharEvent::Forget { slot: 2 })
        );
        assert_eq!(win.right_click(empty.0, empty.1, &view), None);
    }

    /// O5-16: a board plan is dragged to another cell of its row (a click picks it up, the next
    /// click drops it); an occupied cell swaps, another row and a scroll's learn stay as they were.
    #[test]
    fn a_board_plan_is_reordered_by_dropping_it_on_a_cell_of_its_row() {
        let (Ok(install), Ok(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skip: no install/corpus");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            return;
        };
        let strings = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
        let mut loader = AssetLoader::new(crate::DirSource::new(corpus));
        let mut win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
        win.set_page(Page::Plans);
        let plan = |index: usize, slot: u16, item: u16| ItemRow {
            index,
            slot,
            item,
            count: 1,
            name: "Plan".to_string(),
            usable: true,
            wear: vec![],
            stats: None,
            tip: None,
        };
        let mut view = CharView::default();
        view.pages
            .insert(0x1A, vec![plan(0, 0, 280), plan(1, 1, 264)]);
        view.pages.insert(0x20, vec![plan(2, 0, 1270)]);
        let data = crate::QuestbookData::default();
        let fonts = FontSet::new();
        let centre = |a: Area| (a.0 + a.2 as i32 / 2, a.1 + a.3 as i32 / 2);
        let cell = |i: usize, row: usize| centre(plan_area(i, row));
        // A drag from the first plan onto the empty third cell moves it there.
        let (from, to) = (cell(0, 0), cell(2, 0));
        win.press(from.0, from.1, &view, &data, &fonts);
        assert_eq!(
            win.release(to.0, to.1, &view),
            Some(CharEvent::MoveItem { index: 0, slot: 2 })
        );
        // Onto an occupied cell: the move is asked the same way (the sim swaps).
        let other = cell(1, 0);
        win.press(from.0, from.1, &view, &data, &fonts);
        assert_eq!(
            win.release(other.0, other.1, &view),
            Some(CharEvent::MoveItem { index: 0, slot: 1 })
        );
        // Onto the unit row: nothing moves (a building plan stays on its row).
        let unit = cell(3, 1);
        win.press(from.0, from.1, &view, &data, &fonts);
        assert_eq!(win.release(unit.0, unit.1, &view), None);
        // A click picks it up; the next click on a cell of the row drops it there.
        win.carried = None;
        win.press(from.0, from.1, &view, &data, &fonts);
        assert_eq!(win.release(from.0, from.1, &view), None);
        assert!(win.carried.is_some(), "the click attached the plan");
        let third = cell(4, 0);
        win.press(third.0, third.1, &view, &data, &fonts);
        assert_eq!(
            win.release(third.0, third.1, &view),
            Some(CharEvent::MoveItem { index: 0, slot: 4 })
        );
        // The unit row reorders the same way.
        win.carried = None;
        let (ufrom, uto) = (cell(0, 1), cell(5, 1));
        win.press(ufrom.0, ufrom.1, &view, &data, &fonts);
        assert_eq!(
            win.release(uto.0, uto.1, &view),
            Some(CharEvent::MoveItem { index: 2, slot: 5 })
        );
    }

    /// G5-NEW-1: a board plan's tooltip is the row's own (the app's `plan_tip`: facts, cost,
    /// requirements), not the window's name plus the one generic board line.
    #[test]
    fn a_board_plans_hover_shows_the_rows_own_tip() {
        let (Ok(install), Ok(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skip: no install/corpus");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            return;
        };
        let strings = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
        let mut loader = AssetLoader::new(crate::DirSource::new(corpus));
        let mut win = CharWindow::build(&mut loader, Some(&db), &strings, &[6, 7]).unwrap();
        win.set_page(Page::Plans);
        let row = |tip: Option<crate::tooltip::Tip>| ItemRow {
            index: 0,
            slot: 0,
            item: 280,
            count: 1,
            name: "Human Woodcutterhut".to_string(),
            usable: true,
            wear: vec![],
            stats: None,
            tip,
        };
        let rich = crate::tooltip::Tip::new("Human Woodcutterhut", "The description").with_facts(
            String::new(),
            vec![crate::tooltip::Fact {
                label: "Cost:".into(),
                value: "40 Wood".into(),
                grey: false,
                red: false,
                runs: Vec::new(),
            }],
        );
        let board = {
            let a = plan_area(0, 0);
            (a.0 + a.2 as i32 / 2, a.1 + a.3 as i32 / 2)
        };
        win.pointer_move(Some(board));
        let mut view = CharView::default();
        view.pages.insert(0x1A, vec![row(Some(rich.clone()))]);
        let tip = win.hover_tip(&view).expect("a tip");
        assert_eq!(
            tip.facts.len(),
            1,
            "the row's fact lines are shown: {tip:?}"
        );
        assert_eq!(tip.body, "The description");
        // A row the app gave no tip keeps the window's own text.
        view.pages.insert(0x1A, vec![row(None)]);
        let plain = win.hover_tip(&view).expect("a tip");
        assert_eq!(plain.title, "Human Woodcutterhut");
        assert!(plain.facts.is_empty());
    }

    #[test]
    fn a_spells_picture_takes_the_engines_spell_layer_rect_of_the_slot() {
        // The engine's 58-unit slot: x 14, y 12, 28 x 28 (0x005434B0 read by 0x00979560).
        assert_eq!(super::spell_rect((100, 200, 58, 58)), (114, 212, 28, 28));
        // The bag's 57 x 56 cell: 28/58 of the cell, not 64/95 of the drawn scroll (38 px,
        // the r63 4442fd19 size the owner measured ~1.37x too large).
        let r = super::spell_rect((0, 0, 57, 56));
        assert_eq!((r.0, r.1, r.2, r.3), (14, 12, 28, 27));
    }

    #[test]
    fn a_scrolls_picture_is_centred_on_the_roll() {
        // The spell scroll's 57 x 47 face: the 37-px picture is centred, not on the right.
        assert_eq!(super::overlay_rect((100, 50, 57, 47)), (110, 55, 37, 37));
        // The plan scroll's 54 x 57 face: 3/5 of the width, centred in both axes.
        assert_eq!(super::overlay_rect((0, 0, 54, 57)), (11, 12, 32, 32));
    }

    use super::*;

    #[test]
    fn each_page_lists_its_own_category() {
        assert_eq!(left_page(Page::Equipment), Some(1));
        assert_eq!(left_page(Page::Questbook), Some(0x26));
        assert_eq!(left_page(Page::CharInfo), None);
    }

    /// UI-01-206: the slots each tab's record asks for (`0x009C5FE0`, `0x009C61A0`,
    /// `0x009C6650`) are the slots our pages hold: equipment 7, spell book 24, memory 10, rune
    /// board 5 hero and 6 race slots, plans 8 a row, quest book and merchant goods 20.
    #[test]
    fn the_pages_hold_the_engines_record_counts() {
        assert_eq!(DOLL.len(), 7);
        assert_eq!(BOOK_COUNT, 24);
        assert_eq!(MEMORY_COUNT, 10);
        assert_eq!((RUNE_HERO_SLOTS.len(), RUNE_RACE_SLOTS.len()), (5, 6));
        assert_eq!(PLAN_COUNT, 8);
        assert_eq!(PER_PAGE, 20);
        assert_eq!(crate::trade::PER_PAGE, 20);
    }

    #[test]
    fn the_grid_has_twenty_cells_inside_the_container() {
        let last = cell_area(PER_PAGE - 1);
        assert!(last.0 + last.2 as i32 <= WINDOW_POS.0 + LEFT.0 + LEFT.2 as i32);
        assert!(last.1 + last.3 as i32 <= WINDOW_POS.1 + LEFT.1 + LEFT.3 as i32);
    }

    #[test]
    fn the_book_page_is_two_by_twelve() {
        assert_eq!(book_area(0).0 + 56 * 3 + 20, book_area(3).0);
        assert_eq!(book_area(6).1 - book_area(0).1, 56);
    }

    #[test]
    fn copper_splits() {
        assert_eq!(split_copper(10_203), (1, 2, 3));
    }

    #[test]
    fn a_drop_on_another_cell_moves_or_swaps_within_the_page() {
        use sf_game::loot::InventoryEntry;
        let entry = |slot: u16, item: u16, page: u8| InventoryEntry {
            slot,
            item,
            count: 1,
            page,
        };
        let mut e = vec![entry(0, 10, 1), entry(1, 20, 1), entry(1, 30, 8)];
        // An empty cell takes the item.
        assert!(super::move_item(&mut e, 0, 7, |_| 1));
        assert_eq!((e[0].slot, e[0].page), (7, 1));
        // An occupied cell swaps; the other page's slot 1 is untouched.
        assert!(super::move_item(&mut e, 0, 1, |_| 1));
        assert_eq!((e[0].slot, e[1].slot, e[2].slot), (1, 7, 1));
        // The same slot, or no entry: nothing.
        assert!(!super::move_item(&mut e, 0, 1, |_| 1));
        assert!(!super::move_item(&mut e, 9, 2, |_| 1));
    }
}

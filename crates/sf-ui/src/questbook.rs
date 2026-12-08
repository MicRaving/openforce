// SPDX-License-Identifier: GPL-3.0-or-later
//! The inventory window and its quest book page (`UI-01-37`, `QUEST-01`).
//!
//! In the original the quest book is not a window of its own: it is the fifth page of the
//! inventory window `<Cont>Inventory` (`ui_bgr_inv_border`, 972 x 434 at (34, 91), built at
//! `0x009E7550`), picked with the toggle button `ui_btn_inv_toggle_questbox_*` on its left edge
//! (`CUiCInventory` `0x009B4870`; the `CUiCQuestbook` page `0x009B87A0`). This module builds that
//! window: the frame, the six page toggles, the close button, and the quest page. The other
//! pages (character info, equipment, spell book, rune board, plans) are built by
//! [`crate::charwin`], which draws this same window with all six pages; here their toggles only
//! select a page. The backpack is the [`crate::inventory`] panel, drawn by the app at the
//! window's left container.
//!
//! # What the page lists (`QUEST-01`)
//!
//! The page shows two tabs, *Active Quests* and *Solved Quests*. The centre column lists the
//! player's **top-level** quests (parent 0): under the heading *Main Quests* those with the main
//! flag, under *Side Quests* the rest, or *No Entries* when there are none. The active tab lists
//! every quest whose state is not "unknown" (solved ones stay, in grey); the solved tab lists
//! every quest that was ever solved (the book's solved counter). Rows are in the order the quests
//! entered the book. Clicking a row fills the right column with the quest's **steps**: its
//! descendants the book knows (the same query per level, 0x0062D700), depth first, one row
//! each, coloured by state; holding the
//! pointer over a step shows its long text.
//!
//! The module reads nothing from the simulation: the app gives it a [`QuestbookData`].
//!
//! # Exact and draft
//!
//! Exact (read from the executable): the window rectangle, the toggle column, the close button,
//! the page's rectangles (border, tabs, both lists, both scrollbars), the art names, the colours
//! (palette entries 0x11B, 0x11D, 0x11E, 0x11F, 0x120) and the listing rules above. Draft: the
//! order of the six toggles (taken from the manual's screenshot caption and the art names), the
//! indent of steps, the fonts, wrapping, scrolling by wheel and arrows, the thumb drawing and the
//! selected-row highlight. A step's hover text is its row's hint, drawn by the shell's tooltip. The `U+208A` / `U+208B` marker
//! characters the original puts before a step are drawn as the font's cells 0x8A / 0x8B.

use std::collections::BTreeMap;

use sf_render::hud::{FontAtlas, Rect};
use sf_render::R;

use crate::assets::AssetLoader;
use crate::hud::{rect, Area};
use crate::paint::{Paint, TextAlign};
use crate::scrollbar::{self, ScrollBarArt, ScrollBarParts, ScrollHit};
use crate::skin::Skin;
use crate::text::{FontSet, UiStrings};

/// The inventory window's top-left corner on the canvas (exact: `0x009E7550`).
pub const WINDOW_POS: (i32, i32) = (34, 91);
/// The window's size (exact; the size of `ui_bgr_inv_border`).
pub const WINDOW_SIZE: (u32, u32) = (972, 434);

/// The pages of the window, in toggle order (the order of the reference screenshots: the
/// question mark, the gem, the book, the blue gem, the plans, the feather).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    CharInfo,
    Equipment,
    Spellbook,
    Runeboard,
    Plans,
    Questbook,
}

impl Page {
    /// All pages in toggle order.
    pub const ALL: [Page; 6] = [
        Page::CharInfo,
        Page::Equipment,
        Page::Spellbook,
        Page::Runeboard,
        Page::Plans,
        Page::Questbook,
    ];

    /// The art stem of the page's toggle button (`ui_btn_inv_toggle_<stem>_default`).
    pub fn stem(self) -> &'static str {
        match self {
            Page::Equipment => "equipment",
            Page::Spellbook => "spellbook",
            Page::Runeboard => "runeboard",
            Page::Plans => "plans",
            Page::Questbook => "questbox",
            Page::CharInfo => "charinfo",
        }
    }

    fn index(self) -> i32 {
        Page::ALL
            .iter()
            .position(|p| *p == self)
            .and_then(|i| i32::try_from(i).ok())
            .unwrap_or(0)
    }
}

/// A rectangle in window-local pixels.
fn at_window(a: Area) -> Area {
    (a.0 + WINDOW_POS.0, a.1 + WINDOW_POS.1, a.2, a.3)
}

/// Toggle button of `page`, in canvas pixels: 38 x 39 at x = 26, y = 67 + 45 i (exact).
pub fn toggle_area(page: Page) -> Area {
    at_window((26, 67 + 45 * page.index(), 38, 39))
}

/// The close button, 32 x 33 at (905, 378) (exact).
pub const CLOSE_AREA: Area = (WINDOW_POS.0 + 905, WINDOW_POS.1 + 378, 32, 33);

/// The inventory window's trash button (`<>btTrash`, 32 x 33 at window (29, 378); exact:
/// `0x009B4870` passes 29.0 / 378.0 / 32.0 / 33.0 to the button ctor). On the quest page it
/// deletes the chosen quest and its short hint is `0x1155` "Delete Quest".
pub const TRASH_AREA: Area = (WINDOW_POS.0 + 29, WINDOW_POS.1 + 378, 32, 33);

/// The two tab buttons' extended tooltips (chunk 2059 ids 0x40 / 0x41; `0x009B87A0` passes
/// them to `SetExtTooltip`: "Click here to view unsolved quests." / "... quests you have
/// completed.") and their short hints (the captions `0x1153` / `0x1154`).
pub const TAB_TIPS: [(u16, u16); 2] = [(0x40, 0x1153), (0x41, 0x1154)];

/// The page's frame (`ui_cnt_questbook_t2t3_border`, 570 x 323) at (340, 48) (exact).
const PAGE_BORDER: Area = (340, 48, 571, 323);
/// The tab buttons (exact): *Active Quests* and *Solved Quests*, 154 x 32.
const TAB_ACTIVE: Area = (339, 378, 154, 32);
const TAB_SOLVED: Area = (500, 378, 154, 32);
/// The two tab buttons, in canvas pixels (Active, Solved).
pub fn tab_areas() -> [Area; 2] {
    [at_window(TAB_ACTIVE), at_window(TAB_SOLVED)]
}

/// The centre list grid and the detail grid (exact).
const MAIN_GRID: Area = (351, 64, 238, 300);
const DETAIL_GRID: Area = (640, 79, 248, 285);
/// The scrollbars (exact): 40 x 267 art (`ui_oth_scrollbar_border`) at these corners; each bar's
/// own offsets are [`crate::scrollbar::ScrollBarParts::tall`] (`0x009B87A0`).
const MAIN_SCROLL: (i32, i32) = (588, 74);
const DETAIL_SCROLL: (i32, i32) = (886, 74);
/// Where the selected quest's title goes (draft: above the detail grid).
const DETAIL_HEAD: (i32, i32) = (640, 52);
/// Step indent per nesting level, in pixels (draft).
const STEP_INDENT: i32 = 10;
/// The indent of a quest row under its heading (exact: 11.0).
const ROW_INDENT: i32 = 11;
const FONT: u8 = 6;
const TAB_FONT: u8 = 7;

/// Palette colours (exact: palette entries 0x11B header, 0x11D unsolved, 0x11E solved, 0x11F
/// unsolvable, 0x120 tooltip; the table at `0x00C0A0F8`).
pub const HEADER: [u8; 3] = [0xFF, 0xB4, 0x00];
pub const UNSOLVED: [u8; 3] = [0xFF, 0xE1, 0x97];
pub const SOLVED: [u8; 3] = [0xB4, 0xB4, 0xB4];
pub const UNSOLVABLE: [u8; 3] = [0xFF, 0x88, 0x99];
pub const TOOLTIP: [u8; 3] = [0xFF, 0xFF, 0xFF];

/// Quest states (`kDbQuestState`).
pub const STATE_UNSOLVABLE: u8 = 1;
pub const STATE_SOLVED: u8 = 4;
/// `kDbQuestState` 1: failed / unsolvable (listed in the unsolvable colour, 0x11F).
pub const STATE_FAILED: u8 = 1;

/// The colour a quest of `state` is listed in.
pub fn state_colour(state: u8) -> [u8; 3] {
    match state {
        STATE_UNSOLVABLE => UNSOLVABLE,
        STATE_SOLVED => SOLVED,
        _ => UNSOLVED,
    }
}

/// The tab of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Tab {
    #[default]
    Active,
    Solved,
}

/// One quest the player's book holds, with its table row.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct QuestEntry {
    pub id: u32,
    /// The parent quest (0 for a top-level quest).
    pub parent: u32,
    /// The table's main-quest flag.
    pub main: bool,
    pub title: String,
    /// The long text (shown while the pointer is over the quest as a step).
    pub text: String,
    /// `kDbQuestState`, 1..=4.
    pub state: u8,
    /// The book's solved counter.
    pub solved: u16,
    /// The running index the quest entered the book at.
    pub order: u32,
}

/// The page's fixed words, from the UI string table (ids 0x1150 .. 0x1154, exact).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct QuestTexts {
    pub main_heading: String,
    pub none: String,
    pub side_heading: String,
    pub tab_active: String,
    pub tab_solved: String,
}

impl Default for QuestTexts {
    fn default() -> Self {
        Self {
            main_heading: "Main Quests".into(),
            none: "No Entries".into(),
            side_heading: "Side Quests".into(),
            tab_active: "Active Quests".into(),
            tab_solved: "Solved Quests".into(),
        }
    }
}

impl QuestTexts {
    /// The words of the install's language.
    pub fn from_strings(strings: &UiStrings) -> Self {
        let d = Self::default();
        let get = |id: u16, fallback: String| strings.resolve(id).map_or(fallback, str::to_string);
        Self {
            main_heading: get(0x1150, d.main_heading),
            none: get(0x1151, d.none),
            side_heading: get(0x1152, d.side_heading),
            tab_active: get(0x1153, d.tab_active),
            tab_solved: get(0x1154, d.tab_solved),
        }
    }
}

/// Everything the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct QuestbookData {
    /// Quests by id.
    pub quests: BTreeMap<u32, QuestEntry>,
    pub texts: QuestTexts,
    /// Quests the player deleted from this book (and their steps): the page hides them on both
    /// tabs and in the step lists (UIG-10). Ours: the engine's `Delete Quest` action (`0x1155`)
    /// is offered on the chosen row, but what it does to the book is not read (QUEST-01 open
    /// question 2); a script quest cannot be removed from the world, so the deletion hides the
    /// row for this book only.
    pub hidden: std::collections::BTreeSet<u32>,
}

impl QuestbookData {
    pub fn new(entries: impl IntoIterator<Item = QuestEntry>, texts: QuestTexts) -> Self {
        Self {
            quests: entries.into_iter().map(|e| (e.id, e)).collect(),
            texts,
            hidden: std::collections::BTreeSet::new(),
        }
    }

    /// Hide `id` and every step below it (the player's `Delete Quest`, UIG-10).
    pub fn delete(&mut self, id: u32) {
        self.hidden.insert(id);
        let mut stack = vec![id];
        let mut guard = 0usize;
        while let Some(parent) = stack.pop() {
            guard += 1;
            if guard > 4096 {
                break;
            }
            let children: Vec<u32> = self
                .quests
                .values()
                .filter(|e| e.parent == parent && !self.hidden.contains(&e.id))
                .map(|e| e.id)
                .collect();
            for child in children {
                self.hidden.insert(child);
                stack.push(child);
            }
        }
    }

    /// Whether the quest is shown at all (not deleted from the book).
    pub fn shown(&self, id: u32) -> bool {
        !self.hidden.contains(&id)
    }

    /// Whether any quest below `id` (sub-quests of sub-quests too) is still open: known to the
    /// book and neither solved (4) nor failed (1). A step the script has not reached (state 0)
    /// is not in the book's view and does not hold the quest open.
    fn has_open_step(&self, id: u32, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        self.quests
            .values()
            .filter(|c| c.parent == id && self.shown(c.id))
            .any(|c| {
                (c.state != 0 && c.state != STATE_SOLVED && c.state != STATE_FAILED)
                    || self.has_open_step(c.id, depth + 1)
            })
    }

    /// Whether the quest is fully done: it is solved or failed itself and so is every step below
    /// it. Only such a quest sits on the Solved tab (owner's observation of the original,
    /// 2026-11-22, QUEST-01-3a).
    pub fn fully_done(&self, e: &QuestEntry) -> bool {
        (e.state == STATE_SOLVED || e.state == STATE_FAILED || (e.state == 0 && e.solved != 0))
            && !self.has_open_step(e.id, 0)
    }

    /// Whether the tab lists the quest: exactly one tab holds it. The Solved tab lists a fully
    /// done quest, the Active tab every other quest the book knows (state not unknown). A quest
    /// the player deleted is on neither tab.
    pub fn listed(&self, tab: Tab, e: &QuestEntry) -> bool {
        if !self.shown(e.id) {
            return false;
        }
        let done = self.fully_done(e);
        match tab {
            Tab::Active => e.state != 0 && !done,
            Tab::Solved => done,
        }
    }
    /// The top-level quests of a tab in book order, as (main, side). A quest whose parent is not
    /// in the book at all is treated as top-level (draft: the engine's `QuestBegin` activates the
    /// parent too, the script layer here does not yet).
    pub fn top_level(&self, tab: Tab) -> (Vec<&QuestEntry>, Vec<&QuestEntry>) {
        let mut rows: Vec<&QuestEntry> = self
            .quests
            .values()
            .filter(|e| self.listed(tab, e))
            .filter(|e| e.parent == 0 || !self.quests.contains_key(&e.parent))
            .collect();
        rows.sort_by_key(|e| (e.order, e.id));
        rows.into_iter().partition(|e| e.main)
    }

    /// The steps of quest `root`: its descendants the book knows, depth first, root not included
    /// (the detail query 0x0062D700). Each level asks the list query (`CDbLocal` slot 142,
    /// 0x00650E60) for the parent's children: under a parent whose state is not unknown, the
    /// children whose state is not unknown; under an unknown parent, the children solved at least
    /// once. A child the query leaves out is not entered, so a step the script has not reached
    /// yet is not shown (`Screenshots/questbook_original.png`: the solved and the active steps
    /// only). Children come in id order, at most 100 a level; the UI colours each by state
    /// (0x009C7750).
    pub fn steps(&self, root: u32) -> Vec<(&QuestEntry, usize)> {
        let mut out = Vec::new();
        let root_unknown = self.quests.get(&root).is_none_or(|e| e.state == 0);
        self.collect_steps(root, root_unknown, 0, &mut out);
        out
    }

    fn collect_steps<'a>(
        &'a self,
        parent: u32,
        parent_unknown: bool,
        depth: usize,
        out: &mut Vec<(&'a QuestEntry, usize)>,
    ) {
        if depth > 16 || out.len() > 400 {
            return;
        }
        let children = self
            .quests
            .values()
            .filter(|e| e.parent == parent && self.shown(e.id))
            .filter(|e| {
                if parent_unknown {
                    e.solved != 0
                } else {
                    e.state != 0
                }
            })
            .take(100);
        for child in children {
            out.push((child, depth));
            self.collect_steps(child.id, child.state == 0, depth + 1, out);
        }
    }
}

/// One row of a list as laid out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListLine {
    pub text: String,
    pub colour: [u8; 3],
    pub indent: i32,
    /// The quest a click on this row selects (the first line of a quest only).
    pub quest: Option<u32>,
    /// The quest a hover on this row shows the long text of.
    pub step: Option<u32>,
}

/// Wrap `text` on spaces into lines no wider than `max` pixels by `width`.
pub fn wrap(text: &str, max: u32, width: &dyn Fn(&str) -> u32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        if let Some(last) = lines.last_mut() {
            let joined = format!("{last} {word}");
            if width(&joined) <= max {
                *last = joined;
                continue;
            }
        }
        // A word wider than the line is cut into pieces that fit.
        let mut rest = word.to_string();
        while width(&rest) > max && rest.chars().count() > 1 {
            let mut cut = rest.chars().count() - 1;
            while cut > 1 && width(&rest.chars().take(cut).collect::<String>()) > max {
                cut -= 1;
            }
            lines.push(rest.chars().take(cut).collect());
            rest = rest.chars().skip(cut).collect();
        }
        lines.push(rest);
    }
    lines
}

/// The centre list of a tab (`0x009C7BD0`): the heading, then the main quests, then the side
/// quests under their own heading, or *No Entries*.
pub fn main_lines(
    data: &QuestbookData,
    tab: Tab,
    max: u32,
    width: &dyn Fn(&str) -> u32,
) -> Vec<ListLine> {
    let (main, side) = data.top_level(tab);
    let mut out = vec![ListLine {
        text: data.texts.main_heading.clone(),
        colour: HEADER,
        indent: 0,
        quest: None,
        step: None,
    }];
    if main.is_empty() && side.is_empty() {
        out.push(ListLine {
            text: data.texts.none.clone(),
            colour: SOLVED,
            indent: 0,
            quest: None,
            step: None,
        });
        return out;
    }
    let rows = |list: &[&QuestEntry], out: &mut Vec<ListLine>| {
        for e in list {
            let wrapped = wrap(&e.title, max.saturating_sub(ROW_INDENT as u32), width);
            for (i, text) in wrapped.into_iter().enumerate() {
                out.push(ListLine {
                    text,
                    colour: state_colour(e.state),
                    indent: ROW_INDENT,
                    quest: (i == 0).then_some(e.id),
                    step: None,
                });
            }
        }
    };
    rows(&main, &mut out);
    if !side.is_empty() {
        out.push(ListLine {
            text: data.texts.side_heading.clone(),
            colour: HEADER,
            indent: 0,
            quest: None,
            step: None,
        });
        rows(&side, &mut out);
    }
    out
}

/// The right column for quest `root` (`0x009C7750`): one wrapped row group per step.
pub fn detail_lines(
    data: &QuestbookData,
    root: u32,
    max: u32,
    width: &dyn Fn(&str) -> u32,
) -> Vec<ListLine> {
    let mut out = Vec::new();
    for (e, depth) in data.steps(root) {
        let indent = STEP_INDENT * i32::try_from(depth).unwrap_or(0);
        // The step's marker leads its text (0x009C7750 builds U+208A for a solved step and
        // U+208B for the others); the font's cells 0x8A / 0x8B hold the two circles, the low
        // byte of those code points, so the scalars U+008A / U+008B select them here.
        let marker = if e.state == STATE_SOLVED {
            '\u{8a}'
        } else {
            '\u{8b}'
        };
        let wrapped = wrap(
            &format!("{marker}{}", e.title),
            max.saturating_sub(indent as u32),
            width,
        );
        for text in wrapped {
            out.push(ListLine {
                text,
                colour: state_colour(e.state),
                indent,
                quest: None,
                step: Some(e.id),
            });
        }
    }
    out
}

/// A scrolling column: how many rows are above the first one shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Scroll {
    top: usize,
    /// The rows the list holds and how many of them the grid shows (kept by every scroll so a
    /// thumb drag needs no font measurement). Ours.
    total: usize,
    visible: usize,
}

impl Scroll {
    fn clamp(&mut self, total: usize, visible: usize) {
        self.total = total;
        self.visible = visible.max(1);
        self.top = self.top.min(total.saturating_sub(self.visible));
    }
    fn by(&mut self, delta: isize, total: usize, visible: usize) {
        self.total = total;
        self.visible = visible.max(1);
        let moved = self.top.saturating_add_signed(delta);
        self.top = moved.min(total.saturating_sub(self.visible));
    }
}

/// What a click on the window meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowClick {
    /// Not on the window.
    Outside,
    /// On the window; nothing for the app to do.
    Inside,
    /// The close button.
    Close,
    /// The trash button on the quest page: delete this quest from the book (`0x1155`; the
    /// engine's `<>btTrash` click).
    Delete(u32),
}

/// The two tab buttons' extended tooltip id and short hint (chunk 2059 `0x40` / `0x41`,
/// `0x009B87A0`'s `SetExtTooltip`).
pub fn tab_tip(tab: Tab) -> (u16, u16) {
    match tab {
        Tab::Active => TAB_TIPS[0],
        Tab::Solved => TAB_TIPS[1],
    }
}

/// The inventory window: art, page and the quest page's state.
pub struct QuestWindow {
    leather: Skin,
    frame: Skin,
    toggles: Vec<(Skin, Skin)>,
    selected: Skin,
    close: Skin,
    page_border: Skin,
    tab_skins: [Skin; 3],
    /// The two bars' pictures, thumbs and pressed arrows (`sbQuestMain`, `sbQuestDetail`).
    scroll_art: ScrollBarArt,
    page: Page,
    tab: Tab,
    chosen: Option<u32>,
    main_scroll: Scroll,
    detail_scroll: Scroll,
    /// While a bar's thumb is dragged: the press position and the first row it started from,
    /// one entry per list (0 main, 1 detail).
    drag: [Option<(i32, usize)>; 2],
    pointer: Option<(i32, i32)>,
}

fn inside(a: Area, x: i32, y: i32) -> bool {
    x >= a.0 && y >= a.1 && x < a.0 + a.2 as i32 && y < a.1 + a.3 as i32
}

impl QuestWindow {
    /// Load the window's art.
    pub fn build(loader: &mut AssetLoader) -> R<QuestWindow> {
        let mut toggles = Vec::new();
        for page in Page::ALL {
            toggles.push((
                Skin::load(
                    loader,
                    &format!("ui_btn_inv_toggle_{}_default", page.stem()),
                )?,
                Skin::load(
                    loader,
                    &format!("ui_btn_inv_toggle_{}_pressed", page.stem()),
                )?,
            ));
        }
        Ok(QuestWindow {
            leather: Skin::load(loader, "ui_bgr_inv_border_leather")?,
            frame: Skin::load(loader, "ui_bgr_inv_border")?,
            toggles,
            selected: Skin::load(loader, "ui_btn_inv_selectedscreen_38x39")?,
            close: Skin::load(loader, "ui_btn_inv_quit_default")?,
            page_border: Skin::load(loader, "ui_cnt_questbook_t2t3_border")?,
            tab_skins: [
                Skin::load(loader, "ui_btn_standardgold_default")?,
                Skin::load(loader, "ui_btn_standardgold_pressed")?,
                Skin::load(loader, "ui_btn_standardgold_disabled")?,
            ],
            scroll_art: ScrollBarArt::tall(loader),
            page: Page::Equipment,
            tab: Tab::Active,
            chosen: None,
            main_scroll: Scroll::default(),
            detail_scroll: Scroll::default(),
            drag: [None; 2],
            pointer: None,
        })
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn set_page(&mut self, page: Page) {
        self.page = page;
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.chosen = None;
            self.main_scroll = Scroll::default();
            self.detail_scroll = Scroll::default();
        }
    }

    /// The quest whose steps the right column shows.
    pub fn chosen(&self) -> Option<u32> {
        self.chosen
    }

    /// What the quest page's picture depends on besides its data: the tab, the chosen quest
    /// and the two columns' scroll (the window's paint key; without them a click laid the old
    /// picture back and the detail view never appeared - the round-63 quest row).
    pub fn paint_key(&self) -> (Tab, Option<u32>, usize, usize) {
        (
            self.tab,
            self.chosen,
            self.main_scroll.top,
            self.detail_scroll.top,
        )
    }

    pub fn choose(&mut self, quest: Option<u32>) {
        self.chosen = quest;
        self.detail_scroll = Scroll::default();
    }

    /// Whether a canvas position is on the window.
    pub fn contains(x: i32, y: i32) -> bool {
        inside(
            (WINDOW_POS.0, WINDOW_POS.1, WINDOW_SIZE.0, WINDOW_SIZE.1),
            x,
            y,
        )
    }

    /// The pointer moved (canvas pixels; `None` when it left the canvas).
    pub fn pointer_move(&mut self, at: Option<(i32, i32)>) {
        self.pointer = at;
    }

    /// The quest step whose long text the page shows for the pointer now (the step under it in
    /// the detail column), if any: all the pointer changes in the page's picture.
    pub fn hover_step(&self, data: &QuestbookData, fonts: &FontSet) -> Option<u32> {
        if self.page != Page::Questbook {
            return None;
        }
        let (px, py) = self.pointer?;
        let grid = at_window(DETAIL_GRID);
        if !inside(grid, px, py) {
            return None;
        }
        let face = fonts.get(FONT)?;
        let line = i32::from(face.table().line_height()).max(1);
        let (_, detail) = self.lists(data, fonts);
        let row = usize::try_from((py - grid.1) / line).unwrap_or(0) + self.detail_scroll.top;
        let id = detail.get(row)?.step?;
        data.quests
            .get(&id)
            .is_some_and(|e| !e.text.is_empty())
            .then_some(id)
    }

    /// The canvas rectangle of the `row`-th visible line of the quest list (`detail` false) or
    /// of the detail column (`detail` true), for the scenario harness's named targets.
    pub fn row_area(&self, detail: bool, row: usize, fonts: &FontSet) -> Option<Area> {
        let face = fonts.get(FONT)?;
        let line = i32::from(face.table().line_height()).max(1);
        let grid = at_window(if detail { DETAIL_GRID } else { MAIN_GRID });
        let n = i32::try_from(row).ok()?;
        (n * line + line <= grid.3 as i32).then_some((
            grid.0,
            grid.1 + n * line,
            grid.2,
            line as u32,
        ))
    }

    fn rows_visible(face: &FontAtlas, grid: Area) -> usize {
        let line = usize::from(face.table().line_height()).max(1);
        (grid.3 as usize / line).max(1)
    }

    fn lists(&self, data: &QuestbookData, fonts: &FontSet) -> (Vec<ListLine>, Vec<ListLine>) {
        let Some(face) = fonts.get(FONT) else {
            return (Vec::new(), Vec::new());
        };
        let width = |s: &str| face.text_width(s);
        let main = main_lines(data, self.tab, MAIN_GRID.2, &width);
        let detail = self
            .chosen
            .map(|q| detail_lines(data, q, DETAIL_GRID.2, &width))
            .unwrap_or_default();
        (main, detail)
    }

    /// A press at a canvas position. On the quest page it picks a tab, a row, the trash or
    /// scrolls.
    pub fn click(&mut self, x: i32, y: i32, data: &QuestbookData, fonts: &FontSet) -> WindowClick {
        if !Self::contains(x, y) {
            return WindowClick::Outside;
        }
        if inside(CLOSE_AREA, x, y) {
            return WindowClick::Close;
        }
        if self.page == Page::Questbook && inside(TRASH_AREA, x, y) {
            // The trash deletes the chosen quest (`0x1155` "Delete Quest"; UIG-10). Only a
            // quest the page lists now can be deleted: a stale choice after a tab change is
            // not shown, so the click does nothing.
            let chosen = self
                .chosen
                .filter(|q| data.quests.get(q).is_some_and(|e| data.listed(self.tab, e)));
            return chosen.map_or(WindowClick::Inside, WindowClick::Delete);
        }
        for page in Page::ALL {
            if inside(toggle_area(page), x, y) {
                self.page = page;
                return WindowClick::Inside;
            }
        }
        if self.page != Page::Questbook {
            return WindowClick::Inside;
        }
        self.drag = [None; 2];
        if inside(at_window(TAB_ACTIVE), x, y) {
            self.set_tab(Tab::Active);
        } else if inside(at_window(TAB_SOLVED), x, y) {
            self.set_tab(Tab::Solved);
        } else if let Some(face) = fonts.get(FONT) {
            let (main, detail) = self.lists(data, fonts);
            let line = i32::from(face.table().line_height()).max(1);
            let main_visible = Self::rows_visible(face, at_window(MAIN_GRID));
            let detail_visible = Self::rows_visible(face, at_window(DETAIL_GRID));
            let grid = at_window(MAIN_GRID);
            if inside(grid, x, y) {
                let row = usize::try_from((y - grid.1) / line).unwrap_or(0) + self.main_scroll.top;
                if let Some(quest) = main.get(row).and_then(|l| l.quest) {
                    self.choose(Some(quest));
                }
            }
            // The bars: the arrows step, the groove pages, the thumb starts a drag.
            let bars = self.bars();
            for (i, parts) in bars.iter().enumerate() {
                let (total, visible) = if i == 0 {
                    (main.len(), main_visible.max(1))
                } else {
                    (detail.len(), detail_visible.max(1))
                };
                let scroll = if i == 0 {
                    &mut self.main_scroll
                } else {
                    &mut self.detail_scroll
                };
                let hit = scrollbar::hit(parts, x, y, scroll.top, total, visible);
                if !hit.is_bar() {
                    continue;
                }
                if hit == ScrollHit::Thumb {
                    if let Some(slot) = self.drag.get_mut(i) {
                        *slot = Some((y, scroll.top));
                    }
                } else {
                    scroll.top = scrollbar::step(hit, scroll.top, total, visible);
                    scroll.clamp(total, visible);
                }
            }
        }
        WindowClick::Inside
    }

    /// The two bars' parts in canvas pixels (`sbQuestMain`, `sbQuestDetail`).
    pub fn bars(&self) -> [ScrollBarParts; 2] {
        [
            ScrollBarParts::tall(WINDOW_POS.0 + MAIN_SCROLL.0, WINDOW_POS.1 + MAIN_SCROLL.1),
            ScrollBarParts::tall_detail(
                WINDOW_POS.0 + DETAIL_SCROLL.0,
                WINDOW_POS.1 + DETAIL_SCROLL.1,
            ),
        ]
    }

    /// The pointer moved: a grabbed thumb follows it (the lists' sizes are kept by the last
    /// scroll, so no font measurement is needed here).
    pub fn drag_to(&mut self, y: i32) {
        if self.page != Page::Questbook {
            return;
        }
        let bars = self.bars();
        for (i, parts) in bars.iter().enumerate() {
            let scroll = if i == 0 {
                &mut self.main_scroll
            } else {
                &mut self.detail_scroll
            };
            let Some((grab, top0)) = self.drag.get(i).copied().flatten() else {
                continue;
            };
            scroll.top = scrollbar::drag(parts, top0, scroll.total, scroll.visible, grab, y);
        }
    }

    /// The button came up: the drags and the pressed arrows end.
    pub fn pointer_up(&mut self) {
        self.drag = [None; 2];
    }

    /// The wheel turned over a canvas position (`notches` > 0 scrolls down).
    pub fn wheel(&mut self, x: i32, y: i32, notches: i32, data: &QuestbookData, fonts: &FontSet) {
        if self.page != Page::Questbook {
            return;
        }
        let Some(face) = fonts.get(FONT) else { return };
        let (main, detail) = self.lists(data, fonts);
        let delta = isize::try_from(notches).unwrap_or(0) * 3;
        if x < WINDOW_POS.0 + 620 {
            let visible = Self::rows_visible(face, at_window(MAIN_GRID));
            self.main_scroll.by(delta, main.len(), visible);
        } else {
            let visible = Self::rows_visible(face, at_window(DETAIL_GRID));
            self.detail_scroll.by(delta, detail.len(), visible);
        }
        let _ = y;
    }

    /// Draw the window's frame: the art, the six toggles and the close button. The character
    /// window ([`crate::charwin`]) draws the page's content between this and
    /// [`QuestWindow::draw_page`].
    pub fn draw_frame(&self, p: &mut Paint) {
        self.draw_frame_bare(p);
        self.draw_toggles(p);
    }

    /// The page toggles alone: the inventory window lays the (warmed) frame back and draws
    /// these over it, the page's pressed state being the only thing about them that changes.
    pub fn draw_toggles(&self, p: &mut Paint) {
        for (page, (default, pressed)) in Page::ALL.iter().zip(&self.toggles) {
            let (x, y, _, _) = toggle_area(*page);
            if *page == self.page {
                p.skin(pressed, x, y);
                p.skin(&self.selected, x, y);
            } else {
                p.skin(default, x, y);
            }
        }
    }

    /// The frame without the page toggles: leather, border and close button. The merchant page
    /// shows no toggle column (UI-01-90).
    pub fn draw_frame_bare(&self, p: &mut Paint) {
        p.skin(&self.leather, WINDOW_POS.0, WINDOW_POS.1);
        p.skin(&self.frame, WINDOW_POS.0, WINDOW_POS.1);
        p.skin(&self.close, CLOSE_AREA.0, CLOSE_AREA.1);
    }

    /// Draw the quest page when the window is on it.
    pub fn draw_page(&self, p: &mut Paint, data: &QuestbookData) {
        if self.page != Page::Questbook {
            return;
        }
        let line = p.line_height(FONT).max(1);
        let (bx, by, _, _) = at_window(PAGE_BORDER);
        p.skin(&self.page_border, bx, by);
        // Tabs: the shown tab takes the disabled look (draft).
        for (area, tab, caption) in [
            (TAB_ACTIVE, Tab::Active, &data.texts.tab_active),
            (TAB_SOLVED, Tab::Solved, &data.texts.tab_solved),
        ] {
            let (x, y, w, h) = at_window(area);
            let skin = if self.tab == tab {
                &self.tab_skins[2]
            } else {
                &self.tab_skins[0]
            };
            p.skin(skin, x, y);
            let font = if p.layout.get(TAB_FONT).is_some() {
                TAB_FONT
            } else {
                FONT
            };
            let th = p.line_height(font);
            p.text(
                font,
                x + i32::try_from(w).unwrap_or(0) / 2,
                y + (i32::try_from(h).unwrap_or(0) - th) / 2,
                caption,
                if self.tab == tab { SOLVED } else { TOOLTIP },
                TextAlign::Centre,
            );
        }
        let (main, detail) = self.lists_layout(data, p.layout);
        self.draw_column(p, at_window(MAIN_GRID), &main, self.main_scroll, true);
        self.draw_column(
            p,
            at_window(DETAIL_GRID),
            &detail,
            self.detail_scroll,
            false,
        );
        // The chosen quest's title above the steps (draft).
        if let Some(entry) = self
            .chosen
            .filter(|q| data.shown(*q))
            .and_then(|q| data.quests.get(&q))
        {
            let (hx, hy) = (DETAIL_HEAD.0 + WINDOW_POS.0, DETAIL_HEAD.1 + WINDOW_POS.1);
            let wrapped = wrap(&entry.title, DETAIL_GRID.2, &|s| p.text_width(FONT, s));
            if let Some(first) = wrapped.first() {
                p.text(FONT, hx, hy, first, HEADER, TextAlign::Left);
            }
        }
        // Scrollbars: each bar's own picture (both arrow heads included) and the thumb sized to
        // the visible share and placed by the scroll.
        let bars = self.bars();
        for (parts, scroll, total, grid) in [
            (bars[0], self.main_scroll, main.len(), MAIN_GRID),
            (bars[1], self.detail_scroll, detail.len(), DETAIL_GRID),
        ] {
            let visible = (grid.3 as usize / usize::try_from(line).unwrap_or(1)).max(1);
            scrollbar::draw(p, &self.scroll_art, &parts, scroll.top, total, visible);
        }
        // The step under the pointer shows its text as the row's hint, drawn by the shell's
        // tooltip at the pointer ([`QuestWindow::hover_step`]; 0x009C7750).
    }

    fn lists_layout(
        &self,
        data: &QuestbookData,
        fonts: &FontSet,
    ) -> (Vec<ListLine>, Vec<ListLine>) {
        self.lists(data, fonts)
    }

    fn draw_column(
        &self,
        p: &mut Paint,
        grid: Area,
        lines: &[ListLine],
        scroll: Scroll,
        mark_chosen: bool,
    ) {
        let line = p.line_height(FONT).max(1);
        let visible = (grid.3 as usize / usize::try_from(line).unwrap_or(1)).max(1);
        let mut scroll = scroll;
        scroll.clamp(lines.len(), visible);
        for (n, l) in lines.iter().skip(scroll.top).take(visible).enumerate() {
            let y = grid.1 + line * i32::try_from(n).unwrap_or(0);
            if mark_chosen && l.quest.is_some() && l.quest == self.chosen {
                p.fill((grid.0, y, grid.2, line as u32), [90, 70, 30, 150]);
            }
            p.text(
                FONT,
                grid.0 + l.indent,
                y,
                &l.text,
                l.colour,
                TextAlign::Left,
            );
        }
    }
}

/// The window's rectangle as a drawing [`Rect`].
pub fn window_rect() -> Rect {
    rect((WINDOW_POS.0, WINDOW_POS.1, WINDOW_SIZE.0, WINDOW_SIZE.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(id: u32, parent: u32, main: bool, state: u8, solved: u16, order: u32) -> QuestEntry {
        QuestEntry {
            id,
            parent,
            main,
            title: format!("Quest {id}"),
            text: format!("Text {id}"),
            state,
            solved,
            order,
        }
    }

    fn data() -> QuestbookData {
        QuestbookData::new(
            [
                q(14, 0, true, 3, 0, 2),
                q(15, 14, false, 4, 1, 3),
                q(16, 14, false, 3, 0, 4),
                q(17, 14, false, 0, 0, 5),
                q(1, 0, false, 4, 1, 1),
                q(12, 0, true, 4, 1, 0),
            ],
            QuestTexts::default(),
        )
    }

    fn fixed(s: &str) -> u32 {
        s.chars().count() as u32 * 6
    }

    #[test]
    fn a_quest_is_on_exactly_one_tab_the_solved_one_only_when_fully_done() {
        // Owner 2026-11-22 (QUEST-01-3a): 14 has the open step 16, so it is Active only; 12 and 1 are fully done, so Solved only.
        let d = data();
        let (main, side) = d.top_level(Tab::Active);
        assert_eq!(main.iter().map(|e| e.id).collect::<Vec<_>>(), vec![14]);
        assert!(side.is_empty());
        let (main, side) = d.top_level(Tab::Solved);
        assert_eq!(main.iter().map(|e| e.id).collect::<Vec<_>>(), vec![12]);
        assert_eq!(side.iter().map(|e| e.id).collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn steps_are_the_known_descendants_depth_first() {
        // 0x0062D700 asks slot 142 (0x00650E60) per level: under a known parent the children
        // whose state is not unknown, under an unknown parent those solved at least once.
        let mut d = data();
        d.quests.insert(18, q(18, 15, false, 3, 0, 6));
        // 19 hangs under the unknown 17 and was solved once: 17 is not listed, so neither is 19.
        d.quests.insert(19, q(19, 17, false, 4, 1, 7));
        let steps: Vec<(u32, usize)> = d.steps(14).iter().map(|(e, n)| (e.id, *n)).collect();
        assert_eq!(steps, vec![(15, 0), (18, 1), (16, 0)]);
        // The detail view of the unknown 17 (reachable only through the solved tab's rows) lists
        // its children solved at least once.
        let steps: Vec<u32> = d.steps(17).iter().map(|(e, _)| e.id).collect();
        assert_eq!(steps, vec![19]);
    }

    #[test]
    fn a_step_row_leads_with_its_marker() {
        // 0x009C7750: U+208A before a solved step, U+208B before the others.
        let mut d = data();
        d.quests.insert(18, q(18, 15, false, 3, 0, 6));
        let lines = detail_lines(&d, 14, 400, &fixed);
        assert!(!lines.is_empty());
        for l in &lines {
            let e = d.quests.get(&l.step.unwrap_or(0)).unwrap();
            let want = if e.state == STATE_SOLVED {
                '\u{8a}'
            } else {
                '\u{8b}'
            };
            assert_eq!(l.text.chars().next(), Some(want), "{}", l.text);
        }
    }

    #[test]
    fn an_orphan_child_is_listed_at_the_top_level() {
        let d = QuestbookData::new([q(30, 29, false, 3, 0, 0)], QuestTexts::default());
        let (_, side) = d.top_level(Tab::Active);
        assert_eq!(side.len(), 1);
    }

    #[test]
    fn the_centre_list_has_the_headings_of_the_original() {
        let d = data();
        let lines = main_lines(&d, Tab::Active, 200, &fixed);
        let text: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(text, vec!["Main Quests", "Quest 14"]);
        assert_eq!(lines[0].colour, HEADER);
        assert_eq!(lines[1].colour, UNSOLVED);
        let solved = main_lines(&d, Tab::Solved, 200, &fixed);
        assert_eq!(solved[1].colour, SOLVED);
        let empty = main_lines(&QuestbookData::default(), Tab::Active, 200, &fixed);
        assert_eq!(empty.len(), 2);
        assert_eq!(empty[1].text, "No Entries");
    }

    #[test]
    fn long_titles_wrap_and_only_the_first_line_selects() {
        let mut d = data();
        d.quests.get_mut(&14).unwrap().title = "alpha beta gamma delta".into();
        let lines = main_lines(&d, Tab::Active, 11 + 60, &fixed);
        let quest14: Vec<&ListLine> = lines
            .iter()
            .filter(|l| {
                l.text.starts_with("alpha")
                    || l.text.starts_with("gamma")
                    || l.text.starts_with("beta")
                    || l.text.starts_with("delta")
            })
            .collect();
        assert!(quest14.len() >= 2);
        assert_eq!(quest14[0].quest, Some(14));
        assert_eq!(quest14[1].quest, None);
    }

    #[test]
    fn wrapping_breaks_a_word_wider_than_the_line() {
        let lines = wrap("abcdefghij", 30, &fixed);
        assert!(lines.len() >= 2);
        assert!(lines.iter().all(|l| fixed(l) <= 30));
        assert_eq!(lines.concat(), "abcdefghij");
    }

    #[test]
    fn toggles_sit_in_a_column_on_the_window_edge() {
        assert_eq!(toggle_area(Page::CharInfo), (34 + 26, 91 + 67, 38, 39));
        assert_eq!(
            toggle_area(Page::Questbook),
            (34 + 26, 91 + 67 + 225, 38, 39)
        );
        assert!(QuestWindow::contains(34, 91));
        assert!(!QuestWindow::contains(33, 91));
        assert!(!QuestWindow::contains(34 + 972, 91));
    }

    #[test]
    fn scrolling_stays_inside_the_list() {
        let mut s = Scroll::default();
        s.by(5, 12, 10);
        assert_eq!(s.top, 2);
        s.by(-9, 12, 10);
        assert_eq!(s.top, 0);
        s.by(3, 4, 10);
        assert_eq!(s.top, 0);
    }

    #[test]
    fn the_trash_button_hides_the_chosen_quest_and_its_steps() {
        // UIG-10: the inventory window's `<>btTrash` (window (29, 378), 32 x 33) deletes the
        // chosen quest from the book (hint 0x1155 "Delete Quest"); the page hides it on both
        // tabs and in its parent's steps.
        let mut d = data();
        let fonts = FontSet::new();
        let mut w = QuestWindowForTest::new();
        w.set_page(Page::Questbook);
        w.choose(Some(14));
        let (x, y) = (TRASH_AREA.0 + 1, TRASH_AREA.1 + 1);
        assert_eq!(w.click(x, y, &d, &fonts), WindowClick::Delete(14));
        d.delete(14);
        assert!(d.hidden.contains(&14) && d.hidden.contains(&15) && d.hidden.contains(&16));
        let (main, side) = d.top_level(Tab::Active);
        assert!(
            main.is_empty() && side.is_empty(),
            "14 and its steps are gone"
        );
        // The quest chosen before the delete is no longer listed: a second click says nothing.
        w.choose(Some(14));
        assert_eq!(w.click(x, y, &d, &fonts), WindowClick::Inside);
        // The other book entries stay.
        let (main, side) = d.top_level(Tab::Solved);
        assert_eq!(main.iter().map(|e| e.id).collect::<Vec<_>>(), vec![12]);
        assert_eq!(side.iter().map(|e| e.id).collect::<Vec<_>>(), vec![1]);
        assert!(d.steps(14).is_empty());
    }

    #[test]
    fn the_tabs_carry_the_engines_hover_hints() {
        // UIG-11: 0x009B87A0 sets the extended tooltips 0x40 / 0x41 on the two tab buttons
        // ("Click here to view unsolved quests." / "... quests you have completed.") and the
        // captions 0x1153 / 0x1154 as their short hints.
        assert_eq!(tab_tip(Tab::Active), (0x40, 0x1153));
        assert_eq!(tab_tip(Tab::Solved), (0x41, 0x1154));
    }

    /// A quest window with no art, for the press tests (`build` loads meshes).
    struct QuestWindowForTest(QuestWindow);

    impl QuestWindowForTest {
        fn new() -> QuestWindowForTest {
            QuestWindowForTest(QuestWindow {
                leather: crate::skin::Skin::empty(),
                frame: crate::skin::Skin::empty(),
                toggles: Vec::new(),
                selected: crate::skin::Skin::empty(),
                close: crate::skin::Skin::empty(),
                page_border: crate::skin::Skin::empty(),
                tab_skins: Default::default(),
                scroll_art: ScrollBarArt::default(),
                page: Page::Questbook,
                tab: Tab::Active,
                chosen: None,
                main_scroll: Scroll::default(),
                detail_scroll: Scroll::default(),
                drag: [None; 2],
                pointer: None,
            })
        }

        fn set_page(&mut self, page: Page) {
            self.0.page = page;
        }

        fn choose(&mut self, quest: Option<u32>) {
            self.0.choose(quest);
        }

        fn click(&mut self, x: i32, y: i32, data: &QuestbookData, fonts: &FontSet) -> WindowClick {
            self.0.click(x, y, data, fonts)
        }
    }
}

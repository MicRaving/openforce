// SPDX-License-Identifier: GPL-3.0-or-later
//! The save/load window: the in-game save dialog (`CUiSave`, `UI-01-23`) and the pre-game
//! saved-game list (`CUiMenuPreLoad`'s `cntLoad` panel, `UI-01-21`). One window, two modes:
//! Save (writes an OpenForce save under the typed label) and Load (opens a save, retail or
//! OpenForce). Rows are built by the app from `saves::list_saves`; a row that does not parse
//! carries a named refusal instead of a panic.
//!
//! Two layouts ([`ListStyle`]): the **popup** (the in-game dialog, and the list the pre-game
//! screen used before round 41) and the **pregame** list, drawn inline in the campaign screen's
//! right-hand panel (`Screenshots/campaign.png`: rows, info lines and the map frame only; its
//! Delete and Load Game buttons and the nav buttons belong to the screen, see `pregame.rs`).
//!
//! Layout rectangles are the engine's `(x, y, w, h)` from `CUiSave_vt195 @ 0x00A21870` and
//! `CUiMenuPreLoad_vt195 @ 0x009FAE50` (see `docs/spec/UI-01.md`); the pregame list's rectangles
//! are measured on the campaign capture (canvas pixels, ours).

// The row list is indexed by the window's own pressed/selected positions, all bounds-checked
// against `entries.len()` before use; the UI crates may relax the indexing lint (CLAUDE.md).
#![allow(clippy::indexing_slicing)]

use sf_render::R;

use std::sync::Arc;

use sf_render::gpu::Frame;
use sf_render::hud::{Rect, Surface};

use crate::assets::AssetLoader;
use crate::paint::{Paint, TextAlign};
use crate::scrollbar::{self, ScrollBarArt, ScrollBarParts, ScrollHit};
use crate::skin::{Skin, UiScale};
use crate::text::{FontSet, UiStrings};
use crate::tree::{Kept, Painted, Tree};
use crate::viewport::{Viewport, CANVAS_HEIGHT, CANVAS_WIDTH};

/// The mode the window is opened in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SaveLoadMode {
    /// In-game: write the running world under the typed label.
    Save,
    /// In-game or main menu: open a save.
    Load,
}

/// Which layout the window is drawn and hit-tested in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListStyle {
    /// The framed popup (`CUiSave`): header, name edit, Back / OK / Delete buttons.
    Popup,
    /// The pre-game screen's right panel: rows, info lines and the map frame only.
    Pregame,
}

/// The mods and the rules hash a save recorded (OpenForce's extras image, `extras::TuningRecord`):
/// `None` on a row whose file recorded none (a retail save, or one played on the shipped rules
/// with no mods). The load list compares it with the running game's (`mod_mismatch`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveTuning {
    /// The mods in load order.
    pub mods: Vec<String>,
    /// The hash of the rules the save was played under.
    pub rules_hash: u64,
    /// The mod set's stable content hash (`sf_mod::ModSet::hash`, SAVE-01-T9 version 4): an
    /// edited mod keeps its id but changes its content, so the ids alone cannot tell the two
    /// runs apart. Empty on a save written before the record carried it.
    pub mods_hash: String,
}

/// The look a save records of its hero (SAVE-01-04): the figure display is built from these two and
/// the worn items (0x00A04280 -> 0x00A338E0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveLook {
    pub female: bool,
    pub head: u16,
}

/// One row of the list.
#[derive(Clone, Debug)]
pub struct SaveRow {
    pub label: String,
    pub map: String,
    pub level: u8,
    pub timestamp: u32,
    /// True for a character save (starts a new game with that hero).
    pub is_char: bool,
    /// The hero the save belongs to (the pre-game screen lists a hero's saves together).
    pub player: String,
    /// `Some(reason)` when the file could not be read: the row is then disabled for loading.
    pub damaged: Option<String>,
    /// The save's screenshot: 128 x 128 BGR bytes (the save-info chunk's display export, SAVE-01),
    /// None when the save stored none.
    pub frame: Option<std::sync::Arc<Vec<u8>>>,
    /// The mods and the rules the save was played under, when it recorded them.
    pub tuning: Option<SaveTuning>,
    /// The saving hero's equipment item ids, slots 0..15 (the save-info chunk's copy of the
    /// figure record's slot array, SAVE-01-04); empty when the save named none. The campaign
    /// screen dresses its 3-D preview from these.
    pub equipment: Vec<u16>,
    /// The saving hero's sex and head (the save-info chunk's flag byte and head word,
    /// SAVE-01-04); `None` when the save names none. The campaign screen's 3-D figure has them.
    pub look: Option<SaveLook>,
    /// The file the row was read from (empty for a synthetic row). The import panel lists the
    /// savegames of two folders and imports the row's **own** file (`0x00A09B70`'s row names the
    /// save; `0x00A097B0` starts the game from the picked row), so the path travels with it.
    pub path: String,
}

/// The two lines of the mod-mismatch warning (`lbHeaderModDesync`, UI-01-64) for a save and the
/// running game's tuning: `None` when they agree, or when the save recorded nothing and the game
/// runs the defaults. A mismatch is a warning, never a refusal (`docs/MODS.md` 6.2).
pub fn mod_mismatch(save: Option<&SaveTuning>, run: Option<&SaveTuning>) -> Option<[String; 2]> {
    let listed = |t: Option<&SaveTuning>| -> String {
        match t.filter(|t| !t.mods.is_empty()) {
            Some(t) => t.mods.join(", "),
            None => "no mods".to_string(),
        }
    };
    if save == run {
        return None;
    }
    // A save with a record of plain defaults is the same game as one without a record.
    let plain = |t: &SaveTuning| t.mods.is_empty() && t.mods_hash.is_empty();
    if save.map(plain).unwrap_or(true) && run.map(plain).unwrap_or(true) {
        return None;
    }
    // The same mods in the same order can still differ in content (an edited mod,
    // SAVE-01-T9 version 4): the record's content hash is the tell.
    let edited = match (save, run) {
        (Some(s), Some(r)) => s.mods == r.mods && s.mods_hash != r.mods_hash,
        _ => false,
    };
    let mut saved = format!("saved with {}", listed(save));
    if edited {
        saved.push_str(" (content changed)");
    }
    let mut now = format!("this game: {}", listed(run));
    if let Some(now_hash) = run.map(|t| t.rules_hash) {
        now.push_str(&format!(" (rules {now_hash:016x})"));
    }
    // Line 1 is short (the in-game popup has one line of room); line 2 names the running side.
    Some([saved, now])
}

/// What the window asked for.
#[derive(Clone, Debug)]
pub enum SaveLoadEvent {
    Save(String),
    Load(usize),
    Delete(usize),
    Back,
}

/// A button of the in-game save/load popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupButton {
    Back,
    Ok,
    Delete,
}

/// The window.
pub struct SaveLoadWindow {
    pub mode: SaveLoadMode,
    style: ListStyle,
    geo: &'static Geometry,
    outer: Skin,
    /// The outer frame's own alpha pass (`ui_savegame_menu_outer_border_transparency`): the
    /// black ground inside the frame, drawn under the frame in the popup only (the pre-game
    /// list keeps its own frame shade). As authored: every submesh's material is mode 6
    /// (`ONE_INVSRCALPHA`, RENDER-01-03) at opacity 249 (material +0x0B, measured), and its
    /// texels are black at alpha 255 inside, so the panel reads near-opaque black.
    /// `None` when the install lacks it (the popup then draws the frame alone).
    shade: Option<Skin>,
    inner: Skin,
    back: Skin,
    accept: Skin,
    delete: Skin,
    /// The pressed faces of Back, OK and Delete (`_pressed`, UI-01-11: pressed while the mouse
    /// is down on the button).
    back_pressed: Skin,
    accept_pressed: Skin,
    delete_pressed: Skin,
    /// The popup button the left button went down on, and where the pointer is now.
    down: Option<PopupButton>,
    pointer: (i32, i32),
    entries: Vec<SaveRow>,
    selected: Option<usize>,
    scroll: usize,
    pub name: String,
    confirm_delete: bool,
    confirm_overwrite: bool,
    captions: Captions,
    /// The bar's own picture, its thumb and its arrows' pressed faces (`sbGames`).
    scroll_art: ScrollBarArt,
    /// While the thumb is dragged: the press's y and the first row it started from.
    drag: Option<(i32, usize)>,
    /// The press went down on the bar: the release is the bar's, not a row's or a button's.
    bar_press: bool,
    /// The player's name under the header.
    player: String,
    /// The name edit shows its text selected until the first edit replaces it.
    name_selected: bool,
    /// The tuning the running game resolved (its mods and rules hash), for the mod-mismatch
    /// warning; `None` for the shipped rules with no mods.
    run_tuning: Option<SaveTuning>,
    /// The standard confirm box's picture and its small gold button (the same art and place as
    /// the game menu's and the Delete Character confirm: SAVE-01-D2); `None` when the install
    /// lacks them (the box then draws plain).
    confirm_art: Option<Skin>,
    confirm_button: Option<Skin>,
    /// Counts the changes that repaint the whole picture (Look::epoch).
    epoch: u64,
}

/// The confirm box over the popup (`CUiConfirm` 0x00A03980 / `CUiConfirmAlt` 0x009ACE70: the
/// dialogue art, the text, OK and Back; places as `pregame::CONFIRM_BOX`).
const CONFIRM_BOX: (i32, i32, u32, u32) = (351, 269, 322, 229);
const CONFIRM_TEXT: (i32, i32, u32, u32) = (402, 320, 214, 66);
const CONFIRM_OK: (i32, i32, u32, u32) = (381, 409, 122, 32);
const CONFIRM_BACK: (i32, i32, u32, u32) = (519, 409, 122, 32);
/// The screen layer behind the box: opacity 0.2 (0x00A03980, see `pregame::CONFIRM_VEIL`).
const CONFIRM_VEIL: u8 = 51;

/// The parts of one layout, in canvas pixels.
struct Geometry {
    /// The row grid: its rectangle is the click area of the rows.
    grid: (i32, i32, u32, u32),
    /// The first row's top edge.
    rows_top: i32,
    /// Whole rows the grid shows.
    visible: usize,
    /// The info label's rectangle (its three lines, or a pending question).
    info: (i32, i32, u32, u32),
    /// The info label's first line.
    info_top: i32,
    /// The map shot's frame.
    map: (i32, i32, u32, u32),
    /// The right edge of the date column.
    date_right: i32,
    /// The scrollbar's corner; `None` when the layout draws none.
    scrollbar: Option<(i32, i32)>,
}

const OUTER: (i32, i32, u32, u32) = (296, 76, 433, 620);
const INNER: (i32, i32, u32, u32) = (331, 171, 368, 455);
/// The map shot's rectangle in the popup: the dialog's frame art (`inner`, canvas x 455 to 572,
/// y 528 to 617) has a 2-3 px border, so the picture fills what is inside it: 3 px right of and
/// 3 px above the Init's (455, 534) (owner, r66; the frame art is drawn over the picture, as in
/// `Screenshots/savemenu.png`, where the corners are the art's rounded ones).
const MAP_SHOT: (i32, i32, u32, u32) = (458, 531, 112, 83);
const HEADER: (i32, i32) = (512, 105);
const NAME_LABEL: (i32, i32) = (346, 165);
const NAME_EDIT: (i32, i32, u32, u32) = (370, 165, 243, 33);
const GRID: (i32, i32, u32, u32) = (347, 190, 320, 266);
const INFO: (i32, i32, u32, u32) = (347, 480, 320, 59);
const DELETE: (i32, i32, u32, u32) = (455, 635, 117, 33);
const BACK: (i32, i32, u32, u32) = (348, 586, 57, 50);
const OK: (i32, i32, u32, u32) = (628, 586, 57, 50);
/// A string-grid row (measured on the owner's capture: an 18-px pitch for the 16-px font 6).
const ROW_H: i32 = 18;
/// Whole rows in the 266-px grid.
const VISIBLE: usize = 14;
/// The first row's top and the info label's first line (measured on the capture; the grid and
/// label rectangles of UI-01-64 stay the click areas).
const ROWS_TOP: i32 = 186;
const INFO_TOP: i32 = 466;
/// The name label and the edit text sit one font line above their stored `y` (measured on the
/// capture, UI-01-64); the title is placed by the engine label's baseline 105 instead (UI-01-382).
const LINE: i32 = 16;
/// `<Ctrl>sbGames` (UI-01-64): the 40 x 267 art at this corner; the arrows and the groove are
/// the questbook scrollbar's (same art, same size; `0x00A21870`).
const SCROLLBAR: (i32, i32) = (670, 193);
/// The popup's groove and its two arrow buttons, for the repaint book above and the harness's
/// named targets (`ScrollBarParts::tall`'s offsets inside the 40 x 267 bar).
const ARROW_UP: (i32, i32, u32, u32) = (SCROLLBAR.0 + 3, SCROLLBAR.1 + 3, 32, 27);
const ARROW_DOWN: (i32, i32, u32, u32) = (SCROLLBAR.0 + 3, SCROLLBAR.1 + 234, 32, 27);
const TRACK: (i32, i32, u32, u32) = (SCROLLBAR.0 + 15, SCROLLBAR.1 + 36, 10, 192);
/// The selected row's bar and the name edit's selected text (measured on the owner's capture
/// `Screenshots/savemenu.png`: (0, 66, 204)).
const SELECTION: [u8; 4] = [0, 66, 204, 255];
/// Right edge of the date column (measured on the capture: just inside the scrollbar).
const DATE_RIGHT: i32 = 672;
/// Ink of the info labels and of the player line (measured on the capture).
const LABEL_INK: [u8; 3] = [170, 170, 170];
const PLAYER_INK: [u8; 3] = [184, 164, 75];
const HEADER_INK: [u8; 3] = [232, 186, 76];
/// The player's name under the header (centred on the capture: 21 px under the title).
const PLAYER_LINE: (i32, i32) = (521, 116);
/// `<Ctrl>lbHeaderModDesync` (UI-01-64): its rectangle is (51, 55, 320, 59) from the pre-game
/// panel's origin (500, 51). Ours draws two font-8 lines above the first row.
const MOD_DESYNC: (i32, i32) = (551, 112);
/// The in-game dialog's one-line warning: under the title, above the name row.
const POPUP_WARNING: (i32, i32) = (347, 149);
/// The mod-mismatch text and the row that carries one.
const WARNING_INK: [u8; 3] = [232, 186, 76];

/// The popup's layout: the in-game dialog's rectangles above.
const POPUP_GEO: Geometry = Geometry {
    grid: GRID,
    rows_top: ROWS_TOP,
    visible: VISIBLE,
    info: INFO,
    info_top: INFO_TOP,
    map: MAP_SHOT,
    date_right: DATE_RIGHT,
    scrollbar: Some(SCROLLBAR),
};

/// The pre-game screen's right panel (`Screenshots/campaign.png`, canvas pixels, ours): the
/// list box is (549, 145) to (906, 433); fifteen 18-px rows start at 160; the info lines sit at
/// 444, 462 and 480 (their centres are 451, 469 and 488 on the capture); the map frame is at
/// (673, 510). The pre-game list has no scrollbar art.
const PREGAME_GEO: Geometry = Geometry {
    grid: (560, 160, 320, 270),
    rows_top: 160,
    visible: 15,
    info: (560, 444, 320, 54),
    info_top: 444,
    map: (673, 505, 116, 86),
    date_right: 886,
    scrollbar: None,
};

/// The pre-game list's frame (`imgBorderLoad`), measured on the capture: canvas (549, 145) to
/// (910, 542).
const PREGAME_BORDER: (i32, i32, u32, u32) = (549, 145, 362, 397);

fn geometry(style: ListStyle) -> &'static Geometry {
    match style {
        ListStyle::Popup => &POPUP_GEO,
        ListStyle::Pregame => &PREGAME_GEO,
    }
}

impl Geometry {
    /// The bar's parts in canvas pixels, where the layout draws one.
    fn bar(&self) -> Option<ScrollBarParts> {
        self.scrollbar.map(|(x, y)| ScrollBarParts::tall(x, y))
    }
}

/// UI string ids of the window (chunk 2058; the spec's hex ids are these in decimal).
mod ids {
    pub const SAVE_GAME: u16 = 6802;
    pub const LOAD_GAME: u16 = 4452;
    pub const NAME: u16 = 4568;
    pub const LEVEL: u16 = 4425;
    pub const ISLE: u16 = 6502;
    pub const DATE_TIME: u16 = 6503;
    pub const DELETE: u16 = 6500;
    pub const OVERWRITE_ASK: u16 = 6495;
    pub const DELETE_ASK: u16 = 6498;
}

/// The window's captions, resolved once from the install's string table.
#[derive(Clone, Debug)]
struct Captions {
    header_save: String,
    header_load: String,
    name: String,
    level: String,
    isle: String,
    date_time: String,
    delete: String,
    overwrite_ask: String,
    delete_ask: String,
    /// The confirm box's buttons: OK (0x11D1) and Back (0x116B).
    ok: String,
    back_caption: String,
}

impl Captions {
    fn new(strings: &UiStrings) -> Self {
        let text = |id: u16, fallback: &str| strings.resolve(id).unwrap_or(fallback).to_string();
        Self {
            header_save: text(ids::SAVE_GAME, "Save Game"),
            header_load: text(ids::LOAD_GAME, "Load Game"),
            name: text(ids::NAME, "Name"),
            level: text(ids::LEVEL, "Level"),
            isle: text(ids::ISLE, "Isle"),
            date_time: text(ids::DATE_TIME, "Date/Time"),
            delete: text(ids::DELETE, "Delete"),
            overwrite_ask: text(
                ids::OVERWRITE_ASK,
                "Do you really want to overwrite this savegame?",
            ),
            delete_ask: text(ids::DELETE_ASK, "Really delete this savegame?"),
            ok: text(0x11D1, "OK"),
            back_caption: text(0x116B, "Back"),
        }
    }
}

/// `DD.MM.YYYY HH:MM:SS` of a Unix time (UTC; the saves carry no zone). Empty for 0.
pub fn format_stamp(secs: u32) -> String {
    if secs == 0 {
        return String::new();
    }
    let days = i64::from(secs / 86_400);
    let rest = secs % 86_400;
    // Civil date from a day count (proleptic Gregorian, epoch 1970-01-01).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{day:02}.{month:02}.{year} {:02}:{:02}:{:02}",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

impl SaveLoadWindow {
    /// The in-game popup (Save or Load mode).
    pub fn new(loader: &mut AssetLoader, strings: &UiStrings, mode: SaveLoadMode) -> R<Self> {
        Self::build(loader, strings, mode, ListStyle::Popup)
    }

    /// The pre-game screen's inline saved-games list (Load mode, drawn in the right panel).
    pub fn new_pregame(loader: &mut AssetLoader, strings: &UiStrings) -> R<Self> {
        Self::build(loader, strings, SaveLoadMode::Load, ListStyle::Pregame)
    }

    fn build(
        loader: &mut AssetLoader,
        strings: &UiStrings,
        mode: SaveLoadMode,
        style: ListStyle,
    ) -> R<Self> {
        Ok(Self {
            mode,
            style,
            geo: geometry(style),
            outer: Skin::load(loader, "ui_savegame_menu_outer_border")?,
            shade: Skin::load(loader, "ui_savegame_menu_outer_border_transparency").ok(),
            inner: Skin::load(loader, "ui_savegame_menu_inner_border")?,
            back: Skin::load(loader, "ui_btn_nav_back_default")?,
            accept: Skin::load(loader, "ui_btn_nav_accept_default")?,
            delete: Skin::load(loader, "ui_btn_nav_gold_default")?,
            back_pressed: Skin::load(loader, "ui_btn_nav_back_pressed")?,
            accept_pressed: Skin::load(loader, "ui_btn_nav_accept_pressed")?,
            delete_pressed: Skin::load(loader, "ui_btn_nav_gold_pressed")?,
            down: None,
            pointer: (-1, -1),
            entries: Vec::new(),
            selected: None,
            scroll: 0,
            name: String::new(),
            confirm_delete: false,
            confirm_overwrite: false,
            captions: Captions::new(strings),
            scroll_art: ScrollBarArt::tall(loader),
            drag: None,
            bar_press: false,
            player: String::new(),
            name_selected: false,
            run_tuning: None,
            confirm_art: Skin::load(loader, "ui_savegame_menu_dialogue").ok(),
            confirm_button: Skin::load(loader, "ui_btn_standardgold_small_default").ok(),
            epoch: 0,
        })
    }

    /// The layout this window is drawn in.
    pub fn style(&self) -> ListStyle {
        self.style
    }

    /// The tuning the running game resolved: a row that records another one gets the
    /// mod-mismatch warning (`mod_mismatch`).
    pub fn set_run_tuning(&mut self, tuning: Option<SaveTuning>) {
        self.run_tuning = tuning;
        self.epoch += 1;
    }

    /// The mod-mismatch warning of row `i`, if the save was played under other mods or rules.
    pub fn row_warning(&self, i: usize) -> Option<[String; 2]> {
        let row = self.entries.get(i)?;
        mod_mismatch(row.tuning.as_ref(), self.run_tuning.as_ref())
    }

    /// The player (hero) name drawn under the header.
    pub fn set_player(&mut self, name: String) {
        self.player = name;
        self.epoch += 1;
    }

    /// The name a new save starts with, filled into the edit and selected so typing replaces it.
    /// The shell names it after the map being played (r63, item 19).
    pub fn set_new_name(&mut self, name: String) {
        if self.mode != SaveLoadMode::Save {
            return;
        }
        self.name = name;
        self.name_selected = true;
    }

    /// Select row `idx`; in save mode its label fills the name edit (selected text).
    fn select(&mut self, idx: usize) {
        self.selected = Some(idx);
        self.confirm_delete = false;
        self.confirm_overwrite = false;
        if self.mode == SaveLoadMode::Save {
            if let Some(e) = self.entries.get(idx) {
                self.name = e.label.clone();
                self.name_selected = true;
            }
        }
    }

    /// The Up and Down keys: select the row `delta` away (clamped to the list) and scroll it into
    /// view (ours, S-013: the list answered the mouse only).
    pub fn step_selection(&mut self, delta: i32) {
        let Some(next) = step_index(self.selected, delta, self.entries.len()) else {
            return;
        };
        self.select(next);
        self.scroll = scroll_to_show(self.scroll, next, self.geo.visible);
    }

    fn max_scroll(&self) -> usize {
        self.entries.len().saturating_sub(self.geo.visible)
    }

    /// Scroll the list by `lines` (negative = up).
    pub fn wheel(&mut self, lines: i32) {
        let top = self.scroll as i64 + i64::from(lines);
        self.scroll = top.clamp(0, self.max_scroll() as i64) as usize;
    }

    pub fn set_entries(&mut self, entries: Vec<SaveRow>) {
        self.entries = entries;
        self.epoch += 1;
        self.selected = None;
        self.scroll = 0;
        if !self.entries.is_empty() {
            self.select(0);
        }
        self.confirm_delete = false;
        self.confirm_overwrite = false;
    }

    /// The index of the first row on show (the list is scrolled by this much).
    pub fn scroll_top(&self) -> usize {
        self.scroll
    }

    pub fn entries(&self) -> &[SaveRow] {
        &self.entries
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// The Delete button: the first press asks for confirmation, the second deletes the
    /// selected save. Nothing happens without a selection.
    pub fn delete_request(&mut self) -> Option<SaveLoadEvent> {
        let i = self.selected?;
        if self.confirm_delete {
            self.confirm_delete = false;
            return Some(SaveLoadEvent::Delete(i));
        }
        self.confirm_delete = true;
        None
    }

    /// The Load button of the pre-game list: the selected save, unless it is damaged.
    pub fn load_request(&self) -> Option<SaveLoadEvent> {
        let i = self.selected?;
        if self.entries.get(i)?.damaged.is_some() {
            return None;
        }
        Some(SaveLoadEvent::Load(i))
    }

    pub fn pointer_move(&mut self, x: i32, y: i32) {
        self.pointer = (x, y);
        if let (Some((grab, top0)), Some(parts)) = (self.drag, self.geo.bar()) {
            self.scroll =
                scrollbar::drag(&parts, top0, self.entries.len(), self.geo.visible, grab, y);
        }
    }

    /// The popup button at a canvas position (the pre-game list's buttons belong to the screen).
    fn popup_button_at(&self, x: i32, y: i32) -> Option<PopupButton> {
        if self.style != ListStyle::Popup {
            return None;
        }
        [
            (BACK, PopupButton::Back),
            (OK, PopupButton::Ok),
            (DELETE, PopupButton::Delete),
        ]
        .into_iter()
        .find(|(rect, _)| in_rect(x, y, *rect))
        .map(|(_, b)| b)
    }

    /// The popup button drawn pressed: the one the button went down on while the pointer is
    /// still on it (UI-01-11).
    pub fn pressed_button(&self) -> Option<PopupButton> {
        let down = self.down?;
        (self.popup_button_at(self.pointer.0, self.pointer.1) == Some(down)).then_some(down)
    }

    pub fn pointer_down(&mut self, x: i32, y: i32) {
        self.pointer = (x, y);
        self.down = self.popup_button_at(x, y);
        self.drag = None;
        self.bar_press = false;
        // The bar acts on the press, as its buttons do: arrows step, the groove pages, the thumb
        // starts a drag. The confirm box is modal: nothing behind it answers.
        if self.style == ListStyle::Popup && self.pending_question().is_none() {
            if let Some(parts) = self.geo.bar() {
                let total = self.entries.len();
                let visible = self.geo.visible;
                match scrollbar::hit(&parts, x, y, self.scroll, total, visible) {
                    ScrollHit::Outside => {}
                    hit => {
                        self.bar_press = true;
                        if hit == ScrollHit::Thumb {
                            self.drag = Some((y, self.scroll));
                        } else {
                            // `sgGames` is a string grid: a groove click steps one row
                            // (0x009275F0), as an arrow does.
                            self.scroll = scrollbar::step_grid(hit, self.scroll, total, visible);
                        }
                    }
                }
            }
        }
    }

    /// The button came up: the drag and the pressed arrow end, then the click lands on a row or
    /// a button.
    pub fn pointer_up(&mut self, x: i32, y: i32) -> Option<SaveLoadEvent> {
        self.pointer = (x, y);
        self.down = None;
        self.drag = None;
        // The question box is modal: OK answers yes, Back (or anywhere else on Back's button) no.
        if self.pending_question().is_some() {
            if in_rect(x, y, CONFIRM_OK) {
                if self.confirm_delete {
                    self.confirm_delete = false;
                    return self.selected.map(SaveLoadEvent::Delete);
                }
                self.confirm_overwrite = false;
                return Some(SaveLoadEvent::Save(self.name.clone()));
            }
            if in_rect(x, y, CONFIRM_BACK) {
                self.confirm_delete = false;
                self.confirm_overwrite = false;
            }
            return None;
        }
        // rows
        let g = self.geo;
        if std::mem::take(&mut self.bar_press) {
            // The press was the bar's: its release selects nothing.
            return None;
        }
        if in_rect(x, y, g.grid) {
            // The grid holds whole rows; the sliver under the last draws none.
            let row = ((y - g.rows_top).max(0) / ROW_H) as usize;
            let idx = self.scroll + row;
            if row < g.visible && idx < self.entries.len() {
                // A double click activates: the caller repeats the click; here we select.
                self.select(idx);
            }
            return None;
        }
        // The pregame list's buttons belong to the screen (`Pregame::pointer_up`).
        if self.style == ListStyle::Pregame {
            return None;
        }
        // Back
        if in_rect(x, y, BACK) {
            self.confirm_delete = false;
            self.confirm_overwrite = false;
            return Some(SaveLoadEvent::Back);
        }
        // Delete (a press with no selection does nothing; the OK check below cannot match it)
        if in_rect(x, y, DELETE) {
            return self.delete_request();
        }
        // OK / accept
        if in_rect(x, y, OK) {
            match self.mode {
                SaveLoadMode::Save => {
                    // The original's accept (0x00A23C50) tests only whether the name is already
                    // in the list; an empty name is a new name and goes to the save (S-025c).
                    let name = self.name.clone();
                    if self
                        .entries
                        .iter()
                        .any(|e| e.label == name && e.damaged.is_none())
                        && !self.confirm_overwrite
                    {
                        self.confirm_overwrite = true;
                        return None;
                    }
                    self.confirm_overwrite = false;
                    return Some(SaveLoadEvent::Save(name));
                }
                SaveLoadMode::Load => {
                    if let Some(i) = self.selected {
                        if self.entries[i].damaged.is_some() {
                            return None;
                        }
                        return Some(SaveLoadEvent::Load(i));
                    }
                }
            }
        }
        None
    }

    pub fn text(&mut self, c: char) {
        if self.mode != SaveLoadMode::Save {
            return;
        }
        if !valid_name_char(c) {
            return;
        }
        if self.name.chars().count() >= 40 {
            return;
        }
        if self.name_selected {
            self.name.clear();
            self.name_selected = false;
        }
        self.name.push(c);
        self.confirm_overwrite = false;
    }

    pub fn backspace(&mut self) {
        if self.mode != SaveLoadMode::Save {
            return;
        }
        if self.name_selected {
            self.name.clear();
            self.name_selected = false;
        } else {
            self.name.pop();
        }
        self.confirm_overwrite = false;
    }

    pub fn escape(&mut self) -> Option<SaveLoadEvent> {
        if self.confirm_delete || self.confirm_overwrite {
            self.confirm_delete = false;
            self.confirm_overwrite = false;
            return None;
        }
        Some(SaveLoadEvent::Back)
    }

    pub fn control_area(&self, part: &str) -> Option<crate::hud::Area> {
        let g = self.geo;
        let words: Vec<&str> = part.split_whitespace().collect();
        match words.as_slice() {
            ["ok"] | ["accept"] => Some(OK),
            ["back"] | ["return"] => Some(BACK),
            ["delete"] => Some(DELETE),
            ["name"] => Some(NAME_EDIT),
            ["row", n] => {
                let n: usize = n.parse().ok()?;
                let idx = self.scroll + n;
                if idx >= self.entries.len() {
                    return None;
                }
                Some((
                    g.grid.0,
                    g.rows_top + (n as i32) * ROW_H,
                    g.grid.2,
                    ROW_H as u32,
                ))
            }
            ["list"] => Some(g.grid),
            ["arrowup"] | ["up"] => Some(ARROW_UP),
            ["arrowdown"] | ["down"] => Some(ARROW_DOWN),
            ["track"] => Some(TRACK),
            // The thumb at the current scroll (the harness grabs it for a drag).
            ["thumb"] => {
                let parts = g.bar()?;
                let (y, h) = scrollbar::thumb(&parts, self.scroll, self.entries.len(), g.visible);
                Some((
                    parts.track.0,
                    y,
                    parts.track.2,
                    u32::try_from(h).unwrap_or(0),
                ))
            }
            ["confirm", "ok"] => Some(CONFIRM_OK),
            ["confirm", "back"] => Some(CONFIRM_BACK),
            _ => None,
        }
    }

    /// The question the popup's confirm box asks now, if it is up.
    pub fn question(&self) -> Option<&str> {
        self.pending_question().map(String::as_str)
    }

    /// Draw the whole window.
    pub fn draw(&self, paint: &mut Paint) {
        self.draw_part(paint, DrawPart::All);
    }

    /// The pre-game list's fixed art only: the gold frame and the scrollbar's skins. They do not
    /// depend on the rows, so a caller can draw them into a kept picture once and later add
    /// [`SaveLoadWindow::draw_rows`] over it (menuperf-r59: the frame is stretched over a
    /// quarter of a 4K window, ~0.5 s of CPU sampling per draw). For the pre-game style; the
    /// popup draws everything in [`SaveLoadWindow::draw`].
    pub fn draw_frame(&self, paint: &mut Paint) {
        self.draw_part(paint, DrawPart::Frame);
    }

    /// Everything [`SaveLoadWindow::draw`] draws except what [`SaveLoadWindow::draw_frame`]
    /// drew. Over a picture that holds the frame the pixels equal a whole `draw`.
    pub fn draw_rows(&self, paint: &mut Paint) {
        self.draw_part(paint, DrawPart::Rows);
    }

    /// The map shot (`imgMapShot`): the selected save's screenshot, the 128 x 128 frame of its
    /// save-info chunk squeezed into the 112 x 83 rectangle; a save with none shows the frame only.
    fn draw_map_shot(&self, paint: &mut Paint) {
        if let Some(shot) = self
            .selected
            .and_then(|i| self.entries.get(i))
            .filter(|e| e.damaged.is_none())
            .and_then(|e| e.frame.as_deref())
            .and_then(|bgr| frame_surface(bgr))
        {
            paint.surface_in(&shot, self.geo.map);
        }
    }

    fn draw_part(&self, paint: &mut Paint, part: DrawPart) {
        let c = &self.captions;
        let g = self.geo;
        let popup = self.style == ListStyle::Popup;
        if popup {
            // The frame's shade pass under the frame, as authored (mode 6 at opacity 249,
            // RENDER-01-03): without it the bright scene shows through the dialog's middle.
            if let Some(shade) = &self.shade {
                paint.skin_veiled(shade, OUTER.0, OUTER.1, 249);
            }
            // The map shot lies on the shade (under it the shot is black) and under the dialog's
            // art: the rounded frame around it is the art's.
            self.draw_map_shot(paint);
            paint.skin(&self.outer, OUTER.0, OUTER.1);
            let title = match self.mode {
                SaveLoadMode::Save => &c.header_save,
                SaveLoadMode::Load => &c.header_load,
            };
            paint.text_baseline(6, HEADER.0, HEADER.1, title, HEADER_INK, TextAlign::Centre);
            if !self.player.is_empty() {
                paint.text(
                    6,
                    PLAYER_LINE.0,
                    PLAYER_LINE.1,
                    &self.player,
                    PLAYER_INK,
                    TextAlign::Centre,
                );
            }
            if self.mode == SaveLoadMode::Save {
                let label = format!("{}:", c.name);
                paint.text(
                    6,
                    NAME_LABEL.0,
                    NAME_LABEL.1 - LINE,
                    &label,
                    PLAYER_INK,
                    TextAlign::Left,
                );
                // The edit follows the label by 10 px (UI-01-64).
                let edit_x = NAME_LABEL.0 + paint.text_width(6, &label) as i32 + 10;
                // The edit has no art of its own; its text shows selected until it is edited.
                if self.name_selected {
                    paint.fill(
                        (edit_x, NAME_EDIT.1 - LINE - 1, NAME_EDIT.2, ROW_H as u32),
                        SELECTION,
                    );
                }
                paint.text(
                    6,
                    edit_x,
                    NAME_EDIT.1 - LINE,
                    &self.name,
                    [255, 255, 255],
                    TextAlign::Left,
                );
            }
            paint.skin(&self.inner, INNER.0, INNER.1);
        } else {
            // `imgBorderLoad` (the list's double gold frame) stretched over the measured box,
            // and the rule between the rows and the info lines (two 1-px lines, measured on
            // `Screenshots/campaign.png`: canvas y 432 and 434).
            if part != DrawPart::Rows {
                paint.skin(&self.inner, PREGAME_BORDER.0, PREGAME_BORDER.1);
            }
        }
        if part == DrawPart::Frame {
            return;
        }
        // rows: the label at the left, the saved date at the right
        for vi in 0..g.visible {
            let idx = self.scroll + vi;
            let Some(e) = self.entries.get(idx) else {
                break;
            };
            let y = g.rows_top + vi as i32 * ROW_H;
            if Some(idx) == self.selected {
                // The campaign screen's bar is darker than the dialogs' (0, 33, 102 measured).
                let bar = if popup { SELECTION } else { [0, 33, 102, 255] };
                paint.fill((g.grid.0 - 2, y, g.grid.2 + 7, ROW_H as u32), bar);
            }
            let y = y + (ROW_H - LINE) / 2;
            let colour = if e.damaged.is_some() {
                [220, 80, 80]
            } else if self.row_warning(idx).is_some() {
                WARNING_INK
            } else {
                [255, 255, 255]
            };
            paint.text(6, g.grid.0, y, &e.label, colour, TextAlign::Left);
            paint.text(
                6,
                g.date_right,
                y,
                &format_stamp(e.timestamp),
                colour,
                TextAlign::Right,
            );
        }
        // The scrollbar (`sbGames`), where the layout has one: its own picture (both arrow heads
        // included), the pressed arrow's face and the thumb.
        if let (Some(parts), true) = (g.bar(), part == DrawPart::All) {
            scrollbar::draw(
                paint,
                &self.scroll_art,
                &parts,
                self.scroll,
                self.entries.len(),
                g.visible,
            );
        }
        // The info label: a pending question (the pre-game list's inline one; the in-game popup
        // asks in the standard confirm box, drawn last), else the selected save's three lines.
        let ask = if popup {
            None
        } else if self.confirm_delete {
            Some(&c.delete_ask)
        } else if self.confirm_overwrite {
            Some(&c.overwrite_ask)
        } else {
            None
        };
        if let Some(ask) = ask {
            paint.text(8, g.info.0, g.info_top, ask, HEADER_INK, TextAlign::Left);
        } else if let Some(e) = self.selected.and_then(|i| self.entries.get(i)) {
            if let Some(r) = &e.damaged {
                paint.text(8, g.info.0, g.info_top, r, [220, 80, 80], TextAlign::Left);
            } else {
                let line = ROW_H;
                let rows = [
                    (&c.level, e.level.to_string()),
                    (&c.isle, e.map.clone()),
                    (&c.date_time, format_stamp(e.timestamp)),
                ];
                for (n, (label, value)) in rows.iter().enumerate() {
                    let y = g.info_top + n as i32 * line;
                    let label = format!("{}:", label.trim_end());
                    paint.text(8, g.info.0, y, &label, LABEL_INK, TextAlign::Left);
                    // The value follows the colon by one space. Glyphs are not stretched with the
                    // canvas, so the label's width in canvas pixels is the glyph face's drawn
                    // width (surface pixels) scaled back by the canvas-to-surface factor. (The
                    // layout face's `text_width` is canvas pixels already outside the native
                    // path: scaling that again put the value on its label.)
                    let surface_w = i64::from(paint.surface_rect((0, 0, 1024, 1)).w).max(1);
                    let drawn = i64::from(paint.text_surface_width(8, &label)) * 1024 / surface_w;
                    let space = i64::from(paint.text_surface_width(8, " ")) * 1024 / surface_w;
                    // Round up so the gap never shrinks below one space.
                    let w = drawn as i32 + space as i32 + 2;
                    paint.text(8, g.info.0 + w, y, value, [255, 255, 255], TextAlign::Left);
                }
            }
        }
        // The mod-mismatch warning (`<>lbHeaderModDesync`, UI-01-64 at (51, 55, 320, 59) from the
        // panel's origin): the selected save was played under other mods or rules
        // (`docs/MODS.md` 6.2 — a warning, the load is not refused).
        if let Some(warning) = self.selected.and_then(|i| self.row_warning(i)) {
            if popup {
                // The in-game dialog has no such label of its own: the short line sits under the
                // title, above the name row (the info block has its three lines), the full
                // sentence goes to the log and the HUD.
                paint.text(
                    8,
                    POPUP_WARNING.0,
                    POPUP_WARNING.1,
                    &warning[0],
                    WARNING_INK,
                    TextAlign::Left,
                );
            } else {
                for (n, line) in warning.iter().enumerate() {
                    paint.text(
                        8,
                        MOD_DESYNC.0,
                        MOD_DESYNC.1 + n as i32 * ROW_H,
                        line,
                        WARNING_INK,
                        TextAlign::Left,
                    );
                }
            }
        }
        let (mx, my, mw, mh) = g.map;
        if !popup {
            self.draw_map_shot(paint);
        }
        // The shot's frame: three 1-px rings, bright tan to dark tan from the outside in (measured
        // on `Screenshots/campaign.png`: (207, 200, 157), (152, 148, 117), (93, 90, 72)); the
        // original's `imgMapShot` has no art of its own in the Init.
        // The in-game popup has none: its picture (the dialog's art) already carries the slightly
        // rounded frame around the shot, and a rectangle over it was wrong (owner, r66;
        // `Screenshots/savemenu.png`, `ingame_load.png`).
        let rings: &[[u8; 3]] = if popup {
            &[]
        } else {
            &[[207, 200, 157], [152, 148, 117], [93, 90, 72]]
        };
        for (i, ring) in rings.iter().copied().enumerate() {
            let i = i as i32;
            let (w, h) = (mw as i32 - 2 * i, mh as i32 - 2 * i);
            let colour = [ring[0], ring[1], ring[2], 255];
            for r in [
                (mx + i, my + i, w as u32, 1),
                (mx + i, my + i + h - 1, w as u32, 1),
                (mx + i, my + i, 1, h as u32),
                (mx + i + w - 1, my + i, 1, h as u32),
            ] {
                paint.fill(r, colour);
            }
        }
        if !popup {
            return;
        }
        // The round buttons carry their art only; the gold button carries "Delete".
        let pressed = self.pressed_button();
        fn face<'a>(on: bool, rest: &'a Skin, down: &'a Skin) -> &'a Skin {
            if on {
                down
            } else {
                rest
            }
        }
        let on = |b: PopupButton| pressed == Some(b);
        paint.skin(
            face(on(PopupButton::Back), &self.back, &self.back_pressed),
            BACK.0,
            BACK.1,
        );
        paint.skin(
            face(on(PopupButton::Ok), &self.accept, &self.accept_pressed),
            OK.0,
            OK.1,
        );
        paint.skin(
            face(on(PopupButton::Delete), &self.delete, &self.delete_pressed),
            DELETE.0,
            DELETE.1,
        );
        let th = paint.line_height(7);
        paint.text(
            7,
            DELETE.0 + DELETE.2 as i32 / 2,
            DELETE.1 + (DELETE.3 as i32 - th) / 2,
            &c.delete,
            [0, 0, 0],
            TextAlign::Centre,
        );
        self.draw_confirm(paint);
    }

    /// The question box of the in-game popup (overwrite 0x195F, delete 0x1962), over everything.
    fn draw_confirm(&self, paint: &mut Paint) {
        let Some(ask) = self.pending_question() else {
            return;
        };
        paint.fill((0, 0, 1024, 768), [0, 0, 0, CONFIRM_VEIL]);
        let b = CONFIRM_BOX;
        match &self.confirm_art {
            Some(art) => {
                paint.skin_in(art, b);
            }
            None => {
                paint.fill(b, [184, 164, 75, 255]);
                paint.fill((b.0 + 3, b.1 + 3, b.2 - 6, b.3 - 6), [22, 20, 14, 255]);
            }
        }
        // Widths come back in surface pixels: bring them to canvas units before wrapping.
        let surface_w = i64::from(paint.surface_rect((0, 0, 1024, 1)).w).max(1);
        let lines = crate::tooltip::wrap(ask, CONFIRM_TEXT.2, &|t| {
            (i64::from(paint.text_surface_width(8, t)) * 1024 / surface_w) as u32
        });
        for (n, line) in lines.iter().enumerate() {
            paint.text(
                8,
                CONFIRM_TEXT.0 + CONFIRM_TEXT.2 as i32 / 2,
                CONFIRM_TEXT.1 + ROW_H * n as i32,
                line,
                HEADER_INK,
                TextAlign::Centre,
            );
        }
        let c = &self.captions;
        for (rect, caption) in [(CONFIRM_OK, &c.ok), (CONFIRM_BACK, &c.back_caption)] {
            if let Some(face) = &self.confirm_button {
                paint.skin_in(face, rect);
            }
            let th = paint.line_height(7);
            paint.text(
                7,
                rect.0 + rect.2 as i32 / 2,
                rect.1 + (rect.3 as i32 - th) / 2,
                caption,
                [0, 0, 0],
                TextAlign::Centre,
            );
        }
    }

    /// The question of the in-game popup that waits for an answer: the box is drawn and the
    /// window is modal while there is one.
    fn pending_question(&self) -> Option<&String> {
        if self.style != ListStyle::Popup {
            return None;
        }
        if self.confirm_delete {
            Some(&self.captions.delete_ask)
        } else if self.confirm_overwrite {
            Some(&self.captions.overwrite_ask)
        } else {
            None
        }
    }
}

/// What the popup's picture shows, by value: two looks that are equal paint the same pixels
/// (the pointer's place matters only through `pressed`). The kept picture compares the look it
/// last painted with the window's now to find what to repaint ([`SaveLoadPicture`]).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Look {
    /// Counts what changes the whole picture: the rows, the player, the tuning, the mode.
    epoch: u64,
    selected: Option<usize>,
    scroll: usize,
    name: String,
    name_selected: bool,
    question: Option<bool>,
    pressed: Option<PopupButton>,
}

impl SaveLoadWindow {
    fn look(&self) -> Look {
        Look {
            epoch: self.epoch,
            selected: self.selected,
            scroll: self.scroll,
            name: self.name.clone(),
            name_selected: self.name_selected,
            question: self.pending_question().map(|_| self.confirm_delete),
            pressed: self.pressed_button(),
        }
    }

    /// The canvas rectangle of a popup button.
    fn button_rect(button: PopupButton) -> (i32, i32, u32, u32) {
        match button {
            PopupButton::Back => BACK,
            PopupButton::Ok => OK,
            PopupButton::Delete => DELETE,
        }
    }
}

/// A canvas rectangle grown by `by` pixels each way (the glyph and skin slack of a repaint).
fn grown(r: (i32, i32, u32, u32), by: i32) -> Rect {
    let grow = u32::try_from(2 * by).unwrap_or(0);
    Rect::new(
        r.0 - by,
        r.1 - by,
        r.2.saturating_add(grow),
        r.3.saturating_add(grow),
    )
}

/// The in-game popup's kept picture (UI-TREE-16): the window is painted by `Paint` exactly as
/// before, but its picture is kept over the frozen frame and only the canvas rectangles whose look
/// changed are cleared and painted again under a clip (`Kept::image_over`, the pre-game list's
/// route, UI-TREE-14). A pointer move that changes no look repaints nothing.
pub struct SaveLoadPicture {
    kept: Kept<()>,
    seen: Option<Look>,
}

impl Default for SaveLoadPicture {
    fn default() -> Self {
        Self {
            // A layer over the frozen frame: what the window does not paint stays clear.
            kept: Kept::with_clear(Tree::new("UiSaveLoad"), [0, 0, 0, 0]),
            seen: None,
        }
    }
}

impl SaveLoadPicture {
    /// What the last [`SaveLoadPicture::image`] did.
    pub fn last_painted(&self) -> Option<Painted> {
        self.kept.last_painted()
    }

    /// The window-sized layer: the kept one with what changed since repainted. `layout` measures
    /// in canvas units, `glyphs` draws (the `Paint` pair).
    pub fn image(
        &mut self,
        window: &SaveLoadWindow,
        layout: &FontSet,
        glyphs: &FontSet,
        view: Viewport,
    ) -> R<Arc<Frame>> {
        let now = window.look();
        if let Some(seen) = self.seen.take().filter(|_| self.kept.has_picture(view)) {
            for rect in window.damage_between(&seen, &now) {
                self.kept.damage_rect(rect);
            }
        }
        self.seen = Some(now);
        let paint = |surface: &mut Surface, glyphs: &FontSet, _: UiScale, _: Option<Rect>| {
            let mut paint = Paint::filling(surface, layout, glyphs);
            window.draw(&mut paint);
        };
        self.kept.image_over(glyphs, view, &paint)
    }
}

impl SaveLoadWindow {
    /// The canvas rectangles whose pixels differ between two looks of this window; a change of the
    /// whole picture (rows, player, a question box with its veil) is the whole canvas, which the
    /// kept picture answers with a whole draw.
    fn damage_between(&self, a: &Look, b: &Look) -> Vec<Rect> {
        if a == b {
            return Vec::new();
        }
        let whole = Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT);
        if a.epoch != b.epoch || a.question != b.question {
            return vec![whole];
        }
        let g = self.geo;
        let mut out = Vec::new();
        if a.pressed != b.pressed {
            for button in [a.pressed, b.pressed].into_iter().flatten() {
                out.push(grown(Self::button_rect(button), 4));
            }
        }
        if a.selected != b.selected || a.scroll != b.scroll {
            // The rows (the bar and the texts), the thumb, the info lines, the warning and the
            // picture of the save.
            let rows_h = u32::try_from(g.visible).unwrap_or(0) * ROW_H as u32;
            out.push(grown((g.grid.0 - 2, g.rows_top, g.grid.2 + 7, rows_h), 6));
            if g.scrollbar.is_some() {
                out.push(grown(TRACK, 6));
            }
            out.push(grown(
                (g.info.0, g.info_top - 4, g.info.2, 3 * ROW_H as u32 + 8),
                6,
            ));
            out.push(grown(g.map, 6));
            out.push(grown(
                (POPUP_WARNING.0, POPUP_WARNING.1 - 4, g.info.2, 28),
                6,
            ));
        }
        if a.name != b.name || a.name_selected != b.name_selected || a.selected != b.selected {
            // The name line: the label, the edit and its selection bar, up to the frame's edge.
            out.push(grown(
                (
                    NAME_LABEL.0,
                    NAME_EDIT.1 - LINE - 2,
                    (740 - NAME_LABEL.0) as u32,
                    22,
                ),
                4,
            ));
        }
        out
    }
}

/// Which part of the list a draw paints (menuperf-r59): the pre-game list's fixed frame and
/// scrollbar art, the rest, or all.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DrawPart {
    All,
    Frame,
    Rows,
}

/// A save's screenshot (128 x 128 BGR bytes) as an opaque picture.
fn frame_surface(bgr: &[u8]) -> Option<sf_render::hud::Surface> {
    if bgr.len() != 128 * 128 * 3 {
        return None;
    }
    let mut rgba8 = Vec::with_capacity(128 * 128 * 4);
    for &[b, g, r] in bgr.as_chunks::<3>().0 {
        rgba8.extend_from_slice(&[r, g, b, 255]);
    }
    sf_render::hud::Surface::from_frame(sf_render::gpu::Frame {
        width: 128,
        height: 128,
        rgba8,
    })
    .ok()
}

fn in_rect(x: i32, y: i32, r: (i32, i32, u32, u32)) -> bool {
    x >= r.0 && x < r.0 + r.2 as i32 && y >= r.1 && y < r.1 + r.3 as i32
}

fn valid_name_char(c: char) -> bool {
    !matches!(
        c,
        '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '~' | '\n' | '\r' | '\t'
    ) && !c.is_control()
}

/// The row a key step lands on: `delta` rows from the selection (none selected: the first
/// row for Down, the last for Up), clamped to `len` rows; `None` for an empty list.
fn step_index(selected: Option<usize>, delta: i32, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let last = len - 1;
    let from = match selected {
        Some(i) => i.min(last) as i64,
        None if delta < 0 => last as i64 + 1,
        None => -1,
    };
    Some((from + i64::from(delta)).clamp(0, last as i64) as usize)
}

/// The first row on show after row `row` must be visible in a grid of `visible` rows.
fn scroll_to_show(scroll: usize, row: usize, visible: usize) -> usize {
    if row < scroll {
        row
    } else if visible > 0 && row >= scroll + visible {
        row + 1 - visible
    } else {
        scroll
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrow_keys_step_the_selection_and_keep_it_in_view() {
        assert_eq!(step_index(None, 1, 0), None);
        assert_eq!(step_index(None, 1, 19), Some(0));
        assert_eq!(step_index(None, -1, 19), Some(18));
        assert_eq!(step_index(Some(0), -1, 19), Some(0));
        assert_eq!(step_index(Some(18), 1, 19), Some(18));
        assert_eq!(step_index(Some(3), 1, 19), Some(4));
        // 15 rows show: stepping to row 15 scrolls one, back to row 0 scrolls home.
        assert_eq!(scroll_to_show(0, 14, 15), 0);
        assert_eq!(scroll_to_show(0, 15, 15), 1);
        assert_eq!(scroll_to_show(4, 2, 15), 2);
    }

    fn tuning(mods: &[&str], hash: u64) -> SaveTuning {
        SaveTuning {
            mods: mods.iter().map(|m| (*m).to_string()).collect(),
            rules_hash: hash,
            mods_hash: String::new(),
        }
    }

    #[test]
    fn a_save_under_the_same_mods_has_no_warning() {
        assert_eq!(mod_mismatch(None, None), None);
        let same = tuning(&["balance"], 7);
        assert_eq!(mod_mismatch(Some(&same), Some(&same)), None);
        // A save that recorded the plain defaults is the same game as one that recorded nothing.
        let plain = tuning(&[], 1);
        assert_eq!(mod_mismatch(Some(&plain), None), None);
        assert_eq!(mod_mismatch(None, Some(&plain)), None);
    }

    #[test]
    fn a_changed_rules_hash_under_the_same_mods_is_a_mismatch() {
        // The same ids (and no content hash, as an older record has none), another rules hash:
        // the ids alone cannot tell the two runs apart, so the rules hash is the tell.
        let saved = tuning(&["balance"], 7);
        let now = tuning(&["balance"], 8);
        let warning = mod_mismatch(Some(&saved), Some(&now)).expect("another rules hash warns");
        assert!(warning[0].contains("balance"), "{}", warning[0]);
        let lines = format!("rules {:016x}", now.rules_hash);
        assert!(warning[1].contains(&lines), "{}", warning[1]);
    }

    #[test]
    fn an_edited_mod_under_the_same_ids_is_a_mismatch() {
        // SAVE-01-T9 version 4: the content hash tells two runs of the same mod ids apart.
        let mut saved = tuning(&["balance"], 7);
        saved.mods_hash = "aa11".into();
        let mut now = tuning(&["balance"], 7);
        now.mods_hash = "bb22".into();
        let warning = mod_mismatch(Some(&saved), Some(&now)).expect("edited content warns");
        assert!(warning[0].contains("balance"), "{}", warning[0]);
        assert!(warning[0].contains("content changed"), "{}", warning[0]);
        // The same content hash is no warning at all.
        now.mods_hash = "aa11".into();
        assert_eq!(mod_mismatch(Some(&saved), Some(&now)), None);
        // A save from before the hash existed (empty) against a run that has one: content
        // unknown, but the ids agree, so it warns only through the missing hash.
        let mut legacy = tuning(&["balance"], 7);
        legacy.mods_hash.clear();
        assert!(mod_mismatch(Some(&legacy), Some(&saved)).is_some());
    }

    #[test]
    fn another_mod_set_is_named_in_both_lines() {
        let saved = tuning(&["balance", "hardcore"], 0xabcd);
        let now = tuning(&["balance"], 0x1234);
        let warning = mod_mismatch(Some(&saved), Some(&now)).expect("a mismatch is a warning");
        assert!(warning[0].contains("balance, hardcore"), "{}", warning[0]);
        assert!(warning[1].contains("this game: balance"), "{}", warning[1]);
        assert!(warning[1].contains("0000000000001234"), "{}", warning[1]);
        // A modded save opened by a plain game names both sides.
        let warning = mod_mismatch(Some(&saved), None).expect("a mismatch is a warning");
        assert!(warning[1].contains("this game: no mods"), "{}", warning[1]);
    }
}

#[cfg(test)]
mod tree_proof {
    //! UI-TREE-16 acceptance: the kept layer of the popup, repainted in parts, equals a whole draw
    //! of the window (`SaveLoadWindow::draw` onto a cleared window-sized surface) after every step of
    //! a pointer / key / wheel run at 4K, and a whole draw at 1024 x 768 equals the kept layer's.
    //! Needs the install and the corpus; skips without them.
    #![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]
    use super::*;
    use crate::tree::equiv::{median_ms, setup, SIZES};
    use crate::tree::verify::compare;

    const FONTS: &[u8] = &[6, 7, 8, 9];

    fn rows(n: usize) -> Vec<SaveRow> {
        (0..n)
            .map(|i| SaveRow {
                label: format!("Save number {i}"),
                map: "Greyfell".to_string(),
                level: 3 + (i % 20) as u8,
                timestamp: 1_700_000_000 + 3_600 * i as u32,
                is_char: false,
                player: "Hero".to_string(),
                damaged: (i % 11 == 5).then(|| "the file is damaged".to_string()),
                frame: (i % 3 == 0)
                    .then(|| Arc::new((0..128 * 128 * 3).map(|k| (k / 7 + i) as u8).collect())),
                tuning: (i % 7 == 3).then(|| SaveTuning {
                    mods: vec!["balance".to_string()],
                    rules_hash: 0xabcd,
                    mods_hash: "aa11".to_string(),
                }),
                equipment: Vec::new(),
                look: None,
                path: String::new(),
            })
            .collect()
    }

    fn window(loader: &mut AssetLoader, strings: &UiStrings, mode: SaveLoadMode) -> SaveLoadWindow {
        let mut w = SaveLoadWindow::new(loader, strings, mode).expect("window");
        w.set_entries(rows(30));
        w.set_player("Hero".to_string());
        w.set_run_tuning(None);
        if mode == SaveLoadMode::Save {
            w.set_new_name("Quicksave".to_string());
        }
        w
    }

    fn whole(w: &SaveLoadWindow, layout: &FontSet, glyphs: &FontSet, view: Viewport) -> Surface {
        let mut s = Surface::new(view.width, view.height).expect("surface");
        s.fill([0, 0, 0, 0]);
        let mut paint = Paint::filling(&mut s, layout, glyphs);
        w.draw(&mut paint);
        s
    }

    fn surface_of(frame: &Frame) -> Surface {
        Surface::from_frame(frame.clone())
            .map_err(|_| "no surface")
            .expect("surface")
    }

    fn centre(r: (i32, i32, u32, u32)) -> (i32, i32) {
        (r.0 + r.2 as i32 / 2, r.1 + r.3 as i32 / 2)
    }

    enum Ev {
        Move((i32, i32)),
        Down((i32, i32)),
        Up((i32, i32)),
        Text(char),
        Back,
        Wheel(i32),
        Step(i32),
    }

    fn click(at: (i32, i32)) -> [Ev; 3] {
        [Ev::Move(at), Ev::Down(at), Ev::Up(at)]
    }

    fn row_at(n: usize) -> (i32, i32) {
        (GRID.0 + 10, ROWS_TOP + n as i32 * ROW_H + 6)
    }

    #[test]
    fn the_popup_layer_repaints_in_parts_and_equals_a_whole_draw() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let view = Viewport::new(w, h);
        let layout = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS).expect("layout fonts");
        let glyphs = FontSet::load(&mut loader, h, FONTS).expect("glyph fonts");
        for mode in [SaveLoadMode::Save, SaveLoadMode::Load] {
            let mut win = window(&mut loader, &strings, mode);
            let mut pic = SaveLoadPicture::default();
            let mut partial = 0usize;
            let mut step = 0usize;
            let mut script: Vec<Ev> = vec![
                Ev::Move((5, 5)),
                Ev::Move(centre(OK)),
                Ev::Down(centre(OK)),
                Ev::Move(centre(BACK)),
                Ev::Up(centre(BACK)),
            ];
            script.extend(click(row_at(3)));
            script.extend(click(row_at(4)));
            script.extend(click(row_at(5)));
            script.push(Ev::Text('a'));
            script.push(Ev::Text('b'));
            script.push(Ev::Back);
            script.push(Ev::Wheel(5));
            script.push(Ev::Wheel(-2));
            script.push(Ev::Step(1));
            script.push(Ev::Step(-1));
            script.extend(click(centre(ARROW_DOWN)));
            script.extend(click((TRACK.0 + 4, TRACK.1 + TRACK.3 as i32 - 4)));
            script.extend(click(row_at(2)));
            script.extend(click(centre(DELETE)));
            script.extend(click(centre(CONFIRM_BACK)));
            script.extend(click(centre(OK)));
            script.extend(click(centre(CONFIRM_BACK)));
            script.push(Ev::Wheel(-9));
            script.extend(click(row_at(0)));
            for ev in script {
                let what = match ev {
                    Ev::Move((x, y)) => {
                        win.pointer_move(x, y);
                        "move"
                    }
                    Ev::Down((x, y)) => {
                        win.pointer_down(x, y);
                        "down"
                    }
                    Ev::Up((x, y)) => {
                        let _ = win.pointer_up(x, y);
                        "up"
                    }
                    Ev::Text(c) => {
                        win.text(c);
                        "text"
                    }
                    Ev::Back => {
                        win.backspace();
                        "backspace"
                    }
                    Ev::Wheel(n) => {
                        win.wheel(n);
                        "wheel"
                    }
                    Ev::Step(n) => {
                        win.step_selection(n);
                        "step"
                    }
                };
                let got = pic.image(&win, &layout, &glyphs, view).expect("image");
                let kind = pic.last_painted();
                if matches!(kind, Some(Painted::Partial(_) | Painted::Reused)) {
                    partial += 1;
                }
                let diff =
                    compare(&surface_of(&got), &whole(&win, &layout, &glyphs, view)).expect("size");
                eprintln!(
                    "save/load {mode:?} step {step} ({what}): {kind:?} -> {} differing pixels",
                    diff.differing
                );
                assert_eq!(diff.differing, 0, "{mode:?} step {step} ({what}): {diff:?}");
                step += 1;
            }
            assert!(
                partial * 2 >= step,
                "{mode:?}: most steps repaint in parts ({partial} of {step})"
            );
        }
    }

    #[test]
    fn a_whole_draw_at_both_sizes_is_the_window() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        for (w, h) in SIZES {
            let view = Viewport::new(w, h);
            let layout = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS).expect("layout fonts");
            let glyphs = FontSet::load(&mut loader, h, FONTS).expect("glyph fonts");
            for mode in [SaveLoadMode::Save, SaveLoadMode::Load] {
                let mut win = window(&mut loader, &strings, mode);
                win.step_selection(3);
                let mut pic = SaveLoadPicture::default();
                let got = pic.image(&win, &layout, &glyphs, view).expect("image");
                let diff =
                    compare(&surface_of(&got), &whole(&win, &layout, &glyphs, view)).expect("size");
                eprintln!(
                    "save/load {mode:?} at {w}x{h}: {} differing pixels",
                    diff.differing
                );
                assert_eq!(diff.differing, 0, "{mode:?} at {w}x{h}: {diff:?}");
            }
        }
    }

    /// `cargo test -p sf-ui --release --lib save_load::tree_proof::bench -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark: run in release with --ignored --nocapture"]
    fn bench_hover_select_and_typing_at_4k() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let view = Viewport::new(w, h);
        let layout = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS).expect("layout fonts");
        let glyphs = FontSet::load(&mut loader, h, FONTS).expect("glyph fonts");
        let mut win = window(&mut loader, &strings, SaveLoadMode::Save);
        let mut pic = SaveLoadPicture::default();
        let _ = pic.image(&win, &layout, &glyphs, view).expect("first");
        let runs = 9;
        let mut flip = false;
        // Before: the shell dropped the cache on every pointer event and drew the whole window.
        let before_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { row_at(2) } else { (5, 5) };
            win.pointer_move(x, y);
            let _ = whole(&win, &layout, &glyphs, view);
        });
        let after_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { row_at(2) } else { (5, 5) };
            win.pointer_move(x, y);
            let _ = pic.image(&win, &layout, &glyphs, view).expect("image");
        });
        let mut n = 0usize;
        let before_select = median_ms(runs, || {
            n = (n + 1) % 6;
            win.step_selection(if n.is_multiple_of(2) { 1 } else { -1 });
            let _ = whole(&win, &layout, &glyphs, view);
        });
        let after_select = median_ms(runs, || {
            n = (n + 1) % 6;
            win.step_selection(if n.is_multiple_of(2) { 1 } else { -1 });
            let _ = pic.image(&win, &layout, &glyphs, view).expect("image");
        });
        let before_type = median_ms(runs, || {
            win.text('x');
            let _ = whole(&win, &layout, &glyphs, view);
        });
        let after_type = median_ms(runs, || {
            win.text('y');
            let _ = pic.image(&win, &layout, &glyphs, view).expect("image");
        });
        eprintln!("== save/load popup at {w}x{h}, median of {runs} (ms) ==");
        eprintln!("pointer hover:     before {before_hover:8.3} | after {after_hover:8.3}");
        eprintln!("row step:          before {before_select:8.3} | after {after_select:8.3}");
        eprintln!("typed letter:      before {before_type:8.3} | after {after_type:8.3}");
    }

    /// The popup's ground inside the frame is the frame's shade pass
    /// (`ui_savegame_menu_outer_border_transparency` under the outer border, as authored:
    /// material mode 6 at opacity 249, texels black alpha 255): over a white ground the
    /// panel's open middle reads near-black (about 6), not white. The pixel is inside the
    /// outer frame, above the inner border and clear of every label.
    #[test]
    fn the_popup_draws_its_shade_under_the_frame() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let layout = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS).expect("layout fonts");
        for mode in [SaveLoadMode::Save, SaveLoadMode::Load] {
            let win = window(&mut loader, &strings, mode);
            let mut s = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).expect("surface");
            s.fill([255, 255, 255, 255]);
            let mut paint = Paint::filling(&mut s, &layout, &layout);
            win.draw(&mut paint);
            let inside = s.pixel(450, 140).expect("inside texel");
            let outside = s.pixel(100, 100).expect("outside texel");
            eprintln!("popup {mode:?}: inside={inside:?} outside={outside:?}");
            assert!(
                inside[..3].iter().all(|&c| c < 40),
                "{mode:?}: inside the frame reads {inside:?}, the shade pass is missing"
            );
            assert_eq!(
                outside,
                [255, 255, 255, 255],
                "{mode:?}: outside keeps the ground"
            );
        }
    }

    /// The selected save's screenshot shows in the popup: it lies on the shade, not under it
    /// (UI-01-R26-menubg83; under the shade every shot read black).
    #[test]
    fn the_popup_shows_the_map_shot_on_its_shade() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let layout = FontSet::load(&mut loader, CANVAS_HEIGHT, FONTS).expect("layout fonts");
        for mode in [SaveLoadMode::Save, SaveLoadMode::Load] {
            let mut win = window(&mut loader, &strings, mode);
            win.selected = Some(0);
            if let Some(entry) = win.entries.first_mut() {
                entry.damaged = None;
                entry.frame = Some(Arc::new(vec![200; 128 * 128 * 3]));
            }
            let mut s = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).expect("surface");
            s.fill([0, 0, 0, 255]);
            let mut paint = Paint::filling(&mut s, &layout, &layout);
            win.draw(&mut paint);
            let (x, y) = centre(win.geo.map);
            let shot = s.pixel(x as u32, y as u32).expect("shot texel");
            assert!(
                shot[..3].iter().all(|&c| c > 150),
                "{mode:?}: the map shot reads {shot:?}"
            );
        }
    }
}

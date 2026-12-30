// SPDX-License-Identifier: GPL-3.0-or-later
//! The pre-game screen: the campaign screen (`CUiMenuPreLoad`, round 41's layout).
//!
//! # Layout
//!
//! The screen is measured on `Screenshots/campaign.png` (canvas pixels, the screen container's
//! offset (11, 6) included; ours where marked):
//!
//! * The window frame (11, 6, 1008, 757) with `ui_bgr_pregame_border` over the slot's background
//!   (`ui_bgr_pregame_landscape_bg` / `_addon_bg` / `_addon2_bg`, UI-01-20), and its veil.
//! * The title (the campaign's name, centred at the top; `title_id`).
//! * Two framed panels: **character selection** (`ui_bgr_pregame_border_left` at (75, 57),
//!   432 x 619) with the heading `0x197C`, and **load game** (`ui_bgr_pregame_border_right` at
//!   (511, 57), 433 x 620) with the heading `0x1164`.
//! * Left panel: the toggle arrows (`ui_btn_togglearrow_{left,right}_default` at (148, 415) and
//!   (377, 415)), the name field (`ui_oth_pregame_name_field` at (150, 459), 279 x 33), and three
//!   gold buttons 154 x 32 at x = 212, y = 522 / 568 / 613: **New Character** (tag 0, `0x1975`;
//!   on the Shadow of the Phoenix the import caption `0x1cb9`), **Predefined Character** (tag 2,
//!   `0x1976`) and **Delete Character** (tag 4, `0x196F`).
//! * Right panel: the saved-games list (drawn by [`render_pregame`] from a [`SaveLoadWindow`] in
//!   the pregame style, see `save_load.rs`), and two gold buttons 154 x 32 at y = 613: **Delete**
//!   (x = 572, tag 6 ours, caption `0x1964`) and **Load Game** (x = 736, tag 7 ours, `0x1164`).
//! * The round nav buttons: **Back** (`ui_btn_nav_back`, (53, 680), 57 x 50) and **Accept**
//!   (`ui_btn_nav_accept`, (908, 680), 57 x 50; tag 8, ours: it loads the selected save, as the
//!   Load Game button does).
//!
//! The button captions are the install's own strings and are not upper-cased (the capture shows
//! mixed case); the two panel headings and the title are upper-cased, as the capture shows them.
//!
//! # Not drawn yet (open)
//!
//! * The 3-D hero preview is the app's: it draws the figure over [`hero_preview_rect`].
//! * The arrows are buttons (`PreviousHero` / `NextHero`); the app owns the hero list and calls
//!   [`Pregame::set_hero_nav`] and [`Pregame::set_hero_name`] (see `docs/spec/UI-01.md`).
//! * **Delete Character** opens [`Pregame::open_confirm`]; the app deletes on `ConfirmDelete`.
//! * The selected save's map picture (its screenshot, SAVE-01-FRAME) is drawn into the map
//!   frame by the list; a save without one shows the frame empty.
//!
//! # Retired (round 41)
//!
//! The round-40 first-start window (`cntFirstStart` with its three choices and the fourth Load
//! Game choice, and its tests) is gone: the campaign capture shows this layout instead.
//!
//! # What this screen routes to (the app's job)
//!
//! A choice is a [`PregameAction`], not a started game: the app starts the creation screen, the
//! predefined list, the saved-game load, or goes back to the start menu.

use std::sync::Arc;

use sf_render::gpu::Frame;
use sf_render::hud::{Rect, Surface};
use sf_render::R;

use crate::addons::AddOns;
use crate::assets::AssetLoader;
use crate::charcreate::HINT_RECT;
use crate::paint::Paint;
use crate::save_load::{format_stamp, SaveLoadWindow};
use crate::skin::{Skin, UiScale};
use crate::text::{FontSet, UiStrings};
use crate::tree::{ButtonSpec, Kept, Kind, LayoutTable, NodeId, Painted, Tree};
use crate::viewport::{Viewport, CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Align, Button, ButtonSkins, Image, Label, Screen, Widget};

/// The window frame's rectangle (`CUiMenuPreLoad`'s border container).
pub fn frame_rect() -> Rect {
    Rect::new(11, 6, 1008, 757)
}
/// The character-selection panel (left) and the load-game panel (right).
pub fn left_panel_rect() -> Rect {
    Rect::new(75, 57, 432, 619)
}
pub fn right_panel_rect() -> Rect {
    Rect::new(511, 57, 433, 620)
}
/// The name field's rectangle (the art `ui_oth_pregame_name_field`).
pub fn name_field_rect() -> Rect {
    Rect::new(150, 459, 279, 33)
}
/// The Back and Accept nav buttons.
pub fn back_rect() -> Rect {
    Rect::new(53, 680, 57, 50)
}
pub fn accept_rect() -> Rect {
    Rect::new(908, 680, 57, 50)
}
/// A gold button's size (the capture's 154 x 32).
pub const BUTTON_SIZE: (u32, u32) = (154, 32);
/// The caption font of the labels (the title, the headings, the name).
pub const FONT: u8 = 6;
/// The caption font of the buttons: the engine sets font **7** on them, the same face the main
/// menu's buttons use.
pub const BUTTON_FONT: u8 = 7;
/// The gold ink of the labels (the header's palette `0x100`; draft).
pub const GOLD: [u8; 3] = [184, 164, 75];
/// The ink of a button caption: the class default, which the gold buttons show as black.
pub const CAPTION: [u8; 3] = [0, 0, 0];

/// Button tags. 0, 2 and 4 are the engine's (`SetTag`); 6, 7 and 8 are ours.
pub const TAG_NEW: u32 = 0;
pub const TAG_PREDEFINED: u32 = 2;
pub const TAG_DELETE_CHARACTER: u32 = 4;
pub const TAG_DELETE_SAVE: u32 = 6;
pub const TAG_LOAD: u32 = 7;
pub const TAG_ACCEPT: u32 = 8;
/// The toggle arrows' tags (ours).
pub const TAG_ARROW_LEFT: u32 = 10;
pub const TAG_ARROW_RIGHT: u32 = 11;

/// The Delete Character confirm box and its two buttons (ours: the engine's `CUiConfirm` at
/// `0x00A03980` is a stock dialog; its picture is not measured).
///
/// Drawn on the same art and at the same place as the game menu's confirmations
/// (`ui_savegame_menu_dialogue`, 322 x 229, an opaque black panel inside the ornate frame and
/// transparent around it; `options::CONFIRM_BOX`): the original's look (SAVE-01-D2).
pub const CONFIRM_BOX: (i32, i32, u32, u32) = (351, 269, 322, 229);
/// The question's text area inside the box.
const CONFIRM_TEXT: (i32, i32, u32, u32) = (402, 320, 214, 66);
/// The darkening over the whole screen behind the confirm: the builder 0x00A03980 sizes the confirm
/// to the screen and sets the opacity 0.2 on its `<>ImageLayerScreen` image (0x00912EB0 stores the
/// value, clamped to 1, at +0x174), so the layer is 0.2 x 255 = 51. That the layer image is black is
/// unread (its picture comes from the Init data): black is ours.
const CONFIRM_VEIL: u8 = 51;
fn confirm_ok_rect() -> Rect {
    Rect::new(381, 409, 122, 32)
}
/// Back sits on the right of OK; a notice has Back alone and centres it.
fn confirm_back_rect(notice: bool) -> Rect {
    let x = if notice { 351 + (322 - 122) / 2 } else { 519 };
    Rect::new(x, 409, 122, 32)
}

/// The hero preview's rectangle (canvas pixels): the left panel above the arrows, where the
/// capture shows the figure.
pub fn hero_preview_rect() -> Rect {
    Rect::new(150, 66, 279, 340)
}

/// One row of the engine's import list (`<>m_pSGImportChar`, filled by 0x00A09870): a savegame,
/// by its own name and its date, and the avatar in it that the detail labels describe (0x00A0A470).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportEntry {
    /// The savegame's name, the list's first column.
    pub label: String,
    /// The save's time, the list's second column ([`crate::format_stamp`]).
    pub timestamp: u32,
    /// The avatar's name.
    pub name: String,
    pub level: u32,
    /// The mod-check note; empty for a compatible avatar (the engine's
    /// `<>m_pLblImportCharModCheck`).
    pub note: String,
    /// A row of the list's second folder pass (the add-on's `save\campaign2\`, 0x00A09870).
    /// The engine colours pass 0 with style 0x141 and pass 1 with 0x142.
    pub second: bool,
    /// The savegame the row lists. The engine's Accept starts the game from the picked row
    /// (`0x00A097B0` copies that row's save into the start record), so the import reads this
    /// file alone.
    pub path: String,
    /// The avatar's worn items, slots 0..15 ([`crate::SaveRow`]'s): the picked row's figure is
    /// shown in them (0x00A0A470 -> 0x00A04280). Empty when the save named none.
    pub equipment: Vec<u16>,
    /// The avatar's own sex and head, which that figure has too.
    pub look: Option<crate::SaveLook>,
}

/// The import panel's words (0x00A0A470): the level word (`0x1CC3`), each campaign's pair of lines
/// (`0x1CC4`/`0x1D8C` for a hero of the base campaign, `0x1CC5`/`0x1D8B` for one of the first
/// add-on) and the three difficulty notes of two lines each (level 25; 26 and 27; above).
#[derive(Clone, Debug, Default)]
struct ImportTexts {
    level: String,
    from: [String; 2],
    start_as: [String; 2],
    notes: [[String; 2]; 3],
}

impl ImportTexts {
    fn load(strings: &UiStrings) -> ImportTexts {
        let get = |id| strings.get(id).to_string();
        ImportTexts {
            level: get(0x1cc3),
            from: [get(0x1cc4), get(0x1cc5)],
            start_as: [get(0x1d8c), get(0x1d8b)],
            notes: [
                [get(0x1cc6), get(0x1cc9)],
                [get(0x1cc7), get(0x1cca)],
                [get(0x1cc8), get(0x1ccb)],
            ],
        }
    }

    /// The picked row's six detail lines, top to bottom: name and level, the campaign the avatar
    /// comes from, the note's two lines, what the hero starts as, and the mod-check line.
    fn details(&self, entry: &ImportEntry) -> [String; 6] {
        let ([from_base, from_second], [as_base, as_second]) = (&self.from, &self.start_as);
        let (from, start_as) = if entry.second {
            (from_second, as_second)
        } else {
            (from_base, as_base)
        };
        let [at_cap, near, above] = &self.notes;
        let [first, second] = match entry.level {
            25 => at_cap,
            26 | 27 => near,
            _ => above,
        };
        [
            format!("{}, {} {}", entry.name, self.level, entry.level),
            from.clone(),
            first.clone(),
            second.clone(),
            start_as.clone(),
            entry.note.clone(),
        ]
    }
}

impl ImportEntry {
    /// Whether the avatar can be imported (no mod mismatch).
    pub fn compatible(&self) -> bool {
        self.note.is_empty()
    }
}

/// One avatar to import: the name, the level and the school it was saved at, and a note when its
/// mod configuration does not match.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ImportView {
    entries: Vec<ImportEntry>,
    /// The picked row; none until the player picks one (0x00A08A50's import case disables the
    /// Accept and highlights nothing).
    selected: Option<usize>,
}

/// The import panel's rectangles (`CUiMenuPreLoad` Init `0x009FAE50`, canvas pixels): the
/// container `<>m_pCntImportChar` at (500, 51), 433 x 620 with no alpha argument (0x00A02349:
/// 0x43FA0000, 0x424C0000, 0x43D88000, 0x441B0000; 0x00A022E0 pushes its image name, empty, and
/// its layer mesh `ui_bgr_pregame_border_right` ahead of the rectangle); the image
/// `<>m_pImgBorderImportChar` (`ui_bgr_characterimport_border`) 368 x 449 at the container-local
/// (34, 79); the string grid `<>m_pSGImportChar` 284 x 340 at the local (44, 89); the detail
/// labels at the local x 136 from y 459, 474, 504, 519 and 549 and the mod-check at 579. The
/// rectangles are the engine's.
pub const IMPORT_BOX: (i32, i32, u32, u32) = (500, 51, 433, 620);
pub fn import_border_rect() -> Rect {
    Rect::new(534, 130, 368, 449)
}
/// Whether a point belongs to the open import panel: its box, or the Accept and Back buttons that
/// the panel answers itself. Any other point is the screen's: the left-hand buttons stay live.
pub fn import_panel_owns(x: i32, y: i32) -> bool {
    in_rect(
        Rect::new(IMPORT_BOX.0, IMPORT_BOX.1, IMPORT_BOX.2, IMPORT_BOX.3),
        x,
        y,
    ) || in_rect(accept_rect(), x, y)
        || in_rect(back_rect(), x, y)
}
pub fn import_list_rect() -> Rect {
    Rect::new(544, 140, 284, 340)
}
pub const IMPORT_DETAIL_X: i32 = 636;
/// The detail rows' canvas y positions (the engine's local 459, 474, 504, 519, 549 and 579).
pub const IMPORT_DETAIL_Y: [i32; 6] = [510, 525, 555, 570, 600, 630];
/// One list row's height (ours; 340 / 16 = 21 rows).
pub const IMPORT_ROW_H: i32 = 16;

/// The list row under canvas `y` (clamped to the list's top; may exceed the entry count).
pub fn import_row_at(y: i32) -> usize {
    let list = import_list_rect();
    usize::try_from((y - list.y).max(0)).unwrap_or(0) / usize::try_from(IMPORT_ROW_H).unwrap_or(1)
}

/// Whether `(x, y)` lies in a rectangle.
fn in_rect(r: Rect, x: i32, y: i32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w as i32 && y < r.y + r.h as i32
}

/// The open Delete Character question.
struct Confirm {
    ask: String,
    ok: String,
    back: String,
    /// A notice with the Back button only (a refused delete), not a question.
    notice: bool,
}

/// The left panel's gold buttons: `(tag, rectangle)`.
pub fn left_button_rects() -> [(u32, Rect); 3] {
    [
        (TAG_NEW, Rect::new(212, 522, BUTTON_SIZE.0, BUTTON_SIZE.1)),
        (
            TAG_PREDEFINED,
            Rect::new(212, 568, BUTTON_SIZE.0, BUTTON_SIZE.1),
        ),
        (
            TAG_DELETE_CHARACTER,
            Rect::new(212, 613, BUTTON_SIZE.0, BUTTON_SIZE.1),
        ),
    ]
}

/// The right panel's gold buttons: `(tag, rectangle)`.
pub fn right_button_rects() -> [(u32, Rect); 2] {
    [
        (
            TAG_DELETE_SAVE,
            Rect::new(572, 613, BUTTON_SIZE.0, BUTTON_SIZE.1),
        ),
        (TAG_LOAD, Rect::new(736, 613, BUTTON_SIZE.0, BUTTON_SIZE.1)),
    ]
}

/// The toggle arrows' top-left corners (the art's own size).
pub const ARROW_LEFT_AT: (i32, i32) = (148, 415);
pub const ARROW_RIGHT_AT: (i32, i32) = (377, 415);

/// The campaign's title string id by slot (the engine picks it from the campaign id and the
/// installed expansions; OpenForce uses the slot).
pub fn title_id(slot: Option<u8>) -> u16 {
    match slot {
        Some(1) => 0x1bbf,
        Some(2) => 0x1cb8,
        None => 0x1bc0,
        _ => 0x1979,
    }
}

/// What the save list's header (`<>lbHeaderMain`, the window title over the saved-games list)
/// names (`MOD-02-43`).
///
/// The engine's own step picks the campaign's string id from the running campaign type
/// (`[decomp] 0x009FB827`, inside `CUiMenuPreLoad` Init `0x009FAE50`: type 0 -> `0x1979`,
/// 1 -> `0x1BBF`, 2 -> `0x1CB8`); SFSF's `getHdrStringID` hook returns the custom campaign's
/// `campaign_name_id` there and `0x1979` when it names none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreTitle {
    /// A vanilla slot (or the free game for `None`): the slot's own string, [`title_id`].
    Slot(Option<u8>),
    /// A custom campaign: its `campaign_name_id` (a UI string id, the value SFSF's
    /// `getHdrStringID` returns) with the manifest's `name` as the fallback - when the id is
    /// unset, or when the string table holds no text at it (SFSF's own campaign list reads the
    /// name that way: `display_name = text or name`).
    Campaign { id: Option<u16>, name: String },
}

impl PreTitle {
    /// The header's text, as the string table resolves it (the caller upper-cases it, as the
    /// screen shows every heading).
    pub fn resolve(&self, strings: &UiStrings) -> String {
        match self {
            PreTitle::Slot(slot) => strings.get(title_id(*slot)),
            PreTitle::Campaign { id, name } => id
                .and_then(|id| strings.resolve(id))
                .map(str::to_string)
                .unwrap_or_else(|| name.clone()),
        }
    }
}

/// The background mesh by slot / installed expansions (UI-01-20).
fn background_mesh(addons: AddOns) -> &'static str {
    if addons.addon2 {
        "ui_bgr_pregame_addon2_bg"
    } else if addons.addon1 {
        "ui_bgr_pregame_addon_bg"
    } else {
        "ui_bgr_pregame_landscape_bg"
    }
}

/// What the app does when a pre-game control is pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PregameAction {
    /// Tag 0 on the base and Breath of Winter: the create panel (`0x00A08A50(2)`).
    NewCharacter,
    /// Tag 0 on the Shadow of the Phoenix: the import caption; opens the import panel
    /// ([`Pregame::open_import`], the engine's `<>m_pCntImportChar`, `UI-01-84`).
    ImportCharacter,
    /// Tag 2: the predefined-hero list.
    PredefinedCharacter,
    /// Tag 4: Delete Character: the app asks [`Pregame::open_confirm`] and deletes on
    /// [`PregameAction::ConfirmDelete`] (`0x00A06990` case 4 raises the confirm dialog).
    DeleteCharacter,
    /// The left toggle arrow: the previous saved hero (`0x00A06500`).
    PreviousHero,
    /// The right toggle arrow: the next saved hero (`0x00A06500`).
    NextHero,
    /// The confirm dialog's OK.
    ConfirmDelete,
    /// The confirm dialog's Back.
    CancelDelete,
    /// The import panel's Accept: import the selected avatar and start the campaign with it
    /// (the engine's import list, `<>m_pSGImportChar`; PLAY-01-10's imported start).
    ImportAvatar,
    /// The Delete button (ours): asks, then deletes the selected save (the list's own confirm).
    DeleteSave,
    /// The Load Game button and the Accept check (ours): loads the selected save.
    LoadGame,
    /// The Back nav button and Escape: back to the start menu.
    Back,
}

/// The campaign's title and the left heading's string, by the first button's caption.
fn first_caption_id(slot: Option<u8>) -> (u16, PregameAction) {
    if slot == Some(2) {
        (0x1cb9, PregameAction::ImportCharacter)
    } else {
        (0x1975, PregameAction::NewCharacter)
    }
}

/// A round nav button's three pictures (`<mesh>_default`, `_pressed`, `_disabled`).
fn nav_skins(loader: &mut AssetLoader, mesh: &str) -> R<Arc<ButtonSkins>> {
    Ok(Arc::new(ButtonSkins {
        normal: Skin::load(loader, &format!("{mesh}_default"))?,
        hover: None,
        pressed: Skin::load(loader, &format!("{mesh}_pressed"))?,
        disabled: Skin::load(loader, &format!("{mesh}_disabled"))?,
    }))
}

/// The screen's name, the first segment of every path (UI-TREE-09).
pub const SCREEN_NAME: &str = "UiPreLoad";

/// The canvas area the saved-games list paints in (the mod-mismatch warning from y = 112, the
/// list's frame (549, 145, 362 x 397), the rows, the info lines and the map shot down to
/// y = 591): a change of the list reports it.
pub fn list_area() -> Rect {
    Rect::new(540, 104, 380, 496)
}
/// The import panel's area (its container).
fn import_area() -> Rect {
    Rect::new(IMPORT_BOX.0, IMPORT_BOX.1, IMPORT_BOX.2, IMPORT_BOX.3)
}
/// The question box's veil covers the whole canvas.
fn canvas_area() -> Rect {
    Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT)
}

/// Whether a painter whose area is `area` has to draw under a repaint clip reaching `within`.
fn reaches(within: Option<Rect>, area: Rect) -> bool {
    within.is_none_or(|w| {
        let (ax0, ax1, ay0, ay1) = crate::widget::rect_span(area);
        let (wx0, wx1, wy0, wy1) = crate::widget::rect_span(w);
        ax0 < wx1 && wx0 < ax1 && ay0 < wy1 && wy0 < ay1
    })
}

/// What the screen paints over its nodes with the `Paint` painter: the import panel and the
/// question box (the saved-games list is the shell's, lent to [`Pregame::image`]).
struct Overlays {
    gold: Arc<ButtonSkins>,
    /// The confirm's picture and its small gold buttons (the game menu's own art); `None` when the
    /// install lacks them (the confirm then draws plain).
    confirm_art: Option<Skin>,
    confirm_buttons: Option<Arc<ButtonSkins>>,
    confirm: Option<Confirm>,
    confirm_texts: (String, String, String),
    /// The import panel's border art (`ui_bgr_characterimport_border`); `None` when the install
    /// has no such mesh (the panel then draws plain).
    import_border: Option<Skin>,
    /// The import container's own background (`ui_bgr_pregame_border_right`, the Init's
    /// background slot with no alpha call: the art's own alpha; UI-01-84).
    import_backing: Option<Skin>,
    /// The left heading's two texts: "Character Selection" (`0x197C`) and, while the import
    /// panel is open, "Import Character" (`0x1CB9`). One label (`<>lbHeaderChar`, `+0x4FC`) of
    /// the screen's main container takes the panel's text (0x00A08A50 cases 1 and 4); the
    /// import container has no heading of its own (UI-01-314).
    selection_header: String,
    import_header: String,
    /// The text an empty import list shows (UI string `0x1CC2`, 0x00A09870's `FUN_00a0acb0`).
    import_empty: String,
    /// The open import panel (the engine's `<>m_pCntImportChar`), if any.
    import: Option<ImportView>,
    import_texts: ImportTexts,
    /// `<>HintExtPreLoad`: the tooltip of the control under the pointer, empty for none
    /// (UI-01-367).
    hint: String,
}

impl Overlays {
    fn load(loader: &mut AssetLoader, strings: &UiStrings, gold: Arc<ButtonSkins>) -> Overlays {
        Overlays {
            gold,
            import_backing: Skin::load(loader, "ui_bgr_pregame_border_right").ok(),
            confirm_art: Skin::load(loader, "ui_savegame_menu_dialogue").ok(),
            confirm_buttons: nav_skins(loader, "ui_btn_standardgold_small").ok(),
            confirm: None,
            confirm_texts: (
                strings.get(0x1b30).to_string(),
                strings.get(0x11d1).to_string(),
                strings.get(0x116b).to_string(),
            ),
            import_border: Skin::load(loader, "ui_bgr_characterimport_border").ok(),
            import_texts: ImportTexts::load(strings),
            selection_header: strings.get(0x197c).to_uppercase(),
            import_header: strings.get(0x1cb9).to_uppercase(),
            import_empty: strings.get(0x1cc2).to_string(),
            import: None,
            hint: String::new(),
        }
    }

    /// Paint what is open under a repaint clip reaching `within` (`None`: the whole screen), the
    /// list first (it is the load panel's, hidden under the import panel).
    fn paint(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        list: Option<&SaveLoadWindow>,
        within: Option<Rect>,
    ) {
        if let Some(list) = list.filter(|_| self.import.is_none()) {
            if reaches(within, list_area()) {
                let mut paint = Paint::filling(surface, fonts, fonts);
                list.draw(&mut paint);
            }
        }
        if self.import.is_some() && reaches(within, import_area()) {
            let mut paint = Paint::filling(surface, fonts, fonts);
            self.draw_import(&mut paint);
        }
        if !self.hint.is_empty() && self.confirm.is_none() && reaches(within, HINT_RECT) {
            let scale = Paint::filling(surface, fonts, fonts).scale;
            crate::widget::draw_caption(
                surface,
                fonts,
                &mut crate::widget::DrawReport::default(),
                HINT_RECT,
                scale,
                &self.hint,
                FONT,
                Align::Left,
                GOLD,
            );
        }
        if self.confirm.is_some() {
            let mut paint = Paint::filling(surface, fonts, fonts);
            self.draw_confirm(&mut paint);
        }
    }

    fn draw_confirm(&self, paint: &mut Paint) {
        let Some(c) = &self.confirm else {
            return;
        };
        paint.fill((0, 0, CANVAS_WIDTH, CANVAS_HEIGHT), [0, 0, 0, CONFIRM_VEIL]);
        let b = CONFIRM_BOX;
        match &self.confirm_art {
            // The art carries the box: an opaque panel inside the frame, transparent around it.
            Some(art) => {
                paint.skin_in(art, b);
            }
            None => {
                paint.fill(b, [184, 164, 75, 255]);
                paint.fill((b.0 + 3, b.1 + 3, b.2 - 6, b.3 - 6), [22, 20, 14, 255]);
            }
        }
        // This screen's painter measures with the window-height faces, so a width or a height
        // comes back in surface pixels: bring both to canvas units before laying out (at 4K the
        // faces are twice the 1080p ones and the text would wrap word by word).
        let (sx, sy) = (paint.scale.sx.max(0.01), paint.scale.sy.max(0.01));
        let lh = (paint.line_height(8) as f32 / sy).round() as i32;
        let lines = crate::tooltip::wrap(&c.ask, CONFIRM_TEXT.2, &|t| {
            (paint.text_width(8, t) as f32 / sx).round() as u32
        });
        for (n, line) in lines.iter().enumerate() {
            paint.text(
                8,
                CONFIRM_TEXT.0 + CONFIRM_TEXT.2 as i32 / 2,
                CONFIRM_TEXT.1 + lh * i32::try_from(n).unwrap_or(0),
                line,
                GOLD,
                crate::paint::TextAlign::Centre,
            );
        }
        let buttons = self.confirm_buttons.as_ref().unwrap_or(&self.gold);
        let both = [
            (confirm_ok_rect(), &c.ok),
            (confirm_back_rect(c.notice), &c.back),
        ];
        let shown = if c.notice { &both[1..] } else { &both[..] };
        for (rect, caption) in shown.iter().copied() {
            paint.skin_in(&buttons.normal, (rect.x, rect.y, rect.w, rect.h));
            let th = (paint.line_height(BUTTON_FONT) as f32 / sy).round() as i32;
            paint.text(
                BUTTON_FONT,
                rect.x + rect.w as i32 / 2,
                rect.y + (rect.h as i32 - th) / 2,
                caption,
                CAPTION,
                crate::paint::TextAlign::Centre,
            );
        }
    }

    /// Draw the import panel (the engine's `<>m_pCntImportChar`): the border art, the avatar
    /// list with the selected row highlighted, the detail rows and the mod-check note. The
    /// container's background is `ui_bgr_pregame_border_right` (the Init `0x009FAE50` passes it
    /// in the container's background slot and the layer slot empty, and sets no alpha), so the
    /// panel is the load panel's translucent art; the load panel itself is hidden meanwhile.
    fn draw_import(&self, paint: &mut Paint) {
        let Some(view) = self.import.as_ref() else {
            return;
        };
        let box_rect = Rect::new(IMPORT_BOX.0, IMPORT_BOX.1, IMPORT_BOX.2, IMPORT_BOX.3);
        if let Some(skin) = &self.import_backing {
            paint.skin(skin, box_rect.x, box_rect.y);
        }
        let border = import_border_rect();
        if let Some(skin) = &self.import_border {
            paint.skin(skin, border.x, border.y);
        }
        let list = import_list_rect();
        let lh = paint.line_height(FONT);
        let rows =
            usize::try_from(list.h).unwrap_or(0) / usize::try_from(IMPORT_ROW_H).unwrap_or(1);
        // Glyphs are not stretched with the canvas: a drawn width in canvas pixels is the glyph
        // face's surface width scaled back.
        let surface_w = i64::from(paint.surface_rect((0, 0, CANVAS_WIDTH, 1)).w).max(1);
        let width = |paint: &Paint, text: &str| {
            let drawn = i64::from(paint.text_surface_width(FONT, text));
            (drawn * i64::from(CANVAS_WIDTH) / surface_w) as i32 + 1
        };
        let dates = view
            .entries
            .iter()
            .map(|e| width(paint, &format_stamp(e.timestamp)))
            .max()
            .unwrap_or(0);
        for (i, entry) in view.entries.iter().take(rows).enumerate() {
            let y = list.y + i as i32 * IMPORT_ROW_H;
            if Some(i) == view.selected {
                paint.fill((list.x, y, list.w, IMPORT_ROW_H as u32), [60, 70, 96, 255]);
            }
            // The two folder passes are coloured apart (0x00A09870 sets style 0x141 on the
            // first pass's rows and 0x142 on the second's; the palette entries are the inline
            // values 0x00FFF6 and 0x00FF24).
            let colour = if entry.second {
                [0, 255, 36]
            } else {
                [0, 255, 246]
            };
            // The date's column is as wide as its widest text (0x00A09870's last lines); the
            // name has the rest.
            let ty = y + (IMPORT_ROW_H - lh) / 2;
            let right = list.x + list.w as i32 - 4;
            paint.text(
                FONT,
                right - dates,
                ty,
                &format_stamp(entry.timestamp),
                colour,
                crate::paint::TextAlign::Left,
            );
            let room = right - dates - 8 - (list.x + 4);
            let mut label = entry.label.as_str();
            while width(paint, label) > room {
                let Some((cut, _)) = label.char_indices().next_back() else {
                    break;
                };
                label = &label[..cut];
            }
            paint.text(
                FONT,
                list.x + 4,
                ty,
                label,
                colour,
                crate::paint::TextAlign::Left,
            );
        }
        if let Some(entry) = view.selected.and_then(|i| view.entries.get(i)) {
            let lines = self.import_texts.details(entry);
            for (i, (text, y)) in lines.iter().zip(IMPORT_DETAIL_Y).enumerate() {
                let colour = if i == 5 {
                    [223, 125, 59]
                } else {
                    [210, 205, 190]
                };
                paint.text(
                    FONT,
                    IMPORT_DETAIL_X,
                    y,
                    text,
                    colour,
                    crate::paint::TextAlign::Left,
                );
            }
        }
    }
}

/// The nodes the screen's setters reach.
#[derive(Clone, Copy)]
struct Ids {
    character_header: NodeId,
    arrow_left: NodeId,
    arrow_right: NodeId,
    hero_name: NodeId,
    delete_character: NodeId,
    delete_save: NodeId,
    load: NodeId,
    accept: NodeId,
    /// The left panel's three gold buttons (`btChoiceChar0..2`: New / the import caption,
    /// Predefined, Delete Character), hidden with the arrows while the import panel shows.
    left_buttons: [NodeId; 3],
    /// The load panel's nodes, hidden while the import panel shows (the panel switcher
    /// `0x00A08A50` shows one panel at a time): its art, its heading and its two buttons.
    load_panel: [NodeId; 4],
}

/// The pre-game screen: the frame, the panels, the buttons, as a widget tree with its kept
/// picture (UI-TREE-14). The saved-games list, the import panel and the question box are painted
/// over the nodes (`Paint`); [`Pregame::image`] draws all of it.
pub struct Pregame {
    kept: Kept<PregameAction>,
    overlays: Overlays,
    hints: crate::hintbar::Hints,
    ids: Ids,
    /// Whether the last picture was drawn with the saved-games list over it.
    list_shown: bool,
    /// Whether the player has a saved hero (the load panel's Accept, [`Pregame::set_hero_nav`]).
    any_hero: bool,
}

impl Pregame {
    /// The layout table (UI-TREE-02), canvas rectangles as the framework gave them; the arrows
    /// are the size of their art.
    pub fn layout(arrow_left: (u32, u32), arrow_right: (u32, u32)) -> LayoutTable {
        let frame = frame_rect();
        let (left, right) = (left_panel_rect(), right_panel_rect());
        let name_field = name_field_rect();
        let mut table = LayoutTable::new()
            .row("Background", canvas_area())
            .row("Frame", frame)
            .row("FrameShade", frame)
            .row("lbHeaderMain", Rect::new(0, 14, CANVAS_WIDTH, 22))
            .row("lbPanelLeft", left)
            .row("lbPanelRight", right)
            .row(
                "lbHeaderCharacter",
                Rect::new(left.x, left.y + 5, left.w, 20),
            )
            .row("lbHeaderLoad", Rect::new(right.x, right.y + 5, right.w, 20))
            .row(
                "btArrowLeft",
                Rect::new(ARROW_LEFT_AT.0, ARROW_LEFT_AT.1, arrow_left.0, arrow_left.1),
            )
            .row(
                "btArrowRight",
                Rect::new(
                    ARROW_RIGHT_AT.0,
                    ARROW_RIGHT_AT.1,
                    arrow_right.0,
                    arrow_right.1,
                ),
            )
            .row("imgNameField", name_field)
            .row(
                "lbHeroName",
                Rect::new(name_field.x, name_field.y + 8, name_field.w, 20),
            )
            .row("btBackMain", back_rect())
            .row("btAccept", accept_rect());
        for (tag, rect) in left_button_rects().into_iter().chain(right_button_rects()) {
            table.insert(&format!("btPregame{tag}"), rect);
        }
        table
    }

    /// The legacy flat screen (the reference of the proofs, UI-TREE-06): the same art and
    /// constants, one widget per control, no state applied.
    pub fn legacy_screen(
        loader: &mut AssetLoader,
        strings: &UiStrings,
        addons: AddOns,
        slot: Option<u8>,
    ) -> R<Screen<PregameAction>> {
        let mut screen = Screen::new(SCREEN_NAME);

        // The slot's background, then the window frame over it (UI-01-20).
        let background = Skin::load(loader, background_mesh(addons))?;
        screen.push(Widget::Image(Image {
            name: "Background".to_string(),
            rect: Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
            skin: background,
        }));
        let frame = Skin::load(loader, "ui_bgr_pregame_border")?;
        screen.push(Widget::Image(Image {
            name: "Frame".to_string(),
            rect: frame_rect(),
            skin: frame,
        }));
        // The frame's own alpha pass (the transparency mesh; UI-01-20's 0.5 veil).
        if let Ok(shade) = Skin::load(loader, "ui_bgr_pregame_border_transparency") {
            screen.push_veil(
                Image {
                    name: "FrameShade".to_string(),
                    rect: frame_rect(),
                    skin: shade,
                },
                128,
            );
        }

        // The campaign's title, centred on the screen: the engine's `CUiMenuPreLoad` header
        // label (`0x009FAE50`, x = width * 0.5 = 512, baseline 26, font 6, colour 0x100, upper
        // text 0x1979 / 0x1BBF / 0x1CB8 / 0x1BC0, UI-01-382); its rectangle here keeps the ink
        // rows of the owner's `Screenshots/campaign.png` at 4K.
        screen.push(Widget::Label(Label {
            name: "lbHeaderMain".to_string(),
            rect: Rect::new(0, 14, CANVAS_WIDTH, 22),
            text: strings.get(title_id(slot)).to_uppercase(),
            font: FONT,
            align: Align::Centre,
            colour: GOLD,
        }));

        // The two panels and their headings.
        let left = left_panel_rect();
        let right = right_panel_rect();
        for (name, mesh, panel) in [
            ("lbPanelLeft", "ui_bgr_pregame_border_left", left),
            ("lbPanelRight", "ui_savegame_menu_outer_border", right),
        ] {
            screen.push(Widget::Image(Image {
                name: name.to_string(),
                rect: panel,
                skin: Skin::load(loader, mesh)?,
            }));
        }
        for (name, id, panel) in [
            ("lbHeaderCharacter", 0x197c, left),
            ("lbHeaderLoad", 0x1164, right),
        ] {
            screen.push(Widget::Label(Label {
                name: name.to_string(),
                rect: Rect::new(panel.x, panel.y + 5, panel.w, 20),
                text: strings.get(id).to_uppercase(),
                font: FONT,
                align: Align::Centre,
                colour: GOLD,
            }));
        }

        // The toggle arrows: the saved heroes' previous / next (`0x00A06500`).
        for (name, side, at, tag, action, hint) in ARROWS {
            let skins = arrow_skins(loader, side)?;
            let (w, h) = skins.normal.size();
            screen.push(Widget::Button(Button {
                name: name.to_string(),
                rect: Rect::new(at.0, at.1, w, h),
                skins,
                caption: String::new(),
                font: BUTTON_FONT,
                colour: CAPTION,
                action,
                tag,
                enabled: false,
                hint: Some(strings.get(hint)),
            }));
        }
        let name_field = name_field_rect();
        screen.push(Widget::Image(Image {
            name: "imgNameField".to_string(),
            rect: name_field,
            skin: Skin::load(loader, "ui_oth_pregame_name_field")?,
        }));
        screen.push(Widget::Label(Label {
            name: "lbHeroName".to_string(),
            rect: Rect::new(name_field.x, name_field.y + 8, name_field.w, 20),
            text: String::new(),
            font: FONT,
            align: Align::Centre,
            colour: GOLD,
        }));

        // The gold buttons: the left panel's three, the right panel's two.
        let gold = gold_skins(loader)?;
        for (tag, rect, caption_id, action, hint_id) in gold_buttons(slot) {
            screen.push(Widget::Button(Button {
                name: format!("btPregame{tag}"),
                rect,
                skins: Arc::clone(&gold),
                caption: strings.get(caption_id).to_string(),
                font: BUTTON_FONT,
                colour: CAPTION,
                action,
                tag,
                enabled: true,
                hint: hint_id.map(|id| strings.get(id)),
            }));
        }

        // The round nav buttons: Back (the create panel's own) and Accept (ours; loads).
        screen.push(Widget::Button(Button {
            name: "btBackMain".to_string(),
            rect: back_rect(),
            skins: nav_skins(loader, "ui_btn_nav_back")?,
            caption: String::new(),
            font: BUTTON_FONT,
            colour: CAPTION,
            action: PregameAction::Back,
            tag: u32::MAX,
            enabled: true,
            hint: Some(strings.get(0x116b)),
        }));
        screen.push(Widget::Button(Button {
            name: "btAccept".to_string(),
            rect: accept_rect(),
            skins: nav_skins(loader, "ui_btn_nav_accept")?,
            caption: String::new(),
            font: BUTTON_FONT,
            colour: CAPTION,
            action: PregameAction::LoadGame,
            tag: TAG_ACCEPT,
            enabled: true,
            hint: None,
        }));
        Ok(screen)
    }

    /// Build the screen as a widget tree over the install's art. `slot` is the campaign id or
    /// `None` for the free game (it selects the background, the title and the first button's
    /// caption).
    pub fn new(
        loader: &mut AssetLoader,
        strings: &UiStrings,
        addons: AddOns,
        slot: Option<u8>,
    ) -> R<Pregame> {
        Self::new_with_title(loader, strings, addons, slot, PreTitle::Slot(slot))
    }

    /// [`Pregame::new`] with the header's own title: a custom campaign names the header through
    /// its manifest (`MOD-02-43`), so the shell passes it rather than the slot.
    pub fn new_with_title(
        loader: &mut AssetLoader,
        strings: &UiStrings,
        addons: AddOns,
        slot: Option<u8>,
        title: PreTitle,
    ) -> R<Pregame> {
        let refuse =
            |e: crate::tree::TreeError| sf_render::err(sf_render::ErrorKind::Schema, e.to_string());
        let arrow_skins_of = [arrow_skins(loader, "left")?, arrow_skins(loader, "right")?];
        let layout = Self::layout(
            arrow_skins_of[0].normal.size(),
            arrow_skins_of[1].normal.size(),
        );
        let mut tree = Tree::with_layout(SCREEN_NAME, layout);
        let root = tree.root();

        // The slot's background, then the window frame over it (UI-01-20).
        tree.add(
            root,
            "Background",
            Kind::Image(Skin::load(loader, background_mesh(addons))?),
        )
        .map_err(refuse)?;
        tree.add(
            root,
            "Frame",
            Kind::Image(Skin::load(loader, "ui_bgr_pregame_border")?),
        )
        .map_err(refuse)?;
        // The frame's own alpha pass (the transparency mesh; UI-01-20's 0.5 veil).
        if let Ok(shade) = Skin::load(loader, "ui_bgr_pregame_border_transparency") {
            let id = tree
                .add(root, "FrameShade", Kind::Image(shade))
                .map_err(refuse)?;
            tree.set_opacity(id, 128);
        }
        // The campaign's title, centred on the frame's top (position ours).
        tree.add(
            root,
            "lbHeaderMain",
            Kind::text(
                title.resolve(strings).to_uppercase(),
                FONT,
                Align::Centre,
                GOLD,
            ),
        )
        .map_err(refuse)?;

        // The two panels and their headings.
        let mut load_panel = Vec::new();
        let mut character_header = None;
        for (name, mesh) in [
            ("lbPanelLeft", "ui_bgr_pregame_border_left"),
            ("lbPanelRight", "ui_savegame_menu_outer_border"),
        ] {
            let id = tree
                .add(root, name, Kind::Image(Skin::load(loader, mesh)?))
                .map_err(refuse)?;
            if name == "lbPanelRight" {
                load_panel.push(id);
            }
        }
        for (name, id) in [("lbHeaderCharacter", 0x197c), ("lbHeaderLoad", 0x1164)] {
            let node = tree
                .add(
                    root,
                    name,
                    Kind::text(strings.get(id).to_uppercase(), FONT, Align::Centre, GOLD),
                )
                .map_err(refuse)?;
            if name == "lbHeaderLoad" {
                load_panel.push(node);
            } else {
                character_header = Some(node);
            }
        }

        // The toggle arrows: the saved heroes' previous / next (`0x00A06500`).
        let mut arrows = Vec::new();
        for ((name, _, _, tag, action, hint), skins) in ARROWS.into_iter().zip(arrow_skins_of) {
            let id = tree
                .add_button(
                    root,
                    name,
                    ButtonSpec {
                        skins,
                        caption: String::new(),
                        font: BUTTON_FONT,
                        colour: CAPTION,
                        action,
                        tag,
                        enabled: false,
                        tip: Some(strings.get(hint)),
                    },
                )
                .map_err(refuse)?;
            arrows.push(id);
        }
        tree.add(
            root,
            "imgNameField",
            Kind::Image(Skin::load(loader, "ui_oth_pregame_name_field")?),
        )
        .map_err(refuse)?;
        let hero_name = tree
            .add(
                root,
                "lbHeroName",
                Kind::text(String::new(), FONT, Align::Centre, GOLD),
            )
            .map_err(refuse)?;

        // The gold buttons: the left panel's three, the right panel's two.
        let gold = gold_skins(loader)?;
        let mut gold_ids = Vec::new();
        for (tag, _, caption_id, action, hint_id) in gold_buttons(slot) {
            let id = tree
                .add_button(
                    root,
                    &format!("btPregame{tag}"),
                    ButtonSpec {
                        skins: Arc::clone(&gold),
                        caption: strings.get(caption_id).to_string(),
                        font: BUTTON_FONT,
                        colour: CAPTION,
                        action,
                        tag,
                        enabled: true,
                        tip: hint_id.map(|id| strings.get(id)),
                    },
                )
                .map_err(refuse)?;
            gold_ids.push((tag, id));
        }
        let of_tag = |tag: u32| {
            gold_ids
                .iter()
                .find(|(t, _)| *t == tag)
                .map(|(_, id)| *id)
                .unwrap_or(root)
        };

        // The round nav buttons: Back (the create panel's own) and Accept (ours; loads).
        tree.add_button(
            root,
            "btBackMain",
            ButtonSpec {
                skins: nav_skins(loader, "ui_btn_nav_back")?,
                caption: String::new(),
                font: BUTTON_FONT,
                colour: CAPTION,
                action: PregameAction::Back,
                tag: u32::MAX,
                enabled: true,
                tip: Some(strings.get(0x116b)),
            },
        )
        .map_err(refuse)?;
        let accept = tree
            .add_button(
                root,
                "btAccept",
                ButtonSpec {
                    skins: nav_skins(loader, "ui_btn_nav_accept")?,
                    caption: String::new(),
                    font: BUTTON_FONT,
                    colour: CAPTION,
                    action: PregameAction::LoadGame,
                    tag: TAG_ACCEPT,
                    enabled: true,
                    tip: None,
                },
            )
            .map_err(refuse)?;
        crate::mod_layout::apply_registered_tree(&mut tree);

        // The load panel: its art, its heading and its two buttons.
        load_panel.push(of_tag(TAG_DELETE_SAVE));
        load_panel.push(of_tag(TAG_LOAD));
        let ids = Ids {
            arrow_left: arrows.first().copied().unwrap_or(root),
            arrow_right: arrows.get(1).copied().unwrap_or(root),
            hero_name,
            character_header: character_header.unwrap_or(root),
            delete_character: of_tag(TAG_DELETE_CHARACTER),
            delete_save: of_tag(TAG_DELETE_SAVE),
            load: of_tag(TAG_LOAD),
            accept,
            left_buttons: [
                of_tag(TAG_NEW),
                of_tag(TAG_PREDEFINED),
                of_tag(TAG_DELETE_CHARACTER),
            ],
            load_panel: [
                load_panel.first().copied().unwrap_or(root),
                load_panel.get(1).copied().unwrap_or(root),
                load_panel.get(2).copied().unwrap_or(root),
                load_panel.get(3).copied().unwrap_or(root),
            ],
        };
        Ok(Pregame {
            kept: Kept::new(tree),
            overlays: Overlays::load(loader, strings, gold),
            hints: crate::hintbar::Hints::load(strings, &crate::hintbar::character_screen(slot)),
            ids,
            list_shown: false,
            any_hero: true,
        })
    }

    /// Open the import panel (the engine's `<>m_pCntImportChar`, `CUiMenuPreLoad` Init
    /// `0x009FAE50`): the avatars that can be imported into this campaign, listed by name. The
    /// engine fills the list from the character records at `+0x7C4` and the details from the
    /// selected one; the app owns the data. A second call replaces the list.
    pub fn open_import(&mut self, entries: Vec<ImportEntry>) {
        if entries.is_empty() {
            // An empty list never opens the panel: 0x00A09870 answers 0 and `0x00A0ACB0`
            // puts UI string 0x1CC2 in a confirm box (a `CUiConfirmAlt`), and the panel switch
            // 0x00A08A50 leaves the import panel for the load list (or the first-start window
            // when that is empty too). Ours shows the engine's text as the notice and keeps the
            // load panel up, the nearest built counterpart.
            let text = self.overlays.import_empty.clone();
            self.open_notice(&text);
            return;
        }
        self.overlays.import = Some(ImportView {
            entries,
            selected: None,
        });
        self.kept.damage_rect(import_area());
        self.sync_accept();
        self.show_load_panel(false);
        let (id, text) = (
            self.ids.character_header,
            self.overlays.import_header.clone(),
        );
        self.kept.tree_mut().set_text(id, &text);
    }

    /// Close the import panel (Back, or leaving the screen).
    pub fn close_import(&mut self) {
        if self.overlays.import.take().is_some() {
            self.kept.damage_rect(import_area());
            let (id, text) = (
                self.ids.character_header,
                self.overlays.selection_header.clone(),
            );
            self.kept.tree_mut().set_text(id, &text);
            self.sync_accept();
        }
        self.show_load_panel(true);
    }

    /// The Accept's state: under the import panel a picked row whose avatar passes the mod check
    /// (0x00A0A470 ends in the button's SetEnabled), else any saved hero.
    fn sync_accept(&mut self) {
        let on = if self.import_open() {
            self.import_choice().is_some()
        } else {
            self.any_hero
        };
        let id = self.ids.accept;
        self.kept.tree_mut().set_enabled(id, on);
    }

    fn show_load_panel(&mut self, shown: bool) {
        let ids = self.ids.load_panel;
        for id in ids {
            self.kept.tree_mut().set_hidden(id, !shown);
        }
        // The import panel (0x00A08A50 case 4) also hides the left side's hero navigator
        // (`+0x504`, the arrows), the three left buttons `btChoiceChar0..2` (`+0x514..+0x51C`,
        // SetVisible 0) and the name label `lbNameChar` (`+0x510`); only the load panel shows
        // them (import27, UI-01-84 round 3).
        let ids = self.ids;
        for id in [ids.arrow_left, ids.arrow_right, ids.hero_name]
            .into_iter()
            .chain(ids.left_buttons)
        {
            self.kept.tree_mut().set_hidden(id, !shown);
        }
    }

    pub fn import_open(&self) -> bool {
        self.overlays.import.is_some()
    }

    /// The selected importable avatar's index, if the panel is open with an entry selected.
    pub fn import_selected(&self) -> Option<usize> {
        self.overlays.import.as_ref()?.selected
    }

    /// The highlighted avatar, whether or not its mod check passes: the one whose figure is shown.
    pub fn import_highlighted(&self) -> Option<&ImportEntry> {
        let view = self.overlays.import.as_ref()?;
        view.entries.get(view.selected?)
    }

    /// The selected avatar, when it is compatible (the Accept imports it).
    pub fn import_choice(&self) -> Option<&ImportEntry> {
        self.import_highlighted().filter(|e| e.compatible())
    }

    /// The widget tree.
    pub fn tree(&self) -> &Tree<PregameAction> {
        self.kept.tree()
    }

    /// The text of the name field (the hero's name, once the app has one to show).
    pub fn set_hero_name(&mut self, name: &str) {
        let id = self.ids.hero_name;
        self.kept.tree_mut().set_text(id, name);
    }

    /// Enable the arrows for the hero at `index` of `count` saved heroes: the left one from the
    /// second hero on, the right one before the last. Both stay off for a single hero (the
    /// engine hides the navigator then, `0x00A08A50`).
    pub fn set_hero_nav(&mut self, index: usize, count: usize) {
        let many = count > 1;
        let ids = self.ids;
        let tree = self.kept.tree_mut();
        tree.set_enabled(ids.arrow_left, many && index > 0);
        tree.set_enabled(ids.arrow_right, many && index + 1 < count);
        // With no hero there is nothing to delete or load: the three buttons and the Accept check
        // are drawn disabled (S-020). The original shows its first-start window instead of this
        // layout when the list is empty (`0x00A06210` -> `0x00A08A50(0)`); OpenForce keeps this
        // layout (the round-40 first-start window was retired in round 41, see the module doc).
        for id in [ids.delete_character, ids.delete_save, ids.load] {
            tree.set_enabled(id, count > 0);
        }
        self.any_hero = count > 0;
        self.sync_accept();
    }

    /// The saved-games list changed (a row picked, a scroll, new rows): repaint its area.
    pub fn touch_list(&mut self) {
        self.kept.damage_rect(list_area());
    }

    /// Open the Delete Character question (the engine's confirm dialog, text `0x1B30`).
    pub fn open_confirm(&mut self) {
        let (ask, ok, back) = self.overlays.confirm_texts.clone();
        self.overlays.confirm = Some(Confirm {
            ask,
            ok,
            back,
            notice: false,
        });
        self.kept.damage_rect(canvas_area());
    }

    /// Show `text` in the confirm's box with the Back button only: a delete the app refuses
    /// (the hero's savegames lie in a folder OpenForce never deletes from).
    pub fn open_notice(&mut self, text: &str) {
        let back = self.overlays.confirm_texts.2.clone();
        self.overlays.confirm = Some(Confirm {
            ask: text.to_string(),
            ok: String::new(),
            back,
            notice: true,
        });
        self.kept.damage_rect(canvas_area());
    }

    pub fn close_confirm(&mut self) {
        if self.overlays.confirm.take().is_some() {
            self.kept.damage_rect(canvas_area());
        }
    }

    pub fn confirm_open(&self) -> bool {
        self.overlays.confirm.is_some()
    }

    /// Whether the import panel owns the point: its box, and the Accept and Back buttons, which
    /// `pointer_up` answers itself while the panel is open. Everything else on the screen (the
    /// left-hand buttons) stays live (the playtest's P1: Predefined did nothing while the import
    /// panel was open, because its press never reached the screen).
    fn import_owns(&self, x: i32, y: i32) -> bool {
        self.overlays.import.is_some() && import_panel_owns(x, y)
    }

    /// One pointer event on the canvas position (`(-1, -1)`: outside): `None` a move,
    /// `Some(true)` a press, `Some(false)` a release (its action). An open question or import
    /// panel answers its own area first.
    pub fn pointer(&mut self, x: i32, y: i32, pressed: Option<bool>) -> Option<PregameAction> {
        let action = self.pointer_event(x, y, pressed);
        self.refresh_hint(x, y);
        action
    }

    /// The text of the hint bar now, empty while no control with a tooltip is under the pointer.
    pub fn hover_hint(&self) -> &str {
        &self.overlays.hint
    }

    /// Put the tooltip of the control under the pointer into the hint bar.
    fn refresh_hint(&mut self, x: i32, y: i32) {
        let over = if self.import_owns(x, y) || self.confirm_open() {
            ""
        } else {
            let tree = self.kept.tree();
            tree.hover()
                .and_then(|id| tree.node(id))
                .map_or("", |n| self.hints.of(n.name()))
        };
        if over != self.overlays.hint {
            self.overlays.hint = over.to_string();
            self.kept.damage_rect(HINT_RECT);
        }
    }

    fn pointer_event(&mut self, x: i32, y: i32, pressed: Option<bool>) -> Option<PregameAction> {
        match pressed {
            Some(false) => self.pointer_up(x, y),
            _ => {
                if self.overlays.confirm.is_none() && !self.import_owns(x, y) {
                    self.kept.pointer(x, y, pressed);
                }
                None
            }
        }
    }

    fn pointer_up(&mut self, x: i32, y: i32) -> Option<PregameAction> {
        if let Some(confirm) = &self.overlays.confirm {
            return if !confirm.notice && in_rect(confirm_ok_rect(), x, y) {
                Some(PregameAction::ConfirmDelete)
            } else if in_rect(confirm_back_rect(confirm.notice), x, y) {
                Some(PregameAction::CancelDelete)
            } else {
                None
            };
        }
        if self.overlays.import.is_some() {
            // The import panel is modal over its own rectangle; Accept imports the chosen
            // avatar and Back closes it (the engine's own accept leaves the panel and starts
            // the game, `0x00A06620`).
            if in_rect(import_list_rect(), x, y) {
                let mut picked = false;
                if let Some(view) = self.overlays.import.as_mut() {
                    let row = import_row_at(y);
                    if row < view.entries.len() && view.selected != Some(row) {
                        view.selected = Some(row);
                        picked = true;
                    }
                }
                if picked {
                    self.kept.damage_rect(import_area());
                    self.sync_accept();
                }
                return None;
            }
            if in_rect(accept_rect(), x, y) {
                return self.import_choice().map(|_| PregameAction::ImportAvatar);
            }
            if in_rect(back_rect(), x, y) {
                self.close_import();
                return None;
            }
            if in_rect(import_area(), x, y) {
                return None;
            }
        }
        self.kept.pointer(x, y, Some(false))
    }

    /// Note whether the list is shown now: a list that appears or goes away repaints its area.
    fn note_list(&mut self, list: Option<&SaveLoadWindow>) {
        if list.is_some() != self.list_shown {
            self.list_shown = list.is_some();
            self.kept.damage_rect(list_area());
        }
    }

    /// Measure the damage with this thread's `fonts` for a picture another thread draws (the
    /// warm worker, [`Pregame::image`] there): see [`Kept::prepare`].
    pub fn prepare(&mut self, fonts: &FontSet, view: Viewport, list: Option<&SaveLoadWindow>) {
        self.note_list(list);
        self.kept.prepare(fonts, view);
    }

    /// The screen (and its kept picture) moved to another thread's fonts: measure the nodes with
    /// `fonts` without dropping the picture, which stays valid for `view`.
    pub fn adopt(&mut self, fonts: &FontSet, view: Viewport) {
        self.kept.adopt(fonts, view);
    }

    /// Whether a picture is kept for this window size.
    pub fn has_picture(&self, view: Viewport) -> bool {
        self.kept.has_picture(view)
    }

    /// What the last [`Pregame::image`] did.
    pub fn last_painted(&self) -> Option<Painted> {
        self.kept.last_painted()
    }

    /// The window-sized picture: the kept one with the damaged parts repainted. `list` is the
    /// saved-games list painted over the right panel (hidden under the import panel).
    pub fn image(
        &mut self,
        fonts: &FontSet,
        view: Viewport,
        list: Option<&SaveLoadWindow>,
    ) -> R<Arc<Frame>> {
        self.note_list(list);
        let overlays = &self.overlays;
        let paint = |surface: &mut Surface, fonts: &FontSet, _: UiScale, within: Option<Rect>| {
            overlays.paint(surface, fonts, list, within);
        };
        self.kept.image_over(fonts, view, &paint)
    }
}

/// A toggle arrow: node name, art side, top-left corner, tag, action, hint string.
type Arrow = (
    &'static str,
    &'static str,
    (i32, i32),
    u32,
    PregameAction,
    u16,
);
const ARROWS: [Arrow; 2] = [
    (
        "btArrowLeft",
        "left",
        ARROW_LEFT_AT,
        TAG_ARROW_LEFT,
        PregameAction::PreviousHero,
        0x196b,
    ),
    (
        "btArrowRight",
        "right",
        ARROW_RIGHT_AT,
        TAG_ARROW_RIGHT,
        PregameAction::NextHero,
        0x196c,
    ),
];

fn arrow_skins(loader: &mut AssetLoader, side: &str) -> R<Arc<ButtonSkins>> {
    Ok(Arc::new(ButtonSkins {
        normal: Skin::load(loader, &format!("ui_btn_togglearrow_{side}_default"))?,
        hover: None,
        pressed: Skin::load(loader, &format!("ui_btn_togglearrow_{side}_pressed"))?,
        disabled: Skin::load(loader, &format!("ui_btn_togglearrow_{side}_disabled"))?,
    }))
}

fn gold_skins(loader: &mut AssetLoader) -> R<Arc<ButtonSkins>> {
    Ok(Arc::new(ButtonSkins {
        normal: Skin::load(loader, "ui_btn_standardgold_default")?,
        hover: None,
        pressed: Skin::load(loader, "ui_btn_standardgold_pressed")?,
        disabled: Skin::load(loader, "ui_btn_standardgold_disabled")?,
    }))
}

/// The gold buttons in draw order: the left panel's three, the right panel's two, as
/// `(tag, rectangle, caption string, action, hint string)`.
type GoldButton = (u32, Rect, u16, PregameAction, Option<u16>);
fn gold_buttons(slot: Option<u8>) -> Vec<GoldButton> {
    let (first_id, first_action) = first_caption_id(slot);
    let hint_first = if slot == Some(2) { 0x1cba } else { 0x196d };
    let left = left_button_rects();
    let right = right_button_rects();
    vec![
        (
            left[0].0,
            left[0].1,
            first_id,
            first_action,
            Some(hint_first),
        ),
        (
            left[1].0,
            left[1].1,
            0x1976,
            PregameAction::PredefinedCharacter,
            Some(0x196e),
        ),
        (
            left[2].0,
            left[2].1,
            0x196f,
            PregameAction::DeleteCharacter,
            None,
        ),
        (
            right[0].0,
            right[0].1,
            0x1964,
            PregameAction::DeleteSave,
            Some(0x1965),
        ),
        (
            right[1].0,
            right[1].1,
            0x1164,
            PregameAction::LoadGame,
            None,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buttons_sit_at_the_captured_rectangles() {
        let left = left_button_rects();
        assert_eq!(
            left.map(|b| b.0),
            [TAG_NEW, TAG_PREDEFINED, TAG_DELETE_CHARACTER]
        );
        assert_eq!(left[0].1, Rect::new(212, 522, 154, 32));
        assert_eq!(left[1].1, Rect::new(212, 568, 154, 32));
        assert_eq!(left[2].1, Rect::new(212, 613, 154, 32));
        let right = right_button_rects();
        assert_eq!(right[0].1, Rect::new(572, 613, 154, 32));
        assert_eq!(right[1].1, Rect::new(736, 613, 154, 32));
    }

    #[test]
    fn the_engine_tags_are_kept() {
        assert_eq!((TAG_NEW, TAG_PREDEFINED, TAG_DELETE_CHARACTER), (0, 2, 4));
    }

    #[test]
    fn the_first_button_is_the_import_only_on_the_phoenix() {
        assert_eq!(
            first_caption_id(Some(2)),
            (0x1cb9, PregameAction::ImportCharacter)
        );
        assert_eq!(
            first_caption_id(Some(0)),
            (0x1975, PregameAction::NewCharacter)
        );
        assert_eq!(
            first_caption_id(Some(1)),
            (0x1975, PregameAction::NewCharacter)
        );
        assert_eq!(
            first_caption_id(None),
            (0x1975, PregameAction::NewCharacter)
        );
    }

    #[test]
    fn the_panels_and_the_nav_buttons_are_where_the_capture_puts_them() {
        assert_eq!(frame_rect(), Rect::new(11, 6, 1008, 757));
        assert_eq!(left_panel_rect(), Rect::new(75, 57, 432, 619));
        assert_eq!(right_panel_rect(), Rect::new(511, 57, 433, 620));
        assert_eq!(back_rect(), Rect::new(53, 680, 57, 50));
        assert_eq!(accept_rect(), Rect::new(908, 680, 57, 50));
        assert_eq!(name_field_rect(), Rect::new(150, 459, 279, 33));
    }

    #[test]
    fn the_window_title_follows_the_slot() {
        assert_eq!(title_id(Some(0)), 0x1979);
        assert_eq!(title_id(Some(1)), 0x1bbf);
        assert_eq!(title_id(Some(2)), 0x1cb8);
        assert_eq!(title_id(None), 0x1bc0);
    }

    /// `MOD-02-43`: a custom campaign names the save list's header through its
    /// manifest's `campaign_name_id` (a UI string id), and a manifest without one - or an id
    /// the table does not hold - shows the campaign's own name.
    #[test]
    fn a_custom_campaign_names_the_header_through_its_manifest() {
        let strings = UiStrings::from_parts(
            [(0x1979, 10), (0x1234, 11)],
            [
                (10, "Campaign".to_string()),
                (11, "Greyfell Demo".to_string()),
            ],
        );
        // The `campaign_name_id` the manifest sets is the header.
        assert_eq!(
            PreTitle::Campaign {
                id: Some(0x1234),
                name: "Manifest Name".to_string(),
            }
            .resolve(&strings),
            "Greyfell Demo"
        );
        // No id, or an id the table holds no text at: the campaign's name stands.
        assert_eq!(
            PreTitle::Campaign {
                id: None,
                name: "Greyfell Demo".to_string(),
            }
            .resolve(&strings),
            "Greyfell Demo"
        );
        assert_eq!(
            PreTitle::Campaign {
                id: Some(0x9999),
                name: "Greyfell Demo".to_string(),
            }
            .resolve(&strings),
            "Greyfell Demo"
        );
        // The vanilla slots keep the engine's ids.
        assert_eq!(PreTitle::Slot(Some(0)).resolve(&strings), "Campaign");
    }

    #[test]
    fn the_import_panel_rectangles_are_the_engines() {
        // `CUiMenuPreLoad` Init 0x009FAE50 at 0x00A022E0..0x00A02349 [disasm]: the container at
        // (500, 51) 433 x 620 with no alpha argument, the `ui_bgr_characterimport_border` image at
        // the local (34, 79) 368 x 449 and the string grid at the local (44, 89) 284 x 340.
        // (Round 25: the container's width and the border's size were 432 x 620 and 334 x 370.)
        assert_eq!(IMPORT_BOX, (500, 51, 433, 620));
        assert_eq!(import_border_rect(), Rect::new(534, 130, 368, 449));
        assert_eq!(import_list_rect(), Rect::new(544, 140, 284, 340));
    }

    #[test]
    fn the_left_hand_buttons_stay_live_under_the_import_panel() {
        // P1 (pt-sotp): with the import panel open the Predefined button did nothing because its
        // press never reached the screen. The panel owns its box and its Accept / Back buttons.
        for (_, rect) in left_button_rects() {
            let (cx, cy) = (rect.x + rect.w as i32 / 2, rect.y + rect.h as i32 / 2);
            assert!(!import_panel_owns(cx, cy), "{rect:?} belongs to the panel");
        }
        let list = import_list_rect();
        assert!(import_panel_owns(list.x + 10, list.y + 10));
        let accept = accept_rect();
        assert!(import_panel_owns(accept.x + 5, accept.y + 5));
        let back = back_rect();
        assert!(import_panel_owns(back.x + 5, back.y + 5));
    }

    #[test]
    fn the_import_list_row_is_the_pointer_over_it() {
        let list = import_list_rect();
        assert_eq!(import_row_at(list.y), 0);
        assert_eq!(import_row_at(list.y + IMPORT_ROW_H), 1);
        assert_eq!(
            import_row_at(list.y - 5),
            0,
            "above the list clamps to the first row"
        );
        assert!(
            import_row_at(list.y + list.h as i32) > 20,
            "below the last row"
        );
    }

    /// UI-01-84: the detail lines of 0x00A0A470, by the avatar's campaign and level.
    #[test]
    fn the_import_details_follow_the_avatars_campaign_and_level() {
        let t = ImportTexts {
            level: "Level".into(),
            from: ["Rohen".into(), "Aryn".into()],
            start_as: ["Guard".into(), "Blade".into()],
            notes: [
                ["a".into(), "very difficult".into()],
                ["b".into(), "difficult".into()],
                ["c".into(), "adequate".into()],
            ],
        };
        let entry = |level, second| ImportEntry {
            name: "Tahira".into(),
            level,
            second,
            ..ImportEntry::default()
        };
        assert_eq!(
            t.details(&entry(25, false)),
            [
                "Tahira, Level 25",
                "Rohen",
                "a",
                "very difficult",
                "Guard",
                ""
            ]
        );
        assert_eq!(
            t.details(&entry(27, true))[1..5],
            ["Aryn", "b", "difficult", "Blade"]
        );
        assert_eq!(t.details(&entry(28, false))[3], "adequate");
    }

    #[test]
    fn an_avatar_with_a_mod_note_is_not_importable() {
        let ok = ImportEntry {
            name: "Tahira".to_string(),
            level: 28,
            ..ImportEntry::default()
        };
        assert!(ok.compatible());
        let bad = ImportEntry {
            note: "This avatar was created using a mod configuration ...".to_string(),
            ..ok
        };
        assert!(!bad.compatible());
    }
}

#[cfg(test)]
mod tree_proof {
    //! UI-TREE-14 acceptance: the tree equals the legacy flat screen with the same overlays in
    //! pixels (whole at both sizes; after each partial repaint of a pointer + state run at 4K) and
    //! in what every pixel hits. Needs the install and the corpus; skips without them.
    use super::*;
    use crate::save_load::SaveRow;
    use crate::tree::equiv::{centre, median_ms, setup, Step, SIZES};
    use crate::tree::verify::{compare, pointer_grid};

    fn fonts(loader: &mut AssetLoader, height: u32) -> FontSet {
        FontSet::load(loader, height, &[6, 7, 8]).expect("fonts")
    }

    fn rows(n: usize) -> Vec<SaveRow> {
        (0..n)
            .map(|i| SaveRow {
                label: format!("Save {i}"),
                map: "Greyfell".to_string(),
                level: u8::try_from(i % 40).unwrap_or(1).max(1),
                timestamp: 1_700_000_000 + u32::try_from(i).unwrap_or(0),
                is_char: false,
                player: "Tahira".to_string(),
                frame: None,
                equipment: Vec::new(),
                look: None,
                damaged: None,
                tuning: None,
                path: String::new(),
            })
            .collect()
    }

    fn list(loader: &mut AssetLoader, strings: &UiStrings, n: usize) -> SaveLoadWindow {
        let mut list = SaveLoadWindow::new_pregame(loader, strings).expect("list");
        list.set_entries(rows(n));
        list
    }

    fn imports() -> Vec<ImportEntry> {
        let mut v: Vec<ImportEntry> = (0..4)
            .map(|i| ImportEntry {
                name: format!("Avatar {i}"),
                level: 10 + i,
                second: i == 3,
                label: format!("Save {i}"),
                timestamp: 1_100_000_000 + i * 90_000,
                ..ImportEntry::default()
            })
            .collect();
        v[2].note = "This avatar was created using a mod configuration".to_string();
        v
    }

    /// The legacy screen with the state the tree screen shows.
    struct Reference {
        screen: Screen<PregameAction>,
    }

    impl Reference {
        fn hero(&mut self, name: &str, index: usize, count: usize) {
            self.screen.set_label_text("lbHeroName", name);
            let many = count > 1;
            self.screen
                .set_enabled_where(|a| *a == PregameAction::PreviousHero, many && index > 0);
            self.screen
                .set_enabled_where(|a| *a == PregameAction::NextHero, many && index + 1 < count);
            self.screen.set_enabled_where(
                |a| {
                    matches!(
                        a,
                        PregameAction::DeleteCharacter
                            | PregameAction::DeleteSave
                            | PregameAction::LoadGame
                    )
                },
                count > 0,
            );
        }
        /// The load panel, hidden under the import panel, which also retitles the left
        /// heading (`overlays` holds the two texts).
        fn load_panel(&mut self, shown: bool, overlays: &Overlays) {
            let title = if shown {
                &overlays.selection_header
            } else {
                &overlays.import_header
            };
            self.screen.set_label_text("lbHeaderCharacter", title);
            self.screen.set_hidden_where(
                |n| {
                    matches!(
                        n,
                        "lbPanelRight" | "lbHeaderLoad" | "btPregame6" | "btPregame7"
                    // The left side's navigator, name and three buttons (import27).
                        | "btArrowLeft" | "btArrowRight" | "lbHeroName"
                        | "btPregame0" | "btPregame2" | "btPregame4"
                    )
                },
                !shown,
            );
            // The Accept (the Load's action as well): off until a row that can be imported is
            // picked; the load panel's by the saved heroes, which these runs have.
            self.accept(shown);
        }
        fn accept(&mut self, on: bool) {
            self.screen
                .set_enabled_where(|a| *a == PregameAction::LoadGame, on);
        }
    }

    /// What a whole draw of the legacy screen plus the screen's overlays looks like.
    fn whole(
        reference: &Reference,
        overlays: &Overlays,
        list: Option<&SaveLoadWindow>,
        fonts: &FontSet,
        w: u32,
        h: u32,
    ) -> Surface {
        let (mut surface, _) =
            crate::render_filling(&reference.screen, fonts, w, h).expect("legacy");
        overlays.paint(&mut surface, fonts, list, None);
        surface
    }

    fn surface_of(frame: &Frame) -> Surface {
        Surface::from_frame(frame.clone())
            .map_err(|_| "no surface")
            .expect("surface")
    }

    fn built(
        loader: &mut AssetLoader,
        strings: &UiStrings,
        slot: Option<u8>,
    ) -> (Pregame, Reference) {
        let addons = AddOns {
            addon1: true,
            addon2: true,
        };
        let p = Pregame::new(loader, strings, addons, slot).expect("tree");
        let r = Reference {
            screen: Pregame::legacy_screen(loader, strings, addons, slot).expect("legacy"),
        };
        (p, r)
    }

    #[test]
    fn the_tree_draws_the_legacy_pixels_in_every_state() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        for slot in [Some(0), Some(2), None] {
            let (mut p, mut r) = built(&mut loader, &strings, slot);
            let list_window = list(&mut loader, &strings, 20);
            for (w, h) in SIZES {
                let fonts = fonts(&mut loader, h);
                let view = Viewport::new(w, h);
                let check = |what: &str, p: &mut Pregame, r: &Reference, with_list: bool| {
                    p.kept.invalidate();
                    let l = with_list.then_some(&list_window);
                    let got = p.image(&fonts, view, l).expect("image");
                    let want = whole(r, &p.overlays, l, &fonts, w, h);
                    let diff = compare(&surface_of(&got), &want).expect("size");
                    eprintln!(
                        "pregame {slot:?} {what} at {w}x{h}: {} differing pixels",
                        diff.differing
                    );
                    assert_eq!(diff.differing, 0, "{slot:?} {what} at {w}x{h}: {diff:?}");
                };
                check("fresh", &mut p, &r, false);
                p.set_hero_name("Tahira");
                p.set_hero_nav(1, 3);
                r.hero("Tahira", 1, 3);
                check("hero 1 of 3 with the list", &mut p, &r, true);
                p.set_hero_nav(0, 0);
                r.hero("Tahira", 0, 0);
                check("no hero", &mut p, &r, true);
                p.set_hero_nav(2, 3);
                r.hero("Tahira", 2, 3);
                p.open_import(imports());
                r.load_panel(false, &p.overlays);
                check("import open", &mut p, &r, true);
                p.close_import();
                r.load_panel(true, &p.overlays);
                p.open_confirm();
                check("question", &mut p, &r, true);
                p.close_confirm();
                p.open_notice("This hero's savegames lie in the original game's folder.");
                check("notice", &mut p, &r, true);
                p.close_confirm();
            }
        }
    }

    #[test]
    fn every_pixel_hits_the_same_control_with_the_same_action() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let key = |r: Rect, tag: u32| (r.x, r.y, r.w, r.h, tag);
        let (mut p, mut r) = built(&mut loader, &strings, Some(2));
        for (what, count, import) in [
            ("hero", 3, false),
            ("no hero", 0, false),
            ("import", 3, true),
        ] {
            p.set_hero_nav(1, count);
            r.hero("Tahira", 1, count);
            if import {
                p.open_import(imports());
                r.load_panel(false, &p.overlays);
            }
            let old = |x: i32, y: i32| {
                r.screen
                    .hit_test(x, y)
                    .and_then(|i| match r.screen.widgets().get(i) {
                        Some(Widget::Button(b)) => {
                            Some((key(b.rect, b.tag), b.hint.clone(), b.action))
                        }
                        _ => None,
                    })
            };
            let new = |x: i32, y: i32| {
                p.tree().hit(x, y).and_then(|id| {
                    let n = p.tree().node(id)?;
                    Some((
                        key(n.canvas_rect(), n.tag()),
                        n.tip().map(str::to_string),
                        *n.action()?,
                    ))
                })
            };
            let report = pointer_grid(1024, 768, 1, old, new);
            eprintln!(
                "pregame {what}: {} pointer positions, {} mismatches",
                report.checked, report.mismatches
            );
            assert_eq!(report.checked, 1024 * 768);
            assert_eq!(report.mismatches, 0, "{what}: {:?}", report.examples);
        }
    }

    #[test]
    fn a_pointer_and_state_run_repaints_in_parts_and_equals_a_whole_draw() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let view = Viewport::new(w, h);
        let (mut p, mut r) = built(&mut loader, &strings, Some(2));
        let mut window = list(&mut loader, &strings, 30);
        p.set_hero_name("Tahira");
        p.set_hero_nav(1, 3);
        r.hero("Tahira", 1, 3);
        let _ = p.image(&fonts, view, Some(&window)).expect("first");
        let predefined = centre(p.tree(), "btPregame2");
        let new_char = centre(p.tree(), "btPregame0");
        let arrow = centre(p.tree(), "btArrowRight");
        let back = centre(p.tree(), "btBackMain");
        let ok = (confirm_ok_rect().x + 5, confirm_ok_rect().y + 5);
        let import_row = (
            import_list_rect().x + 10,
            import_list_rect().y + 2 * IMPORT_ROW_H + 3,
        );
        let mut partial = 0;
        let mut step = 0usize;
        let mut look = |what: &str, p: &mut Pregame, r: &Reference, window: &SaveLoadWindow| {
            let got = p.image(&fonts, view, Some(window)).expect("image");
            let kind = p.last_painted();
            if matches!(kind, Some(Painted::Partial(_) | Painted::Reused)) {
                partial += 1;
            }
            let want = whole(r, &p.overlays, Some(window), &fonts, w, h);
            let diff = compare(&surface_of(&got), &want).expect("size");
            eprintln!(
                "pregame step {step} {what}: {kind:?} -> {} differing pixels",
                diff.differing
            );
            assert_eq!(diff.differing, 0, "step {step} {what}: {diff:?}");
            step += 1;
        };
        let pointer = |p: &mut Pregame, r: &mut Reference, at: (i32, i32), what: u8| {
            let owned = p.confirm_open() || (p.import_open() && import_panel_owns(at.0, at.1));
            let got = p.pointer(at.0, at.1, [None, Some(true), Some(false)][what as usize]);
            if !owned {
                let want = match what {
                    0 => {
                        r.screen.pointer_move(at.0, at.1);
                        None
                    }
                    1 => {
                        r.screen.pointer_down(at.0, at.1);
                        None
                    }
                    _ => r.screen.pointer_up(at.0, at.1),
                };
                assert_eq!(got, want, "the action fired at {at:?}");
            }
            got
        };
        let script: [Step; 8] = [
            (predefined, 0),
            (predefined, 1),
            (predefined, 2),
            ((700, 700), 0),
            (arrow, 0),
            (arrow, 1),
            (arrow, 2),
            (back, 0),
        ];
        for (i, (at, what)) in script.into_iter().enumerate() {
            pointer(&mut p, &mut r, at, what);
            look(&format!("pointer {i}"), &mut p, &r, &window);
        }
        // The list changes: a row stepped, then scrolled.
        window.step_selection(1);
        p.touch_list();
        look("list row", &mut p, &r, &window);
        window.wheel(3);
        p.touch_list();
        look("list scroll", &mut p, &r, &window);
        // Another hero: name and arrows.
        p.set_hero_name("Zed the Second");
        p.set_hero_nav(2, 3);
        r.hero("Zed the Second", 2, 3);
        look("hero name", &mut p, &r, &window);
        // The import panel: open, pick a row, the hidden left button under it (import27: the
        // engine hides the three and the arrows), Back closes it.
        p.open_import(imports());
        r.load_panel(false, &p.overlays);
        look("import open", &mut p, &r, &window);
        pointer(&mut p, &mut r, import_row, 2);
        assert_eq!(p.import_selected(), Some(2));
        assert_eq!(p.import_choice(), None, "its mod check fails");
        look("import row", &mut p, &r, &window);
        let first_row = (import_row.0, import_list_rect().y + 3);
        pointer(&mut p, &mut r, first_row, 2);
        assert_eq!(p.import_choice().map(|e| e.name.as_str()), Some("Avatar 0"));
        r.accept(true);
        look("import row that can be imported", &mut p, &r, &window);
        pointer(&mut p, &mut r, new_char, 0);
        pointer(&mut p, &mut r, new_char, 1);
        look(
            "left button hidden under the import panel",
            &mut p,
            &r,
            &window,
        );
        for name in [
            "btArrowLeft",
            "btArrowRight",
            "btPregame0",
            "btPregame2",
            "btPregame4",
        ] {
            let node = p.tree().find(name).expect("node");
            assert!(node.is_hidden(), "{name} hides under the import panel");
        }
        pointer(&mut p, &mut r, new_char, 2);
        pointer(&mut p, &mut r, back, 2);
        r.load_panel(true, &p.overlays);
        look("import closed", &mut p, &r, &window);
        // The question, answered.
        p.open_confirm();
        look("question", &mut p, &r, &window);
        let fired = pointer(&mut p, &mut r, ok, 2);
        assert_eq!(fired, Some(PregameAction::ConfirmDelete));
        p.close_confirm();
        look("question closed", &mut p, &r, &window);
        p.open_notice("A refused delete.");
        look("notice", &mut p, &r, &window);
        p.close_confirm();
        look("notice closed", &mut p, &r, &window);
        assert!(partial >= 10, "the run repaints in parts ({partial} steps)");
    }

    /// `cargo test -p sf-ui --release --lib pregame::tree_proof::bench -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark: run in release with --ignored --nocapture"]
    fn bench_hover_and_switch_at_4k() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let view = Viewport::new(w, h);
        let (mut p, mut r) = built(&mut loader, &strings, Some(0));
        let window = list(&mut loader, &strings, 30);
        p.set_hero_name("Tahira");
        p.set_hero_nav(1, 3);
        r.hero("Tahira", 1, 3);
        let predefined = centre(p.tree(), "btPregame2");
        let _ = p.image(&fonts, view, Some(&window)).expect("first");
        let runs = 9;
        let mut flip = false;
        let before_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { predefined } else { (700, 700) };
            r.screen.pointer_move(x, y);
            let _ = whole(&r, &p.overlays, Some(&window), &fonts, w, h);
        });
        let after_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { predefined } else { (700, 700) };
            p.pointer(x, y, None);
            let _ = p.image(&fonts, view, Some(&window)).expect("image");
        });
        let mut hero = 0usize;
        let before_switch = median_ms(runs, || {
            hero = (hero + 1) % 3;
            r.hero(&format!("Hero {hero}"), hero, 3);
            let _ = whole(&r, &p.overlays, Some(&window), &fonts, w, h);
        });
        let after_switch = median_ms(runs, || {
            hero = (hero + 1) % 3;
            p.set_hero_name(&format!("Hero {hero}"));
            p.set_hero_nav(hero, 3);
            let _ = p.image(&fonts, view, Some(&window)).expect("image");
        });
        eprintln!("== pre-game at {w}x{h}, median of {runs} (ms) ==");
        eprintln!(
            "hover on/off: before {before_hover:8.3} (whole repaint) | after {after_hover:8.3}"
        );
        eprintln!(
            "hero switch: before {before_switch:8.3} (whole repaint) | after {after_switch:8.3}"
        );
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The in-game HUD, drawn with the original art over the 3D view (`UI-01-30` .. `UI-01-36`).
//!
//! The HUD is laid out on the 1024x768 canvas like every screen (`UI-01-02`) and drawn at the
//! window's resolution: [`Hud::draw_scaled`] stretches every position with a [`UiScale`] (each
//! axis on its own, as the original does) and draws text 1:1 with the font sheet picked for the
//! window's height, so text stays sharp at 4K. [`Hud::draw`] is the canvas-sized special case.
//!
//! # Exact (read from the executable)
//!
//! * The bottom panel `CUiBottom` (`0x009CC110`): 1024 x 241 docked to the bottom edge (y = 527),
//!   art `ui_bgr_bottom_selection` (`ui_bgr_bottom_dialog` while a dialog runs); local
//!   click-through ranges `(0,0,1024,67)` and `(174,67,676,121)`; ten command buttons 46 x 46 at
//!   y = 191, x = 197 + 50 i; the monument, formation and inventory buttons at y = 191, x = 731,
//!   764, 797 (28 x 46 in their meshes).
//! * The top container (`0x009DF550`): 1024 x 103; click-through `(0,29,1024,74)` and
//!   `(908,3,98,18)`. **Correction of UI-01-32:** the rectangle `(794,3,109,18)` is the *clock*
//!   (`<>Clock`, mesh `ui_clock_sunmoon`, one stretched quad), the options button is the hole
//!   `(908,3,98,18)` with the caption of UI string `0x1AD2` ("Menu") in font 7.
//! * Seven resource slots: icon `<>IconResource%u` 21 x 15 at y = 4, x = 20, 128, 235, 344, 452,
//!   560, 667 (meshes `ui_btn_ressources_{wood,stone,iron,mithril,aria,elenya,upkeep}`), amount
//!   label `<>lbResource%u` 75 wide whose right edge is x = 115, 224, 331, 440, 548, 654, 784, font 8.
//!   The labels print `%u` (the last one `%u(%u)`, used and available food).
//! * The quick-select row: avatar 54 x 62, heroes 43 x 52 at x = 80 + 43 i, race groups 43 x 43 at
//!   x = 752 + 43 i, all at y = 31.
//! * The detail view (`CUiMainDetailView`, `0x00A43510`): name label at local y = 132, level label
//!   at y = 146 (both centred on x = 86, font 6), the experience bar frame (173 x 18) at y = 150
//!   and its fill (167 x 12, `ui_oth_progressbar_detailview`).
//!
//! # Draft (measured on the owner's screenshot of the original at 3838 x 2122)
//!
//! * The detail view's origin is y = 595 (name and level rows are measured at 727 and 741, which
//!   puts the experience frame at 745); its window is a black rectangle at about (4, 600) 166 x 145; the minimap window
//!   (855, 605) 169 x 163; the avatar portrait (17, 33) 48 x 57; the two thin life and mana lines
//!   above the portraits. The bust is a CPU render of the figure's model ([`crate::bust`]).
//! * The resource amounts are blank at zero (the screenshot shows blank slots at the start).
//! * The clock shows the 256-px `ui_clock_sunmoon` strip scrolled so that the day fraction is the
//!   window's centre.
//! * The ten command buttons: slot `i` shows the icon of the hero's `i`-th spell line while the
//!   avatar is selected; a click arms the cast tool (UI-01-44). The row belongs to the selected
//!   figure (UI-01-60): with no figure selected it is empty.
//! * One formation button (owner's eighth playtest, UI-01-53): the small one at x = 764. It
//!   offers "make formation" for a multi-selection that is none, and shows the current kind of a
//!   formation; each click steps the kind on (loose -> circle -> two rows -> half circle ->
//!   block -> loose, FORMATION-01-03). The original's three shape buttons over the right command
//!   slots (0x009CC110, 46 x 46 at x = 547 + 50 i) are no longer drawn.
//! * The orange icon with a percentage on the original's bust (not identified) is not drawn.

use std::sync::Arc;

use sf_render::hud::{Rect, Surface};
use sf_render::R;
use sf_view::FogView;

use crate::assets::AssetLoader;
use crate::dialog::{self, DialogView};
use crate::minimap::{day_brightness, CameraMark, MinimapView, DOT_OUTLINE};
use crate::skin::{Skin, SkinCache, UiScale};
use crate::text::{FontSet, UiStrings};
use crate::tipdata;
use crate::tooltip::{self, Tip};
use crate::viewport::{CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Button, ButtonSkins, DrawReport, Screen, Widget};

mod statusfx;
pub use statusfx::{extended_slots, EffectClock, SIDE_MAX as STATUS_SIDE_MAX};

/// A rectangle as `(x, y, w, h)`.
pub type Area = (i32, i32, u32, u32);

/// The rectangle of an [`Area`].
pub fn rect(a: Area) -> Rect {
    Rect::new(a.0, a.1, a.2, a.3)
}

/// The panel top edge: the bottom panel is docked to the bottom of the 768-px canvas.
pub const BOTTOM_Y: i32 = 527;
/// The bottom panel (exact size, docked position).
pub const BOTTOM: Area = (0, BOTTOM_Y, 1024, 241);
/// The bottom panel's click-through ranges, in panel-local pixels (exact).
pub const BOTTOM_CLICK_THROUGH: [Area; 2] = [(0, 0, 1024, 67), (174, 67, 676, 121)];
/// The row of the buttons inside the bottom panel (exact).
pub const BUTTON_ROW_Y: i32 = 191;
/// Command buttons: count, first x, pitch, size (exact).
pub const COMMAND_COUNT: usize = 10;

/// A mod UI's action grid (ours, `UI-MOD-15`): the command row over the avatar's quick row, one
/// column per command slot (the avatar's ten memory slots fill the quick row's first ten).
pub const GRID_COLUMNS: usize = COMMAND_COUNT;
pub const GRID_ROWS: usize = 2;
/// The grid cell's well, frame and hotkey ink (ours: the combined mockup's dark cell with a
/// thin gold rim).
const GRID_WELL: [u8; 4] = [14, 11, 7, 230];
const GRID_FRAME: [u8; 4] = [150, 122, 72, 255];
const GRID_KEY: [u8; 3] = [232, 214, 160];

/// Cell `column` x `row` of a mod UI's action grid placed in `rect` (surface pixels): square
/// cells as large as the rectangle allows, a small gap between them, the block centred. `None`
/// outside the grid or for a rectangle too small to hold a cell.
pub fn grid_cell(rect: Rect, column: usize, row: usize) -> Option<Rect> {
    if column >= GRID_COLUMNS || row >= GRID_ROWS {
        return None;
    }
    let pitch = (rect.w / GRID_COLUMNS as u32).min(rect.h / GRID_ROWS as u32);
    let gap = (pitch / 12).max(1);
    let size = pitch.checked_sub(gap).filter(|s| *s >= 4)?;
    let block_w = pitch * GRID_COLUMNS as u32;
    let block_h = pitch * GRID_ROWS as u32;
    let x0 = rect.x + i32::try_from((rect.w - block_w) / 2).ok()?;
    let y0 = rect.y + i32::try_from((rect.h - block_h) / 2).ok()?;
    Some(Rect::new(
        x0 + i32::try_from(column as u32 * pitch + gap / 2).ok()?,
        y0 + i32::try_from(row as u32 * pitch + gap / 2).ok()?,
        size,
        size,
    ))
}

/// The grid cell `(column, row)` under a surface position, if any.
pub fn grid_hit(rect: Rect, x: i32, y: i32) -> Option<(usize, usize)> {
    grid_hit_rows(rect, [true; GRID_ROWS], x, y)
}

/// The rows a mod UI's action grid shows (`UI-MOD-21`), each with the slot it takes: `shown` is
/// (command row, avatar's quick row). The shown rows fill the grid's **bottom** slots in their
/// order, so one row sits at the bottom of the element and a second one stacks above it.
pub fn grid_slots(shown: [bool; GRID_ROWS]) -> Vec<(usize, usize)> {
    let rows: Vec<usize> = (0..GRID_ROWS)
        .filter(|r| shown.get(*r).copied().unwrap_or(false))
        .collect();
    let first = GRID_ROWS - rows.len();
    rows.into_iter()
        .enumerate()
        .map(|(i, row)| (row, first + i))
        .collect()
}

/// The cell `(column, row)` under a surface position among the rows the grid shows.
pub fn grid_hit_rows(
    rect: Rect,
    shown: [bool; GRID_ROWS],
    x: i32,
    y: i32,
) -> Option<(usize, usize)> {
    let (ux, uy) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
    grid_slots(shown).into_iter().find_map(|(row, slot)| {
        (0..GRID_COLUMNS)
            .find(|column| grid_cell(rect, *column, slot).is_some_and(|c| c.contains(ux, uy)))
            .map(|column| (column, row))
    })
}

/// The band the shown rows' cells take (the frame a document's grid draws around them, grown
/// by its padding); `None` when no row shows.
pub fn grid_band(rect: Rect, shown: [bool; GRID_ROWS]) -> Option<Rect> {
    let slots = grid_slots(shown);
    let (first, last) = (slots.first()?.1, slots.last()?.1);
    let top_left = grid_cell(rect, 0, first)?;
    let bottom_right = grid_cell(rect, GRID_COLUMNS - 1, last)?;
    let x1 = bottom_right.x + i32::try_from(bottom_right.w).ok()?;
    let y1 = bottom_right.y + i32::try_from(bottom_right.h).ok()?;
    Some(Rect::new(
        top_left.x,
        top_left.y,
        u32::try_from(x1 - top_left.x).ok()?,
        u32::try_from(y1 - top_left.y).ok()?,
    ))
}
pub const COMMAND_X0: i32 = 197;
pub const COMMAND_PITCH: i32 = 50;
pub const COMMAND_SIZE: u32 = 46;
/// Monument, formation and inventory buttons: x (exact) and the mesh size.
pub const SMALL_BUTTON_X: [i32; 3] = [731, 764, 797];
pub const SMALL_BUTTON_SIZE: (u32, u32) = (28, 46);
/// Hint string ids of the three small buttons (`UI-01-31`). They are **not** keys of chunk 2058
/// (neither as decimal nor as hex), so no tooltip shows until the right id space is found (open).
pub const SMALL_BUTTON_HINTS: [u16; 3] = [279, 162, 182];
/// The short hint strings (UI string ids, `SetHint`) of the monument, formation and inventory
/// buttons (`CUiBottom` `0x009CC110`: 0x1995, 0x1173, 0x1172).
pub const SMALL_BUTTON_TITLES: [u16; 3] = [0x1995, 0x1173, 0x1172];
/// The extended tooltip of the minimap (`ext_descriptions` id 1).
pub const MINIMAP_TIP: u16 = 1;

/// The kinds the one formation button steps through (owner's eighth playtest; the kinds and the
/// button's loose kind are FORMATION-01-03's): loose -> circle -> two rows -> half circle ->
/// block -> loose.
pub const FORMATION_CYCLE: [u8; 5] = [
    sf_view::formation::kind::LOOSE,
    sf_view::formation::kind::CIRCLE,
    sf_view::formation::kind::TWO_ROWS,
    sf_view::formation::kind::SEMICIRCLE,
    sf_view::formation::kind::BLOCK,
];

/// The kind after `kind` in [`FORMATION_CYCLE`]; a kind outside the cycle starts at loose.
pub fn next_formation_kind(kind: u8) -> u8 {
    match FORMATION_CYCLE.iter().position(|k| *k == kind) {
        Some(i) => FORMATION_CYCLE
            .get((i + 1) % FORMATION_CYCLE.len())
            .copied()
            .unwrap_or(kind),
        None => FORMATION_CYCLE.first().copied().unwrap_or(kind),
    }
}

/// The mesh stem of each kind's face (`ui_btn_bottom_formation_<stem>_{default,selected}`), in
/// [`FORMATION_CYCLE`] order. Loose has no kind art of its own: the original's
/// `ui_btn_bottom_formation_default` face (the one the small button sends) is used.
const FORMATION_STEMS: [&str; 5] = ["", "circle", "2rows", "semicircle", "block"];

/// The short hint strings (UI string ids, `SetHint`) of the circle, the half circle and the two
/// rows (the block and loose have none in the original's UI) and their extended tooltips.
const FORMATION_TITLES: [u16; 3] = [0x1174, 0x1175, 0x1176];

/// The spell icon is drawn inside the slot's frame, inset by this many canvas pixels on every
/// side (measured on `start_original.png`: 46 px slot, 42 px picture).
pub const COMMAND_ICON_INSET: i32 = 2;

/// The top container (exact).
pub const TOP: Area = (0, 0, 1024, 103);
/// The top container's click-through ranges (exact).
pub const TOP_CLICK_THROUGH: [Area; 2] = [(0, 29, 1024, 74), (908, 3, 98, 18)];
/// The options button (exact; the "Menu" button).
pub const OPTIONS_BUTTON: Area = (908, 3, 98, 18);
/// The clock (exact).
pub const CLOCK: Area = (794, 3, 109, 18);
/// The UI string of the options button's caption.
pub const MENU_STRING: u16 = 0x1AD2;
/// The quick-select row (exact).
pub const QUICK_SELECT_Y: i32 = 31;
/// The avatar button (size exact, x measured).
pub const AVATAR_BUTTON: Area = (12, QUICK_SELECT_Y, 54, 62);
/// The avatar portrait window: the interior of the button's own frame mesh
/// (`ui_btn_qs_avatar_border`, 54 x 62, clear 46 x 54 at (3, 3)), at the button origin.
pub const AVATAR_PORTRAIT: Area = (15, 34, 46, 54);
/// Hero slot `i` (0..5): 43 x 52 at x = 80 + 43 i (exact).
pub fn hero_slot(i: usize) -> Area {
    (
        80 + 43 * i32::try_from(i).unwrap_or(0),
        QUICK_SELECT_Y,
        43,
        52,
    )
}
/// Race-group button `i` (0..6): 43 x 43 at x = 752 + 43 i (exact).
pub const GROUP_SLOT_X0: i32 = 752;
pub const GROUP_SLOT_PITCH: i32 = 43;
pub const GROUP_SLOT_SIZE: i32 = 43;
pub fn group_slot(i: usize) -> Area {
    (
        GROUP_SLOT_X0 + GROUP_SLOT_PITCH * i32::try_from(i).unwrap_or(0),
        QUICK_SELECT_Y,
        u32::try_from(GROUP_SLOT_SIZE).unwrap_or(43),
        u32::try_from(GROUP_SLOT_SIZE).unwrap_or(43),
    )
}

/// The quick spell bar (CUiMain 0x009DF550 `<Ctrl>btQSSub%u:%u`): 12 rows x 6 columns of 38 x 38
/// buttons, one column under the avatar and five under the hero slots. A cell shows one action of
/// the figure its column belongs to; a click runs that action (`CUiMain_vt207` 0x009EBA10 reads
/// the cell's row and column and casts/uses it). Exact, read from the init:
///
/// * column 0 (the avatar): x = 23 (the column's init-time base plus 8), y = 83 + 10 + 38 r;
/// * columns 1..5 (the hero slots): x = 82 + 43 (c - 1), y = 83 + 38 r;
/// * every cell 38 x 38.
pub const QUICK_SPELL_COLUMNS: usize = 6;
pub const QUICK_SPELL_ROWS: usize = 12;
pub const QUICK_SPELL_SIZE: u32 = 38;
pub const QUICK_AVATAR_X: i32 = 23;
pub const QUICK_AVATAR_Y0: i32 = 93;
pub const QUICK_HERO_X0: i32 = 82;
pub const QUICK_HERO_PITCH: i32 = 43;
pub const QUICK_HERO_Y0: i32 = 83;
pub const QUICK_ROW_PITCH: i32 = 38;

/// The canvas rectangle of the quick spell cell at `(column, row)`.
pub fn quick_spell_cell(column: usize, row: usize) -> Area {
    let row = i32::try_from(row).unwrap_or(0);
    let (x, y) = if column == 0 {
        (QUICK_AVATAR_X, QUICK_AVATAR_Y0 + QUICK_ROW_PITCH * row)
    } else {
        (
            QUICK_HERO_X0 + QUICK_HERO_PITCH * i32::try_from(column - 1).unwrap_or(0),
            QUICK_HERO_Y0 + QUICK_ROW_PITCH * row,
        )
    };
    (x, y, QUICK_SPELL_SIZE, QUICK_SPELL_SIZE)
}

/// The six control-group tabs of the top bar (`<Ctrl>btGroupDefine%u`, CUiMain 0x009DF550):
/// 35 x 13 at x = 397 + 43 i, y = 25 (exact, read from the init). They are visible even while
/// the slots are empty (the owner's original screenshot shows the six disabled bars under the
/// resource strip).
pub const GROUP_DEFINE_Y: i32 = 25;
pub const GROUP_DEFINE_X0: i32 = 397;
pub const GROUP_DEFINE_SIZE: (u32, u32) = (35, 13);
pub fn control_group_define(i: usize) -> Area {
    (
        GROUP_DEFINE_X0 + 43 * i32::try_from(i).unwrap_or(0),
        GROUP_DEFINE_Y,
        GROUP_DEFINE_SIZE.0,
        GROUP_DEFINE_SIZE.1,
    )
}

/// The six control-group buttons (`<Ctrl>btGroup%u`): 43 x 43 at x = 394 + 43 i, y = 39 (exact).
/// They are hidden while their slot is empty (the init starts them hidden).
pub const GROUP_BUTTON_Y: i32 = 39;
pub const GROUP_BUTTON_X0: i32 = 394;
pub fn control_group_button(i: usize) -> Area {
    (
        GROUP_BUTTON_X0 + 43 * i32::try_from(i).unwrap_or(0),
        GROUP_BUTTON_Y,
        43,
        43,
    )
}

/// How a quick-bar spell cell paints a target `excess` cells outside the spell's range (the
/// engine's painter 0x009F0DD0): the icon's area scale (the picture's sides shrink by its square
/// root, about the cell's centre, 0x008F68C0) and whether the cell stays usable. In range
/// (`excess` 0) the icon is full size; 1..=50 it shrinks by `1 - excess / 50`, at most to 0.8 and at
/// least 0.33; from 51 on it is 0.33 and the cell is greyed.
pub fn quick_reach_look(excess: u16) -> (f32, bool) {
    match excess {
        0 => (1.0, true),
        1..=50 => ((1.0 - f32::from(excess) / 50.0).clamp(0.33, 0.8), true),
        _ => (0.33, false),
    }
}

/// The attack cell of a quick-bar column (QUICKSPELL-01-10): the character's weapon attack on the
/// selected enemy, listed under its spells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickAttack {
    /// The column's row the cell stands in.
    pub row: usize,
    /// How far the target lies outside the weapon's range, 0 in reach.
    pub excess: u16,
    /// Whether the character can act now; a busy one's cell is dim and takes no click.
    pub ready: bool,
}

impl QuickAttack {
    /// The icon's area scale (0x009F0DD0): full up to 10 cells outside the range, then
    /// `1 - excess / 100`, at least 0.33.
    pub fn scale(self) -> f32 {
        if self.excess > 10 {
            (1.0 - f32::from(self.excess) / 100.0).max(0.33)
        } else {
            1.0
        }
    }

    /// The cell's extended tooltip (chunk 2059, 0x009F0DD0). `direct`: the avatar is steered in
    /// the shoulder view, where the attack does not walk to a target out of reach.
    pub fn tip_id(self, avatar: bool, direct: bool, seen: bool) -> Option<u16> {
        let near = self.scale() >= 1.0;
        match (avatar, self.ready) {
            (true, false) => Some(0x201),
            (true, true) if direct && !seen => Some(0x202),
            (true, true) if direct && self.excess > 0 => None,
            (true, true) => Some(if near { 0xBF } else { 0xAF }),
            (false, false) => Some(0xB1),
            (false, true) => Some(if near { 0xBF } else { 0xB4 }),
        }
    }
}

/// The colour a quick-bar cell the cast cannot reach is drawn in: the cell's own button
/// (`<Ctrl>btQSSub%u:%u`, built in `0x009DF550`) carries the command row's disabled brightness
/// -50, so the picture shows at half its own colour - the engine's own darker version of the
/// spell's icon (`UI-01-121`).
const QUICK_BLOCKED: [u8; 3] = crate::skin::BLOCKED_PICTURE;

/// How many control groups the HUD shows (`INPUT-01-13`: the keys 1..6).
pub const CONTROL_GROUPS: usize = 6;

/// The global build menu button (ours; UI-01-52): 38 x 38, hanging **exactly below the worker
/// icon of the race quick-access row** (the owner's round-35 and round-36 findings). The
/// original has no global button (its plan row opens from a worker's hammer), so the place is
/// ours; the picture is the plans page's scroll toggle
/// (`ui_btn_inv_toggle_plans_{default,pressed}`).
///
/// The race row fills **from the right** (`WORKER_SLOT_RACES` = dark elf .. human), so the
/// player's worker icon is not always in slot 0: the human/primary race sits in slot 5 (x = 967,
/// UI-01-52). Round 35 anchored the button under slot 0, which left it below an empty slot in the
/// human campaign - the owner's round-36 finding. [`build_button`] takes the worker slot, and
/// [`Hud::build_button_area`] uses the rightmost occupied slot (the primary race).
pub fn build_button(slot: usize) -> Area {
    let (x, y, ..) = group_slot(slot);
    // Centred under the 43-px worker icon: the 38-px button leaves 5 px, 2 on the left.
    let inset = (GROUP_SLOT_SIZE - i32::try_from(BUILD_BUTTON_SIZE.0).unwrap_or(38)) / 2;
    (
        x + inset,
        y + GROUP_SLOT_SIZE,
        BUILD_BUTTON_SIZE.0,
        BUILD_BUTTON_SIZE.1,
    )
}
/// The anchor a scenario's `click hud BuildMenu` uses: the primary race's worker slot (the row's
/// last slot, [`WORKER_SLOTS`] - 1). The live button follows the occupied slot.
pub const BUILD_BUTTON: Area = (
    GROUP_SLOT_X0
        + GROUP_SLOT_PITCH * (WORKER_SLOTS as i32 - 1)
        + (GROUP_SLOT_SIZE - BUILD_BUTTON_SIZE.0 as i32) / 2,
    QUICK_SELECT_Y + GROUP_SLOT_SIZE,
    BUILD_BUTTON_SIZE.0,
    BUILD_BUTTON_SIZE.1,
);
/// The global build menu button's size (`ui_btn_inv_toggle_plans_*`, 38 x 38).
pub const BUILD_BUTTON_SIZE: (u32, u32) = (38, 38);

/// Resource slot `i`: icon x (exact), icon size and y (exact).
pub const RESOURCE_ICON_X: [i32; 7] = [20, 128, 235, 344, 452, 560, 667];
pub const RESOURCE_ICON_Y: i32 = 4;
pub const RESOURCE_ICON_SIZE: (u32, u32) = (21, 15);
/// The right edge of each amount label (exact), the label is 75 wide.
pub const RESOURCE_LABEL_RIGHT: [i32; 7] = [115, 224, 331, 440, 548, 654, 784];
/// A resource slot's text: the one bank's amount, or `light/dark` when the player holds both
/// banks (0x009F2BE0 prints the light amount, a `/`, the dark amount).
pub fn resource_text(light: u32, dark: Option<u32>) -> String {
    match dark {
        Some(d) => format!("{light}/{d}"),
        None => light.to_string(),
    }
}

/// The meshes of the seven resource icons: wood, stone, iron, moonsilver, aria, lenya, food.
pub const RESOURCE_MESHES: [&str; 7] = [
    "ui_btn_ressources_wood",
    "ui_btn_ressources_stone",
    "ui_btn_ressources_iron",
    "ui_btn_ressources_mithril",
    "ui_btn_ressources_aria",
    "ui_btn_ressources_elenya",
    "ui_btn_ressources_upkeep",
];
const RESOURCE_FONT: u8 = 8;

/// The dialog's two portrait squares (`CUiDialog` Init 0x00A40E90, UI-01-195): the engine's
/// `<>dvDetailViewLeft` and `<>dvDetailViewRight` are 167 x 167 canvas pixels at (3, 597) and
/// (854, 597) — the current NPC speaker's bust on the left, the player's avatar on the right
/// (0x00A422E0). They are not the HUD's detail window (166 at (4, 597)) or the minimap holder
/// (850, 600): one pixel wider, and 1-3 px further out, as the engine's quads `0x00D8CAA8` /
/// `0x00D8CAC8` are.
pub const DIALOG_PORTRAIT_LEFT: Area = (3, 597, 167, 167);
pub const DIALOG_PORTRAIT_RIGHT: Area = (854, 597, 167, 167);

/// The minimap holder (the clickable block) and the map window inside it (measured).
pub const MINIMAP_HOLDER: Area = (850, 600, 174, 168);
/// The minimap's window: the inner rectangle of its frame in the panel art, as
/// [`crate::frame_fit::window_rect`] measures it at the 1024 x 768 canvas (x 853..1020,
/// y 597..763). `tests/hud_frames.rs` re-measures it at 1280x720, 1920x1080 and 2560x1440.
pub const MINIMAP_MAP: Area = (853, 597, 167, 166);

/// The detail view of the selected unit: the inner rectangle of its frame in the panel art
/// (x 4..170, y 597..763, [`crate::frame_fit::window_rect`]; the label rows are exact). The
/// portrait fills it down to the frame's bottom edge, the experience bar lies over its last rows.
pub const DETAIL_WINDOW: Area = (4, 597, 166, 166);
/// The black square the detail view shows with nothing selected: the whole window, closed at the
/// frame's bottom edge (round 41, the owner's finding: a short window left a strip of map).
pub const DETAIL_EMPTY_SQUARE: Area = DETAIL_WINDOW;
/// Name and level rows: the detail container's top is canvas 595 (the monument window's container
/// sits at bottom-panel y 68, `0x00A4AEE0`), the labels' slot-`0x2C` values 132 / 146 are the
/// text's **vertical centres** (a zero-height label; the monument frame's groove only clears its
/// level row when the row is a centre, UI-01-67), and the centre x.
pub const DETAIL_NAME_Y: i32 = 595 + 132;
/// Where the text of `lbItemType` ends (detail row 161, 0x00A43510): the row a selected
/// building's or object's name takes (0x00A48A70, UI-01-304).
pub const DETAIL_ITEM_TYPE_Y: i32 = 595 + 161;
pub const DETAIL_LEVEL_Y: i32 = 595 + 146;
pub const DETAIL_CENTRE_X: i32 = 86;
/// The room the detail view's name has, canvas px (the window is 166 wide, with a margin).
pub const DETAIL_NAME_ROOM: i32 = 160;
/// The experience bar's frame and fill.
/// The frame is `imgProgress` (`ui_cnt_detailview_xpbarborder`, 173 x 18 at detail-local y 150 =
/// canvas 745, `0x00A43510`) and the fill the slider at local y 154 (12 high): both kept.
pub const XP_FRAME: (i32, i32) = (0, 745);
pub const XP_FILL: (i32, i32) = (3, 748);
/// The fill's size (the mesh `ui_oth_progressbar_detailview` is 167 x 12).
const XP_FILL_W: u32 = 167;
const XP_FILL_H: u32 = 12;
const XP_COLOUR: [u8; 4] = [138, 64, 200, 255];
/// The thin life and mana lines at the top of the detail window (measured on the original's
/// capture: 5 canvas pixels below the window's top edge, 4 in from its sides).
// The rows the measured lines cover (DETAIL_LIFE_TOP 2.53..3.98, DETAIL_MANA_TOP 4.34..5.79 canvas
// rows below the window top): the tooltip split, the repaint area and the tests read these.
pub const DETAIL_LIFE: Area = (DETAIL_WINDOW.0 + 2, DETAIL_WINDOW.1 + 3, 162, 1);
pub const DETAIL_MANA: Area = (DETAIL_WINDOW.0 + 2, DETAIL_WINDOW.1 + 4, 162, 2);
/// The life and mana lines of the detail view as the original draws them (measured on
/// `Screenshots/start_original.png`, 3838 x 2122, 2.763 px per canvas row: 7 px of window above
/// the green line, 4 px green, 1 px gap, 4 px blue): the top of each line below the window's top
/// and the line height, in canvas rows.
const DETAIL_LIFE_TOP: f32 = 7.0 / 2.763;
const DETAIL_MANA_TOP: f32 = 12.0 / 2.763;
const DETAIL_BAR_HEIGHT: f32 = 4.0 / 2.763;
/// The same lines over the avatar portrait: flush with the portrait window's edges, as the
/// original's button shows them (the owner's round-47 finding: the frame looked misaligned --
/// the lines started 2 px inside the window and ran 4 px under the ring).
pub const AVATAR_LIFE: Area = (AVATAR_PORTRAIT.0, AVATAR_PORTRAIT.1, 46, 2);
pub const AVATAR_MANA: Area = (AVATAR_PORTRAIT.0, AVATAR_PORTRAIT.1 + 2, 46, 2);
/// The rune power indicator of the detail view (`CUiMainDetailView` `0x00A43510`): the mesh
/// `ui_oth_icon_runepower.msb`, 26 x 26 at x = 72, with the label `<>lbRunePower` at x = 119
/// (font 6, palette `0x10e`). The engine's y is the detail view's own bottom row + 76; ours
/// is not pinned (it depends on the state bar's height): the owner's round-37 finding D1 is that
/// the icon sits right above the hero name, so it is derived from the name row, a 12-px gap
/// above the name's top (read off the original's capture, UI-01-67).
pub const DETAIL_RUNE_ICON: Area = (72, DETAIL_NAME_Y - 5 - 12 - 26, 26, 26);
/// The percent label, `lbRunePower` (x = 119, row `0x42D60000` = 107 below the detail origin 595,
/// the text's vertical centre).
pub const DETAIL_RUNE_LABEL: (i32, i32) = (119, 595 + 107);

/// The portrait's status icons (UI-01-81, `CUiMainDetailView` `0x00A43510`): four buff image
/// lists (`<Ctrl>imgBuff0..3`) and four debuff lists (`<Ctrl>imgDebuff0..3`), each 26 x 26, in
/// columns 29 px apart, stacking down from `local_70`. The engine sets `local_70 = <the detail
/// view's top> + 3`; its rune-power icon sits at `local_70 + 76` (x = 72), which ours places at
/// canvas 684, so `local_70` is canvas 608. The columns are filled on a single selection only
/// (`0x00A49B10`); the multi-selection cells carry none.
///
/// Ours (the owner's round-43 finding): the engine's buff column at the window's left edge ran
/// into the avatar's spell buttons, so every icon is **aligned to the window's right edge**: the
/// icons flow buffs first, then debuffs, four to a column, the first column flush with the right
/// edge (the engine's debuff column, x = 141, 3 px inside the window) and the next one to its left.
pub const STATUS_ICONS: usize = 4;
pub const STATUS_SIZE: u32 = 26;
const STATUS_PITCH: i32 = 29;
/// The gap between the right-most column and the window's right edge (the engine's debuff
/// column ends 3 px inside the 170-px window edge).
const STATUS_RIGHT_MARGIN: i32 = 3;
/// `local_70` in canvas pixels: the detail view's top (595) + the engine's 3, plus the 10 the
/// rune-power relationship (`local_70 + 76` = our rune icon at 684) fixes.
const STATUS_Y: i32 = 608;

/// Portrait status slot `k` of the flow (buffs, then debuffs): column `k / STATUS_ICONS` counted
/// from the right edge, row `k % STATUS_ICONS` from the top.
pub fn status_slot(k: usize) -> Area {
    let column = i32::try_from(k / STATUS_ICONS).unwrap_or(0);
    let row = i32::try_from(k % STATUS_ICONS).unwrap_or(0);
    let right = DETAIL_WINDOW.0 + i32::try_from(DETAIL_WINDOW.2).unwrap_or(0) - STATUS_RIGHT_MARGIN;
    let x = right - i32::try_from(STATUS_SIZE).unwrap_or(0) - STATUS_PITCH * column;
    (x, STATUS_Y + STATUS_PITCH * row, STATUS_SIZE, STATUS_SIZE)
}

const LIFE_COLOUR: [u8; 4] = [30, 220, 30, 255];
const MANA_COLOUR: [u8; 4] = [40, 120, 255, 255];
const BAR_BACK: [u8; 4] = [10, 10, 10, 255];
/// The picture on one spell slot is grey while the spell recharges: the shade and the number
/// (`UI-01-44`, `SPELL-01-07`).
pub(crate) const COOLDOWN_GREY: [u8; 4] = [20, 20, 24, 165];
const COOLDOWN_NUMBER: [u8; 3] = [255, 255, 255];
const COOLDOWN_SHADOW: [u8; 3] = [12, 10, 8];
const LABEL_FONT: u8 = 6;
const ARMED_COLOUR: [u8; 4] = [255, 214, 64, 255];
/// A line the engine's colour codes wrap whole, `%cRRGGBB`text`%d` (0x008F6E50, 0x008F7110),
/// as its text and colour; any other line as it is, without one.
pub fn colour_run(line: &str) -> (&str, Option<[u8; 3]>) {
    let run = line
        .strip_prefix("%c")
        .and_then(|rest| rest.strip_suffix("%d"));
    let parsed = run.and_then(|run| {
        let code = run.get(..6)?;
        if !code.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(code, 16).ok()?;
        let [_, r, g, b] = v.to_be_bytes();
        Some((run.get(6..)?, Some([r, g, b])))
    });
    parsed.unwrap_or((line, None))
}

/// The row of the centred interjection label (`<>lbInterjection`, y = 580).
pub const NOTICE_Y: i32 = 580;
/// The widest line of the transient row (OURS): centred, it stays right of the command strip's
/// icons (their box ends near canvas x 178).
pub const NOTICE_WRAP_W: i32 = 664;
/// The step between the lines of a wrapped notice (OURS).
pub const NOTICE_LINE_H: i32 = 15;
/// The most lines a notice is drawn in (OURS: the repaint zone is this tall).
pub const NOTICE_LINES: i32 = 6;

/// The lines of a transient notice (OURS). The original's own row (`<>lbInterjection`,
/// `0x009DF550`) is one 1024 wide, centred label with the wrap bit clear; a script's
/// `SetInfoText` has its own box ([`crate::infobox`]). A long line is wrapped here: a line that
/// fits the width stays as it was. The lines stack upward, the last on [`NOTICE_Y`].
pub fn notice_lines(text: &str, max: u32, width: &dyn Fn(&str) -> u32) -> Vec<String> {
    let mut lines = crate::tooltip::wrap(text, max, width);
    lines.truncate(usize::try_from(NOTICE_LINES).unwrap_or(6));
    lines
}
const NAME_COLOUR: [u8; 3] = [236, 230, 205];

/// The chat's own block (NET-02): seven lines as the engine's window keeps (`CUiChat`,
/// 0x009CDD00, UI-01-221), bottom left, the input row under them, just above the notice row.
pub const CHAT_ROWS: usize = 7;
const CHAT_X: i32 = 16;
/// The input row's top (ours): its 18 px end above the selection's command icons, which begin at
/// canvas y 551.
const CHAT_BOTTOM: i32 = 528;
/// The most characters of a chat row or a player-list row drawn (the protocol's chat bound is
/// 256 bytes; the label font's row is what fits the canvas' left side).
pub const CHAT_CHARS: usize = 72;
const CHAT_COLOUR: [u8; 3] = [224, 220, 198];
/// The player list's rows (`L`, `CUiPlayerList` `0x00A54C20`).
const PLAYER_ROWS: usize = 16;
/// The player list's window (`CUiMain`'s build `0x009E7550` places `CUiPlayerList` with
/// `(20, 200, 430, 350)` in canvas pixels; the engine's Init `0x00A54CF0` draws it in font 6 -
/// `LABEL_FONT` - over a black background at alpha 0.1). A row's pitch is the font's.
const PLAYER_X: i32 = 20;
const PLAYER_TOP: i32 = 200;
const PLAYER_WINDOW: (i32, i32) = (430, 350);
/// How many characters of a name fit the window's width (the label font's advance is near 7 px).
const PLAYER_CHARS: usize = 58;
/// The list's header, "List of players participating", and the word for a player that holds
/// nothing, "Defeated" (`0x00A54E80`).
const PLAYER_LIST_HEADER: u16 = 0x1C9D;
const PLAYER_DEFEATED: u16 = 0x1C9C;

/// The engine's four alliance colours, by the alliance byte (the table at `0x00C0ED14`; the
/// lobby's tables hold the same, MP-01-31): blue, red, yellow, green.
pub const ALLIANCE_COLOURS: [[u8; 3]; 4] = [
    [0x08, 0x04, 0xAB],
    [0xFF, 0x00, 0x00],
    [0xF0, 0xFF, 0x00],
    [0x0B, 0xE8, 0x00],
];

/// An alliance byte's colour; `None` for a player without an alliance (0xFF).
pub fn alliance_colour(alliance: u8) -> Option<[u8; 3]> {
    ALLIANCE_COLOURS.get(usize::from(alliance)).copied()
}

/// One row of the multiplayer player list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerRow {
    pub name: String,
    /// The player's alliance byte, 0xFF for none.
    pub alliance: u8,
    /// The player holds no object and no living figure.
    pub defeated: bool,
    /// What follows: the ping, or how long the peer has been silent. Empty for none.
    pub state: String,
}

impl PlayerRow {
    /// The row after the name, in the list's own ink; `defeated_word` is the table's "Defeated".
    pub fn tail(&self, defeated_word: &str) -> String {
        let mut tail = String::new();
        if self.defeated {
            tail.push_str(&format!(" ({defeated_word})"));
        }
        tail.push_str(&self.state);
        tail
    }
}

#[cfg(test)]
mod player_list_tests {
    use super::*;

    #[test]
    fn an_alliance_takes_its_colour_and_no_alliance_takes_none() {
        assert_eq!(alliance_colour(0), Some([0x08, 0x04, 0xAB]));
        assert_eq!(alliance_colour(1), Some([0xFF, 0x00, 0x00]));
        assert_eq!(alliance_colour(2), Some([0xF0, 0xFF, 0x00]));
        assert_eq!(alliance_colour(3), Some([0x0B, 0xE8, 0x00]));
        assert_eq!(alliance_colour(4), None);
        assert_eq!(alliance_colour(0xFF), None);
    }

    #[test]
    fn the_row_says_defeated_before_the_ping() {
        let mut row = PlayerRow {
            name: "joiner".into(),
            alliance: 1,
            defeated: false,
            state: " (12 ms)".into(),
        };
        assert_eq!(row.tail("Defeated"), " (12 ms)");
        row.defeated = true;
        assert_eq!(row.tail("Defeated"), " (Defeated) (12 ms)");
    }
}

/// `text` cut to `chars` characters (a chat row never overruns the screen).
fn clip_to(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

/// The detail view's rune-power percent (`lbRunePower`, palette `0x10e`): gold, 255/204/0 on the
/// original's capture (every solid pixel of the label), UI-01-T8b.
const RUNE_POWER_COLOUR: [u8; 3] = [255, 204, 0];

/// The detail view's name and level lines: white on the original's capture (UI-01-T8b).
const DETAIL_TEXT_COLOUR: [u8; 3] = [255, 255, 255];
const AMOUNT_COLOUR: [u8; 3] = [255, 255, 255];
/// Palette 0x102 = (184, 164, 75), the worker quick-select's selected count (`0x00C0A0F8`).
const WORKER_SELECTED_COLOUR: [u8; 3] = [184, 164, 75];

/// What a minimap dot stands for: the four meshes `ui_oth_minimap_dot_{unit,building,avatar,hero}`
/// (UI-01-33).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DotKind {
    Unit,
    Building,
    Avatar,
    Hero,
}

/// One dot of the minimap: where, which mesh and in which colour. Drawn only on cells the player
/// sees (`0x0089913F`), over an outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MapDot {
    pub cell: (u16, u16),
    pub kind: DotKind,
    pub colour: [u8; 3],
}

/// One minimap alert (SCRIPT-02's `SetMinimapAlert`, and a player figure that spots an enemy):
/// the cell to mark, the tint of the ring, how long it has been shown, in tenths of a second
/// (the sim's tick), and the script's alert type when it came from `SetMinimapAlert`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MapAlert {
    pub cell: (u16, u16),
    pub colour: [u8; 3],
    /// How long it has been shown, in tenths of a second (the sim's tick).
    pub age: u16,
    /// The script's `Type` (`0x00A2F7D0`); `None` for our own neutral/sighting rings.
    pub kind: Option<u32>,
}

/// Seconds a minimap alert stays on screen (ours: the original's alert length was not read).
pub const MAP_ALERT_SECONDS: f32 = 3.0;

/// Kind 8's alert ring (0x00A2F7D0, round 2 rest239): a fixed square of half-side 0.05 of the
/// minimap rectangle, its alpha falling from 255 at birth to 63 at its 3 s cull (the original
/// computes `255 - fade * 1.5 * 255` with `fade = age / 6000 ms`).
pub const ALERT_KIND8_HALF: f32 = 0.05;

/// The alpha of a kind-8 alert `age` tenths of a second old (`0x00A2F7D0`: `int(255 - fade *
/// 1.5 * 255)`, `fade = age_ms / 6000`, clamped to 0..255).
pub fn alert_kind8_alpha(age: u16) -> u8 {
    let fade = (f32::from(age) * 0.1 / 6.0).clamp(0.0, 1.0);
    ((255.0 - fade * 1.5 * 255.0).clamp(0.0, 255.0)) as u8
}

/// The four alert kinds of `SetMinimapAlert` (`GdsActions.lua`: `AlertAttack`, `AlertScout`,
/// `AlertNotify`, `AlertDragica` = the engine text ids `kAttack`, `kAttackAlly`, `kInstruction`,
/// `kEnemySpotted`); the minimap ring's tint per kind is ours.
pub mod alert_colour {
    /// `AlertAttack`: an enemy attack.
    pub const ATTACK: [u8; 3] = [235, 70, 60];
    /// `AlertScout`: a scout's sighting (`ui_lookout.wav`).
    pub const SCOUT: [u8; 3] = [250, 210, 80];
    /// `AlertNotify`: a scripted notice.
    pub const NOTIFY: [u8; 3] = [235, 235, 235];
    /// `AlertDragica`: the enemy-spotted voice (`kEnemySpotted`).
    pub const ENEMY: [u8; 3] = [255, 150, 60];
}

/// How much brighter a held portrait button draws its picture, in percent: the button's pressed
/// brightness byte `+0x3B1`, 10 from `CMnuButton`'s constructor (0x00919840), applied by the
/// pressed state of `CMnuGfxButton`'s update (0x0091D5F0, state 3).
pub const PRESS_BRIGHTNESS: u32 = 10;
/// How far the pressed face's top-left corner moves in, canvas pixels: the byte `+0x514`
/// (0x0091D5F0 draws the face at `x + d, y + d, w - d, h - d`). 1 from the constructor
/// (0x00919EC0): the avatar and hero buttons.
const PRESS_INSET: i32 = 1;
/// The same for the control-group and worker-race buttons: `CUiMain`'s Init (0x009DF550) sets 2.
const PRESS_INSET_GROUP: i32 = 2;

/// A held button's face: the whole face mesh, its top-left corner moved `inset` pixels in and the
/// far edges kept (0x0091D5F0, state 3). `size` is the button's canvas size.
fn draw_pressed_face(
    face: &Skin,
    surface: &mut Surface,
    scale: UiScale,
    at: (i32, i32),
    size: (i32, i32),
    inset: i32,
) -> u64 {
    let (bw, bh) = face.size();
    let (bw, bh) = (
        i32::try_from(bw).unwrap_or(0),
        i32::try_from(bh).unwrap_or(0),
    );
    // The mesh may reach past the button: it shrinks by the button's own ratio.
    let shrunk = |mesh: i32, side: i32| mesh * (side - inset) / side.max(1);
    let (x0, y0) = (scale.x(at.0 + inset), scale.y(at.1 + inset));
    let (x1, y1) = (
        scale.x(at.0 + inset + shrunk(bw, size.0)),
        scale.y(at.1 + inset + shrunk(bh, size.1)),
    );
    face.draw_into(surface, x0, y0, x1 - x0, y1 - y0)
}

/// A top-bar portrait button that is held down (see [`Hud`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TopPress {
    Hero(usize),
    Group(usize),
    Worker(usize),
}

/// The multi-selection panel: the detail view shows one small portrait per group instead of the
/// large one (UI-01-46). Cell rectangles are canvas positions; the detail view's origin is
/// `(0, DETAIL_ORIGIN_Y)`.
pub const DETAIL_ORIGIN_Y: i32 = 595;
/// Up to this many groups the panel is the 3 x 2 grid of 51 x 69 cells, else the 4 x 3 grid of
/// 38 x 43 cells (exact: the builder 0x00A43510 lays out `btDView6-i` and `btDView12-i`).
pub const MULTI_BIG_MAX: usize = 6;
/// The most cells the panel holds.
pub const MULTI_MAX: usize = 12;
/// The small overflow arrow's rectangle in canvas coordinates: the image `imgOverflow`
/// (`ui_btn_arrowright_gold_small.msb`) at the detail view's (142, 152), 24 x 14, shown while
/// more than twelve groups are selected (0x00A43510, 0x00A48780 mode 4).
pub const DETAIL_OVERFLOW: Area = (142, DETAIL_ORIGIN_Y + 152, 24, 14);

/// The height of the top bar's 43 x 43 worker and group buttons: their count labels are placed
/// up from this bottom edge (0x009DF550 anchors them to the bottom, 0x00906F30).
const LABEL_BUTTON_HEIGHT: i32 = 43;

/// The canvas top-left of control group `i`'s member count (label 0 at x 4, 36 up from the
/// button's bottom: the top-left corner).
pub fn group_count_at(i: usize) -> (i32, i32) {
    let area = control_group_button(i);
    (area.0 + 4, area.1 + LABEL_BUTTON_HEIGHT - 36)
}

/// The canvas top-left of worker quick-access slot `i`'s count: the available count (label 1,
/// 36 up: the top-left) or the selected one (label 0, 14 up: the middle-left).
pub fn worker_count_at(i: usize, available: bool) -> (i32, i32) {
    let area = group_slot(i);
    let up = if available { 36 } else { 14 };
    (area.0 + 5, area.1 + LABEL_BUTTON_HEIGHT - up)
}

/// The canvas rectangle of portrait cell `i` when the panel shows `count` groups.
pub fn multi_cell(count: usize, i: usize) -> Area {
    let i = i32::try_from(i).unwrap_or(0);
    if count <= MULTI_BIG_MAX {
        // 51 x 69 at x = 6 + 55 (i % 3), y = 9 + 82 (i / 3).
        (6 + 55 * (i % 3), DETAIL_ORIGIN_Y + 9 + 82 * (i / 3), 51, 69)
    } else {
        // 38 x 43 at x = 6 + 41 (i % 4), y = 9 + 55 (i / 4).
        (6 + 41 * (i % 4), DETAIL_ORIGIN_Y + 9 + 55 * (i / 4), 38, 43)
    }
}

/// The portrait window inside multi cell `i`: the interior of the cell's own border mesh
/// (`ui_btn_detailview_6_border`: clear 47 x 65 at (2, 2) of the 51 x 69 cell;
/// `ui_btn_detailview_12_border`: clear 36 x 41 at (1, 1) of the 38 x 43 cell). The bust is
/// rendered to this window and blitted at its origin, so no portrait edge hides under the
/// cell's border ring.
pub fn multi_window(count: usize, i: usize) -> Area {
    let (x, y, w, h) = multi_cell(count, i);
    if count <= MULTI_BIG_MAX {
        (x + 2, y + 2, w.saturating_sub(4), h.saturating_sub(4))
    } else {
        (x + 1, y + 1, w.saturating_sub(2), h.saturating_sub(2))
    }
}

/// The life and mana lines of a multi cell: 2 canvas px high, 7 and 4 px above the cell's top
/// edge, the cell's width (measured on the original's 1x capture: 6 px bars 8 px apart at a
/// 2.79 vertical stretch, from the cell's left edge to its right edge).
pub fn multi_bars(cell: Area) -> (Area, Area) {
    (
        (cell.0, cell.1 - 7, cell.2, 2),
        (cell.0, cell.1 - 4, cell.2, 2),
    )
}

/// Draw a multi cell's life and mana lines above its border.
fn draw_multi_bars(surface: &mut Surface, scale: UiScale, cell_area: Area, cell: &MultiCell) {
    let (life, mana) = multi_bars(cell_area);
    draw_thin_bar(surface, scale, life, cell.life, MULTI_LIFE_COLOUR);
    draw_thin_bar(surface, scale, mana, cell.mana, MULTI_MANA_COLOUR);
}

/// The state bar's colours in the original's multi-selection cells (pixel values of the capture).
const MULTI_LIFE_COLOUR: [u8; 4] = [0, 255, 0, 255];
const MULTI_MANA_COLOUR: [u8; 4] = [0, 174, 248, 255];

/// The portrait cell under a canvas position, when the panel shows `count` groups.
pub fn multi_cell_at(count: usize, x: i32, y: i32) -> Option<usize> {
    let count = count.min(MULTI_MAX);
    (0..count).find(|i| inside(multi_cell(count, *i), x, y))
}

/// One portrait of the multi-selection panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MultiCell {
    /// The group's life as (sum of current, sum of maximum).
    pub life: (i32, i32),
    /// The group's mana as (sum of current, sum of maximum); drawn under the life bar
    /// (UI-INGAME-002, UI-01-126).
    pub mana: (i32, i32),
    /// How many figures the group holds (a count over 1 is printed on the portrait).
    pub count: u16,
    /// Whether the group is the active part of the selection (the border shows it selected).
    pub active: bool,
    /// The group's 2-D picture (0x00A48170, UI-01-110); `None`: a hero's face (the bust).
    pub picture: Option<crate::rtspanel::UnitPicture>,
}

/// The race quick-access buttons under the top bar (owner's seventh playtest; `CUiMain`
/// 0x009DF550 `<Ctrl>btQSTop%u`, 43 x 43 at x = 752 + 43 i, y = 31): one per race with workers.
/// Slot 5 is the human race, slot 0 the dark elf (the row fills from the right; confirmed on
/// the original at 3840 x 2160 with human workers: the worker face and count sit in slot 5).
pub const WORKER_SLOTS: usize = 6;
/// The figure race of each slot (RACE-01: 1 human, 2 dwarf, 3 elf, 4 troll, 5 orc, 6 dark elf),
/// right to left in the original's index order human, dwarf, elf, orc, troll, dark elf (the
/// builder 0x009DF550 names button `k` from the name table at 0x00D83908, and the counts reach
/// index `k` through the race table 0x00C06A88; r67: orc and troll were swapped).
pub const WORKER_SLOT_RACES: [u8; WORKER_SLOTS] = [6, 4, 5, 3, 2, 1];
/// The box a worker quick-access count label paints in, canvas pixels: the count (font 8, at most
/// a few digits) and its one-pixel shadow, anchored like [`worker_count_at`]. A count that moved
/// repaints this box alone, not the button's face (perf23).
pub fn worker_count_box(i: usize, available: bool) -> Area {
    let (x, y) = worker_count_at(i, available);
    (x - 1, y - 1, 39, 18)
}

/// The race picture stems of the slots (`ui_btn_race_*`; the mesh is the worker's face).
pub const WORKER_SLOT_MESHES: [&str; WORKER_SLOTS] = [
    "ui_btn_race_darkelf",
    "ui_btn_race_troll",
    "ui_btn_race_orc",
    "ui_btn_race_elf",
    "ui_btn_race_dwarf",
    "ui_btn_race_human",
];
/// The extended tooltip of a worker quick-access button (chunk 2059 id 158: "This enables quick
/// access to workers of a particular race. ...").
pub const WORKER_TIP: u16 = 158;

/// One worker quick-access button (`CUiMain` 0x009DF550's race branch): the race, the number of
/// its available (unassigned) workers and the number of its workers in the current selection.
/// The original keeps two labels on the button: the selected count at (5, 14) in palette
/// `0x102` and the available count at (5, 36), both in font 8 (its init creates both; the
/// updates 0x009E5380 / 0x009F19B0 fill them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerSlot {
    pub race: u8,
    pub available: u16,
    pub selected: u16,
}

/// What a HUD control does when clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HudAction {
    /// Open the in-game menu.
    Options,
    /// Command button `i` of the bottom row.
    Command(u8),
    Monument,
    Formation,
    Inventory,
    /// The avatar quick-select button: select (and centre on) the main character.
    Avatar,
    /// Select the next available worker of this race (the race quick-access row).
    WorkerRace(u8),
    /// Select the player's army (ours, `UI-MOD-17`: a mod UI's Army button; the original HUD
    /// has no such control).
    SelectArmy,
    /// Open or close the global build menu (ours; UI-01-52).
    BuildMenu,
    /// Choose the plan of this building in the global build menu.
    BuildPick(u8),
    /// Show this race's plans in the global build menu (its race button, polish12 hud12 f).
    BuildRace(u8),
    /// The control-group tab of slot `i` (`btGroupDefine`): store the selection in the group
    /// (Ctrl + n), or clear the slot when it already is that group.
    GroupDefine(usize),
    /// The control-group button of slot `i` (`btGroup`): select the group, or centre on it when
    /// it already is the selection (INPUT-01-13's digit key).
    GroupSelect(usize),
    /// The quick spell bar cell at `row` of the avatar's column (`btQSSub<row>:0`): cast the
    /// action the cell shows (`CUiMain_vt207` 0x009EBA10 reads the cell's row and runs it).
    QuickSpell(u8),
    /// A hero column cell of the quick bar (`column` 1..=5, `row` 0..=2): cast the action the
    /// cell shows with that hero as the caster (UI-01-73).
    QuickHeroSpell {
        column: u8,
        row: u8,
    },
    /// The quick-select button of hero place `i` (0..5; `ui_btn_qs_hero_*`, UI-01-79): select
    /// the hero, centre on it when it already is the selection.
    HeroSlot(u8),
    /// A button of the command strip left of the unit portrait (H10, H11; ours).
    Mode(crate::cmdstrip::CommandMode),
    /// Stop the selection where it stands (a mod UI's Stop button, `UI-MOD-20`; the original's
    /// `C` key, `SelectionStop`).
    Stop,
}

/// What the formation buttons show for the selection (0x009E3920).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FormationUi {
    /// Not more than one figure of the player's, or something else selected: no formation
    /// buttons, the small button does nothing.
    #[default]
    Hidden,
    /// Several of the player's figures that are not a formation: the small button makes one.
    Offered,
    /// The selection is one formation of this kind: the small button shows the kind's own face
    /// and each click steps the kind on ([`next_formation_kind`]).
    Active(u8),
}

/// How much a figure's tooltip tells, by its owner's relation to the player (0x00A47A70,
/// UI-01-373).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TipFacts {
    /// The player's own: level, life, mana and weapons.
    #[default]
    Own,
    /// An enemy: the same without its mana.
    Hostile,
    /// Another player's friend or a neutral figure: its name alone.
    NameOnly,
}

/// Whether the detail view draws the level row under the name (0x00A48A70, round 2 rest239):
/// the avatar's own selection and a **hostile** figure's (the relation test `0x009687af == 2`);
/// an own, friendly or neutral non-avatar figure shows none (only the avatar earns the XP bar).
pub fn detail_level_row(state: &HudState) -> bool {
    state.level > 0 && (!state.unit_selected || state.tip_facts == TipFacts::Hostile)
}

/// The numbers the HUD shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HudState {
    /// What the shown figure's tooltip may tell.
    pub tip_facts: TipFacts,
    /// The life the detail view's thin bars show as (current, maximum): the selected figure's
    /// (the avatar's while it is the selection), from its life attribute block (FIG-STAT).
    pub life: (i32, i32),
    /// The mana the detail view's thin bars show as (current, maximum), same rule as [`HudState::life`].
    pub mana: (i32, i32),
    /// The avatar's own life (current, maximum). The bars over the avatar portrait always show
    /// the avatar's own values, even while another figure is the selection (the owner's round-61
    /// finding: a selected figure's health leaked into them).
    pub avatar_life: (i32, i32),
    /// The avatar's own mana (current, maximum), same rule as [`HudState::avatar_life`].
    pub avatar_mana: (i32, i32),
    /// The hero's map cell, for the minimap dot.
    pub hero_cell: Option<(u16, u16)>,
    /// The selected figure's name (a transient notice replaces it).
    pub name: String,
    /// The selected figure's level.
    pub level: u8,
    /// The hero's progress through its level for the experience bar under the portrait, as
    /// (experience above this level's requirement, distance to the next level's). `None` for a
    /// figure without experience: the frame shows empty.
    pub xp: Option<(u32, u32)>,
    /// A figure other than the avatar is shown (a unit, a worker, a rune hero): the detail view
    /// has no experience bar for it (only the avatar earns experience, HERO-01-11), and no level
    /// row unless it is hostile (0x00A48A70's relation test 0x009687af == 2; round 2 rest239).
    /// The tooltips still name the level.
    pub unit_selected: bool,
    /// The rune power the detail view shows next to the portrait, in percent (`imgIconRunePower`
    /// / `lbRunePower`, `CUiMainDetailView` `0x00A43510`; the owner's round-35 finding: the
    /// original's indicator was missing). `None` hides it (a figure with no rune power).
    pub rune_power: Option<u32>,
    /// The selected figure's portrait status icons (UI-01-81): the spell line ids of its lasting
    /// buffs and debuffs, in the figure's effect order. At most [`STATUS_ICONS`] of each draw; the
    /// detail view's single-selection mode shows them, the multi-selection cells do not.
    pub buffs: Vec<u16>,
    pub debuffs: Vec<u16>,
    /// The time left of each buff and debuff above, by position (ours, UI-01-81b): filled only
    /// while the extended status icons are on; `None` where the length is not known.
    pub buff_clocks: Vec<Option<EffectClock>>,
    pub debuff_clocks: Vec<Option<EffectClock>>,
    /// Nothing is selected: the detail view stays empty (the owner's round-37 finding D3; the
    /// quick-spell update `0x009E3550` and the detail view only exist for a selection).
    pub nothing_selected: bool,
    /// A transient line (save and load results, the quest notice) shown at the interjection row.
    pub notice: String,
    /// The script's info text in its own box (UI-01-361).
    pub info: Option<crate::infobox::InfoBox>,
    /// The in-game chat's last lines, oldest first (NET-02): drawn at the bottom left above the
    /// input row; a session's chat window (`CUiChat` `0x009CD320`) shows its lines this way.
    pub chat: Vec<String>,
    /// The chat line being typed, while the field is open (Enter in a session, INPUT-02-06).
    /// The open chat field: the UI string id of its channel label and the typed line.
    pub chat_input: Option<(u16, String)>,
    /// The multiplayer player list, one row per player, while it is shown (`L`, the engine's
    /// `CUiPlayerList` `0x00A54C20` / `0x00A54E80`).
    pub players: Option<Vec<PlayerRow>>,
    /// The player's stock: wood, stone, iron, moonsilver, aria, lenya, food.
    pub resources: [u32; 7],
    /// The dark side's stock when the player holds **both** banks (light and dark workers
    /// produced): the original's bar then prints `light/dark` in every slot (0x009F2BE0: the
    /// light label, a `/`, the dark label); `None` shows the one bank in `resources`.
    pub resources_dark: Option<[u32; 7]>,
    /// The day as a 16-bit fraction (0 = midnight), for the clock and the minimap veil.
    pub day_fraction: u16,
    /// Where the camera looks and which way, for the minimap's view mark.
    pub camera: Option<CameraMark>,
    /// The minimap's dots, in drawing order (the avatar last).
    pub dots: Vec<MapDot>,
    /// The minimap's alerts (SCRIPT-02's `SetMinimapAlert` and a sighting), newest last.
    pub alerts: Vec<MapAlert>,
    /// The selected figure's weapon, for its tooltip.
    pub attacks: Vec<AttackFacts>,
    /// The groups of a multi-selection; empty shows the single detail view.
    pub multi: Vec<MultiCell>,
    /// More than twelve groups are selected (the original's mode 4, `0x00A48780`): the small
    /// overflow arrow `imgOverflow` shows at the detail view's lower right (0x00A43510). It is a
    /// picture only, no button (0x00A48780 shows it for mode 4 and hides it otherwise).
    pub multi_overflow: bool,
    /// The race quick-access buttons: `None` hides the slot (no worker of that race).
    pub worker_slots: [Option<WorkerSlot>; WORKER_SLOTS],
    /// The members of each control group (`None`: the slot is empty). The six tabs stay visible.
    pub control_groups: [Option<u16>; CONTROL_GROUPS],
    /// Whether the slot's group is the current selection (the button shows the selected border).
    pub control_group_active: [bool; CONTROL_GROUPS],
    /// Whether a dialog window is open (the minimap is hidden and the two bottom squares show the
    /// speakers' busts; UI-01/DIALOG-01).
    pub dialog_open: bool,
    /// The game is paused (the pause key): the pause banner shows (`<Cont>PauseDisp`).
    pub paused: bool,
}

/// The facts one hero quick-select button shows (UI-01-79). `None` in [`Hud::set_hero_buttons`]:
/// the place has no summoned hero and the button is not shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeroButton {
    pub name: String,
    pub level: u8,
    pub life: (i32, i32),
    pub mana: (i32, i32),
    /// The hero is (part of) the selection: the selected border.
    pub selected: bool,
    /// The hero is dead: the face is veiled and the button does nothing.
    pub dead: bool,
}

/// Hero places with a quick-select button.
pub const HERO_BUTTONS: usize = 5;

/// One weapon row of a figure's tooltip ("Damage 2-3 every 1.0s, Range 1"; UI-01-50).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AttackFacts {
    /// The hand's label (UI text 0x12C0 left, 0x12C1 right) of a figure with two weapons.
    pub label: Option<u16>,
    pub min: i32,
    pub max: i32,
    /// The cycle in ticks (a tenth of a second each).
    pub cycle_ticks: i32,
    pub range_min: i32,
    pub range_max: i32,
}

/// What the HUD draws besides [`HudState`]: the fog and the two bust pictures (already sized for
/// the surface, see [`portrait_pixels`]).
#[derive(Default)]
pub struct HudScene<'a> {
    pub fog: Option<&'a dyn FogView>,
    pub avatar_bust: Option<&'a Surface>,
    /// The face of each hero button, by place (sized for the 43 x 52 button).
    pub hero_busts: Vec<Option<&'a Surface>>,
    pub detail_bust: Option<&'a Surface>,
    /// The busts of the multi-selection's groups, by cell (sized by [`portrait_pixels`] of
    /// [`multi_window`], the cell's interior).
    pub multi_busts: Vec<Option<&'a Surface>>,
    /// The bust of each control group's leader, by slot (sized for the 43 x 43 button).
    pub group_busts: Vec<Option<&'a Surface>>,
    /// Whether a dialog window is open.
    pub dialog_open: bool,
    /// The hero's bust for the dialog's bottom-right square ([`DIALOG_PORTRAIT_RIGHT`]),
    /// rendered at [`portrait_pixels`] of it.
    pub dialog_hero_bust: Option<&'a Surface>,
    /// The current NPC speaker's bust for the dialog's bottom-left square
    /// ([`DIALOG_PORTRAIT_LEFT`]), rendered at [`portrait_pixels`] of it.
    pub npc_bust: Option<&'a Surface>,
}

/// The pixel size of an [`Area`] on a surface stretched by `scale`.
pub fn portrait_pixels(area: Area, scale: UiScale) -> (u32, u32) {
    let w = scale.x(area.0 + i32::try_from(area.2).unwrap_or(0)) - scale.x(area.0);
    let h = scale.y(area.1 + i32::try_from(area.3).unwrap_or(0)) - scale.y(area.1);
    (
        u32::try_from(w).unwrap_or(1).max(1),
        u32::try_from(h).unwrap_or(1).max(1),
    )
}

/// The rectangles of every HUD button, in draw order (pure: the same table the hit test uses).
pub fn button_areas() -> Vec<(HudAction, Area)> {
    let mut out = vec![
        (HudAction::Options, OPTIONS_BUTTON),
        (HudAction::Avatar, AVATAR_BUTTON),
    ];
    for i in 0..COMMAND_COUNT {
        let x = COMMAND_X0 + COMMAND_PITCH * i32::try_from(i).unwrap_or(0);
        out.push((
            HudAction::Command(u8::try_from(i).unwrap_or(0)),
            (x, BOTTOM_Y + BUTTON_ROW_Y, COMMAND_SIZE, COMMAND_SIZE),
        ));
    }
    for (action, x) in [
        HudAction::Monument,
        HudAction::Formation,
        HudAction::Inventory,
    ]
    .into_iter()
    .zip(SMALL_BUTTON_X)
    {
        out.push((
            action,
            (
                x,
                BOTTOM_Y + BUTTON_ROW_Y,
                SMALL_BUTTON_SIZE.0,
                SMALL_BUTTON_SIZE.1,
            ),
        ));
    }
    out
}

/// The short hint string (UI string id) and the extended tooltip of a formation kind, in the
/// original's button table (FORMATION-01-03): circle 0x1174/184, half circle 0x1175/185, two rows
/// 0x1176/186. Loose and block have neither.
fn formation_strings(kind: u8) -> (Option<u16>, Option<u16>) {
    use sf_view::formation::kind;
    match kind {
        kind::CIRCLE => (
            Some(FORMATION_TITLES[0]),
            tipdata::hud::FORMATIONS.first().copied(),
        ),
        kind::SEMICIRCLE => (
            Some(FORMATION_TITLES[1]),
            tipdata::hud::FORMATIONS.get(1).copied(),
        ),
        kind::TWO_ROWS => (
            Some(FORMATION_TITLES[2]),
            tipdata::hud::FORMATIONS.get(2).copied(),
        ),
        _ => (None, None),
    }
}

/// The name of a kind that has no UI string in the original's table.
fn formation_fallback_name(kind: u8) -> &'static str {
    use sf_view::formation::kind;
    match kind {
        kind::CIRCLE => "Circle",
        kind::SEMICIRCLE => "Half circle",
        kind::TWO_ROWS => "Two rows",
        kind::BLOCK => "Block",
        _ => "Loose",
    }
}

/// Whether the canvas point (`x`, `y`) lies in `a`.
pub fn inside(a: Area, x: i32, y: i32) -> bool {
    match (u32::try_from(x), u32::try_from(y)) {
        (Ok(ux), Ok(uy)) => rect(a).contains(ux, uy),
        _ => false,
    }
}

fn local(a: Area, origin: (i32, i32)) -> Area {
    (a.0 + origin.0, a.1 + origin.1, a.2, a.3)
}

/// Whether a canvas position belongs to the HUD, so a click there is the HUD's and must not
/// order the hero (`UI-01-31`: the click-through ranges are the parts of a container that give
/// the click to the world). `dialog`: the dialog window covers the whole bottom panel.
pub fn blocks_pointer(x: i32, y: i32, dialog: bool) -> bool {
    let areas: Vec<Area> = button_areas().into_iter().map(|(_, a)| a).collect();
    blocks_pointer_with(&areas, x, y, dialog)
}

/// [`blocks_pointer`] over the buttons' current rectangles (a mod's layout moves them).
fn blocks_pointer_with(buttons: &[Area], x: i32, y: i32, dialog: bool) -> bool {
    // Controls are the HUD's wherever they sit, even inside a click-through range (the options
    // button, the quick-select row).
    if buttons.iter().any(|area| inside(*area, x, y)) {
        return true;
    }
    if inside(MINIMAP_HOLDER, x, y) {
        return true;
    }
    let through = |container: Area, ranges: &[Area]| {
        ranges
            .iter()
            .any(|r| inside(local(*r, (container.0, container.1)), x, y))
    };
    if inside(BOTTOM, x, y) && (dialog || !through(BOTTOM, &BOTTOM_CLICK_THROUGH)) {
        return true;
    }
    inside(TOP, x, y) && !through(TOP, &TOP_CLICK_THROUGH)
}

/// How far a spell's recast has run down: what the slot's grey sweep and its count show
/// (`SPELL-01-07`: the recast a player sees comes from the UI/order code).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Cooldown {
    /// Milliseconds left before the spell may be cast again.
    pub remaining_ms: u32,
    /// The spell's full recast time in milliseconds.
    pub total_ms: u32,
}

/// What one slot of the command row shows now: whether its spell may be chosen, the recast
/// still running, and the conditions that are not met (drawn red in the tooltip).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct SpellSlotState {
    /// False while a condition of the cast is unmet: the slot ignores clicks and shows its
    /// disabled art (`UI-01-06`).
    pub enabled: bool,
    /// The recast still running, if the spell was cast recently.
    pub cooldown: Option<Cooldown>,
    /// The conditions that are not met, one sentence each (the tooltip's red lines).
    pub alerts: Vec<String>,
}

/// The grey sweep of a recharging slot: the fraction of the recast that has run down, drawn
/// from the left so the grey disappears left to right (the owner's rule). `0` is fresh, `1` is
/// ready. Also the count shown in the corner (whole seconds left, rounded up).
pub fn cooldown_view(cooldown: Cooldown) -> (f32, u32) {
    let total = cooldown.total_ms.max(1);
    let left = cooldown.remaining_ms.min(total);
    ((total - left) as f32 / total as f32, left.div_ceil(1000))
}

/// One window of the bottom panel's frames: the detail view's or the minimap's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameWindow {
    Detail,
    Minimap,
}

/// The two frame windows measured on a surface of `size` while the dialog mode was `dialog`
/// (`None`: no plain rectangle was found, the canvas rectangle stands in).
pub struct FrameMeasure {
    size: (u32, u32),
    dialog: bool,
    rects: [Option<(i32, i32, u32, u32)>; 2],
}

/// A dot sprite's texels kept for a frame: which sprite and quad, its tint and the pixel box
/// they were sampled for. The sampled texels depend only on the box's size (the quad's UV step
/// is the box's), not on where the dot is, so a dot that moves reuses them (perf12's cut:
/// `draw_minimap_dynamic` cut every dot anew at every origin).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct DotTexelKey {
    kind: usize,
    outline: bool,
    quad: usize,
    tint: [u8; 3],
    cols: u32,
    rows: u32,
    smooth: bool,
}

/// The kept dot texels, cleared once they grow past this many sprites.
const DOT_TEXEL_CAP: usize = 1024;

/// The minimap dots' texels, row-major colours per [`DotTexelKey`].
type DotTexelCache = std::collections::HashMap<DotTexelKey, Vec<[u8; 4]>>;

/// The in-game HUD: its art, its buttons and their pointer state.
pub struct Hud {
    /// The minimap dots' texels by [`DotTexelKey`] (`draw_minimap_dynamic`).
    dot_texels: std::cell::RefCell<DotTexelCache>,
    top_bg: Skin,
    selection_bg: Skin,
    dialog_bg: Skin,
    avatar_bg: Skin,
    /// `ui_oth_border_paused`: the banner a paused game shows (`<Cont>PauseDisp`, 0x0058E000);
    /// `None` when the install lacks it.
    pause_border: Option<Skin>,
    /// The dot meshes and their outlines, by [`DotKind`].
    dots: Vec<(Skin, Skin)>,
    /// The minimap alert ring (`ui_oth_minimap_effect_circle`), an alert's cell marker
    /// (SCRIPT-02's `SetMinimapAlert` and a player figure sighting an enemy; UI-01-54).
    alert_ring: Option<Skin>,
    resource_icons: Vec<Skin>,
    /// The race quick-access pictures (`ui_btn_race_*`) and their frame skins.
    worker_icons: Vec<Skin>,
    group_border: Skin,
    group_selected: Skin,
    /// The control groups' tabs: `ui_btn_qs_group_{default,pressed,disabled}` (35 x 13). The
    /// pressed face marks the slot that is the current selection (0x009E5AA0 sets it).
    group_define: [Skin; 3],
    /// `ui_btn_qs_ungroup_default`: the tab of a group that is the current selection (UI-01-75).
    group_ungroup: Option<Skin>,
    /// The shapes the original cuts button pictures to (UI-01-76): the quick-bar action cell and
    /// the command row's spell slot.
    mask_action: Option<crate::skin::AlphaMask>,
    mask_group: Option<crate::skin::AlphaMask>,
    mask_avatar: Option<crate::skin::AlphaMask>,
    mask_hero: Option<crate::skin::AlphaMask>,
    hero_border: Skin,
    hero_border_selected: Skin,
    hero_buttons: [Option<HeroButton>; HERO_BUTTONS],
    /// The held avatar button's face outside and inside the selection (0x009E4AA0).
    avatar_faces: [Skin; 2],
    avatar_selected: bool,
    /// The held press on a top-bar portrait button that has no widget (hero, control group,
    /// worker race) and whether the pointer is still over it. Only a held button shows its
    /// pressed state ([`PRESS_BRIGHTNESS`]); a selected one has no lasting frame.
    press: Option<TopPress>,
    press_over: bool,
    /// The global build menu button's skins (ours; shown while the player has workers).
    build_skins: Arc<ButtonSkins>,
    build_down: bool,
    /// The options row `GlobalBuildMenu` (ours): whether the build menu button is offered.
    global_build: bool,
    /// The race slots shown now, for the hit test (`state` carries the same for drawing).
    worker_slots: [Option<WorkerSlot>; WORKER_SLOTS],
    /// The control groups shown now, for the hit test (the draw reads the same fields from the
    /// state).
    control_groups: [Option<u16>; CONTROL_GROUPS],
    control_group_active: [bool; CONTROL_GROUPS],
    /// The 2-D picture of each control group's button (0x009E6A40, UI-01-110); `None`: the
    /// leader's face (the scene's group bust) or an empty slot.
    group_pictures: [Option<crate::rtspanel::UnitPicture>; CONTROL_GROUPS],
    /// A building or monument fills the detail view ([`Hud::set_detail_object`]).
    detail_object: bool,
    /// The selection cells' and the group buttons' 2-D pictures, loaded with the HUD: every
    /// UiTypes picture, the six races' worker pictures and the dummy.
    unit_art: std::collections::HashMap<crate::rtspanel::UnitPicture, Skin>,
    /// The clock's 214 x 18 sky strip (`ui_oth_clock_sunmoon`, one quad of a 256-px atlas),
    /// drawn one strip pixel per canvas pixel and scrolled by the day (UI-01-38, corrected by
    /// the owner's clock capture: a stretched 256-px square turned the sun into an ellipse).
    clock: Option<Skin>,
    xp_frame: Skin,
    xp_fill: Skin,
    /// The rounded pocket of the experience frame, the shape the fill is cut to (UI-01-T6b).
    xp_trough: Option<crate::skin::AlphaMask>,
    /// The detail view's rune power icon (`ui_oth_icon_runepower.msb`); `None` when the install
    /// has no such mesh (the percent then draws alone).
    rune_power: Option<Skin>,
    /// The portrait's status icons (UI-01-81): the buff and debuff borders
    /// (`ui_btn_detailview_border_{buff,debuff}`) and the spell line icons by line id
    /// (`LineRow::ui_handle`). A lasting spell of a line with the portrait flag shows its line's
    /// icon in the buff or debuff column of the detail view.
    buff_border: Option<Skin>,
    debuff_border: Option<Skin>,
    line_icons: std::collections::HashMap<u16, Skin>,
    /// `ui_btn_detailview_{6,12}_border_{default,selected}` for the multi-selection cells.
    multi_borders: [[Option<Skin>; 2]; 2],
    /// `imgOverflow` (0x00A43510, 0x00A48780): the small right arrow shown while more than
    /// twelve groups are selected. A picture, not a button.
    overflow_arrow: Option<Skin>,
    spell_icons: Vec<Option<Skin>>,
    /// The quick spell bar's cells (CUiMain 0x009DF550 `<Ctrl>btQSSub%u:%u`): the action picture
    /// of the avatar's column, one per row. An empty slot draws nothing. `quick_border` and
    /// `quick_pressed` are the cell's frame faces (`ui_btn_qs_herorace_border{,_selected}`).
    quick_icons: Vec<Option<Skin>>,
    quick_border: Skin,
    quick_pressed: Skin,
    quick_tips: std::collections::HashMap<u8, Tip>,
    quick_enabled: Vec<bool>,
    /// The hero columns 1..=5 of the bar (D12): the pictures of each column's rows and the
    /// tooltips by `(column, row)`. Display only; the cast tool serves the avatar's column.
    quick_hero_icons: Vec<Vec<Option<Skin>>>,
    /// Per quick-bar column and row: how far the target lies outside the spell's range, for the
    /// cells the engine paints with their distance (0x009F0DD0); `None` paints the plain icon.
    quick_reach: [Vec<Option<u16>>; QUICK_SPELL_COLUMNS],
    /// Per quick-bar column and row: whether the caster sees the target cell (the entry test's
    /// `0x100000` leg, QUICKSPELL-01-02b); `None` for a cell that casts no look.
    quick_sight: [Vec<Option<bool>>; QUICK_SPELL_COLUMNS],
    /// Whether the avatar is steered in the shoulder view (camera mode 2 at `+0x76F8`, its figure
    /// at `+0x76FC`): only then does the painter block the avatar's cells whose target is out of
    /// range or out of sight (0x009F0DD0) - the avatar does not walk to it there.
    quick_direct: bool,
    /// Per quick-bar column: the attack cell under its spells (QUICKSPELL-01-10).
    quick_attack: [Option<QuickAttack>; QUICK_SPELL_COLUMNS],
    /// The command strip's art and what it shows (H10, H11).
    strip: Option<crate::cmdstrip::CommandStrip>,
    /// The close button's picture of the info text's box (UI-01-361).
    info_close: Option<Skin>,
    strip_state: crate::cmdstrip::StripState,
    /// The options row `UserInterface/CommandBar` (ours, hud-r50): whether the strip is offered.
    command_bar: bool,
    /// The Game row `UserInterface/ExtendedStatusIcons` (ours, UI-01-81b): more status icons
    /// with a time-left bar. Off: the original's four a side.
    extended_status: bool,
    /// The time-left bar's colour per side (buff, debuff), taken from the borders' art.
    status_bar_colours: [[u8; 4]; 2],
    quick_hero_tips: std::collections::HashMap<(usize, usize), Tip>,
    /// The disabled frame of a command slot (`ui_btn_bottom_buttons_disabled`), drawn under a
    /// spell whose condition is not met (`UI-01-06`).
    command_disabled: Skin,
    /// What each slot shows now (the app's cast test and recast); a slot without an entry is
    /// enabled by its icon.
    spell_states: Vec<Option<SpellSlotState>>,
    /// Counts the loads of the command row's icons: the slot pictures change with them.
    spell_art_rev: u64,
    /// The spell icons read so far, for the next listing of the bars.
    spell_store: crate::spellicons::SpellIcons,
    /// The small pictures as they are drawn, and the window size they were sampled for
    /// (PERF-01-R27-perf207-7).
    small: crate::skin::SkinCache,
    small_for: (u32, u32),
    /// Tooltips by control (spell slots, the three small buttons).
    tips: std::collections::HashMap<HudAction, Tip>,
    minimap_tip: Option<Tip>,
    /// The words and extended tooltips of the install, for the tooltips built from the numbers.
    strings: UiStrings,
    /// The command slot whose spell the cast tool holds.
    armed: Option<u8>,
    /// The face of each formation kind, in [`FORMATION_CYCLE`] order (the one formation button
    /// shows the current kind's).
    formation_art: Vec<Skin>,
    /// What the formation button shows now.
    formation: FormationUi,
    top: Screen<HudAction>,
    bottom: Screen<HudAction>,
    dialog: bool,
    minimap: Option<MinimapView>,
    /// Bumped with each [`Hud::set_minimap`].
    minimap_rev: u64,
    /// The frames' windows measured from the panel art, by surface size and dialog mode
    /// ([`Hud::window_px`]).
    frame_windows: std::sync::Mutex<Vec<FrameMeasure>>,
    /// A mod's whole-UI document for the HUD (`ui/screens.json`, [`crate::mod_ui`]), with the art
    /// it draws and the screen compiled for the window it last drew at. `None` when no mod
    /// shipped one.
    mod_ui: Option<ModUiLayer>,
    /// The window [`Hud::mod_ui`] was last drawn at (input follows a frame).
    mod_ui_view: std::cell::Cell<Option<crate::mod_ui::View>>,
    /// The mod UI button pressed (its action index), for the release that follows: the screen
    /// is recompiled every frame with live text, so the pressed state cannot live in it.
    mod_ui_press: std::cell::Cell<Option<u32>>,
    /// The active quests' lines the app gives a mod UI's quest tracker (`Hud::set_mod_quests`).
    mod_quests: Vec<String>,
    /// The words of the "questbook updated" notice (`Hud::set_mod_quest_notice`): while it is
    /// the notice, a mod UI's tracker shows the update and its event feed does not repeat it.
    mod_quest_notice: String,
    /// The global build menu is open (`Hud::set_mod_build_open`, for a mod UI's `build.open`).
    mod_build_open: bool,
    /// The rows a mod UI's action grid showed in its last frame, as (command row, quick row):
    /// the click and the hit test find the cells that are drawn ([`Hud::mod_ui_grid_rows`]).
    mod_grid_rows: std::cell::Cell<[bool; 2]>,
}

/// A document rectangle (surface pixels of `view`) as the build panel's canvas place
/// (UI-MOD-23): the canvas is stretched per axis to the window, so each edge is divided back,
/// rounded inwards so the panel stays inside the element.
fn place_on_canvas(rect: Rect, view: crate::mod_ui::View) -> crate::buildmenu::PanelPlace {
    let sx = view.width.max(1) as f32 / crate::viewport::CANVAS_WIDTH as f32;
    let sy = view.height.max(1) as f32 / crate::viewport::CANVAS_HEIGHT as f32;
    let right = (rect.x + rect.w as i32) as f32 / sx;
    let top = rect.y as f32 / sy;
    let bottom = (rect.y + rect.h as i32) as f32 / sy;
    let top = top.ceil() as i32;
    crate::buildmenu::PanelPlace {
        right: right.floor() as i32,
        top,
        max_height: bottom.floor() as i32 - top,
    }
}

/// The mod's HUD document, its resolved art and its compiled screen.
struct ModUiLayer {
    screen: crate::mod_ui::ScreenDoc,
    skins: crate::mod_ui::Skins,
    /// The compiled screen and the window it was compiled for. The pointer methods use the
    /// last drawn one (input follows a frame).
    compiled: std::cell::RefCell<Option<(crate::mod_ui::View, crate::mod_ui::Compiled)>>,
}

impl ModUiLayer {
    /// Compile for `view` when the cached screen is for another window (or, with bindings, every
    /// draw, since the live text is part of the widgets), and run `f` on it.
    fn with<R>(
        &self,
        view: crate::mod_ui::View,
        bindings: Option<&crate::mod_ui::Bindings>,
        f: impl FnOnce(&mut crate::mod_ui::Compiled) -> R,
    ) -> Option<R> {
        let mut cache = self.compiled.try_borrow_mut().ok()?;
        if let Some(bindings) = bindings {
            let mut compiled =
                crate::mod_ui::compile_with(&self.screen, view, &self.skins, bindings);
            let result = f(&mut compiled);
            *cache = Some((view, compiled));
            return Some(result);
        }
        if cache.as_ref().is_none_or(|(cached, _)| *cached != view) {
            *cache = Some((
                view,
                crate::mod_ui::compile(&self.screen, view, &self.skins),
            ));
        }
        let (_, compiled) = cache.as_mut()?;
        Some(f(compiled))
    }

    /// Whether the document names a place for the build panel (an element bound to
    /// `build.panel`, UI-MOD-23), at any depth.
    fn places_build_panel(&self) -> bool {
        fn any(elements: &[crate::mod_ui::Element]) -> bool {
            elements.iter().any(|e| {
                e.source.as_deref() == Some(crate::mod_ui::BUILD_PANEL_SOURCE) || any(&e.children)
            })
        }
        any(&self.screen.elements)
    }

    /// Whether a button is under a surface position.
    fn at(&self, x: i32, y: i32) -> bool {
        let Ok(cache) = self.compiled.try_borrow() else {
            return false;
        };
        cache
            .as_ref()
            .is_some_and(|(_, compiled)| compiled.screen.hit_test(x, y).is_some())
    }

    /// Whether a host-drawn element is under a surface position (its rectangle; the host
    /// decides what a click there means).
    fn host_at(&self, x: i32, y: i32, grid_rows: [bool; GRID_ROWS]) -> bool {
        let Ok(cache) = self.compiled.try_borrow() else {
            return false;
        };
        let Some((_, compiled)) = cache.as_ref() else {
            return false;
        };
        let (ux, uy) = (
            u32::try_from(x).unwrap_or(u32::MAX),
            u32::try_from(y).unwrap_or(u32::MAX),
        );
        compiled.specials.iter().any(|special| match special.kind {
            // An action grid takes the clicks of the rows it shows only: the world under its
            // empty second row stays clickable (`UI-MOD-21`).
            crate::mod_ui::Kind::ActionGrid => {
                grid_band(special.rect, grid_rows).is_some_and(|band| band.contains(ux, uy))
            }
            // The dial is a picture: a click through it reaches the world.
            crate::mod_ui::Kind::Dial => false,
            _ => special.rect.contains(ux, uy),
        })
    }

    /// The tooltip of the document's button under a surface position (`tooltip`: the first
    /// line is the title, the rest the body).
    fn tip_at(&self, x: i32, y: i32) -> Option<String> {
        let cache = self.compiled.try_borrow().ok()?;
        let (_, compiled) = cache.as_ref()?;
        let index = compiled.screen.hit_test(x, y)?;
        match compiled.screen.widgets().get(index) {
            Some(crate::widget::Widget::Button(button)) => button.hint.clone(),
            _ => None,
        }
    }
}

impl Hud {
    /// Load the art and build the controls. `strings` resolves the tooltips and captions.
    pub fn build(loader: &mut AssetLoader, strings: &UiStrings) -> R<Hud> {
        // The detail views' per-model cameras (`data/camera.des`, 0x00A321C0): read once with the
        // HUD's art; a source without the file (the unpacked corpus has none) keeps the fixed
        // window for every figure.
        // `OPENFORCE_CAMERA_DES` names a file for a corpus run (ours, a review aid).
        let table = std::env::var_os("OPENFORCE_CAMERA_DES")
            .and_then(|p| std::fs::read(p).ok())
            .or_else(|| loader.read("data/camera.des"));
        match table {
            Some(bytes) => {
                let rows = crate::modelcam::ModelCameras::parse(&String::from_utf8_lossy(&bytes));
                eprintln!("hud: data/camera.des: {} model camera rows", rows.len());
                crate::modelcam::install(rows);
            }
            None if crate::modelcam::rows() == 0 => {
                eprintln!("hud: data/camera.des not found: figures that are not heroes show whole")
            }
            None => {}
        }
        let command_skins = Arc::new(ButtonSkins {
            normal: Skin::load(loader, "ui_btn_bottom_buttons_default")?,
            hover: None,
            pressed: Skin::load(loader, "ui_btn_bottom_buttons_pressed")?,
            // An empty command slot draws nothing: the original shows only the slots that hold a
            // spell or command (UI-01-31), not ten permanent frames.
            disabled: Skin::default(),
        });
        let small = |loader: &mut AssetLoader, stem: &str| -> R<Arc<ButtonSkins>> {
            Ok(Arc::new(ButtonSkins {
                normal: Skin::load(loader, &format!("ui_btn_bottom_{stem}_default"))?,
                hover: None,
                pressed: Skin::load(loader, &format!("ui_btn_bottom_{stem}_pressed"))?,
                disabled: Skin::load(loader, &format!("ui_btn_bottom_{stem}_disabled"))?,
            }))
        };
        let monument = small(loader, "monument")?;
        let formation = small(loader, "formation_small")?;
        let inventory = small(loader, "inventory_small")?;
        let options = Arc::new(ButtonSkins {
            normal: Skin::load(loader, "ui_btn_options_default")?,
            hover: None,
            pressed: Skin::load(loader, "ui_btn_options_pressed")?,
            disabled: Skin::load(loader, "ui_btn_options_disabled")?,
        });
        // The global build button: the plans-page scroll, 38 x 38 (`ui_btn_inv_toggle_plans_*`),
        // so the workers' old hammer stays hidden (owner's seventh playtest).
        let build_skins = Arc::new(ButtonSkins {
            normal: Skin::load(loader, "ui_btn_inv_toggle_plans_default")?,
            hover: None,
            pressed: Skin::load(loader, "ui_btn_inv_toggle_plans_pressed")?,
            disabled: Skin::load(loader, "ui_btn_inv_toggle_plans_default")?,
        });
        // The avatar button is its border skin over a coloured background; the border is its
        // pressed look too (the engine's alpha mask meshes are `.msh`, not read).
        // The held avatar button's face is drawn by [`Hud::draw_held_avatar`], inset as the
        // engine's pressed state is, so the widget's own pressed picture is empty.
        let avatar = Arc::new(ButtonSkins {
            normal: Skin::load(loader, "ui_btn_qs_avatar_border")?,
            hover: None,
            pressed: Skin::empty(),
            disabled: Skin::load(loader, "ui_btn_qs_avatar_border")?,
        });

        let mut top = Screen::new("HudTop");
        let mut bottom = Screen::new("HudBottom");
        for (tag, (action, area)) in (0u32..).zip(button_areas()) {
            let (skins, hint, enabled, to_top) = match action {
                HudAction::Options => (&options, None, true, true),
                HudAction::Avatar => (&avatar, None, true, true),
                HudAction::Command(_) => (&command_skins, None, false, false),
                HudAction::WorkerRace(_)
                | HudAction::SelectArmy
                | HudAction::QuickSpell(_)
                | HudAction::QuickHeroSpell { .. }
                | HudAction::HeroSlot(_)
                | HudAction::Mode(_)
                | HudAction::Stop
                | HudAction::BuildPick(_)
                | HudAction::BuildRace(_)
                | HudAction::BuildMenu
                | HudAction::GroupDefine(_)
                | HudAction::GroupSelect(_) => continue,
                HudAction::Monument => (
                    &monument,
                    strings.resolve(SMALL_BUTTON_HINTS[0]).map(str::to_string),
                    true,
                    false,
                ),
                HudAction::Formation => (
                    &formation,
                    strings.resolve(SMALL_BUTTON_HINTS[1]).map(str::to_string),
                    true,
                    false,
                ),
                HudAction::Inventory => (
                    &inventory,
                    strings.resolve(SMALL_BUTTON_HINTS[2]).map(str::to_string),
                    true,
                    false,
                ),
            };
            let caption = match action {
                HudAction::Options => strings.resolve(MENU_STRING).unwrap_or("Menu").to_string(),
                _ => String::new(),
            };
            let (font, colour) = match action {
                HudAction::Options => (7, [0, 0, 0]),
                _ => (LABEL_FONT, [255; 3]),
            };
            let widget = Widget::Button(Button {
                name: format!("{action:?}"),
                rect: rect(area),
                skins: Arc::clone(skins),
                caption,
                font,
                colour,
                action,
                tag,
                enabled,
                hint,
            });
            if to_top {
                top.push(widget);
            } else {
                bottom.push(widget);
            }
        }
        let resource_icons = RESOURCE_MESHES
            .iter()
            .map(|m| Skin::load(loader, m).map(|s| s.cropped_ground_keyed()))
            .collect::<R<Vec<_>>>()?;
        let worker_icons = WORKER_SLOT_MESHES
            .iter()
            .map(|m| Skin::load(loader, m))
            .collect::<R<Vec<_>>>()?;
        // The face of each formation kind. The one button shows the current kind; the
        // `_selected` (blue) face is the original's mark of the active shape, so each kind uses
        // it, and loose (no kind art) the small button's own default face.
        let formation_art = FORMATION_STEMS
            .iter()
            .map(|stem| {
                if stem.is_empty() {
                    Skin::load(loader, "ui_btn_bottom_formation_default")
                } else {
                    Skin::load(loader, &format!("ui_btn_bottom_formation_{stem}_selected"))
                }
            })
            .collect::<R<Vec<_>>>()?;
        let clock = Skin::load(loader, "ui_oth_clock_sunmoon").ok();
        let xp_frame = Skin::load(loader, "ui_cnt_detailview_xpbarborder")?;
        let buff_border = Skin::load(loader, "ui_btn_detailview_border_buff").ok();
        let debuff_border = Skin::load(loader, "ui_btn_detailview_border_debuff").ok();
        let status_bar_colours =
            statusfx::bar_colours(buff_border.as_ref(), debuff_border.as_ref());
        let selection_bg = Skin::load(loader, "ui_bgr_bottom_selection")?;
        // A mod's whole-UI HUD document (`ui/screens.json`): its art is resolved here, once,
        // and its elements are compiled per window size when the HUD draws.
        let mod_ui = crate::mod_ui::registered_screen("hud").map(|screen| {
            let mut named = std::collections::BTreeMap::new();
            for name in crate::mod_ui::ModUi::art_names(&screen) {
                match Skin::load(loader, &name) {
                    Ok(skin) => {
                        named.insert(name, skin);
                    }
                    Err(e) => eprintln!("spellforce: mod ui: art '{name}' not drawn: {e}"),
                }
            }
            ModUiLayer {
                screen,
                skins: crate::mod_ui::Skins {
                    panel: Some(selection_bg.clone()),
                    button: Some(options.as_ref().clone()),
                    named,
                    bar: Some(selection_bg.clone()),
                    bar_fill: Some(command_skins.normal.clone()),
                },
                compiled: std::cell::RefCell::new(None),
            }
        });
        // The dot meshes in the order of [`DotKind`], each with its outline.
        let mut dots = Vec::new();
        for name in ["unit", "building", "avatar", "hero"] {
            dots.push((
                Skin::load(loader, &format!("ui_oth_minimap_dot_{name}"))?,
                Skin::load(loader, &format!("ui_oth_minimap_dot_{name}_outline"))?,
            ));
        }
        Ok(Hud {
            dot_texels: Default::default(),
            top_bg: Skin::load(loader, "ui_cnt_top_border")?,
            selection_bg,
            dialog_bg: Skin::load(loader, "ui_bgr_bottom_dialog")?,
            avatar_bg: Skin::load(loader, "ui_btn_qs_bg_heroavatar_blue")?,
            pause_border: Skin::load(loader, "ui_oth_border_paused").ok(),
            dots,
            alert_ring: Skin::load(loader, "ui_oth_minimap_effect_circle").ok(),
            resource_icons,
            worker_icons,
            group_border: Skin::load(loader, "ui_btn_qs_grouprace_border")?,
            group_selected: Skin::load(loader, "ui_btn_qs_grouprace_border_selected")?,
            group_define: [
                Skin::load(loader, "ui_btn_qs_group_default")?,
                Skin::load(loader, "ui_btn_qs_group_pressed")?,
                Skin::load(loader, "ui_btn_qs_group_disabled")?,
            ],
            group_ungroup: Skin::load(loader, "ui_btn_qs_ungroup_default").ok(),
            mask_action: crate::skin::AlphaMask::load(loader, "ui_btn_qs_action_alpha"),
            mask_group: crate::skin::AlphaMask::load(loader, "ui_btn_qs_grouprace_alpha"),
            mask_avatar: crate::skin::AlphaMask::load(loader, "ui_btn_qs_avatar_alpha"),
            mask_hero: crate::skin::AlphaMask::load(loader, "ui_btn_qs_hero_alpha"),
            hero_border: Skin::load(loader, "ui_btn_qs_hero_border")?,
            hero_border_selected: Skin::load(loader, "ui_btn_qs_hero_border_selected")?,
            hero_buttons: Default::default(),
            avatar_faces: [
                Skin::load(loader, "ui_btn_qs_avatar_border")?,
                Skin::load(loader, "ui_btn_qs_avatar_border_selected")?,
            ],
            avatar_selected: false,
            press: None,
            press_over: false,
            build_skins,
            build_down: false,
            global_build: true,
            worker_slots: [None; WORKER_SLOTS],
            control_groups: [None; CONTROL_GROUPS],
            control_group_active: [false; CONTROL_GROUPS],
            group_pictures: [None; CONTROL_GROUPS],
            detail_object: false,
            unit_art: crate::rtspanel::unit_pictures()
                .into_iter()
                .filter_map(|p| Skin::load(loader, &p.mesh()).ok().map(|s| (p, s)))
                .collect(),
            clock,
            xp_trough: xp_trough_of(&xp_frame),
            xp_frame,
            xp_fill: Skin::load(loader, "ui_oth_progressbar_detailview")?,
            rune_power: Skin::load(loader, "ui_oth_icon_runepower").ok(),
            buff_border,
            debuff_border,
            line_icons: std::collections::HashMap::new(),
            multi_borders: [6, 12].map(|n| {
                ["default", "selected"]
                    .map(|k| Skin::load(loader, &format!("ui_btn_detailview_{n}_border_{k}")).ok())
            }),
            overflow_arrow: Skin::load(loader, "ui_btn_arrowright_gold_small").ok(),
            spell_icons: vec![None; COMMAND_COUNT],
            quick_icons: vec![None; QUICK_SPELL_ROWS],
            quick_border: Skin::load(loader, "ui_btn_qs_herorace_border")?,
            quick_pressed: Skin::load(loader, "ui_btn_qs_herorace_pressed")?,
            quick_tips: std::collections::HashMap::new(),
            quick_enabled: vec![false; QUICK_SPELL_ROWS],
            quick_hero_icons: vec![Vec::new(); QUICK_SPELL_COLUMNS - 1],
            quick_reach: Default::default(),
            quick_sight: Default::default(),
            quick_direct: false,
            quick_attack: Default::default(),
            strip: crate::cmdstrip::CommandStrip::load(loader),
            info_close: Skin::load(loader, crate::infobox::CLOSE_SKIN).ok(),
            strip_state: crate::cmdstrip::StripState::default(),
            command_bar: true,
            extended_status: false,
            status_bar_colours,
            quick_hero_tips: std::collections::HashMap::new(),
            command_disabled: Skin::load(loader, "ui_btn_bottom_buttons_disabled")?,
            spell_states: vec![None; COMMAND_COUNT],
            spell_art_rev: 0,
            spell_store: crate::spellicons::SpellIcons::default(),
            small: crate::skin::SkinCache::small_pictures(),
            small_for: (0, 0),
            formation_art,
            formation: FormationUi::Hidden,
            tips: small_tips(strings),
            minimap_tip: strings
                .ext_tooltip(MINIMAP_TIP)
                .map(|(h, b)| Tip::new(h, b)),
            strings: strings.clone(),
            armed: None,
            top,
            bottom,
            dialog: false,
            minimap: None,
            minimap_rev: 0,
            frame_windows: std::sync::Mutex::new(Vec::new()),
            mod_ui,
            mod_ui_view: std::cell::Cell::new(None),
            mod_ui_press: std::cell::Cell::new(None),
            mod_quests: Vec::new(),
            mod_quest_notice: String::new(),
            mod_build_open: false,
            mod_grid_rows: std::cell::Cell::new([true, false]),
        })
    }

    /// The pixel rectangle of a frame window on a surface stretched by `scale`: the fill of the
    /// panel art itself, measured on that surface ([`crate::frame_fit::window_rect`]), so the
    /// portrait and the minimap fill their frames exactly at any size (the owner's round-43
    /// finding 5). The canvas rectangles [`DETAIL_WINDOW`] and [`MINIMAP_MAP`] stand in where the
    /// art has no plain window (and serve the hit tests, which work in canvas pixels). The first
    /// call at a size draws the panel once into a scratch surface; the result is kept.
    pub fn window_px(&self, which: FrameWindow, scale: UiScale) -> (i32, i32, u32, u32) {
        let (index, canvas) = match which {
            FrameWindow::Detail => (0, DETAIL_WINDOW),
            FrameWindow::Minimap => (1, MINIMAP_MAP),
        };
        let size = (
            (CANVAS_WIDTH as f32 * scale.sx).round().max(1.0) as u32,
            (CANVAS_HEIGHT as f32 * scale.sy).round().max(1.0) as u32,
        );
        let Ok(mut cache) = self.frame_windows.lock() else {
            return scaled_rect(canvas, scale);
        };
        let at = match cache
            .iter()
            .position(|m| m.size == size && m.dialog == self.dialog)
        {
            Some(at) => at,
            None => {
                let mut rects = [None, None];
                if let Ok(mut art) = Surface::new(size.0, size.1) {
                    self.draw_backgrounds(&mut art, scale);
                    for (slot, area) in rects.iter_mut().zip([DETAIL_WINDOW, MINIMAP_MAP]) {
                        let (x, y, w, h) = scaled_rect(area, scale);
                        let seed = (
                            u32::try_from(x + i32::try_from(w / 2).unwrap_or(0)).unwrap_or(0),
                            u32::try_from(y + i32::try_from(h / 2).unwrap_or(0)).unwrap_or(0),
                        );
                        *slot =
                            crate::frame_fit::window_rect(&art, seed).and_then(|(x, y, w, h)| {
                                Some((i32::try_from(x).ok()?, i32::try_from(y).ok()?, w, h))
                            });
                    }
                }
                if cache.len() >= 8 {
                    cache.remove(0);
                }
                cache.push(FrameMeasure {
                    size,
                    dialog: self.dialog,
                    rects,
                });
                cache.len() - 1
            }
        };
        cache
            .get(at)
            .and_then(|m| m.rects.get(index).copied().flatten())
            .unwrap_or_else(|| scaled_rect(canvas, scale))
    }

    /// The pixel size of the detail window's portrait on a surface stretched by `scale`
    /// ([`Hud::window_px`]); the busts are cut to it.
    pub fn detail_pixels(&self, scale: UiScale) -> (u32, u32) {
        let (_, _, w, h) = self.window_px(FrameWindow::Detail, scale);
        (w.max(1), h.max(1))
    }

    /// Give the HUD the map's minimap picture.
    pub fn set_minimap(&mut self, minimap: Option<MinimapView>) {
        self.minimap = minimap;
        self.minimap_rev = self.minimap_rev.wrapping_add(1);
    }

    /// Counts the changes of the map's picture ([`Hud::set_minimap`]): a key for the static part of
    /// the minimap.
    pub fn minimap_rev(&self) -> u64 {
        self.minimap_rev
    }

    /// The race quick-access buttons shown now (the app counts the races' available workers).
    pub fn set_worker_slots(&mut self, slots: [Option<WorkerSlot>; WORKER_SLOTS]) {
        self.worker_slots = slots;
    }

    /// The control groups shown now: each slot's member count (`None`: empty) and whether it is
    /// the current selection (`INPUT-01-13`).
    pub fn set_control_groups(
        &mut self,
        groups: [Option<u16>; CONTROL_GROUPS],
        active: [bool; CONTROL_GROUPS],
    ) {
        self.control_groups = groups;
        self.control_group_active = active;
    }

    /// The 2-D picture each control group's button shows (`None`: the leader's face, from the
    /// scene's group busts; 0x009E6A40).
    pub fn set_group_pictures(
        &mut self,
        pictures: [Option<crate::rtspanel::UnitPicture>; CONTROL_GROUPS],
    ) {
        self.group_pictures = pictures;
    }

    /// Whether a building or monument (the RTS view) fills the detail view: its hover tooltip is
    /// then not the selected figure's.
    pub fn set_detail_object(&mut self, on: bool) {
        self.detail_object = on;
    }

    /// The picture group slot `i` shows, for the scenario probe.
    pub fn group_picture(&self, i: usize) -> Option<crate::rtspanel::UnitPicture> {
        self.group_pictures.get(i).copied().flatten()
    }

    /// Whether the HUD holds the art of `picture` (the probe: a picture that did not load draws
    /// nothing).
    pub fn has_unit_art(&self, picture: crate::rtspanel::UnitPicture) -> bool {
        self.unit_art.contains_key(&picture)
    }

    /// The hero quick-select buttons shown now (UI-01-79).
    pub fn set_hero_buttons(&mut self, buttons: [Option<HeroButton>; HERO_BUTTONS]) {
        self.hero_buttons = buttons;
    }

    /// The hero button under a canvas position, when its place holds a hero.
    pub fn hero_button_at(&self, x: i32, y: i32) -> Option<usize> {
        (0..HERO_BUTTONS).find(|i| {
            self.hero_buttons.get(*i).is_some_and(Option::is_some) && inside(hero_slot(*i), x, y)
        })
    }

    /// The control-group control under a canvas position, when it takes the click: a tab that
    /// stores a group, or the button of a non-empty group.
    pub fn control_group_at(&self, x: i32, y: i32) -> Option<HudAction> {
        (0..CONTROL_GROUPS)
            .find(|i| inside(control_group_button(*i), x, y))
            .filter(|i| self.control_groups.get(*i).is_some_and(Option::is_some))
            .map(HudAction::GroupSelect)
            .or_else(|| {
                (0..CONTROL_GROUPS)
                    .find(|i| inside(control_group_define(*i), x, y))
                    .map(HudAction::GroupDefine)
            })
    }

    /// The quick-select button under a canvas position (`btQSTop0..11`, `0x009EBBE0`): the
    /// avatar's, a hero place's that holds a hero, or a shown race button - in a mod's layout
    /// too (its portraits are the avatar's and the heroes' buttons) - or the button of a stored
    /// control group. Their right click centres the view (`0x009F1B60`, UI-01-322; the group's
    /// `0x009EB530`, UI-01-371).
    pub fn quick_select_at(&self, x: i32, y: i32) -> Option<HudAction> {
        if let Some(action @ (HudAction::Avatar | HudAction::HeroSlot(_))) =
            self.mod_ui_host_action(x, y)
        {
            return Some(action);
        }
        if let Some(i) = self.hero_button_at(x, y) {
            return Some(HudAction::HeroSlot(u8::try_from(i).unwrap_or(u8::MAX)));
        }
        if let Some(race) = self.worker_at(x, y) {
            return Some(HudAction::WorkerRace(race));
        }
        if let Some(group @ HudAction::GroupSelect(_)) = self.control_group_at(x, y) {
            return Some(group);
        }
        inside(AVATAR_BUTTON, x, y).then_some(HudAction::Avatar)
    }

    /// The race of the worker quick-access button under a canvas position, when it is shown.
    pub fn worker_at(&self, x: i32, y: i32) -> Option<u8> {
        (0..WORKER_SLOTS)
            .find(|i| {
                self.worker_slots.get(*i).is_some_and(Option::is_some)
                    && inside(group_slot(*i), x, y)
            })
            .and_then(|i| self.worker_slots.get(i).copied().flatten())
            .map(|s| s.race)
    }

    /// Controls whose picture the HUD draws outside the widget tree (the portrait, the spell
    /// icons of the command slots): a mod's layout cannot move them.
    pub const LAYOUT_FIXED: [&'static str; 2] = ["Avatar", "Command("];

    /// Apply a mod's HUD layout (`ui/layout/hud.json`, M-E8; ours): move, resize and rebind the
    /// named buttons. A rebound button takes the picture, the enabled state and the hint of the
    /// buttons the game built for its new action (so it looks and behaves as that action does;
    /// its size follows too unless the layout gives one). A layout that lists nothing changes
    /// nothing.
    pub fn apply_layout(
        &mut self,
        layout: &crate::mod_layout::ModLayout,
    ) -> crate::mod_layout::ApplyReport {
        Self::apply_layout_to(&mut self.top, &mut self.bottom, layout)
    }

    /// [`Hud::apply_layout`] on a pair of button screens (`top`, `bottom`): the editor's
    /// preview applies a layout to clones of the HUD's screens.
    pub fn apply_layout_to(
        top: &mut Screen<HudAction>,
        bottom: &mut Screen<HudAction>,
        layout: &crate::mod_layout::ModLayout,
    ) -> crate::mod_layout::ApplyReport {
        use crate::mod_layout::Command;
        type Face = (Arc<ButtonSkins>, bool, Option<String>, (u32, u32));
        let faces: std::collections::HashMap<HudAction, Face> = [&*top, &*bottom]
            .iter()
            .flat_map(|s| s.buttons())
            .map(|b| {
                (
                    b.action,
                    (
                        Arc::clone(&b.skins),
                        b.enabled,
                        b.hint.clone(),
                        (b.rect.w, b.rect.h),
                    ),
                )
            })
            .collect();
        let action_of = |c: Command| {
            Some(match c {
                Command::Options => HudAction::Options,
                Command::Monument => HudAction::Monument,
                Command::Formation => HudAction::Formation,
                Command::Inventory => HudAction::Inventory,
                Command::Avatar => HudAction::Avatar,
            })
        };
        let fixed = Self::LAYOUT_FIXED;
        let mut report = layout.apply(top, action_of, &fixed);
        let bottom_report = layout.apply(bottom, action_of, &fixed);
        report.moved.extend(bottom_report.moved);
        report.rebound.extend(bottom_report.rebound);
        // Unknown only when neither half holds the control; refused is the same in both.
        report.unknown.retain(|n| bottom_report.unknown.contains(n));
        for screen in [top, bottom] {
            for name in &report.rebound {
                let Some(control) = layout.controls.iter().find(|(n, _)| n == name) else {
                    continue;
                };
                let Some(button) = screen.button_mut(name) else {
                    continue;
                };
                if let Some((skins, enabled, hint, (w, h))) = faces.get(&button.action) {
                    button.skins = Arc::clone(skins);
                    button.enabled = *enabled;
                    button.hint = hint.clone();
                    if control.1.w.is_none() {
                        button.rect.w = *w;
                    }
                    if control.1.h.is_none() {
                        button.rect.h = *h;
                    }
                }
            }
        }
        report
    }

    /// The two screens that hold the HUD's buttons (the top bar's, the bottom panel's), for the
    /// editor's preview.
    pub fn button_screens(&self) -> [&Screen<HudAction>; 2] {
        [&self.top, &self.bottom]
    }
    /// The global build menu button is shown while the player has a worker (ours; UI-01-52).
    pub fn build_button_shown(&self) -> bool {
        self.global_build && self.worker_slots.iter().any(Option::is_some)
    }

    /// Turn the global build menu button on or off (the options row, UI-01-67 D13).
    pub fn set_global_build(&mut self, on: bool) {
        self.global_build = on;
    }

    /// Whether the global build menu button is offered (the row `GlobalBuildMenu`).
    pub fn global_build(&self) -> bool {
        self.global_build
    }

    /// The worker slot the global build button hangs under: the **rightmost occupied** slot, so
    /// it sits below the primary race's worker icon (the row fills from the right; the human race
    /// is slot 5, UI-01-52). Falls back to the last slot when none is occupied (then the button
    /// is hidden anyway).
    fn build_slot(&self) -> usize {
        (0..WORKER_SLOTS)
            .rev()
            .find(|i| self.worker_slots.get(*i).is_some_and(Option::is_some))
            .unwrap_or(WORKER_SLOTS - 1)
    }

    /// The live rectangle of the global build menu button, under the occupied worker slot.
    pub fn build_button_area(&self) -> Area {
        build_button(self.build_slot())
    }

    /// Whether the primary button is held down on the global build menu button (its pressed face).
    pub fn build_down(&self) -> bool {
        self.build_down
    }

    /// Whether the global build menu button is under a canvas position.
    pub fn build_at(&self, x: i32, y: i32) -> bool {
        self.build_button_shown() && inside(self.build_button_area(), x, y)
    }

    /// The minimap's picture, when there is one.
    pub fn minimap(&self) -> Option<&MinimapView> {
        self.minimap.as_ref()
    }

    /// Whether the minimap is shown.
    pub fn has_minimap(&self) -> bool {
        self.minimap.is_some()
    }

    /// The box the minimap's view mark covers for `mark`, in surface pixels (perf-r48): measured
    /// in the same rectangle [`Hud::draw_minimap_dynamic`] draws the mark in
    /// ([`Hud::window_px`]`(FrameWindow::Minimap, scale)`), so a repaint clipped to it erases the
    /// old mark and draws the new one exactly. `None` when there is no minimap or the camera has
    /// no heading (it looks straight down).
    pub fn minimap_mark_box(&self, scale: UiScale, mark: CameraMark) -> Option<Rect> {
        let minimap = self.minimap.as_ref()?;
        let (x, y, w, h) = self.window_px(FrameWindow::Minimap, scale);
        minimap.view_mark_box(Rect::new(x, y, w, h), mark)
    }

    /// The HUD's kept small pictures, for what is painted with it (the RTS panel, the build
    /// menu).
    pub fn small_pictures(&self) -> &crate::skin::SkinCache {
        &self.small
    }

    /// The window is this big: small pictures sampled for another size are let go.
    pub fn fit_small_pictures(&mut self, window: (u32, u32)) {
        if self.small_for != window {
            self.small.clear();
            self.small_for = window;
        }
    }

    /// Let go of the small pictures: their art has changed.
    pub fn forget_small_pictures(&self) {
        self.small.clear();
    }

    /// Read these icons now, for the bars to list later without reading anything
    /// (PERF-01-R27-perf207-6).
    pub fn prepare_spell_icons<'a>(
        &mut self,
        loader: &mut AssetLoader,
        meshes: impl IntoIterator<Item = &'a str>,
    ) {
        for mesh in meshes {
            let _ = self.spell_store.whole(loader, mesh);
        }
    }

    /// Let go of the icons read so far: their art has changed (another language, mod set or
    /// source). The bars keep what they show until they are listed again.
    pub fn forget_spell_icons(&mut self) {
        self.spell_store.clear();
    }

    /// Put spell icons on the command row: `meshes[i]` is the icon mesh of slot `i` (a slot with
    /// an icon is enabled).
    pub fn set_spell_icons(&mut self, loader: &mut AssetLoader, meshes: &[Option<String>]) {
        let store = &mut self.spell_store;
        self.spell_art_rev = self.spell_art_rev.wrapping_add(1);
        self.spell_icons = (0..COMMAND_COUNT)
            .map(|i| {
                meshes
                    .get(i)
                    .and_then(|m| m.as_deref())
                    // No colour key: the rounded mask `ui_btn_alpha_actionspell` cuts the
                    // picture to its shape (UI-01-76). A key here also removed the icon's own
                    // near-black texels that touch the edge, which read as cut-outs (round 41).
                    .and_then(|m| store.whole(loader, m))
            })
            .collect();
        // A slot that holds a spell answers clicks (the cast tool, INPUT-01-08); an empty one
        // stays disabled.
        for i in 0..COMMAND_COUNT {
            let filled = meshes.get(i).is_some_and(Option::is_some);
            let slot = u8::try_from(i).unwrap_or(u8::MAX);
            self.bottom
                .set_enabled_where(|a| *a == HudAction::Command(slot), filled);
        }
    }

    /// Put the portrait's status icons (UI-01-81): the spell lines' icon meshes, keyed by line id.
    /// `None` meshes are skipped. Called once, when the install's spell catalogue is known.
    pub fn set_line_icons(&mut self, loader: &mut AssetLoader, icons: &[(u16, String)]) {
        self.line_icons = icons
            .iter()
            .filter(|(_, m)| !m.is_empty())
            .filter_map(|(line, m)| Skin::load(loader, m).ok().map(|s| (*line, s.cropped())))
            .collect();
    }

    /// Put what each command slot shows now: whether its spell may be chosen, the recast left
    /// and the unmet conditions (the tooltip's red lines). Called every frame; a slot past the
    /// end keeps its icon's state (an empty slot stays disabled).
    pub fn set_spell_states(&mut self, states: &[SpellSlotState]) {
        for i in 0..COMMAND_COUNT {
            let filled = self.spell_icons.get(i).is_some_and(Option::is_some);
            let enabled = states.get(i).map_or(filled, |s| s.enabled);
            let slot = u8::try_from(i).unwrap_or(u8::MAX);
            self.bottom
                .set_enabled_where(|a| *a == HudAction::Command(slot), enabled);
        }
        self.spell_states = (0..COMMAND_COUNT).map(|i| states.get(i).cloned()).collect();
    }

    /// What each command slot's picture depends on: whether it holds an icon, whether it may be
    /// clicked and the recast left. A change of one slot repaints that slot alone; an unchanged
    /// key repaints nothing.
    pub fn spell_slot_keys(&self) -> [u64; COMMAND_COUNT] {
        use std::hash::{Hash, Hasher};
        std::array::from_fn(|i| {
            let icon = self.spell_icons.get(i).is_some_and(Option::is_some);
            let state = self.spell_states.get(i).and_then(Option::as_ref);
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (icon, state.map(|s| (s.enabled, s.cooldown))).hash(&mut h);
            h.finish()
        })
    }

    /// Counts the loads of the command row's icon art (`ZoneKeys`).
    pub fn spell_art_rev(&self) -> u64 {
        self.spell_art_rev
    }

    /// Put the hero's actions on the quick spell bar's avatar column: `meshes[i]` is the picture
    /// of row `i` (an empty row draws nothing), `tips[i]` its tooltip. A row with a picture is
    /// clickable (a click casts/uses the action it shows, `CUiMain_vt207` 0x009EBA10).
    pub fn set_quick_spells(
        &mut self,
        loader: &mut AssetLoader,
        meshes: &[Option<String>],
        tips: &[Option<Tip>],
    ) {
        let store = &mut self.spell_store;
        self.quick_icons = (0..QUICK_SPELL_ROWS)
            .map(|i| {
                meshes
                    .get(i)
                    .and_then(|m| m.as_deref())
                    .and_then(|m| store.cut(loader, m))
            })
            .collect();
        self.quick_enabled = (0..QUICK_SPELL_ROWS)
            .map(|i| self.quick_icons.get(i).is_some_and(Option::is_some))
            .collect();
        self.quick_tips.clear();
        for i in 0..QUICK_SPELL_ROWS {
            if let Some(tip) = tips.get(i).cloned().flatten() {
                self.quick_tips
                    .insert(u8::try_from(i).unwrap_or(u8::MAX), tip);
            }
        }
    }

    /// Set how far each quick-bar cell's target lies outside its spell's range (`reach[column][row]`,
    /// `None` for a cell the engine paints plain). Returns whether anything changed.
    pub fn set_quick_reach(&mut self, reach: [Vec<Option<u16>>; QUICK_SPELL_COLUMNS]) -> bool {
        if self.quick_reach == reach {
            return false;
        }
        self.quick_reach = reach;
        true
    }

    /// The distance outside the spell's range each cell of quick-bar column `column` carries.
    pub fn quick_reach(&self, column: usize) -> &[Option<u16>] {
        self.quick_reach.get(column).map_or(&[], Vec::as_slice)
    }

    /// Set whether each quick-bar cell's target cell is in the caster's sight (the entry test's
    /// `0x100000`, QUICKSPELL-01-02b): `None` for a cell that casts no look. Returns whether
    /// anything changed.
    pub fn set_quick_sight(&mut self, sight: [Vec<Option<bool>>; QUICK_SPELL_COLUMNS]) -> bool {
        if self.quick_sight == sight {
            return false;
        }
        self.quick_sight = sight;
        true
    }

    /// Whether each quick-bar cell's target cell is in sight (see [`Hud::set_quick_sight`]).
    pub fn quick_sight(&self, column: usize) -> &[Option<bool>] {
        self.quick_sight.get(column).map_or(&[], Vec::as_slice)
    }

    /// Whether the avatar is steered in the shoulder view. Returns whether it changed.
    pub fn set_quick_direct(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.quick_direct, on) != on
    }

    /// Set the attack cell of each quick-bar column. Returns whether anything changed.
    pub fn set_quick_attack(&mut self, attack: [Option<QuickAttack>; QUICK_SPELL_COLUMNS]) -> bool {
        std::mem::replace(&mut self.quick_attack, attack) != attack
    }

    /// The attack cell of quick-bar column `column`.
    pub fn quick_attack(&self, column: usize) -> Option<QuickAttack> {
        self.quick_attack.get(column).copied().flatten()
    }

    /// Whether the shoulder view blocks cell `(column, row)`: the avatar's, its target out of
    /// range or out of sight.
    fn quick_direct_blocks(&self, column: usize, row: usize) -> bool {
        let far = match self.quick_attack(column).filter(|a| a.row == row) {
            Some(a) => a.excess > 0,
            None => self
                .quick_reach(column)
                .get(row)
                .copied()
                .flatten()
                .is_some_and(|e| e > 0),
        };
        let unseen = self.quick_sight(column).get(row).copied().flatten() == Some(false);
        self.quick_direct && column == 0 && (far || unseen)
    }

    /// Whether the attack cell of `column` takes a click.
    pub fn quick_attack_ready(&self, column: usize) -> bool {
        self.quick_attack(column)
            .is_some_and(|a| a.ready && !self.quick_direct_blocks(column, a.row))
    }

    /// The tooltip of the attack cell of `column`: the original's text for its state under the
    /// action's name (UI string 0x11C8).
    fn quick_attack_tip(&self, column: usize, attack: QuickAttack) -> Tip {
        let seen = self
            .quick_sight(column)
            .get(attack.row)
            .copied()
            .flatten()
            .unwrap_or(true);
        let name = self.strings.get(0x11C8);
        match attack
            .tip_id(column == 0, self.quick_direct, seen)
            .and_then(|id| self.strings.ext_tooltip(id))
        {
            Some(("", body)) => Tip::new(name, body),
            Some((title, body)) => Tip::new(title, body),
            None => Tip::new(name, ""),
        }
    }

    /// Set what the command strip shows.
    pub fn set_strip_state(&mut self, state: crate::cmdstrip::StripState) {
        self.strip_state = state;
    }

    /// Show or hide the command strip (the options row `UserInterface/CommandBar`, ours). Hidden,
    /// it is neither drawn nor hit; its keys still work.
    pub fn set_command_bar(&mut self, on: bool) {
        self.command_bar = on;
    }

    /// Whether the command strip is offered (the options row `UserInterface/CommandBar`).
    pub fn command_bar(&self) -> bool {
        self.command_bar
    }

    /// The strip button under a canvas position, while the strip is shown.
    pub fn strip_mode_at(&self, x: i32, y: i32) -> Option<crate::cmdstrip::CommandMode> {
        if self.dialog || !self.command_bar || !self.strip_state.visible {
            return None;
        }
        crate::cmdstrip::strip_at(x, y)
    }

    /// Fill hero column `column` (1..=5) of the quick bar: `meshes[r]` is row `r`'s picture,
    /// `tips[r]` its tooltip (`0x009DF300` copies the hero place's three memory entries).
    pub fn set_quick_hero_column(
        &mut self,
        loader: &mut AssetLoader,
        column: usize,
        meshes: &[Option<String>],
        tips: &[Option<Tip>],
    ) {
        let store = &mut self.spell_store;
        let Some(slot) = column
            .checked_sub(1)
            .and_then(|c| self.quick_hero_icons.get_mut(c))
        else {
            return;
        };
        *slot = meshes
            .iter()
            .take(QUICK_SPELL_ROWS)
            .map(|m| m.as_deref().and_then(|m| store.cut(loader, m)))
            .collect();
        self.quick_hero_tips.retain(|(c, _), _| *c != column);
        for (r, tip) in tips.iter().enumerate() {
            if let Some(tip) = tip {
                self.quick_hero_tips.insert((column, r), tip.clone());
            }
        }
    }

    /// The hero-column cell under a canvas position, as `(column, row)`.
    pub fn quick_hero_cell_at(&self, x: i32, y: i32) -> Option<(usize, usize)> {
        if self.dialog {
            return None;
        }
        for (c, icons) in self.quick_hero_icons.iter().enumerate() {
            for (r, icon) in icons.iter().enumerate() {
                if icon.is_some() && inside(quick_spell_cell(c + 1, r), x, y) {
                    return Some((c + 1, r));
                }
            }
        }
        None
    }

    /// Empty the bottom spell row: the command row's icons and states, the quick spell bar and
    /// their tooltips. The bottom row belongs to the **selected** figure (`CUiMain`'s QS-sub
    /// update 0x009E3550 builds the lists only for a single selected figure), so a selection that
    /// does not hold the avatar shows nothing rather than the avatar's spells (the owner's
    /// round-36 finding: an unselected avatar's spells stayed on the bar and a click on one was
    /// refused with an error line).
    pub fn clear_spells(&mut self) {
        self.spell_art_rev = self.spell_art_rev.wrapping_add(1);
        self.spell_icons = vec![None; COMMAND_COUNT];
        self.spell_states = vec![None; COMMAND_COUNT];
        self.quick_icons = vec![None; QUICK_SPELL_ROWS];
        self.quick_enabled = vec![false; QUICK_SPELL_ROWS];
        self.quick_tips.clear();
        self.quick_hero_icons = vec![Vec::new(); QUICK_SPELL_COLUMNS - 1];
        self.quick_hero_tips.clear();
        self.quick_reach = Default::default();
        self.quick_sight = Default::default();
        self.quick_attack = Default::default();
        for i in 0..COMMAND_COUNT {
            let slot = u8::try_from(i).unwrap_or(u8::MAX);
            self.tips.remove(&HudAction::Command(slot));
            self.bottom
                .set_enabled_where(|a| *a == HudAction::Command(slot), false);
        }
    }

    /// How many cells the quick bar's avatar column fills (the probe and tests read it).
    pub fn quick_spell_count(&self) -> usize {
        self.quick_icons.iter().filter(|i| i.is_some()).count()
    }

    /// How many cells quick-bar column `column` (0 the avatar's, 1..=5 the hero places') lists
    /// now: the rows a hotkey may press (the shown list closes up under a target filter).
    pub fn quick_column_count(&self, column: usize) -> usize {
        if column == 0 {
            return self.quick_spell_count();
        }
        column
            .checked_sub(1)
            .and_then(|c| self.quick_hero_icons.get(c))
            .map_or(0, |icons| icons.iter().filter(|i| i.is_some()).count())
    }

    /// The quick spell cells that carry a spell (the avatar's column and the five heroes'), in
    /// canvas pixels: what a dialog takes away and gives back, and nothing of the bar's empty
    /// rows (O5-43).
    pub fn quick_drawn_cells(&self) -> Vec<Area> {
        let mut out = Vec::new();
        for (row, icon) in self.quick_icons.iter().enumerate() {
            if icon.is_some() {
                out.push(quick_spell_cell(0, row));
            }
        }
        for (column, icons) in self.quick_hero_icons.iter().enumerate() {
            for (row, icon) in icons.iter().enumerate() {
                if icon.is_some() {
                    out.push(quick_spell_cell(column + 1, row));
                }
            }
        }
        out
    }

    /// The quick spell row under a canvas position in the avatar's column, when the cell holds an
    /// action (`CUiMain`'s `btQSSub<r>:0`).
    pub fn quick_spell_at(&self, x: i32, y: i32) -> Option<u8> {
        // The bar is not drawn while a dialog is open, so it takes no click either.
        if self.dialog {
            return None;
        }
        (0..QUICK_SPELL_ROWS)
            .find(|i| {
                self.quick_enabled.get(*i).copied().unwrap_or(false)
                    && inside(quick_spell_cell(0, *i), x, y)
            })
            .map(|i| u8::try_from(i).unwrap_or(u8::MAX))
    }

    /// Put the spell tooltips on the command row: `tips[i]` is slot `i`'s.
    pub fn set_spell_tips(&mut self, tips: &[Option<Tip>]) {
        for i in 0..COMMAND_COUNT {
            let action = HudAction::Command(u8::try_from(i).unwrap_or(u8::MAX));
            match tips.get(i).cloned().flatten() {
                Some(t) => {
                    self.tips.insert(action, t);
                }
                None => {
                    self.tips.remove(&action);
                }
            }
        }
    }

    /// The spell tooltip of command slot `slot` (the tests read it).
    pub fn spell_tip(&self, slot: u8) -> Option<&Tip> {
        self.tips.get(&HudAction::Command(slot))
    }

    /// Mark the command slot whose spell the cast tool holds (`None`: no tool armed).
    pub fn set_armed(&mut self, slot: Option<u8>) {
        self.armed = slot;
    }

    pub fn armed(&self) -> Option<u8> {
        self.armed
    }

    /// What the formation button shows for the selection now.
    pub fn set_formation(&mut self, formation: FormationUi) {
        self.formation = formation;
    }

    pub fn formation(&self) -> FormationUi {
        self.formation
    }

    /// The tooltip of the one formation button while a formation is selected: the current kind
    /// (the circle, the half circle and the two rows have UI names and extended tooltips) and the
    /// click's rule.
    fn formation_tip(&self, kind: u8) -> Tip {
        let (title_id, ext_id) = formation_strings(kind);
        let name = |kind: u8| {
            let (id, _) = formation_strings(kind);
            id.and_then(|id| self.strings.resolve(id))
                .map_or_else(|| formation_fallback_name(kind).to_string(), str::to_string)
        };
        let next = next_formation_kind(kind);
        let body = match ext_id.and_then(|id| self.strings.ext_tooltip(id)) {
            Some((_, b)) if !b.is_empty() => {
                format!("{b} Click: the {}", name(next).to_lowercase())
            }
            _ => format!("Click: the {}", name(next).to_lowercase()),
        };
        let title = title_id
            .and_then(|id| self.strings.resolve(id))
            .map_or_else(|| formation_fallback_name(kind).to_string(), str::to_string);
        Tip::new(title, body)
    }

    /// Whether the canvas point is on the formation button (the right click that dissolves,
    /// FORMATION-01-10): the button where it stands now, a mod's layout or document included.
    pub fn formation_button_at(&self, x: i32, y: i32) -> bool {
        self.formation != FormationUi::Hidden && self.bottom_button_at(HudAction::Formation, x, y)
    }

    /// Whether the canvas point is on the monument button (the right click that centres the view on
    /// the monuments one after another, UI-01-276).
    pub fn monument_button_at(&self, x: i32, y: i32) -> bool {
        self.bottom_button_at(HudAction::Monument, x, y)
    }

    /// Whether the canvas point is on the bottom panel's button of `action`, where it stands now
    /// (a mod's layout or document included).
    fn bottom_button_at(&self, action: HudAction, x: i32, y: i32) -> bool {
        if self.mod_ui_replaces_hud() {
            return self.mod_ui_host_action(x, y) == Some(action);
        }
        self.bottom
            .buttons()
            .any(|b| b.action == action && inside((b.rect.x, b.rect.y, b.rect.w, b.rect.h), x, y))
    }

    /// The words and tooltip texts the HUD was built with.
    pub fn strings(&self) -> &UiStrings {
        &self.strings
    }

    /// The `ExtendedTooltips` option (`UI-01-44`): off shows only the short hints of the tooltips.
    pub fn set_extended_tooltips(&mut self, on: bool) {
        self.strings.set_extended_tooltips(on);
        // The tips built at start from the strings (the command tips, the minimap's) are rebuilt.
        // The spells' own texts come from the game data ([`Hud::set_spell_tips`]) and are listed
        // only when the bar changes: they stay (UI-01-44).
        let mut tips = small_tips(&self.strings);
        tips.extend(
            std::mem::take(&mut self.tips)
                .into_iter()
                .filter(|(action, _)| matches!(action, HudAction::Command(_))),
        );
        self.tips = tips;
        self.minimap_tip = self
            .strings
            .ext_tooltip(MINIMAP_TIP)
            .map(|(h, b)| Tip::new(h, b));
    }

    /// Read every caption and tooltip the HUD was built with again from `strings` (the text
    /// language changed while the game runs, ours, LANG-01): the Menu caption, the short hints of
    /// the small buttons, the command tips and the minimap's. The `ExtendedTooltips` option is
    /// kept. The spell tips come from game data: the caller sets them again
    /// ([`Hud::set_spell_tips`], [`Hud::set_quick_spell_tips`]).
    pub fn set_strings(&mut self, strings: &UiStrings) {
        let extended = self.strings.extended_tooltips();
        self.strings = strings.clone();
        self.strings.set_extended_tooltips(extended);
        let hints = [
            ("Monument", SMALL_BUTTON_HINTS[0]),
            ("Formation", SMALL_BUTTON_HINTS[1]),
            ("Inventory", SMALL_BUTTON_HINTS[2]),
        ];
        for (name, id) in hints {
            for screen in [&mut self.top, &mut self.bottom] {
                if let Some(b) = screen.button_mut(name) {
                    b.hint = self.strings.resolve(id).map(str::to_string);
                }
            }
        }
        if let Some(b) = self.top.button_mut("Options") {
            b.caption = self
                .strings
                .resolve(MENU_STRING)
                .unwrap_or("Menu")
                .to_string();
        }
        self.tips = small_tips(&self.strings);
        self.minimap_tip = self
            .strings
            .ext_tooltip(MINIMAP_TIP)
            .map(|(h, b)| Tip::new(h, b));
    }

    /// Replace the tooltips of the quick spell bar's avatar column, keeping its icons.
    pub fn set_quick_spell_tips(&mut self, tips: &[Option<Tip>]) {
        self.quick_tips.clear();
        for i in 0..QUICK_SPELL_ROWS {
            if let Some(tip) = tips.get(i).cloned().flatten() {
                self.quick_tips
                    .insert(u8::try_from(i).unwrap_or(u8::MAX), tip);
            }
        }
    }

    /// The tooltip of what is under the pointer: a bar, a resource, the clock, the portraits, a
    /// control of the HUD, or the minimap (`UI-01-44`, sources in [`crate::tipdata`]).
    pub fn hover_tip(&self, at: (i32, i32), state: &HudState) -> Option<Tip> {
        // A replacing document has no tooltips of its own yet: the original's hover would name
        // controls that are not drawn.
        if self.mod_ui_replaces_hud() {
            return self.mod_ui_tip(at, state);
        }
        let word = |id: u16, fallback: &str| {
            self.strings
                .resolve(id)
                .map_or_else(|| fallback.to_string(), str::to_string)
        };
        let ext = |id: u16| self.strings.ext_tooltip(id).map_or("", |(_, b)| b);
        let on = |a: Area, by: i32| {
            let (x, y, w, h) = a;
            inside(
                (x - by, y - by, w + 2 * by as u32, h + 2 * by as u32),
                at.0,
                at.1,
            )
        };
        let bar = |label: u16, name: &str, (cur, max): (i32, i32), ext_id: u16| {
            Tip::new(format!("{}: {cur}/{max}", word(label, name)), ext(ext_id))
        };
        // The thin bars lie on the portraits: they answer first. Each portrait's tooltip names
        // that portrait's values: the avatar's own over the avatar, the selection's in the
        // detail view.
        for (life, mana, values) in [
            (
                AVATAR_LIFE,
                AVATAR_MANA,
                (state.avatar_life, state.avatar_mana),
            ),
            (DETAIL_LIFE, DETAIL_MANA, (state.life, state.mana)),
        ] {
            if on(life, 2) && at.1 < mana.1 {
                return Some(bar(0x1137, "Life", values.0, tipdata::hud::LIFE));
            }
            if on(mana, 2) && at.1 >= mana.1 {
                return Some(bar(0x1138, "Mana", values.1, tipdata::hud::MANA));
            }
        }
        if let Some(mode) = self.strip_mode_at(at.0, at.1) {
            return Some(crate::cmdstrip::strip_tip(mode, self.strip_state));
        }
        if let Some(i) = (!self.dialog)
            .then(|| (0..CONTROL_GROUPS).find(|i| inside(control_group_define(*i), at.0, at.1)))
            .flatten()
        {
            let occupied = self.control_groups.get(i).is_some_and(Option::is_some);
            let active = self.control_group_active.get(i).copied().unwrap_or(false);
            let id = tipdata::hud::group_tab(state.nothing_selected, occupied, occupied && active);
            if let Some((title, body)) = self.strings.ext_tooltip(id) {
                return Some(Tip::new(title, body));
            }
        }
        if let Some(row) = self.quick_spell_at(at.0, at.1) {
            if let Some(a) = self.quick_attack(0).filter(|a| a.row == usize::from(row)) {
                return Some(self.quick_attack_tip(0, a));
            }
            return self.quick_tips.get(&row).cloned();
        }
        if let Some(cell) = self.quick_hero_cell_at(at.0, at.1) {
            if let Some(a) = self.quick_attack(cell.0).filter(|a| a.row == cell.1) {
                return Some(self.quick_attack_tip(cell.0, a));
            }
            return self.quick_hero_tips.get(&cell).cloned();
        }
        if let Some(race) = self.worker_at(at.0, at.1) {
            let count = self
                .worker_slots
                .iter()
                .flatten()
                .find(|s| s.race == race)
                .map_or(0, |s| s.available);
            let title = word(0x198E, "Worker");
            return Some(Tip::new(format!("{title}: {count}"), ext(WORKER_TIP)));
        }
        if let Some(i) = (!self.dialog)
            .then(|| {
                (0..CONTROL_GROUPS).find(|i| {
                    inside(control_group_button(*i), at.0, at.1)
                        && self.control_groups.get(*i).is_some_and(Option::is_some)
                })
            })
            .flatten()
        {
            if let Some(tip) = self.strings.ext_tip(tipdata::hud::GROUP) {
                // The slot's number is ours: the table's text has no title.
                let title = if tip.title.is_empty() {
                    (i + 1).to_string()
                } else {
                    tip.title.clone()
                };
                return Some(Tip::new(title, tip.body));
            }
        }
        if self.build_at(at.0, at.1) {
            return Some(Tip::new("Build", "Every plan your boards hold"));
        }
        if let Some(b) = self
            .hero_button_at(at.0, at.1)
            .and_then(|i| self.hero_buttons.get(i))
            .and_then(Option::as_ref)
        {
            let facts = HudState {
                life: b.life,
                mana: b.mana,
                name: b.name.clone(),
                level: b.level,
                ..HudState::default()
            };
            return Some(self.symbol_tip(tipdata::hud::HERO, &facts));
        }
        let action = self
            .top
            .hover_action()
            .or_else(|| (!self.dialog).then(|| self.bottom.hover_action()).flatten());
        match action {
            Some(HudAction::Options) => {
                return Some(Tip::new(
                    word(MENU_STRING, "Menu"),
                    ext(tipdata::hud::OPTIONS),
                ));
            }
            Some(HudAction::Avatar) => {
                return Some(self.symbol_tip(tipdata::hud::AVATAR, state));
            }
            Some(HudAction::BuildMenu) => {
                return Some(Tip::new("Build", "Every plan your boards hold"));
            }
            Some(HudAction::WorkerRace(_))
            | Some(HudAction::BuildPick(_))
            | Some(HudAction::BuildRace(_)) => return None,
            Some(HudAction::Command(slot)) => {
                // A slot whose condition is not met keeps its tooltip; the missing requirement
                // is added as a red line (UI-01-06, the owner's rule).
                let mut tip = self
                    .tips
                    .get(&HudAction::Command(slot))
                    .cloned()
                    .unwrap_or_default();
                if let Some(state) = self
                    .spell_states
                    .get(usize::from(slot))
                    .and_then(Option::as_ref)
                {
                    tip.alerts = state.alerts.clone();
                }
                return (!tip.is_empty()).then_some(tip);
            }
            Some(HudAction::Formation) => {
                // The engine's rebuild of the action bar (`0x009EE770`) sets the formation
                // control's extended tooltip by its own state: `0xA2` while no formation page
                // is up, `0xB7` while one is (the longer text of the two rows of chunk 2059).
                return Some(match self.formation {
                    FormationUi::Active(kind) => {
                        let mut tip = self.formation_tip(kind);
                        if let Some((_, body)) = self.strings.ext_tooltip(0xB7) {
                            if !body.is_empty() {
                                tip.body = body.to_string();
                            }
                        }
                        // Ours (FORMATION-01-10).
                        if self.strings.extended_tooltips() {
                            let line = crate::own_text::tr("Right click: dissolve the formation.");
                            tip.body = format!("{} {line}", tip.body).trim_start().to_string();
                        }
                        tip
                    }
                    _ => self
                        .tips
                        .get(&HudAction::Formation)
                        .cloned()
                        .unwrap_or_else(|| Tip::new("Formation", "Click: make a formation")),
                });
            }
            Some(a) => return self.tips.get(&a).cloned(),
            None => {}
        }
        if self.dialog {
            return None;
        }
        for (i, x) in RESOURCE_ICON_X.iter().enumerate() {
            let right = RESOURCE_LABEL_RIGHT.get(i).copied().unwrap_or(*x);
            let area = (*x - 4, 0, u32::try_from(right - *x + 4).unwrap_or(0), 24);
            if on(area, 0) {
                let name = tipdata::hud::RESOURCES.get(i).map_or("", |id| ext(*id));
                let amount = state.resources.get(i).copied().unwrap_or(0);
                let dark = state.resources_dark.map(|d| d.get(i).copied().unwrap_or(0));
                return Some(Tip::new(
                    format!("{name}: {}", resource_text(amount, dark)),
                    "",
                ));
            }
        }
        if on(CLOCK, 0) {
            let minutes = u32::from(state.day_fraction) * 24 * 60 / 65536;
            return Some(Tip::new(
                format!("{:02}:{:02}", minutes / 60, minutes % 60),
                ext(tipdata::hud::CLOCK),
            ));
        }
        if on((XP_FRAME.0, XP_FRAME.1, 173, 18), 0) {
            let body = match state.xp {
                Some((done, span)) => format!(
                    "{}
{done} / {span}",
                    ext(tipdata::hud::XP)
                ),
                None => ext(tipdata::hud::XP).to_string(),
            };
            let title = format!("{} {}", word(0x1149, "Level"), state.level);
            return Some(Tip::new(title, body));
        }
        if on(DETAIL_WINDOW, 0) && !self.detail_object {
            if let Some(harmful) = self.status_side_at(state, at) {
                if let Some(id) = tipdata::hud::STATUS.get(usize::from(harmful)).copied() {
                    if let Some(tip) = self.strings.ext_tip(id) {
                        return Some(tip);
                    }
                }
            }
            return Some(self.figure_tip(state));
        }
        if self.minimap.is_some() && on(MINIMAP_HOLDER, 0) {
            return self.minimap_tip.clone();
        }
        None
    }

    /// The tooltip of a symbol of the quick-select row: what its clicks do (0x009E5730), then
    /// our lines about the figure ([`Hud::figure_tip`]).
    fn symbol_tip(&self, id: u16, state: &HudState) -> Tip {
        let mut tip = self.figure_tip(state);
        let text = self.strings.ext_tooltip(id).map_or("", |(_, b)| b);
        if !text.is_empty() {
            tip.body = format!("{text}\n{}", tip.body);
        }
        tip
    }

    /// The tooltip of the selected figure: name and level, life, mana and its weapon
    /// (`Screenshots/avatartooltip_original.png`).
    pub fn figure_tip(&self, state: &HudState) -> Tip {
        let word = |id: u16, fallback: &str| {
            self.strings
                .resolve(id)
                .map_or_else(|| fallback.to_string(), str::to_string)
        };
        if state.tip_facts == TipFacts::NameOnly {
            return Tip::new(state.name.clone(), "");
        }
        // The second row is the mana.
        let body = self
            .figure_stat_rows(state)
            .into_iter()
            .enumerate()
            .filter(|(i, _)| *i != 1 || state.tip_facts == TipFacts::Own)
            .map(|(_, row)| row)
            .map(|(label, value)| format!("{label} {value}"))
            .collect::<Vec<_>>()
            .join("\n");
        Tip::new(
            format!("{} ({} {})", state.name, word(0x1149, "Level"), state.level),
            body,
        )
    }

    /// The stats block of [`Hud::figure_tip`] as rows of a label (as drawn: `Life:`, `Damage`)
    /// and its value: life, mana and one row per weapon. The plan tooltip (O3-4, ours) takes the
    /// same rows for the unit a plan makes, so the numbers have one source.
    pub fn figure_stat_rows(&self, state: &HudState) -> Vec<(String, String)> {
        let word = |id: u16, fallback: &str| {
            self.strings
                .resolve(id)
                .map_or_else(|| fallback.to_string(), str::to_string)
        };
        let mut rows = vec![
            (
                format!("{}:", word(0x1137, "Life")),
                format!("{}/{}", state.life.0, state.life.1),
            ),
            (
                format!("{}:", word(0x1138, "Mana")),
                format!("{}/{}", state.mana.0, state.mana.1),
            ),
        ];
        for a in state.attacks.iter().filter(|a| a.max > 0) {
            let every = word(0x12c3, "every %.1fs");
            let secs = f64::from(a.cycle_ticks.max(1)) / 10.0;
            let every = every.replace("%.1f", &format!("{secs:.1}"));
            let damage = if a.min == a.max {
                a.max.to_string()
            } else {
                format!("{}-{}", a.min, a.max)
            };
            let range = if a.range_min == a.range_max || a.range_min == 0 {
                a.range_max.to_string()
            } else {
                format!("{}-{}", a.range_min, a.range_max)
            };
            let hand = a
                .label
                .map(|id| {
                    let fallback = if id == 0x12c0 {
                        "Left Hand"
                    } else {
                        "Right Hand"
                    };
                    format!("{}: ", word(id, fallback))
                })
                .unwrap_or_default();
            rows.push((
                format!("{hand}{}", word(0x11b3, "Damage")),
                format!("{damage} {every}, {} {range}", word(0x11b4, "Range")),
            ));
        }
        rows
    }

    /// Switch the bottom panel to the dialog art (and hide its buttons), or back.
    pub fn set_dialog(&mut self, on: bool) {
        self.dialog = on;
    }

    pub fn dialog_mode(&self) -> bool {
        self.dialog
    }

    /// What the pointer changes in the controls' picture: the hovered and pressed button of the
    /// top bar and of the bottom panel.
    pub fn interaction(&self) -> [Option<usize>; 5] {
        let (th, tp) = self.top.interaction();
        let (bh, bp) = self.bottom.interaction();
        let held = self.press.map(|p| match p {
            TopPress::Hero(i) => 1 + i,
            TopPress::Group(i) => 100 + i,
            TopPress::Worker(i) => 200 + i,
        });
        [
            th,
            tp,
            bh,
            bp,
            held.map(|h| h * 2 + usize::from(self.press_over)),
        ]
    }

    /// The canvas rectangles of the buttons that are hovered or pressed now: where a pointer move
    /// can change the picture (at most the two controls of each bar). No allocation per frame.
    pub fn hot_areas(&self) -> [Option<Area>; 5] {
        let mut out = [None; 5];
        let mut n = 0;
        for (screen, (hover, pressed)) in [
            (&self.top, self.top.interaction()),
            (&self.bottom, self.bottom.interaction()),
        ] {
            for index in [hover, pressed].into_iter().flatten() {
                if let Some(r) = screen.button_rect(index) {
                    if let Some(slot) = out.get_mut(n) {
                        *slot = Some((r.x, r.y, r.w, r.h));
                        n += 1;
                    }
                }
            }
        }
        out[4] = self.press.map(|p| match p {
            TopPress::Hero(i) => hero_slot(i),
            TopPress::Group(i) => control_group_button(i),
            TopPress::Worker(i) => group_slot(i),
        });
        out
    }

    /// Tell the HUD whether the avatar is in the selection: only then does a held avatar button
    /// show the `_selected` frame (0x009E4AA0).
    pub fn set_avatar_selected(&mut self, selected: bool) {
        self.avatar_selected = selected;
    }

    /// The avatar's button while it is held with the pointer over it.
    fn held_avatar(&self) -> Option<Rect> {
        let (hover, pressed) = self.top.interaction();
        let index = pressed.filter(|p| hover == Some(*p))?;
        (self.top.hover_action() == Some(HudAction::Avatar))
            .then(|| self.top.button_rect(index))
            .flatten()
    }

    /// The held avatar button's face, over the widgets.
    fn draw_held_avatar(&self, surface: &mut Surface, scale: UiScale) -> u64 {
        let Some(r) = self.held_avatar() else {
            return 0;
        };
        let face = if self.avatar_selected {
            &self.avatar_faces[1]
        } else {
            &self.avatar_faces[0]
        };
        draw_pressed_face(
            face,
            surface,
            scale,
            (r.x, r.y),
            (
                i32::try_from(r.w).unwrap_or(0),
                i32::try_from(r.h).unwrap_or(0),
            ),
            PRESS_INSET,
        )
    }

    /// The top-bar portrait button under a canvas position that has a pressed face of its own.
    fn top_press_at(&self, x: i32, y: i32) -> Option<TopPress> {
        if let Some(i) = self.hero_button_at(x, y) {
            return Some(TopPress::Hero(i));
        }
        if let Some(i) = (0..CONTROL_GROUPS).find(|i| {
            self.control_groups.get(*i).is_some_and(Option::is_some)
                && inside(control_group_button(*i), x, y)
        }) {
            return Some(TopPress::Group(i));
        }
        (0..WORKER_SLOTS)
            .find(|i| {
                self.worker_slots.get(*i).is_some_and(Option::is_some)
                    && inside(group_slot(*i), x, y)
            })
            .map(TopPress::Worker)
    }

    /// Whether a click at this canvas position belongs to the HUD.
    pub fn blocks_pointer(&self, x: i32, y: i32) -> bool {
        // A mod's UI button is over everything the HUD draws.
        if self.mod_ui_at(x, y) {
            return true;
        }
        // A document that replaces the HUD owns the HUD's clicks: its elements are the HUD.
        if self.mod_ui_replaces_hud() {
            return false;
        }
        if self.build_at(x, y) {
            return true;
        }
        if self.quick_spell_at(x, y).is_some() || self.strip_mode_at(x, y).is_some() {
            return true;
        }
        if (0..WORKER_SLOTS).any(|i| {
            self.worker_slots.get(i).is_some_and(Option::is_some) && inside(group_slot(i), x, y)
        }) {
            return true;
        }
        if self.control_group_at(x, y).is_some() || self.hero_button_at(x, y).is_some() {
            return true;
        }
        // The buttons where they sit now: a mod's layout (`mod_layout`) may have moved them, and
        // then the old place is the world's again.
        let live: Vec<Area> = [&self.top, &self.bottom]
            .iter()
            .flat_map(|s| s.buttons())
            .map(|b| (b.rect.x, b.rect.y, b.rect.w, b.rect.h))
            .collect();
        blocks_pointer_with(&live, x, y, self.dialog)
    }

    /// Whether the HUD control under the pointer is disabled (`UI-01-06`): the disabled
    /// pointer shows over it, the enabled pointer over every other control.
    pub fn hovered_disabled(&self, x: i32, y: i32) -> bool {
        for screen in [&self.top, &self.bottom] {
            if let Some(i) = screen.hit_test(x, y) {
                return screen.state_of(i) == Some(crate::widget::ButtonState::Disabled);
            }
        }
        false
    }

    /// The pointer moved.
    pub fn pointer_move(&mut self, x: i32, y: i32) {
        if let (Some(layer), Some((px, py))) = (&self.mod_ui, self.mod_ui_point(x, y)) {
            if let Some(view) = self.mod_ui_view.get() {
                layer.with(view, None, |compiled| compiled.screen.pointer_move(px, py));
            }
        }
        // A replacing document is the HUD: the original's hover state (and its tooltips) is not
        // updated under it.
        if self.mod_ui_replaces_hud() {
            return;
        }
        if let Some(p) = self.press {
            self.press_over = self.top_press_at(x, y) == Some(p);
        }
        self.top.pointer_move(x, y);
        if self.dialog {
            self.bottom.pointer_move(-1, -1);
        } else {
            self.bottom.pointer_move(x, y);
        }
    }

    /// The mod UI's pointer position for a HUD (canvas) one: the document is compiled in surface
    /// pixels, the HUD receives the 1024x768 canvas position.
    fn mod_ui_point(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        let view = self.mod_ui_view.get()?;
        let scale = UiScale::filling(view.width, view.height);
        Some((scale.x(x), scale.y(y)))
    }

    /// Whether the mod's HUD document draws **instead of** the original HUD (its screen lists
    /// `hud` in `replaces`, which `base: hud` does by default). A running dialog keeps the
    /// original HUD: its dialog box and answers are the engine's.
    pub fn mod_ui_replaces_hud(&self) -> bool {
        !self.dialog
            && self
                .mod_ui
                .as_ref()
                .is_some_and(|layer| layer.screen.replaces.iter().any(|s| s == "hud"))
    }

    /// The active quests' lines a mod UI's quest tracker shows (`source: quest.N`), given by the
    /// app from its quest book.
    pub fn set_mod_quests(&mut self, lines: Vec<String>) {
        self.mod_quests = lines;
    }

    /// The words of the "questbook updated" notice (the app's quest text): while the notice
    /// line is this, a mod UI's tracker shows the update (`quest.update`) and its event feed
    /// stays quiet (`UI-MOD-22`).
    pub fn set_mod_quest_notice(&mut self, words: impl Into<String>) {
        self.mod_quest_notice = words.into();
    }

    /// Whether the global build menu is open (a mod UI's `build.open` mark).
    pub fn set_mod_build_open(&mut self, open: bool) {
        self.mod_build_open = open;
    }

    /// The place (surface pixels) of the mod HUD document's element `name` in the last drawn
    /// frame, for the scenario probe; `None` while the element is hidden.
    pub fn mod_ui_place(&self, name: &str) -> Option<Rect> {
        let layer = self.mod_ui.as_ref()?;
        let cache = layer.compiled.try_borrow().ok()?;
        let (_, compiled) = cache.as_ref()?;
        compiled
            .rects
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, rect)| *rect)
    }

    /// Where a replacing mod UI puts the floating build panel (UI-MOD-23): its `build.panel`
    /// element's right edge, top and height, from surface pixels back to the canvas the panel
    /// is laid out in. `None` without such an element (the panel keeps its own place) or before
    /// the document's first frame.
    pub fn mod_build_place(&self) -> Option<crate::buildmenu::PanelPlace> {
        if !self.mod_ui_replaces_hud() {
            return None;
        }
        let layer = self.mod_ui.as_ref()?;
        let view = self.mod_ui_view.get()?;
        let rect = layer.with(view, None, |compiled| compiled.build_panel)??;
        Some(place_on_canvas(rect, view))
    }

    /// A press on a mod UI button or host element: `true` when one took it (the HUD beneath
    /// must not see it).
    pub fn mod_ui_pointer_down(&mut self, x: i32, y: i32) -> bool {
        let Some(layer) = &self.mod_ui else {
            return false;
        };
        let (Some(view), Some((px, py))) = (self.mod_ui_view.get(), self.mod_ui_point(x, y)) else {
            return false;
        };
        let host = layer.host_at(px, py, self.mod_grid_rows.get());
        let pressed = layer
            .with(view, None, |compiled| {
                let index = compiled.screen.hit_test(px, py);
                compiled.screen.pointer_down(px, py);
                index.and_then(|index| match compiled.screen.widgets().get(index) {
                    Some(crate::widget::Widget::Button(button)) => Some(button.action),
                    _ => None,
                })
            })
            .flatten();
        self.mod_ui_press.set(pressed);
        pressed.is_some() || host
    }

    /// A release on the mod UI: what the clicked button runs.
    pub fn mod_ui_pointer_up(&mut self, x: i32, y: i32) -> Option<crate::mod_ui::Action> {
        let pressed = self.mod_ui_press.take()?;
        let layer = self.mod_ui.as_ref()?;
        let (view, (px, py)) = (self.mod_ui_view.get()?, self.mod_ui_point(x, y)?);
        layer.with(view, None, |compiled| {
            let index = compiled.screen.hit_test(px, py)?;
            let action = match compiled.screen.widgets().get(index) {
                Some(crate::widget::Widget::Button(button)) => button.action,
                _ => return None,
            };
            (action == pressed)
                .then(|| compiled.actions.get(action as usize).cloned())
                .flatten()
        })?
    }

    /// Whether a mod UI button is under a HUD (canvas) position.
    pub fn mod_ui_at(&self, x: i32, y: i32) -> bool {
        let Some((px, py)) = self.mod_ui_point(x, y) else {
            return false;
        };
        self.mod_ui.as_ref().is_some_and(|layer| {
            layer.at(px, py) || layer.host_at(px, py, self.mod_grid_rows.get())
        })
    }

    /// What a click on a host-drawn element (the command row's cells, the portrait, the
    /// minimap) runs, in HUD terms; `None` outside them.
    pub fn mod_ui_host_action(&self, x: i32, y: i32) -> Option<HudAction> {
        let layer = self.mod_ui.as_ref()?;
        let (px, py) = self.mod_ui_point(x, y)?;
        let cache = layer.compiled.try_borrow().ok()?;
        let (_, compiled) = cache.as_ref()?;
        let (ux, uy) = (u32::try_from(px).ok()?, u32::try_from(py).ok()?);
        for special in compiled.specials.iter().rev() {
            if !special.rect.contains(ux, uy) {
                continue;
            }
            match special.kind {
                crate::mod_ui::Kind::ActionGrid => {
                    let Some((column, row)) =
                        grid_hit_rows(special.rect, self.mod_grid_rows.get(), px, py)
                    else {
                        continue;
                    };
                    let slot = u8::try_from(column).unwrap_or(u8::MAX);
                    return Some(if row == 0 {
                        HudAction::Command(slot)
                    } else {
                        HudAction::QuickSpell(slot)
                    });
                }
                // A multi-selection cell is the portrait panel's click ([`Hud::mod_ui_multi_at`]).
                crate::mod_ui::Kind::Portrait
                    if special
                        .source
                        .as_deref()
                        .is_some_and(|s| s.starts_with("portrait.multi.")) =>
                {
                    return None;
                }
                // A party card's face is its hero's quick-select button (`HeroSlot`), the
                // selection's portrait the avatar button.
                crate::mod_ui::Kind::Portrait => {
                    let hero = special
                        .source
                        .as_deref()
                        .and_then(|s| s.strip_prefix("portrait.hero."))
                        .and_then(|i| i.parse::<u8>().ok());
                    return Some(match hero {
                        Some(place) => HudAction::HeroSlot(place),
                        None => HudAction::Avatar,
                    });
                }
                crate::mod_ui::Kind::Dial => continue,
                // The minimap's click is the world's camera move, handled by
                // `minimap_cell_at`, not a HUD action.
                _ => return None,
            }
        }
        None
    }

    /// The multi-selection cell (`portrait.multi.N`) under a HUD (canvas) position: a click there
    /// is the portrait panel's own (select that group, a right click centres on it).
    pub fn mod_ui_multi_at(&self, x: i32, y: i32) -> Option<usize> {
        let layer = self.mod_ui.as_ref()?;
        let (px, py) = self.mod_ui_point(x, y)?;
        let cache = layer.compiled.try_borrow().ok()?;
        let (_, compiled) = cache.as_ref()?;
        let (ux, uy) = (u32::try_from(px).ok()?, u32::try_from(py).ok()?);
        compiled.specials.iter().rev().find_map(|special| {
            let index = special
                .source
                .as_deref()?
                .strip_prefix("portrait.multi.")?
                .parse()
                .ok()?;
            (special.kind == crate::mod_ui::Kind::Portrait && special.rect.contains(ux, uy))
                .then_some(index)
        })
    }

    /// The tooltip of what is under the pointer over a replacing document: its own button's
    /// `tooltip` (first line the title), a command cell's spell, the clock.
    fn mod_ui_tip(&self, at: (i32, i32), state: &HudState) -> Option<Tip> {
        let layer = self.mod_ui.as_ref()?;
        let (px, py) = self.mod_ui_point(at.0, at.1)?;
        if let Some(text) = layer.tip_at(px, py) {
            let (title, body) = text.split_once('\n').unwrap_or((text.as_str(), ""));
            return Some(Tip::new(title, body));
        }
        let cache = layer.compiled.try_borrow().ok()?;
        let (_, compiled) = cache.as_ref()?;
        let (ux, uy) = (u32::try_from(px).ok()?, u32::try_from(py).ok()?);
        for special in compiled.specials.iter().rev() {
            if !special.rect.contains(ux, uy) {
                continue;
            }
            if special.kind == crate::mod_ui::Kind::ActionGrid {
                let (column, row) = grid_hit_rows(special.rect, self.mod_grid_rows.get(), px, py)?;
                let tip = if row == 0 {
                    self.tips
                        .get(&HudAction::Command(u8::try_from(column).ok()?))
                } else {
                    self.quick_tips.get(&u8::try_from(column).ok()?)
                };
                return tip.cloned();
            }
            if special.kind == crate::mod_ui::Kind::Dial {
                let minutes = u32::from(state.day_fraction) * 24 * 60 / 65536;
                return Some(Tip::new(
                    format!("{:02}:{:02}", minutes / 60, minutes % 60),
                    "The time of day: the sun by day, the moon by night.",
                ));
            }
        }
        None
    }

    /// The HUD action a document's [`crate::mod_ui::UiAction`] runs: a group tab is the group's
    /// own button (`GroupSelect`, as its digit key), Idle is the worker row's button of the first
    /// race with an idle worker (`WorkerRace`), Army selects the army. A menu action is not the
    /// HUD's (`None`).
    pub fn mod_ui_hud_action(&self, action: crate::mod_ui::UiAction) -> Option<HudAction> {
        use crate::mod_ui::UiAction;
        match action {
            UiAction::Group(slot) => {
                let slot = usize::from(slot);
                (slot < CONTROL_GROUPS).then_some(HudAction::GroupSelect(slot))
            }
            UiAction::IdleWorker => self
                .worker_slots
                .iter()
                .rev()
                .flatten()
                .find(|s| s.available > 0)
                .map(|s| HudAction::WorkerRace(s.race)),
            UiAction::Army => Some(HudAction::SelectArmy),
            // The quick commands work on a selection of the player's (the strip's rule).
            UiAction::Mode(mode) => self.strip_state.visible.then_some(HudAction::Mode(mode)),
            UiAction::Stop => self.strip_state.visible.then_some(HudAction::Stop),
            UiAction::BuildMenu => self.build_button_shown().then_some(HudAction::BuildMenu),
            UiAction::Menu(_) => None,
        }
    }

    /// The primary button went down.
    pub fn pointer_down(&mut self, x: i32, y: i32) {
        if self.mod_ui_replaces_hud() {
            return;
        }
        self.press = self.top_press_at(x, y);
        self.press_over = self.press.is_some();
        self.build_down = self.build_at(x, y);
        if self.build_down {
            return;
        }
        self.top.pointer_down(x, y);
        if !self.dialog {
            self.bottom.pointer_down(x, y);
        }
    }

    /// The primary button went up: the action of the control that was clicked.
    pub fn pointer_up(&mut self, x: i32, y: i32) -> Option<HudAction> {
        if self.mod_ui_replaces_hud() {
            return None;
        }
        self.press = None;
        self.press_over = false;
        if self.build_down {
            self.build_down = false;
            if self.build_at(x, y) {
                return Some(HudAction::BuildMenu);
            }
            return None;
        }
        if let Some(mode) = self.strip_mode_at(x, y) {
            return Some(HudAction::Mode(mode));
        }
        if let Some(row) = self.quick_spell_at(x, y) {
            return Some(HudAction::QuickSpell(row));
        }
        if let Some((column, row)) = self.quick_hero_cell_at(x, y) {
            return Some(HudAction::QuickHeroSpell {
                column: u8::try_from(column).unwrap_or(u8::MAX),
                row: u8::try_from(row).unwrap_or(u8::MAX),
            });
        }
        if let Some(i) = self.hero_button_at(x, y) {
            let alive = self
                .hero_buttons
                .get(i)
                .and_then(Option::as_ref)
                .is_some_and(|b| !b.dead);
            return alive.then(|| HudAction::HeroSlot(u8::try_from(i).unwrap_or(0)));
        }
        if let Some(race) = self.worker_at(x, y) {
            return Some(HudAction::WorkerRace(race));
        }
        if let Some(action) = self.control_group_at(x, y) {
            return Some(action);
        }
        let a = self.top.pointer_up(x, y);
        let b = if self.dialog {
            None
        } else {
            self.bottom.pointer_up(x, y)
        };
        a.or(b)
    }

    /// The tooltip of the control under the pointer.
    pub fn tooltip(&self) -> Option<&str> {
        self.top.hover_tooltip().or_else(|| {
            (!self.dialog)
                .then(|| self.bottom.hover_tooltip())
                .flatten()
        })
    }

    /// The map cell under a canvas position inside the minimap's map, if any (a click there
    /// recentres the camera; y is flipped, `INPUT-01-18`).
    pub fn minimap_cell_at(&self, x: i32, y: i32) -> Option<(u16, u16)> {
        if self.dialog {
            return None;
        }
        // A replacing document draws its own minimap: the cell is read from its rectangle.
        if self.mod_ui_replaces_hud() {
            let view = self.mod_ui_view.get()?;
            let layer = self.mod_ui.as_ref()?;
            let scale = UiScale::filling(view.width, view.height);
            let (px, py) = (scale.x(x), scale.y(y));
            let cache = layer.compiled.try_borrow().ok()?;
            let (_, compiled) = cache.as_ref()?;
            for special in compiled.specials.iter().rev() {
                if special.kind != crate::mod_ui::Kind::Minimap {
                    continue;
                }
                let r = special.rect;
                if px >= r.x
                    && py >= r.y
                    && px < r.x.saturating_add(r.w as i32)
                    && py < r.y.saturating_add(r.h as i32)
                {
                    return self.minimap.as_ref()?.cell_at((r.x, r.y, r.w, r.h), px, py);
                }
            }
            return None;
        }
        self.minimap.as_ref()?.cell_at(MINIMAP_MAP, x, y)
    }

    /// Draw the HUD onto a canvas-sized surface, dialog included.
    pub fn draw(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        state: &HudState,
        dialog_view: Option<(&DialogView, Option<usize>)>,
    ) -> DrawReport {
        let mut report = self.draw_scaled(
            surface,
            fonts,
            UiScale::IDENTITY,
            state,
            &HudScene::default(),
        );
        if let (true, Some((view, hover))) = (self.dialog, dialog_view) {
            let drawn = dialog::draw_dialog(surface, fonts, view, hover);
            report.glyph_texels += u64::try_from(drawn.text_lines + drawn.options).unwrap_or(0);
        }
        report
    }

    /// Draw the HUD onto a surface that the 1024x768 canvas is stretched to fill. `fonts` must be
    /// loaded for the surface's height (faces 6, 7 and 8).
    pub fn draw_scaled(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
    ) -> DrawReport {
        let mut report = DrawReport::default();
        report.skin_texels += self.draw_backgrounds(surface, scale);
        let rest = self.draw_foreground(surface, fonts, scale, state, scene);
        report.skin_texels += rest.skin_texels;
        report.glyph_texels += rest.glyph_texels;
        report
    }

    /// The two panel backgrounds (the top container and the bottom panel, the dialog's art while
    /// a dialog runs): the first thing [`Hud::draw_scaled`] paints, on a cleared surface, and
    /// the same whatever the numbers are, so a caller can keep the picture and copy it back
    /// (see [`Surface::copy_from`]) instead of sampling the art again.
    pub fn draw_backgrounds(&self, surface: &mut Surface, scale: UiScale) -> u64 {
        // A replacing document draws its own backdrop: the original panel art is not under it.
        if self.mod_ui_replaces_hud() {
            return 0;
        }
        let top = self.top_bg.draw_scaled(surface, TOP.0, TOP.1, 255, scale);
        for i in 0..RESOURCE_ICON_X.len() {
            even_resource_ground(surface, scale, i);
        }
        let bg = if self.dialog {
            &self.dialog_bg
        } else {
            &self.selection_bg
        };
        top + bg.draw_scaled(surface, BOTTOM.0, BOTTOM.1, 255, scale)
    }

    /// Everything [`Hud::draw_scaled`] paints after the backgrounds.
    pub fn draw_foreground(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
    ) -> DrawReport {
        let mut report = DrawReport::default();
        let mut sp = crate::spans::Spans::new(
            "foreground",
            &[
                "topbar", "avatar", "top", "bottom", "spells", "detail", "strip", "minimap",
            ],
        );
        // A mod's document that replaces the HUD is the HUD: the original's parts are not
        // drawn under it (the world, the cursor, the selection marks and the floating text are
        // the app's, drawn around this picture; a dialog keeps the original HUD).
        if self.mod_ui_replaces_hud() {
            self.draw_mod_ui(surface, fonts, scale, state, scene, &mut report);
            return report;
        }
        {
            let (x0, y0, x1, y1) = surface.draw_bounds();
            if x0 <= 0
                && y0 <= 0
                && x1 >= i32::try_from(surface.width()).unwrap_or(0)
                && y1 >= i32::try_from(surface.height()).unwrap_or(0)
            {
                sp.once();
            }
        }
        self.draw_top_bar(surface, fonts, scale, state, scene, &mut report);
        sp.lap(0);
        self.draw_avatar(surface, scale, state, scene, &mut report);
        sp.lap(1);
        let top = draw_screen(&self.top, surface, fonts, scale);
        report.skin_texels += self.draw_held_avatar(surface, scale);
        sp.lap(2);
        let bottom = if self.dialog {
            DrawReport::default()
        } else {
            draw_screen(&self.bottom, surface, fonts, scale)
        };
        sp.lap(3);
        for r in [&top, &bottom] {
            report.skin_texels += r.skin_texels;
            report.glyph_texels += r.glyph_texels;
        }
        if !self.dialog {
            self.draw_spell_icons(surface, fonts, scale, &mut report);
            self.draw_quick_spells(surface, scale, &mut report);
            self.draw_formation(surface, scale, &mut report);
        }
        sp.lap(4);
        self.draw_detail(surface, fonts, scale, state, scene, &mut report);
        sp.lap(5);
        // The command bar lies above the detail window's frame (round 44), fitted to the window
        // measured from the art.
        if let (false, true, Some(strip)) = (self.dialog, self.command_bar, &self.strip) {
            let window = self.window_px(FrameWindow::Detail, scale);
            report.skin_texels += strip.draw(surface, scale, self.strip_state, window);
        }
        sp.lap(6);
        self.draw_minimap(surface, scale, state, scene);
        sp.lap(7);
        if let (false, Some(face)) = (state.notice.is_empty(), fonts.get(LABEL_FONT)) {
            let (notice, colour) = colour_run(&state.notice);
            let lines = notice_lines(
                notice,
                u32::try_from(scale.x(NOTICE_WRAP_W)).unwrap_or(u32::MAX),
                &|s| face.text_width(s),
            );
            let last = i32::try_from(lines.len()).unwrap_or(1) - 1;
            for (i, line) in (0..).zip(&lines) {
                let w = i32::try_from(face.text_width(line)).unwrap_or(0);
                report.glyph_texels += face.draw_text_tinted(
                    surface,
                    scale.x(i32::try_from(CANVAS_WIDTH / 2).unwrap_or(512)) - w / 2,
                    scale.y(NOTICE_Y - NOTICE_LINE_H * (last - i)),
                    line,
                    colour.unwrap_or(NAME_COLOUR),
                );
            }
        }
        if let (false, Some(info)) = (self.dialog, &state.info) {
            report.glyph_texels += info.draw(surface, fonts, scale, self.info_close.as_ref());
        }
        if state.paused {
            self.draw_pause(surface, fonts, scale, &mut report);
        }
        self.draw_chat(surface, fonts, scale, state, &mut report);
        self.draw_player_list(surface, fonts, scale, state, &mut report);
        // A mod's whole-UI document draws over everything (its own anchoring, at the window's
        // real resolution, not the stretched canvas). A dialog is the engine's.
        if !self.dialog {
            self.draw_mod_ui(surface, fonts, scale, state, scene, &mut report);
        }
        report
    }

    /// Draw the mod's HUD document at this surface's size with the frame's live values, then the
    /// elements the HUD itself draws (the minimap, portraits, the command row's cells).
    fn draw_mod_ui(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
        report: &mut DrawReport,
    ) {
        let Some(layer) = &self.mod_ui else {
            return;
        };
        let view = crate::mod_ui::View::new(surface.width(), surface.height());
        self.mod_ui_view.set(Some(view));
        let mut bindings = self.mod_ui_bindings(state);
        // The multi-selection's portraits: the grid shows only while more than one figure is
        // selected, and an empty place draws no frame.
        // A cell is a group of the selection (`state.multi`, workers and units alike, with the
        // unit's 2-D picture) or, for a figure without one, its rendered bust.
        let cells = state.multi.len().max(scene.multi_busts.len());
        let shown = |i: usize| {
            state.multi.get(i).is_some_and(|c| c.count > 0)
                || scene.multi_busts.get(i).is_some_and(Option::is_some)
        };
        let multi = (0..cells).filter(|i| shown(*i)).count();
        bindings.set(
            "portrait.multi.any",
            crate::mod_ui::Bound {
                hidden: multi < 2,
                ..crate::mod_ui::Bound::default()
            },
        );
        // The single portrait shows while the multi grid does not.
        bindings.set(
            "portrait.single",
            crate::mod_ui::Bound {
                hidden: multi >= 2,
                ..crate::mod_ui::Bound::default()
            },
        );
        // ... and so does its level: a group has none.
        if multi >= 2 {
            bindings.set_text("selection.level", String::new());
        }
        for i in 0..MULTI_MAX {
            let count = state.multi.get(i).map_or(0, |c| c.count);
            bindings.set(
                format!("portrait.multi.{i}"),
                crate::mod_ui::Bound {
                    hidden: !shown(i),
                    ..crate::mod_ui::Bound::default()
                },
            );
            bindings.set(
                format!("portrait.multi.{i}.count"),
                crate::mod_ui::Bound {
                    hidden: count < 2,
                    text: Some(count.to_string()),
                    ..crate::mod_ui::Bound::default()
                },
            );
        }
        let drawn = layer.with(view, Some(&bindings), |compiled| {
            let mut drawn = compiled.draw(surface, fonts);
            self.draw_mod_ui_hosts(surface, fonts, scale, state, scene, compiled, report);
            let over = compiled.draw_overlay(surface, fonts);
            drawn.skin_texels += over.skin_texels;
            drawn.glyph_texels += over.glyph_texels;
            drawn
        });
        if let Some(drawn) = drawn {
            report.skin_texels += drawn.skin_texels;
            report.glyph_texels += drawn.glyph_texels;
        }
    }

    /// The live values of the document's elements, from the HUD's own state (the same numbers
    /// its own picture draws): resources and clock, the selection's name, level, life, mana and
    /// experience, the party's hero buttons, the notice and the chat, the active quests the app
    /// gave, and the command row's spell states.
    pub fn mod_ui_bindings(&self, state: &HudState) -> crate::mod_ui::Bindings {
        use crate::mod_ui::{Bindings, Bound};
        let percent = |(now, max): (i32, i32)| -> u32 {
            if max <= 0 {
                0
            } else {
                (i64::from(now) * 100 / i64::from(max)).clamp(0, 100) as u32
            }
        };
        let mut bindings = Bindings::new();
        for i in 0..7 {
            let amount = state.resources.get(i).copied().unwrap_or(0);
            let dark = state.resources_dark.map(|d| d.get(i).copied().unwrap_or(0));
            // The original shows a blank slot at zero (its draw skips the amount then); a
            // document's strip names each resource by its icon, so it shows the 0 (ours).
            bindings.set_text(format!("resource.{i}"), resource_text(amount, dark));
            // The original HUD's own resource icon (`RESOURCE_MESHES`).
            if let Some(icon) = self.resource_icons.get(i) {
                bindings.set(
                    format!("resource.{i}.icon"),
                    Bound {
                        art: Some(icon.clone()),
                        ..Bound::default()
                    },
                );
            }
        }
        // The control groups: the tab's caption carries the member count, the active group's
        // mark shows (`INPUT-01-13`; the engine keeps six).
        for slot in 0..CONTROL_GROUPS {
            let count = self.control_groups.get(slot).copied().flatten();
            let label = slot + 1;
            bindings.set_text(
                format!("group.{label}"),
                match count {
                    Some(n) if n > 0 => format!("{label}:{n}"),
                    _ => label.to_string(),
                },
            );
            bindings.set(
                format!("group.{label}.active"),
                Bound {
                    hidden: !self
                        .control_group_active
                        .get(slot)
                        .copied()
                        .unwrap_or(false),
                    ..Bound::default()
                },
            );
        }
        // The idle workers of every race (the worker row's available counts).
        let idle: u32 = self
            .worker_slots
            .iter()
            .flatten()
            .map(|s| u32::from(s.available))
            .sum();
        bindings.set(
            "workers.idle",
            Bound {
                text: Some(if idle > 0 {
                    format!("Idle {idle}")
                } else {
                    "Idle".to_string()
                }),
                enabled: Some(idle > 0),
                ..Bound::default()
            },
        );
        // The same for an icon button: the count alone, nothing at zero.
        bindings.set(
            "workers.idle.count",
            Bound {
                text: Some(if idle > 0 {
                    idle.to_string()
                } else {
                    String::new()
                }),
                enabled: Some(idle > 0),
                ..Bound::default()
            },
        );
        let minutes = u32::from(state.day_fraction) * 24 * 60 / 65536;
        bindings.set_text("clock", format!("{:02}:{:02}", minutes / 60, minutes % 60));
        // The quick commands (`UI-MOD-20`): the column shows while a figure of the player's is
        // selected (the command strip's rule); an armed or switched-on mode lights its mark.
        let strip = self.strip_state;
        let hide = |hidden: bool| Bound {
            hidden,
            ..Bound::default()
        };
        bindings.set("commands.quick", hide(!strip.visible));
        for (name, mode) in [
            ("move", crate::cmdstrip::CommandMode::Move),
            ("attack", crate::cmdstrip::CommandMode::Attack),
            ("patrol", crate::cmdstrip::CommandMode::Patrol),
            ("hold", crate::cmdstrip::CommandMode::Hold),
            ("role", crate::cmdstrip::CommandMode::Role),
        ] {
            let on = strip.armed == Some(mode)
                || (mode == crate::cmdstrip::CommandMode::Hold && strip.hold)
                || (mode == crate::cmdstrip::CommandMode::Role && strip.role != 0);
            bindings.set(format!("mode.{name}.on"), hide(!on));
            let enabled = mode != crate::cmdstrip::CommandMode::Role || strip.followers;
            bindings.set(
                format!("mode.{name}"),
                Bound {
                    enabled: Some(enabled),
                    ..Bound::default()
                },
            );
        }
        // The build menu's button shows while the player has a worker; its mark while the
        // panel is open.
        bindings.set("build", hide(!self.build_button_shown()));
        bindings.set("build.open", hide(!self.mod_build_open));
        // One quest place (`UI-MOD-22`): while the notice is the questbook's update, the
        // tracker shows it in its own head and the event feed does not repeat it; an empty
        // feed draws nothing.
        let quest_notice = !self.mod_quest_notice.is_empty()
            && !state.notice.is_empty()
            && colour_run(&state.notice).0 == self.mod_quest_notice;
        bindings.set(
            "quest.update",
            Bound {
                hidden: !quest_notice,
                text: Some(self.mod_quest_notice.clone()),
                ..Bound::default()
            },
        );
        // The tracker's head: its title, or the update while it is the notice.
        bindings.set_text(
            "quest.head",
            if quest_notice {
                self.mod_quest_notice.clone()
            } else {
                "Quests".to_string()
            },
        );
        let feed_notice = !state.notice.is_empty() && !quest_notice;
        bindings.set("feed.any", hide(!feed_notice && state.chat.is_empty()));
        // The open build panel takes the tracker's place (its corner) unless the document gives
        // the panel a place of its own (`build.panel`, UI-MOD-23); closing it brings it back.
        let panel_placed = self
            .mod_ui
            .as_ref()
            .is_some_and(|layer| layer.places_build_panel());
        bindings.set(
            "quest.any",
            hide(
                (self.mod_quests.is_empty() && !quest_notice)
                    || (self.mod_build_open && !panel_placed),
            ),
        );
        bindings.set_text("selection.name", &state.name);
        bindings.set_text("selection.level", state.level.to_string());
        for (source, (now, max)) in [
            ("selection.life", state.life),
            ("selection.mana", state.mana),
            ("selection.avatar-life", state.avatar_life),
            ("selection.avatar-mana", state.avatar_mana),
        ] {
            bindings.set(
                source,
                Bound {
                    text: Some(format!("{now}/{max}")),
                    value: Some(percent((now, max))),
                    ..Bound::default()
                },
            );
        }
        if let Some((above, need)) = state.xp {
            bindings.set(
                "selection.xp",
                Bound {
                    text: Some(format!("{above}/{need}")),
                    value: above
                        .checked_mul(100)
                        .and_then(|v| v.checked_div(need))
                        .map(|v| v.min(100)),
                    ..Bound::default()
                },
            );
        }
        bindings.set_text(
            "notice",
            if feed_notice {
                colour_run(&state.notice).0
            } else {
                ""
            },
        );
        for (i, line) in state.chat.iter().rev().take(4).enumerate() {
            bindings.set_text(format!("chat.{i}"), line);
        }
        for (i, line) in self.mod_quests.iter().take(3).enumerate() {
            bindings.set_text(format!("quest.{i}"), line);
        }
        for (i, hero) in self.hero_buttons.iter().enumerate() {
            let Some(hero) = hero else {
                // An empty place draws no row: the card's panel is bound to `party.i`, so
                // hiding it hides its children too.
                bindings.set(
                    format!("party.{i}"),
                    Bound {
                        hidden: true,
                        ..Bound::default()
                    },
                );
                continue;
            };
            bindings.set(
                format!("party.{i}"),
                Bound {
                    hidden: hero.dead,
                    ..Bound::default()
                },
            );
            bindings.set_text(
                format!("party.{i}.name"),
                format!("{} {}", hero.name, hero.level),
            );
            bindings.set(
                format!("party.{i}.life"),
                Bound {
                    value: Some(percent(hero.life)),
                    ..Bound::default()
                },
            );
            bindings.set(
                format!("party.{i}.mana"),
                Bound {
                    value: Some(percent(hero.mana)),
                    ..Bound::default()
                },
            );
        }
        let any_party = self.hero_buttons.iter().any(Option::is_some);
        bindings.set(
            "party.any",
            Bound {
                hidden: !any_party,
                ..Bound::default()
            },
        );
        for slot in 0..COMMAND_COUNT {
            let icon = self.spell_icons.get(slot).and_then(Option::clone);
            let slot_state = self.spell_states.get(slot).and_then(Option::as_ref);
            if icon.is_none() && slot_state.is_none() {
                continue;
            }
            let mut bound = Bound {
                art: icon,
                enabled: slot_state.map(|s| s.enabled),
                ..Bound::default()
            };
            if let Some(cooldown) = slot_state.and_then(|s| s.cooldown) {
                let (_, seconds) = cooldown_view(cooldown);
                bound.text = Some(seconds.to_string());
            }
            bindings.set(format!("cell.{slot}"), bound);
        }
        bindings
    }

    /// Draw what only the HUD can: the real minimap, the busts and the command cells, inside
    /// the rectangles a document's elements placed for them.
    #[allow(clippy::too_many_arguments)]
    fn draw_mod_ui_hosts(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
        compiled: &crate::mod_ui::Compiled,
        report: &mut DrawReport,
    ) {
        for special in &compiled.specials {
            match (special.kind, special.source.as_deref()) {
                (crate::mod_ui::Kind::Minimap, Some("minimap")) => {
                    self.draw_minimap_picture(surface, special.rect, state, scene);
                    self.draw_minimap_moving(surface, special.rect, scale, state);
                }
                (crate::mod_ui::Kind::Portrait, Some(source))
                    if source.starts_with("portrait.multi.") =>
                {
                    let index: usize = source["portrait.multi.".len()..]
                        .parse()
                        .unwrap_or(usize::MAX);
                    report.skin_texels +=
                        self.draw_mod_ui_multi(surface, special.rect, index, state, scene);
                }
                (crate::mod_ui::Kind::Dial, _) => {
                    if let Some(clock) = &self.clock {
                        draw_dial(surface, clock, special.rect, state.day_fraction);
                    }
                }
                (crate::mod_ui::Kind::Portrait, Some(source)) => {
                    let bust = match source {
                        "portrait.detail" => scene.detail_bust,
                        "portrait.avatar" => scene.avatar_bust,
                        other => {
                            let (kind, index) = other.split_once('.').unwrap_or(("", ""));
                            let index: usize = index.parse().unwrap_or(usize::MAX);
                            match kind {
                                "portrait.hero" => scene.hero_busts.get(index).copied().flatten(),
                                "portrait.group" => scene.group_busts.get(index).copied().flatten(),
                                "portrait.multi" => scene.multi_busts.get(index).copied().flatten(),
                                _ => None,
                            }
                        }
                    };
                    if let Some(bust) = bust {
                        draw_surface_fitted(surface, bust, special.rect);
                    } else if source == "portrait.detail" {
                        // UICOMB-4 (ours): a group has no detail bust; the portrait shows the
                        // selection's leading group (the multi grid's first cell, UI-01-34b's
                        // order) instead of its empty ground.
                        report.skin_texels +=
                            self.draw_mod_ui_lead(surface, special.rect, state, scene);
                    }
                }
                (crate::mod_ui::Kind::ActionGrid, Some("commands")) => {
                    self.draw_mod_ui_grid(surface, fonts, special, report);
                }
                _ => {}
            }
        }
    }

    /// The rows a document's action grid shows (`UI-MOD-21`): the command row while the
    /// selection has a command (an icon or a state in any slot), the avatar's quick row only
    /// while it holds a quick spell. One row is the rule; the second appears only when the
    /// selection has both.
    fn mod_grid_shown(&self) -> [bool; GRID_ROWS] {
        let commands = (0..COMMAND_COUNT).any(|slot| {
            self.spell_icons.get(slot).is_some_and(Option::is_some)
                || self.spell_states.get(slot).is_some_and(Option::is_some)
        });
        let quick = self
            .quick_icons
            .iter()
            .take(GRID_COLUMNS)
            .any(Option::is_some);
        [commands, quick]
    }

    /// One cell of a document's multi-selection grid (`portrait.multi.N`, `UI-MOD-19`): the
    /// original cell's teal knot-work ground, the unit's own 2-D picture (a worker's race face,
    /// a unit's portrait) or else its rendered bust, its life and mana lines along the bottom.
    /// The cell's frame and count are the document's (the element's children).
    /// The picture of the selection's first group (its unit picture, else its bust) drawn
    /// square into `rect`, without the cell's ground or lines: the detail portrait while a
    /// group is selected (UICOMB-4). Nothing when the selection has no group.
    fn draw_mod_ui_lead(
        &self,
        surface: &mut Surface,
        rect: Rect,
        state: &HudState,
        scene: &HudScene<'_>,
    ) -> u64 {
        let cell = state.multi.first().filter(|c| c.count > 0);
        let art = cell
            .and_then(|c| c.picture)
            .and_then(|p| self.unit_art.get(&p));
        if let Some(art) = art {
            let (w, h) = (
                i32::try_from(rect.w).unwrap_or(0),
                i32::try_from(rect.h).unwrap_or(0),
            );
            let side = w.min(h);
            return art.draw_into_small(
                surface,
                (rect.x + (w - side) / 2, rect.y + (h - side) / 2, side, side),
                &self.small,
            );
        }
        if cell.is_some() {
            if let Some(bust) = scene.multi_busts.first().copied().flatten() {
                draw_surface_fitted(surface, bust, rect);
            }
        }
        0
    }

    fn draw_mod_ui_multi(
        &self,
        surface: &mut Surface,
        rect: Rect,
        index: usize,
        state: &HudState,
        scene: &HudScene<'_>,
    ) -> u64 {
        let mut texels = 0;
        let (w, h) = (
            i32::try_from(rect.w).unwrap_or(0),
            i32::try_from(rect.h).unwrap_or(0),
        );
        let cell = state.multi.get(index);
        let bust = scene.multi_busts.get(index).copied().flatten();
        if cell.is_none_or(|c| c.count == 0) && bust.is_none() {
            return 0;
        }
        texels += self
            .avatar_bg
            .draw_into_small(surface, (rect.x, rect.y, w, h), &self.small);
        let art = cell
            .and_then(|c| c.picture)
            .and_then(|p| self.unit_art.get(&p));
        if let Some(art) = art {
            let side = w.min(h);
            texels += art.draw_into_small(
                surface,
                (rect.x + (w - side) / 2, rect.y + (h - side) / 2, side, side),
                &self.small,
            );
        } else if let Some(bust) = bust {
            draw_surface_fitted(surface, bust, rect);
        }
        if let Some(cell) = cell {
            // The life and mana lines, each a tenth of the cell's height, at its foot.
            let line = (rect.h / 12).max(2);
            let base = rect.y + h - i32::try_from(line * 2).unwrap_or(0);
            for (i, ((now, max), colour)) in [
                (cell.life, MULTI_LIFE_COLOUR),
                (cell.mana, MULTI_MANA_COLOUR),
            ]
            .into_iter()
            .enumerate()
            {
                if max <= 0 {
                    continue;
                }
                let y = base + i32::try_from(line).unwrap_or(0) * i32::try_from(i).unwrap_or(0);
                surface.fill_rect(Rect::new(rect.x, y, rect.w, line), BAR_BACK);
                surface.fill_rect(
                    Rect::new(rect.x, y, fill_width(rect.w, now, max), line),
                    colour,
                );
            }
        }
        texels
    }

    /// A document's action grid (ours, `UI-MOD-15`): the command row of the selection over the
    /// avatar's quick row, [`GRID_COLUMNS`] square cells each, every cell a dark well in a
    /// closed frame with its icon inside, the disabled veil over a cell whose condition is not
    /// met, the Alt + digit key in the corner of the command row and the recast seconds.
    fn draw_mod_ui_grid(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        special: &crate::mod_ui::Special,
        report: &mut DrawReport,
    ) {
        let rect = special.rect;
        let face = fonts.get(6);
        let shown = self.mod_grid_shown();
        self.mod_grid_rows.set(shown);
        // The grid's own frame wraps the rows it shows (`UI-MOD-21`), grown by its padding.
        if let (Some(frame), Some(band)) = (special.frame, grid_band(rect, shown)) {
            let pad = i32::try_from(frame.padding_px).unwrap_or(0);
            let outer = Rect::new(
                band.x - pad,
                band.y - pad,
                band.w + frame.padding_px * 2,
                band.h + frame.padding_px * 2,
            );
            if let Some(fill) = frame.fill {
                surface.fill_rect(outer, fill);
            }
            if let Some(border) = frame.border {
                for strip in crate::mod_ui::frame_strips(outer, frame.border_px.max(1)) {
                    surface.fill_rect(strip, border);
                }
            }
        }
        for (row, slot) in grid_slots(shown) {
            for column in 0..GRID_COLUMNS {
                let Some(cell) = grid_cell(rect, column, slot) else {
                    continue;
                };
                surface.fill_rect(cell, GRID_WELL);
                for strip in crate::mod_ui::frame_strips(cell, 1) {
                    surface.fill_rect(strip, GRID_FRAME);
                }
                let inner = Rect::new(
                    cell.x + 2,
                    cell.y + 2,
                    cell.w.saturating_sub(4),
                    cell.h.saturating_sub(4),
                );
                let (iw, ih) = (
                    i32::try_from(inner.w).unwrap_or(0),
                    i32::try_from(inner.h).unwrap_or(0),
                );
                let (icon, disabled) = if row == 0 {
                    let state = self.spell_states.get(column).and_then(Option::as_ref);
                    (
                        self.spell_icons.get(column).and_then(Option::as_ref),
                        state.is_some_and(|s| !s.enabled),
                    )
                } else {
                    let icon = self.quick_icons.get(column).and_then(Option::as_ref);
                    (
                        icon,
                        icon.is_some() && !self.quick_enabled.get(column).copied().unwrap_or(false),
                    )
                };
                if let Some(icon) = icon {
                    report.skin_texels +=
                        icon.draw_into_small(surface, (inner.x, inner.y, iw, ih), &self.small);
                }
                if disabled {
                    report.skin_texels += self.command_disabled.draw_into_small(
                        surface,
                        (inner.x, inner.y, iw, ih),
                        &self.small,
                    );
                }
                let Some(face) = face else {
                    continue;
                };
                if row == 0 {
                    // Alt + 1..0 presses command slot n (`keymap` SpellSlot, ours).
                    let key = if column == 9 {
                        "0".to_string()
                    } else {
                        (column + 1).to_string()
                    };
                    report.glyph_texels +=
                        face.draw_text_tinted(surface, inner.x + 1, inner.y, &key, GRID_KEY);
                    let cooldown = self
                        .spell_states
                        .get(column)
                        .and_then(Option::as_ref)
                        .and_then(|s| s.cooldown);
                    if let Some(cooldown) = cooldown {
                        let (_, seconds) = cooldown_view(cooldown);
                        if seconds > 0 {
                            let text = seconds.to_string();
                            let tw = i32::try_from(face.text_width(&text)).unwrap_or(0);
                            report.glyph_texels += face.draw_text_tinted(
                                surface,
                                inner.x + iw - tw - 1,
                                inner.y + ih - i32::from(face.table().line_height()),
                                &text,
                                [255, 220, 120],
                            );
                        }
                    }
                }
            }
        }
    }

    /// The chat's last lines and the input field, bottom left above the notice row (NET-02): the
    /// engine's `CUiChat` window shows its lines this way, and Enter's field sits under them.
    /// The lines and how long each stays are the app's (UI-01-221). Ours draws text only: the
    /// window's frame art is not read.
    fn draw_chat(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        report: &mut DrawReport,
    ) {
        if state.chat.is_empty() && state.chat_input.is_none() {
            return;
        }
        let Some(face) = fonts.get(LABEL_FONT) else {
            return;
        };
        let lines = state.chat.len().min(CHAT_ROWS);
        let base = CHAT_BOTTOM - 18 * i32::try_from(lines).unwrap_or(0);
        for (i, line) in state
            .chat
            .iter()
            .skip(state.chat.len().saturating_sub(lines))
            .enumerate()
        {
            let y = base + 18 * i32::try_from(i).unwrap_or(0);
            report.glyph_texels += face.draw_text_tinted(
                surface,
                scale.x(CHAT_X),
                scale.y(y),
                &clip_to(line, CHAT_CHARS),
                CHAT_COLOUR,
            );
        }
        if let Some((label, input)) = &state.chat_input {
            let channel = self.strings.resolve(*label).unwrap_or_default();
            let y = base + 18 * i32::try_from(lines).unwrap_or(0);
            report.glyph_texels += face.draw_text_tinted(
                surface,
                scale.x(CHAT_X),
                scale.y(y),
                &clip_to(&format!("{channel}> {input}_"), CHAT_CHARS),
                NAME_COLOUR,
            );
        }
    }

    /// The player list (`L`, MP-01-31, UI-01-100): the header "List of players participating:"
    /// and one row per player, the name in its alliance's colour (`0x00A54E80`; the engine draws
    /// no race icon). The window is the engine's `(20, 200, 430, 350)` in font 6 over a black
    /// background at alpha 0.1 (`CUiMain`'s build `0x009E7550`; the Init `0x00A54CF0`).
    fn draw_player_list(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        report: &mut DrawReport,
    ) {
        let Some(rows) = &state.players else {
            return;
        };
        let Some(face) = fonts.get(LABEL_FONT) else {
            return;
        };
        // The window's own veil (alpha 0.1, the Init's 0x3DCCCCCD).
        let (x, y) = (scale.x(PLAYER_X), scale.y(PLAYER_TOP));
        let (right, bottom) = (
            scale.x(PLAYER_X + PLAYER_WINDOW.0).max(x + 1),
            scale.y(PLAYER_TOP + PLAYER_WINDOW.1).max(y + 1),
        );
        surface.fill_rect(
            Rect::new(
                x,
                y,
                u32::try_from(right - x).unwrap_or(1),
                u32::try_from(bottom - y).unwrap_or(1),
            ),
            [0, 0, 0, 26],
        );
        let mut line = |x: i32, y: i32, text: &str, ink: [u8; 3]| {
            face.draw_text_tinted(surface, x + 1, y + 1, text, [0, 0, 0]);
            report.glyph_texels += face.draw_text_tinted(surface, x, y, text, ink);
        };
        let left = x;
        if let Some(header) = self.strings.resolve(PLAYER_LIST_HEADER) {
            line(
                left,
                scale.y(PLAYER_TOP + 4),
                &format!("{header}:"),
                CHAT_COLOUR,
            );
        }
        let defeated = self.strings.resolve(PLAYER_DEFEATED).unwrap_or_default();
        for (i, row) in rows.iter().take(PLAYER_ROWS).enumerate() {
            let y = scale.y(PLAYER_TOP + 22 + 18 * i32::try_from(i).unwrap_or(0));
            let name = clip_to(&row.name, PLAYER_CHARS);
            let ink = alliance_colour(row.alliance).unwrap_or(CHAT_COLOUR);
            line(left, y, &name, ink);
            let width = i32::try_from(face.text_width(&name)).unwrap_or(0);
            line(left + width, y, &row.tail(defeated), CHAT_COLOUR);
        }
    }

    /// The pause banner: the border art in `<Cont>PauseDisp` at (347, 358) of the canvas, 330 x 51
    /// (the container's rectangle in the engine's builder, 0x0058E000), and `<Ctrl>PauseLabel`
    /// (text 0x19E2, font 6) in it. The label's alignment and ink are ours: centred, the gold of
    /// the titles.
    fn draw_pause(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        report: &mut DrawReport,
    ) {
        const PAUSE_BOX: (i32, i32, i32, i32) = (347, 358, 330, 51);
        const PAUSE_TEXT: u16 = 0x19E2;
        let Some(border) = &self.pause_border else {
            return;
        };
        report.skin_texels += border.draw_scaled(surface, PAUSE_BOX.0, PAUSE_BOX.1, 255, scale);
        let (Some(face), Some(text)) = (fonts.get(LABEL_FONT), self.strings.resolve(PAUSE_TEXT))
        else {
            return;
        };
        let w = i32::try_from(face.text_width(text)).unwrap_or(0);
        let h = i32::from(face.table().line_height());
        report.glyph_texels += face.draw_text_tinted(
            surface,
            scale.x(PAUSE_BOX.0 + PAUSE_BOX.2 / 2) - w / 2,
            scale.y(PAUSE_BOX.1 + PAUSE_BOX.3 / 2) - h / 2,
            text,
            NAME_COLOUR,
        );
    }

    /// Draw one of the top bar's small fixed pieces (`perf23`): its sampled texels are kept in
    /// [`SkinCache::small_static`], so a repaint of a button row under a narrow clip blits them
    /// instead of sampling the texture again (the six worker faces and the resource icons were
    /// 6-7 ms of a placement's HUD repaint at 1080p; the grid paints the plain draw's pixels,
    /// [`Skin::draw_scaled_cached`]).
    fn draw_small(surface: &mut Surface, skin: &Skin, x: i32, y: i32, scale: UiScale) -> u64 {
        skin.draw_scaled_cached(surface, x, y, 255, scale, SkinCache::small_static())
    }

    fn draw_top_bar(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
        report: &mut DrawReport,
    ) {
        for (i, icon) in self.resource_icons.iter().enumerate() {
            let x = RESOURCE_ICON_X.get(i).copied().unwrap_or(0);
            let right = RESOURCE_LABEL_RIGHT.get(i).copied().unwrap_or(x);
            let wide = u32::try_from((right - x).max(0) + 6).unwrap_or(1);
            if !reaches(surface, scale, (x - 3, 0, wide, 26)) {
                continue;
            }
            // The bar's own art carries the slot background; the icons are keyed out of their
            // black ground and drawn straight onto it (owner: no extra dark boxes;
            // UI-01-R25-icons25-1, `Skin::cropped_ground_keyed` at the load).
            report.skin_texels += Self::draw_small(
                surface,
                icon,
                RESOURCE_ICON_X.get(i).copied().unwrap_or(0),
                RESOURCE_ICON_Y,
                scale,
            );
            let amount = state.resources.get(i).copied().unwrap_or(0);
            let dark = state.resources_dark.map(|d| d.get(i).copied().unwrap_or(0));
            if amount == 0 && dark.unwrap_or(0) == 0 {
                continue;
            }
            let Some(face) = fonts.get(RESOURCE_FONT) else {
                continue;
            };
            let text = resource_text(amount, dark);
            let width = i32::try_from(face.text_width(&text)).unwrap_or(0);
            let height = i32::from(face.table().line_height());
            let right = scale.x(RESOURCE_LABEL_RIGHT.get(i).copied().unwrap_or(0) - 4);
            let mid = scale.y(RESOURCE_ICON_Y) + scale.y(RESOURCE_ICON_SIZE.1 as i32) / 2;
            report.glyph_texels += face.draw_text_tinted(
                surface,
                right - width,
                mid - height / 2,
                &text,
                AMOUNT_COLOUR,
            );
        }
        if let Some(skin) = self
            .clock
            .as_ref()
            .filter(|_| reaches(surface, scale, CLOCK))
        {
            draw_clock(surface, skin, CLOCK, scale, state.day_fraction);
            // The strip lies **under** the bar's art in the original: the gold rim covers its
            // edges and the rim's soft inner shading rounds both ends into a pill (the owner's
            // 11-08 finding; `start_original.png`). The engine's clock is one plain quad
            // (`CUiClock` 0x00A1E4E0, texture alpha 255 everywhere), so the shape is the art's:
            // the bar's slot is transparent inside and semi-transparent at the ends
            // (`ui_cnt17`). The art of the clock's rectangle goes back over the strip.
            report.skin_texels += cover_with_art(surface, &self.top_bg, TOP, CLOCK, scale);
        }
        self.draw_workers(surface, fonts, scale, state, report);
        self.draw_control_groups(surface, fonts, scale, state, scene, report);
        self.draw_hero_buttons(surface, scale, scene, report);
        if self.build_button_shown() && reaches(surface, scale, self.build_button_area()) {
            let skin = if self.build_down {
                &self.build_skins.pressed
            } else {
                &self.build_skins.normal
            };
            let area = self.build_button_area();
            report.skin_texels += Self::draw_small(surface, skin, area.0, area.1, scale);
        }
    }

    /// The race quick-access buttons (owner's seventh playtest; `CUiMain` 0x009DF550): the
    /// race's worker face, the frame and the number of available workers at the top-left.
    fn draw_workers(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        report: &mut DrawReport,
    ) {
        for (i, slot) in state.worker_slots.iter().enumerate() {
            let Some(slot) = slot else {
                continue;
            };
            let Some(icon) = self.worker_icons.get(i) else {
                continue;
            };
            let area = group_slot(i);
            if !reaches(surface, scale, area) {
                continue;
            }
            // The blue ground (64 x 64, centred) and the face are cut to the group-race mask
            // (UI-01-90); the frame goes over the cut edge.
            let held = self.press_over && self.press == Some(TopPress::Worker(i));
            report.skin_texels += crate::hud_cutout::draw(
                surface,
                self.mask_group.as_ref(),
                &self.avatar_bg,
                (area.0, area.1),
                scale,
                &|scratch, w, h| {
                    icon.draw_into_small(scratch, (0, 0, w, h), &self.small);
                    if held {
                        scratch.brighten(PRESS_BRIGHTNESS);
                    }
                },
            );
            // The race buttons keep their one frame (0x009DF550 gives them no `_selected` one);
            // held, it moves in. The number of selected workers is the label below.
            report.skin_texels += if held {
                draw_pressed_face(
                    &self.group_border,
                    surface,
                    scale,
                    (area.0, area.1),
                    (43, 43),
                    PRESS_INSET_GROUP,
                )
            } else {
                Self::draw_small(surface, &self.group_border, area.0, area.1, scale)
            };
            let Some(face) = fonts.get(RESOURCE_FONT) else {
                continue;
            };
            // The two counters the original keeps on the button (font 8, CUiMain 0x009DF550's
            // label 0 at (5, 14) in palette 0x102 and label 1 at (5, 36)): the workers **in the
            // current selection** at the top-left in the gold palette - 0x009E5380 counts the
            // selected figures per race and feeds label 0 - and the **available** (unassigned)
            // ones at the bottom-left, whose label top sits at 36 so the glyph runs to the
            // button's bottom edge like the control group's count does. A count of zero stays
            // blank (0x009E5380 / 0x009F19B0 clear the label). Round-61 item 47: the two counts
            // sat in each other's corner.
            // r66: the labels are anchored to the button's bottom edge (0x009DF550 calls
            // 0x00906F30 with the vertical anchor 1), so 14 and 36 count up from the bottom of
            // the 43-px button: the available count sits at the top-left, the selected one at
            // the middle-left (the owner's reading of the original, 11-15).
            for (count, available, colour) in [
                (slot.selected, false, WORKER_SELECTED_COLOUR),
                (slot.available, true, AMOUNT_COLOUR),
            ] {
                if count == 0 {
                    continue;
                }
                let text = count.to_string();
                let (cx, cy) = worker_count_at(i, available);
                let x = scale.x(cx);
                let y = scale.y(cy);
                report.glyph_texels +=
                    face.draw_text_tinted(surface, x + 1, y + 1, &text, [0, 0, 0]);
                report.glyph_texels += face.draw_text_tinted(surface, x, y, &text, colour);
            }
        }
    }

    /// The six control-group indicators of the top bar (`CUiMain` 0x009DF550, INPUT-01-13): a
    /// 35 x 13 tab per slot at (397 + 43 i, 25) — disabled while the slot is empty, with no
    /// caption — and, over an occupied slot, the 43 x 43 group button at (394 + 43 i, 39) with the
    /// blue portrait ground, the group's leader bust, its size and the selected border while the
    /// slot is the current selection.
    fn draw_control_groups(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
        report: &mut DrawReport,
    ) {
        // The tab `btGroupDefine%u` carries **no caption** (CUiMain 0x009DF550: it is created
        // disabled with the three faces, a tag and no text; the original's six tabs draw the same
        // art). The group's own size is a font-8 label on the 43 x 43 button (0x009E5AA0).
        let face = fonts.get(RESOURCE_FONT);
        for i in 0..CONTROL_GROUPS {
            let members = state.control_groups.get(i).copied().flatten();
            let active = state.control_group_active.get(i).copied().unwrap_or(false);
            let tab = control_group_define(i);
            // The tab's face follows 0x009E5AA0 (UI-01-75): with nothing selected every tab is
            // the disabled one; with a selection an empty slot offers the default tab (the
            // gold one with the arrow pointing down: store the selection here), an occupied
            // slot the same tab to reassign it, or the ungroup tab when it is the selection.
            let skin = if state.nothing_selected {
                &self.group_define[2]
            } else if members.is_some() && active {
                self.group_ungroup.as_ref().unwrap_or(&self.group_define[1])
            } else {
                &self.group_define[0]
            };
            if reaches(surface, scale, tab) {
                report.skin_texels += Self::draw_small(surface, skin, tab.0, tab.1, scale);
            }
            let Some(members) = members else {
                continue;
            };
            let area = control_group_button(i);
            if !reaches(surface, scale, area) {
                continue;
            }
            // The ground and the bust fill the button together, both cut to the group-race mask
            // (UI-01-90); the frame is drawn over it (the portrait runs under the border).
            let bust = scene.group_busts.get(i).and_then(Option::as_ref);
            let held = self.press_over && self.press == Some(TopPress::Group(i));
            // A group without a hero shows its unit's 2-D picture (0x009E6A40), cut like a face.
            let art = self
                .group_pictures
                .get(i)
                .copied()
                .flatten()
                .and_then(|p| self.unit_art.get(&p));
            report.skin_texels += crate::hud_cutout::draw(
                surface,
                self.mask_group.as_ref(),
                &self.avatar_bg,
                (area.0, area.1),
                scale,
                &|scratch, w, h| {
                    if let Some(art) = art {
                        art.draw_into_small(scratch, (0, 0, w, h), &self.small);
                    } else if let Some(bust) = bust {
                        draw_surface_scaled(
                            scratch,
                            bust,
                            0,
                            0,
                            w.unsigned_abs().max(1),
                            h.unsigned_abs().max(1),
                        );
                    }
                    if held {
                        scratch.brighten(PRESS_BRIGHTNESS);
                    }
                },
            );
            // `_selected` is the pressed face while the group is the selection (0x009E4AA0).
            report.skin_texels += if held {
                let border = if active {
                    &self.group_selected
                } else {
                    &self.group_border
                };
                draw_pressed_face(
                    border,
                    surface,
                    scale,
                    (area.0, area.1),
                    (43, 43),
                    PRESS_INSET_GROUP,
                )
            } else {
                Self::draw_small(surface, &self.group_border, area.0, area.1, scale)
            };
            if let Some(face) = face {
                // Label 0 at x 4, 36 up from the button's bottom edge (0x009DF550, the bottom
                // anchor of 0x00906F30): the top-left of the button (r66; it sat at the bottom).
                let text = members.to_string();
                let (cx, cy) = group_count_at(i);
                let x = scale.x(cx);
                let y = scale.y(cy);
                report.glyph_texels +=
                    face.draw_text_tinted(surface, x + 1, y + 1, &text, [0, 0, 0]);
                report.glyph_texels += face.draw_text_tinted(surface, x, y, &text, AMOUNT_COLOUR);
            }
        }
    }

    /// The hero quick-select buttons (`btQSTop1..5`, 43 x 52 at x = 80 + 43 i, UI-01-79): the
    /// knot-work ground and the hero's face cut to `ui_btn_qs_hero_alpha`, two thin life and mana
    /// lines, the border (the selected border for the selection), a veil over a dead hero.
    fn draw_hero_buttons(
        &self,
        surface: &mut Surface,
        scale: UiScale,
        scene: &HudScene<'_>,
        report: &mut DrawReport,
    ) {
        for (i, button) in self.hero_buttons.iter().enumerate() {
            let Some(b) = button else {
                continue;
            };
            let area = hero_slot(i);
            if !reaches(surface, scale, (area.0, area.1, 43, 52)) {
                continue;
            }
            let (x0, x1) = (scale.x(area.0), scale.x(area.0 + 43));
            let (y0, y1) = (scale.y(area.1), scale.y(area.1 + 52));
            let (w, h) = (
                u32::try_from((x1 - x0).max(1)).unwrap_or(1),
                u32::try_from((y1 - y0).max(1)).unwrap_or(1),
            );
            let face = scene.hero_busts.get(i).copied().flatten();
            let ground = &self.avatar_bg;
            let held = self.press_over && self.press == Some(TopPress::Hero(i));
            let paint = |scratch: &mut Surface| {
                // The 64 x 64 ground, centred on the button and clipped to it.
                let clip = (0, 0, w, h);
                draw_skin_clipped(scratch, ground, (-10, -6), scale, clip);
                if let Some(bust) = face {
                    draw_surface_scaled(scratch, bust, 0, 0, w, h);
                }
                if held {
                    scratch.brighten(PRESS_BRIGHTNESS);
                }
            };
            let rect = (
                x0,
                y0,
                i32::try_from(w).unwrap_or(1),
                i32::try_from(h).unwrap_or(1),
            );
            match self.mask_hero.as_ref() {
                Some(mask) => mask.paint(surface, rect, &paint),
                None => {
                    let mut scratch = match Surface::new(w, h) {
                        Ok(s) => s,
                        Err(_) => continue,
                    };
                    paint(&mut scratch);
                    blit(surface, &scratch, x0, y0);
                }
            }
            if b.dead {
                surface.fill_rect(Rect::new(x0, y0, w, h), [0, 0, 0, 150]);
            }
            let life: Area = (area.0 + 3, area.1 + 3, 37, 2);
            let mana: Area = (area.0 + 3, area.1 + 5, 37, 2);
            draw_thin_bar(surface, scale, life, b.life, LIFE_COLOUR);
            draw_thin_bar(surface, scale, mana, b.mana, MANA_COLOUR);
            // The `_selected` border is the button's pressed face while the hero is in the
            // selection (0x009E4AA0), not a lasting frame (owner 11-26: no broad frame).
            report.skin_texels += if held {
                let border = if b.selected {
                    &self.hero_border_selected
                } else {
                    &self.hero_border
                };
                draw_pressed_face(
                    border,
                    surface,
                    scale,
                    (area.0, area.1),
                    (43, 52),
                    PRESS_INSET,
                )
            } else {
                Self::draw_small(surface, &self.hero_border, area.0, area.1, scale)
            };
        }
    }

    fn draw_avatar(
        &self,
        surface: &mut Surface,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
        report: &mut DrawReport,
    ) {
        // The portrait: the coloured background, the bust, then (drawn with the buttons) the
        // frame. The background is clipped to the window; its mesh is authored at the frame
        // control's origin, so both draw at the button origin and the ring covers the excess.
        if !reaches(surface, scale, AVATAR_BUTTON)
            && !reaches(surface, scale, AVATAR_LIFE)
            && !reaches(surface, scale, AVATAR_MANA)
        {
            return;
        }
        let mut sp = crate::spans::Spans::new("avatar", &["picture", "bars"]);
        let clip = scaled_rect(AVATAR_PORTRAIT, scale);
        let button = scaled_rect(AVATAR_BUTTON, scale);
        let held = self.held_avatar().is_some();
        let paint = |target: &mut Surface, shift: (i32, i32)| {
            let local = (clip.0 - shift.0, clip.1 - shift.1, clip.2, clip.3);
            let written = draw_skin_clipped(target, &self.avatar_bg, (0, 0), scale, local);
            if let Some(bust) = scene.avatar_bust {
                blit(target, bust, local.0, local.1);
            }
            // Only the masked path paints on a picture of its own (`shift` is its origin).
            if held && shift != (0, 0) {
                target.brighten(PRESS_BRIGHTNESS);
            }
            written
        };
        match self.mask_avatar.as_ref() {
            // The picture is cut to the button's own shape (`ui_btn_qs_avatar_alpha`, UI-01-78):
            // round top corners, the frame ring lies over the edge.
            Some(mask) => {
                let cell = std::cell::Cell::new(0u64);
                mask.paint(
                    surface,
                    (
                        button.0,
                        button.1,
                        i32::try_from(button.2).unwrap_or(0),
                        i32::try_from(button.3).unwrap_or(0),
                    ),
                    &|scratch| cell.set(paint(scratch, (button.0, button.1))),
                );
                report.skin_texels += cell.get();
            }
            None => {
                // The background's mesh is authored at the frame control's origin.
                report.skin_texels += draw_skin_clipped(
                    surface,
                    &self.avatar_bg,
                    (AVATAR_BUTTON.0, AVATAR_BUTTON.1),
                    scale,
                    clip,
                );
                if let Some(bust) = scene.avatar_bust {
                    blit(surface, bust, clip.0, clip.1);
                }
            }
        }
        sp.lap(0);
        // The bars over the avatar portrait always show the avatar's own values (UI-01: a
        // selected figure's health and mana belong to the detail view, not to the avatar).
        draw_thin_bar(surface, scale, AVATAR_LIFE, state.avatar_life, LIFE_COLOUR);
        draw_thin_bar(surface, scale, AVATAR_MANA, state.avatar_mana, MANA_COLOUR);
        sp.lap(1);
    }

    /// The one formation button while the selection is a formation: its face is the current
    /// kind's own art (the owner's rule), fitted into the small button's rectangle. The widget
    /// drew its normal face; this covers it.
    fn draw_formation(&self, surface: &mut Surface, scale: UiScale, report: &mut DrawReport) {
        let FormationUi::Active(kind) = self.formation else {
            return;
        };
        let Some(index) = FORMATION_CYCLE.iter().position(|k| *k == kind) else {
            return;
        };
        let Some(face) = self.formation_art.get(index) else {
            return;
        };
        // Where the formation button sits now (a mod's layout may have moved it).
        let Some(area) = self
            .bottom
            .buttons()
            .find(|b| b.action == HudAction::Formation)
            .map(|b| (b.rect.x, b.rect.y, b.rect.w, b.rect.h))
        else {
            return;
        };
        if !reaches(surface, scale, area) {
            return;
        }
        let (x, y, w, h) = scaled_rect(area, scale);
        report.skin_texels += face.draw_into_small(
            surface,
            (
                x,
                y,
                i32::try_from(w).unwrap_or(0),
                i32::try_from(h).unwrap_or(0),
            ),
            &self.small,
        );
    }

    fn draw_spell_icons(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        report: &mut DrawReport,
    ) {
        let size = i32::try_from(COMMAND_SIZE).unwrap_or(46);
        for (i, icon) in self.spell_icons.iter().enumerate() {
            let slot_x = COMMAND_X0 + COMMAND_PITCH * i32::try_from(i).unwrap_or(0);
            let slot_y = BOTTOM_Y + BUTTON_ROW_Y;
            if !reaches(surface, scale, (slot_x, slot_y, COMMAND_SIZE, COMMAND_SIZE)) {
                continue;
            }
            // The picture is stretched to the slot's inside whatever the mesh's own size.
            let (x0, x1) = (
                scale.x(slot_x + COMMAND_ICON_INSET),
                scale.x(slot_x + size - COMMAND_ICON_INSET),
            );
            let (y0, y1) = (
                scale.y(slot_y + COMMAND_ICON_INSET),
                scale.y(slot_y + size - COMMAND_ICON_INSET),
            );
            let state = self.spell_states.get(i).and_then(Option::as_ref);
            let cooldown = state.and_then(|s| s.cooldown);
            if icon.is_some() && cooldown.is_none() && state.is_some_and(|s| !s.enabled) {
                // An unclickable slot keeps its disabled frame under the picture (`UI-01-06`).
                let (dx, dy, dw, dh) =
                    scaled_rect((slot_x, slot_y, COMMAND_SIZE, COMMAND_SIZE), scale);
                report.skin_texels += self.command_disabled.draw_into_small(
                    surface,
                    (
                        dx,
                        dy,
                        i32::try_from(dw).unwrap_or(0),
                        i32::try_from(dh).unwrap_or(0),
                    ),
                    &self.small,
                );
            }
            if let Some(icon) = icon {
                // The picture fills the slot's square whole, never cut to a shape (UI-01-91: the
                // owner's round-44 finding; the slot's frame is square, a cut left holes at its
                // corners). A slot whose cast condition is unmet draws its own picture darker -
                // the engine's blocked picture (`UI-01-121`: the command row sets the button's
                // disabled brightness to -50, so half colour), never under a veil. The recast
                // sweep covers the same square.
                let (w, h) = (x1 - x0, y1 - y0);
                let blocked = cooldown.is_none() && state.is_some_and(|s| !s.enabled);
                {
                    {
                        let tint = crate::skin::picture_colour(!blocked);
                        if tint == [255; 3] {
                            icon.draw_into_small(surface, (x0, y0, w, h), &self.small);
                        } else {
                            icon.draw_into_tinted(surface, (x0, y0, w, h), 255, tint);
                        }
                        if let Some(cooldown) = cooldown {
                            draw_cooldown(surface, fonts, (x0, y0, x1, y1), cooldown);
                        }
                    }
                }
            }
            if self.armed.is_some_and(|a| usize::from(a) == i) {
                // The armed slot: a bright frame on the slot's border (draft: the original's
                // indicator is not read).
                let t = scale.x(2).max(2);
                let (fx0, fx1) = (scale.x(slot_x), scale.x(slot_x + size));
                let (fy0, fy1) = (scale.y(slot_y), scale.y(slot_y + size));
                let w = u32::try_from((fx1 - fx0).max(0)).unwrap_or(0);
                let h = u32::try_from((fy1 - fy0).max(0)).unwrap_or(0);
                let tt = u32::try_from(t).unwrap_or(2);
                for r in [
                    Rect::new(fx0, fy0, w, tt),
                    Rect::new(fx0, fy1 - t, w, tt),
                    Rect::new(fx0, fy0, tt, h),
                    Rect::new(fx1 - t, fy0, tt, h),
                ] {
                    surface.fill_rect(r, ARMED_COLOUR);
                }
            }
        }
    }

    /// The quick spell bar's avatar column (`btQSSub<r>:0`): the action's picture over the
    /// whole cell with the frame's ring over its edge (the original layers the button's picture
    /// under the `ui_btn_qs_herorace_border` ring - round-61 item 44: an inset picture ran
    /// into the ring and read as misaligned). Empty rows draw nothing.
    fn draw_quick_spells(&self, surface: &mut Surface, scale: UiScale, report: &mut DrawReport) {
        for (i, icon) in self.quick_icons.iter().enumerate() {
            let Some(icon) = icon else {
                continue;
            };
            let area = quick_spell_cell(0, i);
            if !reaches(surface, scale, area) {
                continue;
            }
            // The cell whose action the cast tool holds shows the pressed face
            // (`ui_btn_qs_herorace_pressed`) under the picture, the others the plain ground.
            let armed = self.armed.is_some_and(|a| usize::from(a) == i);
            if armed {
                report.skin_texels += self
                    .quick_pressed
                    .draw_scaled(surface, area.0, area.1, 255, scale);
            }
            report.skin_texels += self.draw_quick_cell(surface, scale, area, icon, 0, i);
            report.skin_texels += self
                .quick_border
                .draw_scaled(surface, area.0, area.1, 255, scale);
        }
        for (c, icons) in self.quick_hero_icons.iter().enumerate() {
            for (r, icon) in icons.iter().enumerate() {
                let Some(icon) = icon else {
                    continue;
                };
                let area = quick_spell_cell(c + 1, r);
                if !reaches(surface, scale, area) {
                    continue;
                }
                report.skin_texels += self.draw_quick_cell(surface, scale, area, icon, c + 1, r);
                report.skin_texels += self
                    .quick_border
                    .draw_scaled(surface, area.0, area.1, 255, scale);
            }
        }
    }

    /// One quick-bar cell's picture. A cell the engine paints with its distance (0x009F0DD0,
    /// [`Hud::set_quick_reach`]) gets the black ground (`ui_btn_qs_bg_black`) and the picture
    /// shrunk by [`quick_reach_look`] about the cell's centre; out of range it is greyed.
    fn draw_quick_cell(
        &self,
        surface: &mut Surface,
        scale: UiScale,
        area: Area,
        icon: &Skin,
        column: usize,
        row: usize,
    ) -> u64 {
        let (x, y, w, h) = scaled_rect(area, scale);
        let full = (
            x,
            y,
            i32::try_from(w).unwrap_or(0),
            i32::try_from(h).unwrap_or(0),
        );
        let reach = self
            .quick_reach
            .get(column)
            .and_then(|c| c.get(row))
            .copied()
            .flatten();
        // In the shoulder view the avatar's cells are blocked outside range and sight
        // (0x100000 and any distance, QUICKSPELL-01-02b).
        let blocked = self.quick_direct_blocks(column, row);
        let look = match self.quick_attack(column).filter(|a| a.row == row) {
            Some(a) => Some((a.scale(), a.ready)),
            None => reach.map(quick_reach_look),
        };
        let Some((factor, usable)) = look else {
            if blocked {
                return self.draw_masked_icon(
                    surface,
                    icon,
                    full,
                    self.mask_action.as_ref(),
                    QUICK_BLOCKED,
                );
            }
            return self.draw_masked_icon(surface, icon, full, self.mask_action.as_ref(), [255; 3]);
        };
        let usable = usable && !blocked;
        let side = factor.sqrt();
        let (sw, sh) = (
            (full.2 as f32 * side).round() as i32,
            (full.3 as f32 * side).round() as i32,
        );
        let shrunk = (
            full.0 + (full.2 - sw) / 2,
            full.1 + (full.3 - sh) / 2,
            sw,
            sh,
        );
        let tint = if usable { [255; 3] } else { QUICK_BLOCKED };
        let mut written = 0;
        match self.mask_action.as_ref() {
            Some(mask) => {
                mask.paint(surface, full, &|scratch| {
                    scratch.fill_rect(
                        Rect::new(0, 0, full.2.unsigned_abs(), full.3.unsigned_abs()),
                        [0, 0, 0, 255],
                    );
                });
                written += u64::try_from(full.2.max(0)).unwrap_or(0)
                    * u64::try_from(full.3.max(0)).unwrap_or(0);
            }
            None => surface.fill_rect(
                Rect::new(full.0, full.1, full.2.unsigned_abs(), full.3.unsigned_abs()),
                [0, 0, 0, 255],
            ),
        }
        written + self.draw_masked_icon(surface, icon, shrunk, self.mask_action.as_ref(), tint)
    }

    /// A picture stretched over `rect`, cut to `mask`'s shape when there is one (UI-01-76),
    /// its colours multiplied by `tint`.
    fn draw_masked_icon(
        &self,
        surface: &mut Surface,
        icon: &Skin,
        rect: (i32, i32, i32, i32),
        mask: Option<&crate::skin::AlphaMask>,
        tint: [u8; 3],
    ) -> u64 {
        let Some(mask) = mask else {
            return icon.draw_into_tinted(surface, rect, 255, tint);
        };
        let (w, h) = (rect.2, rect.3);
        mask.paint(surface, rect, &|scratch| {
            icon.draw_into_tinted(scratch, (0, 0, w, h), 255, tint);
        });
        u64::try_from(w.max(0)).unwrap_or(0) * u64::try_from(h.max(0)).unwrap_or(0)
    }

    /// Draw the tooltip of the control under the pointer over everything else, if there is one.
    pub fn draw_tooltip(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        at: (i32, i32),
        state: &HudState,
    ) -> Option<Rect> {
        let tip = self.hover_tip(at, state)?;
        tooltip::draw(surface, fonts, scale, &tip, at)
    }

    /// The canvas box the experience bar paints: the frame's art (`imgProgress`,
    /// `ui_cnt_detailview_xpbarborder`) and the fill's box. `Skin::size` measures the quads'
    /// union, not the 173 x 18 the control is authored at, so a frame whose right end reaches
    /// past that box is covered too. Needed because selecting a figure that earns no experience
    /// (a monument, a unit) takes the whole bar away: the fill's box alone left the frame's
    /// right end standing in the kept picture (A1's class in the detail view's own bar).
    pub fn xp_extent(&self) -> Area {
        let (fw, fh) = self.xp_frame.size();
        let left = XP_FRAME.0.min(XP_FILL.0);
        let top = XP_FRAME.1.min(XP_FILL.1);
        let right = XP_FRAME
            .0
            .saturating_add(i32::try_from(fw).unwrap_or(0))
            .max(
                XP_FILL
                    .0
                    .saturating_add(i32::try_from(XP_FILL_W).unwrap_or(0)),
            );
        let bottom = XP_FRAME
            .1
            .saturating_add(i32::try_from(fh).unwrap_or(0))
            .max(
                XP_FILL
                    .1
                    .saturating_add(i32::try_from(XP_FILL_H).unwrap_or(0)),
            );
        (
            left,
            top,
            u32::try_from(right.saturating_sub(left)).unwrap_or(0),
            u32::try_from(bottom.saturating_sub(top)).unwrap_or(0),
        )
    }

    fn draw_detail(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
        report: &mut DrawReport,
    ) {
        if !reaches(
            surface,
            scale,
            (
                0,
                DETAIL_ORIGIN_Y,
                174,
                768 - DETAIL_ORIGIN_Y.unsigned_abs(),
            ),
        ) {
            return;
        }
        if self.dialog {
            // During a conversation the bottom-left square shows the current NPC speaker's bust
            // (0x00A422E0 puts the speaker in <>dvDetailViewLeft, UI-01-195), in the engine's
            // own 167 x 167 view at (3, 597) - not in the HUD's detail window.
            // No black backdrop (dialog-r44, DIALOG-01-21): the bust is drawn with its own alpha
            // over the window art.
            let win = scaled_rect(DIALOG_PORTRAIT_LEFT, scale);
            if let Some(bust) = scene.npc_bust {
                blit(surface, bust, win.0, win.1);
            }
            let _ = (fonts, state, report);
            return;
        }
        if state.nothing_selected {
            let square = self.window_px(FrameWindow::Detail, scale);
            surface.fill_rect(
                Rect::new(square.0, square.1, square.2, square.3),
                [0, 0, 0, 255],
            );
            return;
        }
        let win = self.window_px(FrameWindow::Detail, scale);
        let mut sp = crate::spans::Spans::new(
            "detail",
            &[
                "setup",
                "fill",
                "bust",
                "bars",
                "xp",
                "rune icon",
                "rune text",
                "status",
                "text",
            ],
        );
        sp.lap(0);
        surface.fill_rect(Rect::new(win.0, win.1, win.2, win.3), [0, 0, 0, 255]);
        sp.lap(1);
        if !state.multi.is_empty() {
            self.draw_multi(surface, fonts, scale, state, scene, report);
            return;
        }
        if let Some(bust) = scene.detail_bust {
            blit(surface, bust, win.0, win.1);
        }
        sp.lap(2);
        for (offset, value, colour) in [
            (DETAIL_LIFE_TOP, state.life, [0, 255, 0, 255]),
            (DETAIL_MANA_TOP, state.mana, [0, 174, 248, 255]),
        ] {
            // Rows in canvas units below the window's top, measured on the original (the lines
            // are 4 px tall at 2122 px, 1.45 canvas rows): not whole canvas pixels.
            let y = win.1 + (offset * scale.sy).round() as i32;
            let h = ((DETAIL_BAR_HEIGHT * scale.sy).round() as u32).max(1);
            let x = scale.x(DETAIL_LIFE.0);
            let w = scaled_rect(DETAIL_LIFE, scale).2;
            surface.fill_rect(Rect::new(x, y, w, h), BAR_BACK);
            surface.fill_rect(Rect::new(x, y, fill_width(w, value.0, value.1), h), colour);
        }
        sp.lap(3);
        // The experience fill (167 x 12 inside the frame, `ui_oth_progressbar_detailview`, a solid
        // purple) grows from the left with the progress through the level (FIG-STAT-T6, UI-01).
        // Only the avatar earns experience (HERO-01-11) and shows a level row and this bar; every
        // other figure's portrait runs to the frame's bottom edge without them.
        let progress = !state.unit_selected;
        let xp_area = (
            0,
            XP_FRAME.1,
            174,
            u32::try_from(768 - XP_FRAME.1).unwrap_or(23),
        );
        if let (true, true, Some((done, span))) =
            (progress, reaches(surface, scale, xp_area), state.xp)
        {
            let (x, y, w, h) = scaled_rect((XP_FILL.0, XP_FILL.1, XP_FILL_W, XP_FILL_H), scale);
            match &self.xp_trough {
                // The shipped fill art, cut to the frame's rounded trough.
                Some(trough) => crate::barfill::draw_fill_on(
                    surface,
                    trough,
                    &self.xp_fill,
                    (x, y, w, h),
                    done,
                    span,
                ),
                None => {
                    let width = fill_width(
                        w,
                        i32::try_from(done).unwrap_or(i32::MAX),
                        i32::try_from(span).unwrap_or(i32::MAX),
                    );
                    surface.fill_rect(Rect::new(x, y, width, h), XP_COLOUR);
                }
            }
        }
        if progress && reaches(surface, scale, xp_area) {
            report.skin_texels += self
                .xp_frame
                .draw_scaled(surface, XP_FRAME.0, XP_FRAME.1, 255, scale);
        }
        sp.lap(4);
        // The rune power indicator (`imgIconRunePower` / `lbRunePower`, CUiMainDetailView
        // 0x00A43510): the icon and the percent next to the portrait. Missing in the owner's
        // round-35 finding; `None` while the selected figure has no rune power.
        if let Some(power) = state
            .rune_power
            .filter(|_| reaches(surface, scale, (60, DETAIL_NAME_Y - 60, 114, 60)))
        {
            if let Some(skin) = &self.rune_power {
                // A fixed icon under a clip that follows the bust animation: its sampled texels
                // are kept (perf15; the plain draw sampled the icon again on every bust step).
                report.skin_texels += skin.draw_scaled_cached(
                    surface,
                    DETAIL_RUNE_ICON.0,
                    DETAIL_RUNE_ICON.1,
                    255,
                    scale,
                    crate::skin::SkinCache::small_static(),
                );
            }
            sp.lap(5);
            if let Some(face) = fonts.get(LABEL_FONT) {
                let half = i32::from(face.table().line_height()) / 2;
                report.glyph_texels += face.draw_text_tinted(
                    surface,
                    scale.x(DETAIL_RUNE_LABEL.0),
                    scale.y(DETAIL_RUNE_LABEL.1) - half,
                    &format!("{power}%"),
                    RUNE_POWER_COLOUR,
                );
            }
        }
        sp.lap(6);
        if self.extended_status {
            self.draw_status_extended(surface, fonts, scale, state, report);
        } else {
            self.draw_status_icons(surface, scale, state, report);
        }
        sp.lap(7);
        if !reaches(surface, scale, (0, DETAIL_NAME_Y - 14, 174, 44)) {
            return;
        }
        let Some(face) = fonts.get(LABEL_FONT) else {
            return;
        };
        let line = i32::from(face.table().line_height());
        let cx = scale.x(DETAIL_CENTRE_X);
        let mut text_at = |y: i32, text: &str| {
            let w = i32::try_from(face.text_width(text)).unwrap_or(0);
            report.glyph_texels += face.draw_text_tinted(
                surface,
                cx - w / 2,
                scale.y(y) - line / 2,
                text,
                DETAIL_TEXT_COLOUR,
            );
        };
        if !state.name.is_empty() {
            // A name wider than the detail window (166 canvas px, less a margin) is cut with ".."
            // so it cannot run past the frame (r60; the engine's label has no wrap rule in the
            // data, UI-01-T8b).
            let room = u32::try_from(scale.x(DETAIL_NAME_ROOM)).unwrap_or(0);
            let mut name = state.name.clone();
            while face.text_width(&name) > room && name.chars().count() > 3 {
                name.pop();
                if face.text_width(&format!("{name}..")) <= room {
                    name.push_str("..");
                    break;
                }
            }
            text_at(DETAIL_NAME_Y, &name);
        }
        // The level row is the avatar's (0x00A48A70's own-figure arm) and a hostile figure's
        // (the relation test 0x009687af == 2): own friendly or neutral non-avatar figures show
        // none, only the avatar earns the XP bar (round 2 rest239).
        if detail_level_row(state) {
            // The line under the name, 14 canvas rows below it (slot 0x2C's 132 / 146); the
            // experience bar below carries no text. Measured on the original: name centre at
            // +132 and level centre at +146 from the window's top (UI-01-T8b). The word is the
            // install's row for 0x1149 ("Level" / "Stufe"), never an English literal (UIG-13).
            let level = self
                .strings
                .resolve(crate::text::words::LEVEL)
                .unwrap_or("Level");
            text_at(DETAIL_NAME_Y + 14, &format!("{level} {}", state.level));
        }
        sp.lap(8);
    }

    /// The portrait's status icons (UI-01-81): the selected figure's lasting buffs down the detail
    /// view's left, its debuffs down the right, each the spell line's icon in the line's border
    /// (`ui_btn_detailview_border_{buff,debuff}`). Only a single selection shows them.
    fn draw_status_icons(
        &self,
        surface: &mut Surface,
        scale: UiScale,
        state: &HudState,
        report: &mut DrawReport,
    ) {
        let mut slot = |k: usize, border: Option<&Skin>, line: u16| {
            let area = status_slot(k);
            if !reaches(surface, scale, area) {
                return;
            }
            let (x, y, w, h) = scaled_rect(area, scale);
            if let Some(border) = border {
                report.skin_texels += border.draw_into_small(
                    surface,
                    (
                        x,
                        y,
                        i32::try_from(w).unwrap_or(0),
                        i32::try_from(h).unwrap_or(0),
                    ),
                    &self.small,
                );
            }
            if let Some(art) = self.line_icons.get(&line) {
                let inner = scaled_rect(
                    (
                        area.0 + 2,
                        area.1 + 2,
                        area.2.saturating_sub(4),
                        area.3.saturating_sub(4),
                    ),
                    scale,
                );
                report.skin_texels += art.draw_into_small(
                    surface,
                    (
                        inner.0,
                        inner.1,
                        i32::try_from(inner.2).unwrap_or(0),
                        i32::try_from(inner.3).unwrap_or(0),
                    ),
                    &self.small,
                );
            }
        };
        // Buffs first, then debuffs, flowing from the window's right edge.
        let buffs = state.buffs.iter().take(STATUS_ICONS);
        let debuffs = state.debuffs.iter().take(STATUS_ICONS);
        for (k, line) in buffs.clone().enumerate() {
            slot(k, self.buff_border.as_ref(), *line);
        }
        for (k, line) in debuffs.enumerate() {
            slot(buffs.len() + k, self.debuff_border.as_ref(), *line);
        }
    }

    /// Whether the effect icon under canvas point `at` is a harmful one; `None` off the icons.
    /// The slots are the drawn ones, with the extended icons ([`extended_slots`]) or without.
    fn status_side_at(&self, state: &HudState, at: (i32, i32)) -> Option<bool> {
        let hit = |area: &Area| inside(*area, at.0, at.1);
        if self.extended_status {
            let (buffs, debuffs) = extended_slots(state.buffs.len(), state.debuffs.len());
            return if buffs.iter().any(hit) {
                Some(false)
            } else {
                debuffs.iter().any(hit).then_some(true)
            };
        }
        let buffs = state.buffs.len().min(STATUS_ICONS);
        let all = buffs + state.debuffs.len().min(STATUS_ICONS);
        (0..all).find(|k| hit(&status_slot(*k))).map(|k| k >= buffs)
    }

    /// The portraits of a multi-selection: the coloured background, the bust, a life line, the
    /// count of a cluster and the border (selected when the group is active).
    fn draw_multi(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
        report: &mut DrawReport,
    ) {
        let n = state.multi.len().min(MULTI_MAX);
        let set = usize::from(n > MULTI_BIG_MAX);
        for (i, cell) in state.multi.iter().take(n).enumerate() {
            let area = multi_cell(n, i);
            let clip = scaled_rect(area, scale);
            // The portrait background is the 64 x 64 teal knot-work, centred in the cell and
            // clipped to it (the cell is 51 x 69 or 38 x 43); a corner-anchored copy left black
            // strips on the right and bottom of every cell (the owner's "wrong portrait
            // background").
            let (bw, bh) = self.avatar_bg.size();
            let origin = (
                area.0 + (i32::try_from(area.2).unwrap_or(0) - i32::try_from(bw).unwrap_or(0)) / 2,
                area.1 + (i32::try_from(area.3).unwrap_or(0) - i32::try_from(bh).unwrap_or(0)) / 2,
            );
            report.skin_texels += draw_skin_clipped(surface, &self.avatar_bg, origin, scale, clip);
            if let Some(art) = cell.picture.and_then(|p| self.unit_art.get(&p)) {
                // The unit's 2-D picture (0x00A48170). Ours: a square as wide as the cell's
                // interior, centred in it (how the cell button fits its picture is unread).
                let win = scaled_rect(multi_window(n, i), scale);
                let (w, h) = (
                    i32::try_from(win.2).unwrap_or(0),
                    i32::try_from(win.3).unwrap_or(0),
                );
                let side = w.min(h);
                report.skin_texels += art.draw_into_small(
                    surface,
                    (win.0 + (w - side) / 2, win.1 + (h - side) / 2, side, side),
                    &self.small,
                );
            } else if let Some(Some(bust)) = scene.multi_busts.get(i) {
                // The bust is rendered to the cell's interior window and blitted at its origin
                // (`multi_window`), so its edges do not run under the border ring.
                let win = scaled_rect(multi_window(n, i), scale);
                blit(surface, bust, win.0, win.1);
            }
            // The state bar of the cell (`sbState6-i` / `sbState12-i`): a life line and a mana
            // line in the black strip above the cell's border, as wide as the cell. Measured on
            // `Screenshots/original_multiselect_heroes.png` (UI-01-126).
            draw_multi_bars(surface, scale, area, cell);
            if let Some(border) = self
                .multi_borders
                .get(set)
                .and_then(|b| b.get(usize::from(cell.active)))
                .and_then(Option::as_ref)
            {
                report.skin_texels += border.draw_scaled(surface, area.0, area.1, 255, scale);
            }
            if cell.count > 1 {
                if let Some(face) = fonts.get(RESOURCE_FONT) {
                    let text = cell.count.to_string();
                    let w = i32::try_from(face.text_width(&text)).unwrap_or(0);
                    let h = i32::from(face.table().line_height());
                    let right = scale.x(area.0 + i32::try_from(area.2).unwrap_or(0) - 3);
                    let bottom = scale.y(area.1 + i32::try_from(area.3).unwrap_or(0) - 3);
                    report.glyph_texels +=
                        face.draw_text_tinted(surface, right - w, bottom - h, &text, AMOUNT_COLOUR);
                }
            }
        }
        // More than twelve groups: the overflow arrow at the panel's lower right (0x00A48780
        // shows `imgOverflow` in mode 4 only, hidden in mode 3 and below; it is a CMnuImage, so
        // a click on it does nothing).
        if state.multi_overflow && n > 0 {
            if let Some(arrow) = self.overflow_arrow.as_ref() {
                report.skin_texels +=
                    arrow.draw_scaled(surface, DETAIL_OVERFLOW.0, DETAIL_OVERFLOW.1, 255, scale);
            }
        }
    }

    fn draw_minimap(
        &self,
        surface: &mut Surface,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
    ) {
        if self.dialog {
            // During a conversation the minimap is not drawn; the bottom-right square shows the
            // player's avatar (0x00A422E0 puts the player in <>dvDetailViewRight, UI-01-195), in
            // the engine's own 167 x 167 view at (854, 597).
            // No black backdrop (dialog-r44, DIALOG-01-21): the bust alone over the window art.
            let win = scaled_rect(DIALOG_PORTRAIT_RIGHT, scale);
            if let Some(bust) = scene.dialog_hero_bust {
                blit(surface, bust, win.0, win.1);
            }
            let _ = state;
            return;
        }
        self.draw_minimap_static(surface, scale, state, scene);
        self.draw_minimap_dynamic(surface, scale, state, scene);
    }

    /// The minimap's static picture: the terrain, the fog and the day's veil. Nothing in it moves
    /// with the dots, so the HUD keeps it between frames and repaints it only when the fog, the
    /// day step or the map change (see [`Hud::minimap_rev`]).
    pub fn draw_minimap_static(
        &self,
        surface: &mut Surface,
        scale: UiScale,
        state: &HudState,
        scene: &HudScene<'_>,
    ) {
        if self.dialog {
            return;
        }
        let r = self.window_px(FrameWindow::Minimap, scale);
        self.draw_minimap_picture(surface, Rect::new(r.0, r.1, r.2, r.3), state, scene);
    }

    /// The minimap's map picture (the terrain, the fog and the day's veil) in any rectangle: the
    /// HUD's own frame uses [`Hud::draw_minimap_static`], a mod UI's minimap element passes its
    /// placed rectangle.
    pub fn draw_minimap_picture(
        &self,
        surface: &mut Surface,
        rect: Rect,
        state: &HudState,
        scene: &HudScene<'_>,
    ) {
        let Some(minimap) = &self.minimap else {
            return;
        };
        let day = f32::from(state.day_fraction) / 65_536.0;
        minimap.draw(surface, rect, scene.fog, day_brightness(day));
    }

    /// Paint one dot sprite at `origin`: each quad is sampled once per pixel box it scales to
    /// and the kept texels are laid down wherever that dot goes (the same pixels as
    /// [`Skin::draw_scaled_tinted`] with `tint`).
    fn blend_dot(
        &self,
        surface: &mut Surface,
        origin: (i32, i32),
        scale: UiScale,
        (kind, outline): (usize, bool),
        (skin, companion): (&Skin, Option<&Skin>),
        tint: [u8; 3],
    ) {
        let smooth = !scale.is_identity();
        let mut kept = self.dot_texels.borrow_mut();
        for (quad, q) in skin.quads().iter().enumerate() {
            if q.texture.is_none() {
                continue;
            }
            let (sx0, sx1, sy0, sy1) = q.pixel_span();
            // The quad's scaled pixel box at this origin: the edges are rounded the way the
            // scaled draw rounds them, and the box's size is what the texels depend on.
            let cx0 = scale.x(origin.0 + sx0);
            let cy0 = scale.y(origin.1 + sy0);
            let cols = scale.x(origin.0 + sx1) - cx0;
            let rows = scale.y(origin.1 + sy1) - cy0;
            if cols <= 0 || rows <= 0 {
                continue;
            }
            let key = DotTexelKey {
                kind,
                outline,
                quad,
                tint,
                cols: u32::try_from(cols).unwrap_or(0),
                rows: u32::try_from(rows).unwrap_or(0),
                smooth,
            };
            if kept.len() >= DOT_TEXEL_CAP && !kept.contains_key(&key) {
                kept.clear();
            }
            let texels = kept.entry(key).or_insert_with(|| {
                let own = skin
                    .sprite_texels(quad, cols, rows, smooth, tint)
                    .unwrap_or_default();
                // A scaled or HD draw lays the outline as a soft one-pixel edge round the body
                // (UI-01-R40-minimap40-2); the native 1:1 draw keeps the shipped opaque ring.
                let soft = smooth || q.texture.as_deref().is_some_and(|t| t.is_upscale());
                match companion {
                    Some(body) if soft => body
                        .sprite_texels(quad, cols, rows, smooth, [255; 3])
                        .filter(|b| b.len() == own.len())
                        .map_or_else(
                            || own.clone(),
                            |b| soft_ring(&b, &own, cols as usize, rows as usize),
                        ),
                    _ => own,
                }
            });
            surface.blend_tile(cx0, cy0, key.cols, key.rows, texels);
        }
    }

    /// The minimap's moving parts: the camera's view mark, the dots and the alert rings, drawn
    /// over the static picture in the order the original draws them.
    pub fn draw_minimap_dynamic(
        &self,
        surface: &mut Surface,
        scale: UiScale,
        state: &HudState,
        _scene: &HudScene<'_>,
    ) {
        if self.dialog {
            return;
        }
        let r = self.window_px(FrameWindow::Minimap, scale);
        self.draw_minimap_moving(surface, Rect::new(r.0, r.1, r.2, r.3), scale, state);
    }

    /// The minimap's moving parts (the view mark, the dots, the alerts) in any rectangle.
    pub fn draw_minimap_moving(
        &self,
        surface: &mut Surface,
        rect: Rect,
        scale: UiScale,
        state: &HudState,
    ) {
        let Some(minimap) = &self.minimap else {
            return;
        };
        let rf = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
        // The view mark's quads, the outer one under the dots and the inner one over them.
        let mark = state.camera.and_then(|c| minimap.view_mark(c));
        if let Some(quads) = &mark {
            minimap.draw_mark_quad(surface, rect, &quads[0]);
        }
        for dot in &state.dots {
            // The dots are the app's (`GameUi::map_dots`): it keeps another player's dot only
            // on a cell the seat sees now (the original's `0x0089913F` gates the four dot
            // lists) and the seat's own always (FOG-01, owner decision 2026-12-18). Drawn as
            // given.
            let (px, py) = minimap.pixel_of(rf, f32::from(dot.cell.0), f32::from(dot.cell.1));
            let index = match dot.kind {
                DotKind::Unit => 0,
                DotKind::Building => 1,
                DotKind::Avatar => 2,
                DotKind::Hero => 3,
            };
            let Some((body, outline)) = self.dots.get(index) else {
                continue;
            };
            let (w, h) = body.size();
            let (cx, cy) = (
                (px / scale.sx).round() as i32 - i32::try_from(w / 2).unwrap_or(0),
                (py / scale.sy).round() as i32 - i32::try_from(h / 2).unwrap_or(0),
            );
            self.blend_dot(
                surface,
                (cx, cy),
                scale,
                (index, true),
                (outline, Some(body)),
                DOT_OUTLINE,
            );
            self.blend_dot(
                surface,
                (cx, cy),
                scale,
                (index, false),
                (body, None),
                dot.colour,
            );
        }
        if let Some(quads) = &mark {
            minimap.draw_mark_quad(surface, rect, &quads[1]);
        }
        // The alerts (UI-01-54; round 2 rest239 for kind 8's original drawing): a script's
        // `SetMinimapAlert` or a player figure's sighting. A kind-8 alert is the engine's fixed
        // 0.05-half square with its own alpha; the other rings keep our expanding circle sprite.
        for alert in &state.alerts {
            let age = f32::from(alert.age) * 0.1;
            if !(0.0..MAP_ALERT_SECONDS).contains(&age) {
                continue;
            }
            if alert.kind == Some(8) {
                let (px, py) =
                    minimap.pixel_of(rf, f32::from(alert.cell.0), f32::from(alert.cell.1));
                let hw = ALERT_KIND8_HALF * rf.2;
                let hh = ALERT_KIND8_HALF * rf.3;
                let x0 = (px - hw).round() as i32;
                let y0 = (py - hh).round() as i32;
                let x1 = (px + hw).round() as i32;
                let y1 = (py + hh).round() as i32;
                let w = u32::try_from(x1.saturating_sub(x0)).unwrap_or(0);
                let h = u32::try_from(y1.saturating_sub(y0)).unwrap_or(0);
                let alpha = alert_kind8_alpha(alert.age);
                surface.fill_rect(
                    Rect::new(x0, y0, w, h),
                    [alert.colour[0], alert.colour[1], alert.colour[2], alpha],
                );
                continue;
            }
            let Some(ring) = &self.alert_ring else {
                continue;
            };
            let (w, h) = ring.size();
            let (w, h) = (w as f32, h as f32);
            let phase = age / MAP_ALERT_SECONDS;
            // A fixed minimap size (12 -> 30 canvas pixels), not the mesh's authored size: the
            // effect circle is a small texture and the minimap is 169 pixels wide.
            let target = 12.0 + 18.0 * phase;
            let sx = scale.sx * target / w.max(1.0);
            let sy = scale.sy * target / h.max(1.0);
            let opacity = ((1.0 - phase) * 230.0).round().clamp(0.0, 255.0) as u8;
            let (px, py) = minimap.pixel_of(rf, f32::from(alert.cell.0), f32::from(alert.cell.1));
            // `draw_scaled_tinted` scales the origin too: the ring is centred on the cell in
            // surface pixels, so the origin is the wanted left/top divided by its own scale.
            let x = ((px - target * scale.sx / 2.0) / sx).round() as i32;
            let y = ((py - target * scale.sy / 2.0) / sy).round() as i32;
            let stretched = UiScale { sx, sy };
            ring.draw_scaled_tinted(surface, x, y, opacity, stretched, alert.colour);
        }
    }
}

/// How dark the outline of a dot is at a scaled or HD draw (UI-01-R40-minimap40-2): the shipped
/// ring is opaque black one texel wide, which at a scaled window grows to several pixels and
/// reads as a black seam round the coloured core.
pub(crate) const SOFT_RING_ALPHA: f32 = 0.55;

/// The dot outline for a scaled draw: black, as wide as one screen pixel round the body and no
/// further, `SOFT_RING_ALPHA` strong, and never outside the shipped outline's own shape.
/// `body` and `outline` are the same `cols` x `rows` box (row-major), the body cut white.
pub(crate) fn soft_ring(
    body: &[[u8; 4]],
    outline: &[[u8; 4]],
    cols: usize,
    rows: usize,
) -> Vec<[u8; 4]> {
    let at = |x: isize, y: isize| -> u8 {
        if x < 0 || y < 0 || x as usize >= cols || y as usize >= rows {
            return 0;
        }
        body.get(y as usize * cols + x as usize).map_or(0, |t| t[3])
    };
    let mut out = Vec::with_capacity(outline.len());
    for y in 0..rows {
        for x in 0..cols {
            let mut reach = 0u8;
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    reach = reach.max(at(x as isize + dx, y as isize + dy));
                }
            }
            let shape = outline.get(y * cols + x).map_or(0, |t| t[3]);
            let a = f32::from(reach) / 255.0 * f32::from(shape) * SOFT_RING_ALPHA;
            out.push([0, 0, 0, a.round().clamp(0.0, 255.0) as u8]);
        }
    }
    out
}

/// An [`Area`] in surface pixels: `(x, y, w, h)`.
/// The tooltips of the monument, formation and inventory buttons: the short hint as the header,
/// the extended tooltip as the body.
fn small_tips(strings: &UiStrings) -> std::collections::HashMap<HudAction, Tip> {
    [
        HudAction::Monument,
        HudAction::Formation,
        HudAction::Inventory,
    ]
    .into_iter()
    .zip(SMALL_BUTTON_TITLES.into_iter().zip(SMALL_BUTTON_HINTS))
    .filter_map(|(action, (title, ext))| {
        let tip = Tip::new(
            strings.resolve(title).unwrap_or_default(),
            strings.ext_tooltip(ext).map_or("", |(_, b)| b),
        );
        (!tip.is_empty()).then_some((action, tip))
    })
    .collect()
}

/// Draw a recharging spell slot's grey sweep and its count: the grey covers the part of the
/// recast still to run (so it leaves the picture from left to right as the recast runs down),
/// and the small number in the top right is the whole seconds left (`SPELL-01-07`, UI-01-44).
fn draw_cooldown(
    surface: &mut Surface,
    fonts: &FontSet,
    icon: (i32, i32, i32, i32),
    cooldown: Cooldown,
) {
    if cooldown.remaining_ms == 0 {
        return;
    }
    let (x0, y0, x1, y1) = icon;
    let (elapsed, seconds) = cooldown_view(cooldown);
    let width = (x1 - x0).max(0);
    let grey_from = x0 + (width as f32 * elapsed) as i32;
    if grey_from < x1 {
        surface.fill_rect(
            Rect::new(
                grey_from,
                y0,
                u32::try_from(x1 - grey_from).unwrap_or(0),
                u32::try_from((y1 - y0).max(0)).unwrap_or(0),
            ),
            COOLDOWN_GREY,
        );
    }
    if seconds == 0 {
        return;
    }
    let Some(face) = fonts.get(LABEL_FONT) else {
        return;
    };
    let text = seconds.to_string();
    let w = i32::try_from(face.text_width(&text)).unwrap_or(0);
    let (tx, ty) = (x1 - w - 1, y0);
    face.draw_text_tinted(surface, tx + 1, ty + 1, &text, COOLDOWN_SHADOW);
    face.draw_text_tinted(surface, tx, ty, &text, COOLDOWN_NUMBER);
}

pub fn scaled_rect(a: Area, scale: UiScale) -> (i32, i32, u32, u32) {
    let (w, h) = portrait_pixels(a, scale);
    (scale.x(a.0), scale.y(a.1), w, h)
}

/// Copy `src` onto `surface` at `(x, y)` with alpha blending. Each row is blitted as runs of
/// its non-transparent texels (the same pixels as blending each texel on its own, one blend
/// call per run instead of per texel).
pub fn blit(surface: &mut Surface, src: &Surface, x: i32, y: i32) {
    let (rows, cols) = crate::skin::clipped_ranges(
        surface.draw_bounds(),
        (x, y),
        (
            i32::try_from(src.width()).unwrap_or(0),
            i32::try_from(src.height()).unwrap_or(0),
        ),
    );
    for sy in rows {
        let Ok(sy) = u32::try_from(sy) else {
            continue;
        };
        let Some(src_row) = src.row(sy) else {
            continue;
        };
        let src_texels = src_row.as_chunks::<4>().0;
        let mut run_start: Option<usize> = None;
        for cx in cols.clone() {
            let Some(texel) = src_texels.get(cx as usize) else {
                continue;
            };
            if texel[3] == 0 {
                if let Some(start) = run_start.take() {
                    blit_run(surface, src_texels, start, cx as usize, x, y, sy);
                }
            } else if run_start.is_none() {
                run_start = Some(cx as usize);
            }
        }
        if let Some(start) = run_start {
            blit_run(
                surface,
                src_texels,
                start,
                cols.end.max(0) as usize,
                x,
                y,
                sy,
            );
        }
    }
}

/// [`blit`] for one run: the source texels `start..end` of an already-fetched row onto the
/// destination row, the columns starting at `x + start`.
fn blit_run(
    surface: &mut Surface,
    src_texels: &[[u8; 4]],
    start: usize,
    end: usize,
    x: i32,
    y: i32,
    sy: u32,
) {
    let Ok(dy) = u32::try_from(i64::from(y) + i64::from(sy)) else {
        return;
    };
    let Ok(dx) = u32::try_from(i64::from(x) + i64::from(start as i32)) else {
        return;
    };
    let end = end.max(start).min(src_texels.len());
    let Some(run) = src_texels.get(start..end) else {
        return;
    };
    surface.blend_premultiplied_span(dy, dx, run);
}

/// Copy `src` onto `surface` at `(x, y)` scaled to `w` x `h` (nearest sample).
fn draw_surface_scaled(surface: &mut Surface, src: &Surface, x: i32, y: i32, w: u32, h: u32) {
    if src.width() == 0 || src.height() == 0 || w == 0 || h == 0 {
        return;
    }
    for dy in 0..h {
        let sy = (u64::from(dy) * u64::from(src.height()) / u64::from(h)) as u32;
        let sy = sy.min(src.height() - 1);
        for dx in 0..w {
            let sx = (u64::from(dx) * u64::from(src.width()) / u64::from(w)) as u32;
            let sx = sx.min(src.width() - 1);
            let Some(px) = src.pixel(sx, sy) else {
                continue;
            };
            if px[3] == 0 {
                continue;
            }
            if let (Ok(px_x), Ok(px_y)) = (
                u32::try_from(i64::from(x) + i64::from(dx)),
                u32::try_from(i64::from(y) + i64::from(dy)),
            ) {
                surface.blend_premultiplied(px_x, px_y, px);
            }
        }
    }
}

/// Draw a surface into `rect`, scaled to fit it and centred: the busts are rendered for the
/// original windows' sizes, while a document's portrait element may be any size.
fn draw_surface_fitted(surface: &mut Surface, src: &Surface, rect: Rect) {
    let (sw, sh) = (src.width().max(1), src.height().max(1));
    let scale = (rect.w as f32 / sw as f32)
        .min(rect.h as f32 / sh as f32)
        .max(0.01);
    let w = ((sw as f32 * scale).round() as u32).max(1);
    let h = ((sh as f32 * scale).round() as u32).max(1);
    draw_surface_scaled(
        surface,
        src,
        rect.x + (rect.w as i32 - w as i32) / 2,
        rect.y + (rect.h as i32 - h as i32) / 2,
        w,
        h,
    );
}

/// Draw a skin whose origin is at canvas `(x, y)`, keeping only what falls inside `clip`
/// (surface pixels).
fn draw_skin_clipped(
    surface: &mut Surface,
    skin: &Skin,
    origin: (i32, i32),
    scale: UiScale,
    clip: (i32, i32, u32, u32),
) -> u64 {
    // Nothing of the window is inside the surface's clip: nothing to draw.
    let (bx0, by0, bx1, by1) = surface.draw_bounds();
    let clip_end = (
        i64::from(clip.0) + i64::from(clip.2),
        i64::from(clip.1) + i64::from(clip.3),
    );
    if i64::from(clip.0) >= i64::from(bx1)
        || i64::from(clip.1) >= i64::from(by1)
        || clip_end.0 <= i64::from(bx0)
        || clip_end.1 <= i64::from(by0)
    {
        return 0;
    }
    let (w, h) = skin.size();
    let tw = u32::try_from(scale.x(i32::try_from(w).unwrap_or(0)) + 2).unwrap_or(1);
    let th = u32::try_from(scale.y(i32::try_from(h).unwrap_or(0)) + 2).unwrap_or(1);
    let Ok(mut tmp) = Surface::new(tw.max(1), th.max(1)) else {
        return 0;
    };
    let (ox, oy) = (scale.x(origin.0), scale.y(origin.1));
    // Only the part of the skin inside both clips is sampled and copied: the temporary's clip is
    // the intersection (surface bounds and the wanted window) in its own coordinates.
    let (wx0, wy0) = (clip.0.max(bx0), clip.1.max(by0));
    let wx1 = i32::try_from(clip_end.0.min(i64::from(bx1))).unwrap_or(i32::MAX);
    let wy1 = i32::try_from(clip_end.1.min(i64::from(by1))).unwrap_or(i32::MAX);
    let local = Rect::new(
        wx0 - ox,
        wy0 - oy,
        u32::try_from((wx1 - wx0).max(0)).unwrap_or(0),
        u32::try_from((wy1 - wy0).max(0)).unwrap_or(0),
    );
    tmp.set_clip(Some(local));
    let written = skin.draw_scaled(&mut tmp, 0, 0, 255, scale);
    let rows =
        local.y.max(0)..(local.y + i32::try_from(local.h).unwrap_or(0)).min(tmp.height() as i32);
    let cols =
        local.x.max(0)..(local.x + i32::try_from(local.w).unwrap_or(0)).min(tmp.width() as i32);
    for ty in rows.map(|v| v as u32) {
        for tx in cols.clone().map(|v| v as u32) {
            let (sx, sy) = (ox + tx as i32, oy + ty as i32);
            let in_clip = sx >= clip.0
                && sy >= clip.1
                && sx < clip.0 + clip.2 as i32
                && sy < clip.1 + clip.3 as i32;
            if !in_clip {
                continue;
            }
            if let (Some(px), Ok(dx), Ok(dy)) =
                (tmp.pixel(tx, ty), u32::try_from(sx), u32::try_from(sy))
            {
                if px[3] != 0 {
                    // The temporary holds premultiplied pixels like every surface (`blend`).
                    surface.blend_premultiplied(dx, dy, px);
                }
            }
        }
    }
    written
}

/// Whether the canvas `area` can touch the pixels the surface's clip lets through (a few pixels
/// of slack for filtered edges and glyphs). A draw whose area misses the clip changes nothing, so
/// a partial repaint skips it instead of replaying it (perf-hud-r61).
pub(crate) fn reaches(surface: &Surface, scale: UiScale, area: Area) -> bool {
    let (x, y, w, h) = scaled_rect(area, scale);
    let (bx0, by0, bx1, by1) = surface.draw_bounds();
    let pad = i64::from(scale.x(4).max(scale.y(4)).max(4));
    let (x0, y0) = (i64::from(x) - pad, i64::from(y) - pad);
    let (x1, y1) = (
        i64::from(x) + i64::from(w) + pad,
        i64::from(y) + i64::from(h) + pad,
    );
    x0 < i64::from(bx1) && x1 > i64::from(bx0) && y0 < i64::from(by1) && y1 > i64::from(by0)
}

/// Draw a widget screen onto the surface: under a clip only the widgets that reach it are drawn
/// ([`Screen::draw_scaled_within`]); the pixels inside the clip are the whole draw's.
fn draw_screen<A: Copy>(
    screen: &crate::widget::Screen<A>,
    surface: &mut Surface,
    fonts: &FontSet,
    scale: UiScale,
) -> DrawReport {
    let (bx0, by0, bx1, by1) = surface.draw_bounds();
    let whole = i32::try_from(surface.width()).unwrap_or(i32::MAX);
    if bx0 <= 0
        && by0 <= 0
        && bx1 >= whole
        && by1 >= i32::try_from(surface.height()).unwrap_or(i32::MAX)
    {
        return screen.draw_scaled(surface, fonts, scale);
    }
    // The clip in canvas pixels, grown by the widgets' own slack.
    let to_canvas = |v: i32, s: f32, up: bool| {
        let f = v as f32 / s.max(0.01);
        (if up { f.ceil() } else { f.floor() }) as i32
    };
    let (cx0, cy0) = (
        to_canvas(bx0, scale.sx, false) - 2,
        to_canvas(by0, scale.sy, false) - 2,
    );
    let (cx1, cy1) = (
        to_canvas(bx1, scale.sx, true) + 2,
        to_canvas(by1, scale.sy, true) + 2,
    );
    let within = Rect::new(
        cx0,
        cy0,
        u32::try_from((cx1 - cx0).max(0)).unwrap_or(0),
        u32::try_from((cy1 - cy0).max(0)).unwrap_or(0),
    );
    screen.draw_scaled_within(surface, fonts, scale, within)
}

/// The experience frame's rounded trough at the fill's place in it (UI-01-T6b).
fn xp_trough_of(frame: &Skin) -> Option<crate::skin::AlphaMask> {
    let rect = (
        u32::try_from(XP_FILL.0 - XP_FRAME.0).ok()?,
        u32::try_from(XP_FILL.1 - XP_FRAME.1).ok()?,
        XP_FILL_W,
        XP_FILL_H,
    );
    crate::barfill::trough_of_skin(frame, frame.size(), rect)
}

/// A bar of a thin line: dark well and the filled part, `current` of `max`.
fn draw_thin_bar(
    surface: &mut Surface,
    scale: UiScale,
    area: Area,
    (current, max): (i32, i32),
    colour: [u8; 4],
) {
    let (x, y, w, h) = scaled_rect(area, scale);
    surface.fill_rect(Rect::new(x, y, w, h), BAR_BACK);
    surface.fill_rect(Rect::new(x, y, fill_width(w, current, max), h), colour);
}

/// The clock: the 214 x 18 sky strip of `ui_oth_clock_sunmoon`, drawn **one strip pixel per
/// canvas pixel** and scrolled so the day fraction is the window's centre (UI-01-38). The strip
/// is 214 px of a 256-px atlas (`ui_oth6`): the sun is a 14-px disc in it, and stretching the
/// atlas into the 109 x 18 control turned it into an ellipse (owner's capture). Scrolling wraps
/// around. `scale` then stretches the canvas as the rest of the HUD (`UI-01-02`).
fn draw_clock(surface: &mut Surface, skin: &Skin, area: Area, scale: UiScale, day: u16) {
    draw_sky(surface, skin, scaled_rect(area, scale), scale, day);
}

/// A document's day/night dial (`UI-MOD-19`): the clock's sky strip in a surface rectangle,
/// one strip pixel per `rect.h / 18` surface pixels on both axes (the sun stays a disc), the
/// day fraction at its centre.
fn draw_dial(surface: &mut Surface, skin: &Skin, rect: Rect, day: u16) {
    let k = rect.h as f32 / 18.0;
    draw_sky(
        surface,
        skin,
        (rect.x, rect.y, rect.w, rect.h),
        UiScale { sx: k, sy: k },
        day,
    );
}

fn draw_sky(surface: &mut Surface, skin: &Skin, at: Area, scale: UiScale, day: u16) {
    let Some(quad) = skin.quads().first() else {
        return;
    };
    let Some(tex) = quad.texture.as_deref() else {
        return;
    };
    let (x, y, w, h) = at;
    let strip_w = 214.0f32;
    let strip_h = 18.0f32;
    let f = f32::from(day) / 65_536.0;
    // The day fraction sits at the window's centre; the window shows half its width each side.
    let centre = f * strip_w;
    let first = centre - f32::from(i16::try_from(w / 2).unwrap_or(0)) / scale.sx.max(0.01);
    let (rows, cols) = crate::skin::clipped_ranges(
        surface.draw_bounds(),
        (x, y),
        (i32::try_from(w).unwrap_or(0), i32::try_from(h).unwrap_or(0)),
    );
    for row in rows {
        let row = u32::try_from(row).unwrap_or(0);
        let canvas_row = (row as f32 + 0.5) / scale.sy.max(0.01);
        if canvas_row >= strip_h {
            continue;
        }
        let ty = canvas_row / strip_h;
        let v = quad.v0 + (quad.v1 - quad.v0) * ty;
        for col in cols.clone() {
            let col = u32::try_from(col).unwrap_or(0);
            let canvas_col = (col as f32 + 0.5) / scale.sx.max(0.01);
            let mut sx = first + canvas_col;
            sx -= (sx / strip_w).floor() * strip_w;
            let tu = sx / strip_w;
            let u = quad.u0 + (quad.u1 - quad.u0) * tu;
            let texel = tex.sample(u, v);
            if let (Ok(px), Ok(py)) = (
                u32::try_from(i64::from(x) + i64::from(col)),
                u32::try_from(i64::from(y) + i64::from(row)),
            ) {
                surface.blend(px, py, texel);
            }
        }
    }
}

/// The ground of resource slot `i` as one even, translucent black (the owner's 11-08 decision,
/// superseding UI-01-89 (a)): the bar's art (`ui_cnt16`) fills each slot with a dark pocket whose
/// faint pattern read as noise. The pocket is found in the drawn art itself - the dark, nearly
/// opaque texels (alpha at least [`POCKET_ALPHA`], no channel above [`POCKET_DARK`]) connected to
/// the slot's centre, bounded by the gold rim - and every texel of it becomes black at the
/// pocket's mean alpha, so the slot keeps the art's translucency and loses only the pattern.
fn even_resource_ground(surface: &mut Surface, scale: UiScale, i: usize) {
    let (Some(&left), Some(&right)) = (RESOURCE_ICON_X.get(i), RESOURCE_LABEL_RIGHT.get(i)) else {
        return;
    };
    let bounds = scaled_rect(
        (
            left - 6,
            0,
            u32::try_from(right - left + 12).unwrap_or(0),
            26,
        ),
        scale,
    );
    let seed = (scale.x((left + right) / 2), scale.y(RESOURCE_GROUND_MID_Y));
    let in_pocket = |p: [u8; 4]| p[3] >= POCKET_ALPHA && p[0].max(p[1]).max(p[2]) <= POCKET_DARK;
    let inside = |x: i32, y: i32| {
        x >= bounds.0
            && y >= bounds.1
            && x < bounds.0 + i32::try_from(bounds.2).unwrap_or(0)
            && y < bounds.1 + i32::try_from(bounds.3).unwrap_or(0)
    };
    let mut seen = std::collections::HashSet::new();
    let mut pocket = Vec::new();
    let mut stack = vec![seed];
    while let Some((x, y)) = stack.pop() {
        if !inside(x, y) || !seen.insert((x, y)) {
            continue;
        }
        let (Ok(ux), Ok(uy)) = (u32::try_from(x), u32::try_from(y)) else {
            continue;
        };
        let Some(p) = surface.pixel(ux, uy).filter(|p| in_pocket(*p)) else {
            continue;
        };
        pocket.push((ux, uy, p[3]));
        stack.extend([(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]);
    }
    if pocket.is_empty() {
        return;
    }
    let mean = pocket.iter().map(|(_, _, a)| u64::from(*a)).sum::<u64>() / pocket.len() as u64;
    let alpha = u8::try_from(mean).unwrap_or(u8::MAX);
    for (x, y, _) in pocket {
        let (Ok(sx), Ok(sy)) = (i32::try_from(x), i32::try_from(y)) else {
            continue;
        };
        surface.clear_rect(Rect::new(sx, sy, 1, 1));
        surface.blend_premultiplied(x, y, [0, 0, 0, alpha]);
    }
}

/// A resource slot's pocket: texels at least this opaque (the art's pocket is alpha 238, its
/// soft inner edge lower) and no channel brighter than [`POCKET_DARK`] (the gold rim is far
/// brighter), measured on `ui_cnt_top_border` drawn alone.
const POCKET_ALPHA: u8 = 200;
const POCKET_DARK: u8 = 60;
/// The canvas row through the middle of the resource slots' pockets (rows 3..20 of the art).
const RESOURCE_GROUND_MID_Y: i32 = 11;

/// Draw `art` (laid at the canvas area `at`) again over `area` only: what lies under the art
/// there (the clock strip) shows through the art's own alpha. The art is drawn into a scratch
/// surface of `area`'s pixels and blended back, so the surface's clip (a zone repaint) is kept.
fn cover_with_art(surface: &mut Surface, art: &Skin, at: Area, area: Area, scale: UiScale) -> u64 {
    let (x, y, w, h) = scaled_rect(area, scale);
    let Ok(mut scratch) = Surface::new(w.max(1), h.max(1)) else {
        return 0;
    };
    let (ax, ay, aw, ah) = scaled_rect(at, scale);
    art.draw_into(
        &mut scratch,
        ax - x,
        ay - y,
        i32::try_from(aw).unwrap_or(0),
        i32::try_from(ah).unwrap_or(0),
    );
    let mut written = 0;
    for row in 0..scratch.height() {
        for col in 0..scratch.width() {
            let Some(texel) = scratch.pixel(col, row) else {
                continue;
            };
            if texel[3] == 0 {
                continue;
            }
            if let (Ok(px), Ok(py)) = (u32::try_from(x + col as i32), u32::try_from(y + row as i32))
            {
                surface.blend_premultiplied(px, py, texel);
                written += 1;
            }
        }
    }
    written
}

/// The width of a bar's fill: `current / max` of `width`, clamped to the bar.
pub fn fill_width(width: u32, current: i32, max: i32) -> u32 {
    if max <= 0 || current <= 0 {
        return 0;
    }
    let ratio = i64::from(current.min(max)) * i64::from(width) / i64::from(max);
    u32::try_from(ratio).unwrap_or(0)
}

/// Where the parts of the HUD that change on their own are drawn, in surface pixels: a change of
/// one of them repaints its zone and nothing else. Each zone is generous (a margin for what
/// overhangs: the minimap's dots, a text wider than its slot); a full replay clipped to a zone
/// gives the pixels a full redraw would, so a zone that is too big only costs time.
pub struct HudZones {
    /// The clock strip.
    pub clock: Rect,
    /// The thin life and mana lines over the avatar and over the detail window.
    pub bars: [Rect; 2],
    /// The experience fill.
    pub xp: Rect,
    /// The minimap window.
    pub minimap: Rect,
    /// The row of the transient notice.
    pub notice: Rect,
    /// The info text's box at its tallest (UI-01-361).
    pub info: Rect,
    /// One resource slot each: an amount change repaints its own slot, not the whole bar.
    pub resource: [Rect; 7],
    /// The monument window's production progress bar, taken from the panel's own
    /// [`rtspanel::QUEUE_BAR`] (A2: a hand-typed rectangle left its top two canvas rows out).
    pub rts_queue_bar: Rect,
    /// The selection area of the bottom panel (the RTS panel's text, bar and buttons).
    pub selection: Rect,
    /// The detail view (the multi-selection's portraits).
    pub detail: Rect,
    /// The quick-select avatar button (its head is a live picture, r59).
    pub avatar: Rect,
    /// One command slot each: a recast or a disabled frame repaints its own slot.
    pub command: [Rect; COMMAND_COUNT],
    /// The quick spell bar's columns (the avatar's and the five heroes'), each all twelve rows:
    /// the bar is listed with the bottom spell row, so a change of the row repaints them too.
    pub quick_bar: [Rect; QUICK_SPELL_COLUMNS],

    /// The command strip above the detail window's frame (the five mode icons, H10/H11).
    pub strip: Rect,
    /// The bottom panel's band: the RTS panel, or the dialog's panel while one runs. What a
    /// dialog takes away (or gives back) lies in it.
    pub panel: Rect,
    /// Where a dialog puts its words, its answers and its exit hint (the bottom panel's right
    /// part): a turn of the dialog repaints this box, not the picture (O5-43).
    pub dialog_text: Rect,
    /// The global build menu button's six places (under the race row's slots): it appears, hides
    /// and follows the occupied slot, so a worker-slot change repaints the row (O5-43).
    pub build_row: Rect,
    /// The scale the zones were laid out for (the options window's rectangle follows it).
    pub scale: UiScale,
}

impl HudZones {
    pub fn new(scale: UiScale) -> HudZones {
        HudZones {
            clock: grown(CLOCK, 2, scale),
            bars: [
                grown(bar_pair(AVATAR_LIFE, AVATAR_MANA), 2, scale),
                grown(bar_pair(DETAIL_LIFE, DETAIL_MANA), 2, scale),
            ],
            xp: grown((XP_FILL.0, XP_FILL.1, XP_FILL_W, XP_FILL_H), 2, scale),
            minimap: grown(MINIMAP_HOLDER, 12, scale),
            notice: grown(
                (
                    0,
                    NOTICE_Y - 4 - NOTICE_LINE_H * (NOTICE_LINES - 1),
                    CANVAS_WIDTH,
                    40 + u32::try_from(NOTICE_LINE_H * (NOTICE_LINES - 1)).unwrap_or(0),
                ),
                0,
                scale,
            ),
            info: grown(crate::infobox::REACH, 0, scale),
            resource: std::array::from_fn(|i| {
                let x = RESOURCE_ICON_X.get(i).copied().unwrap_or(0);
                let right = RESOURCE_LABEL_RIGHT.get(i).copied().unwrap_or(x);
                let w = u32::try_from((right - x).max(0) + 4).unwrap_or(1);
                grown((x - 2, 0, w, 22), 2, scale)
            }),
            rts_queue_bar: grown(crate::rtspanel::QUEUE_BAR, 2, scale),
            selection: grown((174, BOTTOM_Y + 67, 676, 241 - 67), 0, scale),
            detail: grown((0, DETAIL_ORIGIN_Y, 174, 768 - 595), 0, scale),
            avatar: grown(AVATAR_BUTTON, 2, scale),
            command: std::array::from_fn(|i| {
                let x = COMMAND_X0 + COMMAND_PITCH * i32::try_from(i).unwrap_or(0);
                grown(
                    (x, BOTTOM_Y + BUTTON_ROW_Y, COMMAND_SIZE, COMMAND_SIZE),
                    2,
                    scale,
                )
            }),
            quick_bar: std::array::from_fn(|column| {
                let (x, y, w, _) = quick_spell_cell(column, 0);
                let rows = u32::try_from(QUICK_SPELL_ROWS).unwrap_or(0);
                grown((x, y, w, QUICK_SPELL_SIZE * rows), 2, scale)
            }),
            strip: grown(strip_box(), 2, scale),
            panel: grown(
                (
                    0,
                    BOTTOM_Y,
                    CANVAS_WIDTH,
                    u32::try_from(i32::try_from(CANVAS_HEIGHT).unwrap_or(768) - BOTTOM_Y)
                        .unwrap_or(0),
                ),
                0,
                scale,
            ),
            dialog_text: grown(
                (
                    crate::dialog::TEXT_VEIL.0,
                    crate::dialog::TEXT_VEIL.1,
                    CANVAS_WIDTH - u32::try_from(crate::dialog::TEXT_VEIL.0).unwrap_or(0),
                    CANVAS_HEIGHT - u32::try_from(crate::dialog::TEXT_VEIL.1).unwrap_or(0),
                ),
                4,
                scale,
            ),
            build_row: grown(
                (
                    GROUP_SLOT_X0,
                    QUICK_SELECT_Y + GROUP_SLOT_SIZE,
                    u32::try_from(GROUP_SLOT_PITCH * i32::try_from(WORKER_SLOTS).unwrap_or(6))
                        .unwrap_or(258),
                    BUILD_BUTTON_SIZE.1,
                ),
                2,
                scale,
            ),
            scale,
        }
    }

    /// The options dialog's rectangle: the compact in-game menu page, or the settings panel,
    /// in surface pixels.
    pub fn menu(&self, page: u8) -> Rect {
        let area = if page == 0 {
            crate::options::MENU_PANEL
        } else {
            (
                crate::options::PANEL_IN_GAME.0,
                crate::options::PANEL_IN_GAME.1,
                crate::options::PANEL_SIZE.0,
                crate::options::PANEL_SIZE.1,
            )
        };
        grown(area, 2, self.scale)
    }
}

/// The canvas box of the command strip's five icons: the row between the notice line and the
/// detail window's frame. The strip is drawn on the window measured from the art
/// ([`crate::frame_fit`], the rule `crate::cmdstrip` states), which sits a few pixels above the
/// canvas row at most sizes, so the box reaches from the notice down to the frame's top edge.
fn strip_box() -> Area {
    let top = BOTTOM_Y - 10;
    let bottom = DETAIL_WINDOW.1;
    (
        0,
        top,
        u32::try_from(DETAIL_WINDOW.0 + i32::try_from(DETAIL_WINDOW.2).unwrap_or(0) + 8)
            .unwrap_or(178),
        u32::try_from(bottom - top).unwrap_or(80),
    )
}

/// The area covering a life line and the mana line under it.
fn bar_pair(life: Area, mana: Area) -> Area {
    let bottom = mana.1 + i32::try_from(mana.3).unwrap_or(0);
    (
        life.0,
        life.1,
        life.2,
        u32::try_from(bottom - life.1).unwrap_or(0),
    )
}

/// An [`Area`] on a surface, grown by `by` canvas pixels on every side (at least one pixel).
fn grown(a: Area, by: i32, scale: UiScale) -> Rect {
    let (x, y, w, h) = scaled_rect(a, scale);
    let (gx, gy) = (scale.x(by).max(1), scale.y(by).max(1));
    Rect::new(
        x - gx,
        y - gy,
        w + 2 * u32::try_from(gx).unwrap_or(1),
        h + 2 * u32::try_from(gy).unwrap_or(1),
    )
}

/// The canvas size the HUD is laid out for.
pub const HUD_CANVAS: (u32, u32) = (CANVAS_WIDTH, CANVAS_HEIGHT);

#[cfg(test)]
mod tests {
    use super::*;

    /// 0x00A48A70 (round 2 rest239): the detail view's level row shows for the avatar and for a
    /// selected hostile figure (relation 2), not for an own/friendly/neutral unit.
    #[test]
    fn the_detail_level_row_shows_for_the_avatar_and_a_hostile_figure() {
        let avatar = HudState {
            level: 5,
            unit_selected: false,
            tip_facts: TipFacts::Own,
            ..HudState::default()
        };
        let own = HudState {
            level: 5,
            unit_selected: true,
            tip_facts: TipFacts::Own,
            ..HudState::default()
        };
        let hostile = HudState {
            level: 5,
            unit_selected: true,
            tip_facts: TipFacts::Hostile,
            ..HudState::default()
        };
        let neutral = HudState {
            level: 5,
            unit_selected: true,
            tip_facts: TipFacts::NameOnly,
            ..HudState::default()
        };
        let mut no_level = avatar.clone();
        no_level.level = 0;
        assert!(detail_level_row(&avatar));
        assert!(!detail_level_row(&own));
        assert!(detail_level_row(&hostile));
        assert!(!detail_level_row(&neutral));
        assert!(!detail_level_row(&no_level));
    }

    /// 0x00A2F7D0 (round 2 rest239): kind 8's fixed square alpha is `int(255 - fade * 1.5 *
    /// 255)` with `fade = age / 6000 ms`, from 255 at birth to 63 near its 3 s cull.
    #[test]
    fn the_kind8_alert_alpha_falls_from_255_to_63() {
        assert_eq!(alert_kind8_alpha(0), 255);
        assert_eq!(alert_kind8_alpha(10), 191, "1 s: fade 1/6");
        assert_eq!(alert_kind8_alpha(20), 127, "2 s: fade 1/3");
        assert_eq!(alert_kind8_alpha(29), 70, "just before the 3 s cull");
        assert_eq!(alert_kind8_alpha(30), 63, "at 3 s: fade 0.5");
    }

    /// A mod UI's action grid: square cells inside the element, none touching another, and a
    /// click finds the cell it lands in (and nothing in a gap).
    #[test]
    fn a_mod_ui_grid_has_square_separate_cells_inside_its_rect() {
        for rect in [
            Rect::new(100, 50, 660, 120),
            Rect::new(0, 0, 880, 160),
            Rect::new(7, 9, 300, 300),
        ] {
            let mut cells = Vec::new();
            for row in 0..GRID_ROWS {
                for column in 0..GRID_COLUMNS {
                    let cell = grid_cell(rect, column, row).unwrap();
                    assert_eq!(cell.w, cell.h);
                    assert!(cell.x >= rect.x && cell.y >= rect.y);
                    assert!(cell.x + cell.w as i32 <= rect.x + rect.w as i32);
                    assert!(cell.y + cell.h as i32 <= rect.y + rect.h as i32);
                    let (cx, cy) = (cell.x + cell.w as i32 / 2, cell.y + cell.h as i32 / 2);
                    assert_eq!(grid_hit(rect, cx, cy), Some((column, row)));
                    cells.push(cell);
                }
            }
            for (i, a) in cells.iter().enumerate() {
                for b in cells.iter().skip(i + 1) {
                    let overlap = a.x < b.x + b.w as i32
                        && b.x < a.x + a.w as i32
                        && a.y < b.y + b.h as i32
                        && b.y < a.y + a.h as i32;
                    assert!(!overlap, "{a:?} {b:?}");
                }
            }
        }
        assert_eq!(grid_cell(Rect::new(0, 0, 20, 4), 0, 0), None);
        assert_eq!(grid_cell(Rect::new(0, 0, 660, 120), GRID_COLUMNS, 0), None);
    }

    /// UI-MOD-21: one row is the rule and sits at the grid's foot; the second row stacks above it
    /// only when the selection has both; a click in an empty slot is nobody's.
    #[test]
    fn a_mod_ui_grid_shows_one_row_at_its_foot_unless_the_selection_has_more() {
        let rect = Rect::new(0, 0, 720, 144);
        assert_eq!(grid_slots([true, false]), [(0, 1)]);
        assert_eq!(grid_slots([false, true]), [(1, 1)]);
        assert_eq!(grid_slots([true, true]), [(0, 0), (1, 1)]);
        assert!(grid_slots([false, false]).is_empty());
        let bottom = grid_cell(rect, 3, 1).unwrap();
        let top = grid_cell(rect, 3, 0).unwrap();
        let centre = |c: Rect| (c.x + c.w as i32 / 2, c.y + c.h as i32 / 2);
        // One row: the command row in the bottom slot, nothing above it.
        let (bx, by) = centre(bottom);
        let (tx, ty) = centre(top);
        assert_eq!(grid_hit_rows(rect, [true, false], bx, by), Some((3, 0)));
        assert_eq!(grid_hit_rows(rect, [true, false], tx, ty), None);
        // Both rows: the command row above, the quick row below.
        assert_eq!(grid_hit_rows(rect, [true, true], tx, ty), Some((3, 0)));
        assert_eq!(grid_hit_rows(rect, [true, true], bx, by), Some((3, 1)));
        // The frame's band is the shown rows only.
        let one = grid_band(rect, [true, false]).unwrap();
        assert_eq!((one.y, one.h), (bottom.y, bottom.h));
        let two = grid_band(rect, [true, true]).unwrap();
        assert_eq!(two.y, top.y);
        assert_eq!(two.y + two.h as i32, bottom.y + bottom.h as i32);
        assert_eq!(grid_band(rect, [false, false]), None);
    }

    /// minimap40: a scaled dot's outline is a soft edge one pixel round the body, never the
    /// shipped solid disc, and never darker than `SOFT_RING_ALPHA`.
    #[test]
    fn the_soft_ring_is_one_pixel_wide_and_translucent() {
        // A 9x9 box: a 3x3 opaque body in the middle, a solid opaque outline over all of it.
        let (cols, rows) = (9usize, 9usize);
        let mut body = vec![[255, 255, 255, 0]; cols * rows];
        for y in 3..6 {
            for x in 3..6 {
                body[y * cols + x] = [255, 255, 255, 255];
            }
        }
        let outline = vec![[0, 0, 0, 255]; cols * rows];
        let ring = soft_ring(&body, &outline, cols, rows);
        let a = |x: usize, y: usize| ring[y * cols + x][3];
        let max = (SOFT_RING_ALPHA * 255.0).round() as u8;
        assert_eq!(a(4, 4), max, "under the body");
        assert_eq!(a(2, 4), max, "one pixel out");
        assert_eq!(a(1, 4), 0, "two pixels out: no ring");
        assert_eq!(a(0, 0), 0, "the corner: no ring");
        assert!(ring.iter().all(|t| t[..3] == [0, 0, 0] && t[3] <= max));
    }

    #[test]
    fn a_multi_cell_draws_a_life_and_a_mana_line_above_its_border() {
        // UI-INGAME-002: the original's cells carry both lines (`sbState6-i`), life over mana, in
        // the black strip above the border (Screenshots/original_multiselect_heroes.png).
        let cell = MultiCell {
            life: (10, 10),
            mana: (5, 10),
            count: 1,
            ..MultiCell::default()
        };
        let area = multi_cell(3, 0);
        let mut surface = Surface::new(1024, 768).unwrap();
        draw_multi_bars(&mut surface, UiScale::IDENTITY, area, &cell);
        let (life, mana) = multi_bars(area);
        let at = |a: Area, dx: i32| {
            surface
                .pixel(
                    u32::try_from(a.0 + dx).unwrap(),
                    u32::try_from(a.1).unwrap(),
                )
                .unwrap()
        };
        // Life is full across the cell; mana is half: its left half is blue, its right is not.
        assert_eq!(at(life, 0)[..3], MULTI_LIFE_COLOUR[..3]);
        assert_eq!(at(life, 50)[..3], MULTI_LIFE_COLOUR[..3]);
        assert_eq!(at(mana, 2)[..3], MULTI_MANA_COLOUR[..3]);
        assert_ne!(at(mana, 48)[..3], MULTI_MANA_COLOUR[..3]);
        // The lines lie above the cell, life over mana.
        assert!(life.1 + 2 <= mana.1 && mana.1 + 2 <= area.1);
    }

    #[test]
    fn each_worker_slot_shows_its_own_races_face() {
        // The slot's picture names the slot's race (0x00D83908 through 0x00C06A88).
        for (race, mesh) in WORKER_SLOT_RACES.iter().zip(WORKER_SLOT_MESHES) {
            let name = usize::from(*race)
                .checked_sub(1)
                .and_then(|i| crate::rtspanel::CUE_RACES.get(i));
            assert_eq!(
                name.map(|n| format!("ui_btn_race_{n}")),
                Some(mesh.to_string())
            );
        }
    }

    #[test]
    fn the_button_counts_count_up_from_the_bottom_edge() {
        // 0x009DF550: group label 0 at (4, 36), worker labels 0/1 at (5, 14)/(5, 36), anchored to
        // the bottom of the 43-px buttons: the group count and the available workers top-left,
        // the selected workers middle-left (r66; before, the group count sat at the bottom and
        // the worker counts the other way round).
        let group = control_group_button(0);
        assert_eq!(group_count_at(0), (group.0 + 4, group.1 + 7));
        let slot = group_slot(0);
        assert_eq!(worker_count_at(0, true), (slot.0 + 5, slot.1 + 7));
        assert_eq!(worker_count_at(0, false), (slot.0 + 5, slot.1 + 29));
    }

    #[test]
    fn a_blit_paints_the_same_pixels_as_per_texel_blends() {
        // A 9x7 picture with every alpha class, blitted at origins that clip it: the span
        // blit leaves exactly the pixels blending each texel on its own leaves, and the
        // tracked extent agrees.
        let bytes: Vec<u8> = (0..9 * 7 * 4)
            .map(|i| match i % 4 {
                3 => ((i / 4) * 53 % 256) as u8, // alpha: every class
                _ => (i * 29 % 256) as u8,
            })
            .collect();
        let pic = Surface::from_frame(sf_render::gpu::Frame {
            width: 9,
            height: 7,
            rgba8: bytes,
        })
        .unwrap();
        for (x, y) in [(0, 0), (5, 3), (-3, 2), (7, 5)] {
            for clip in [
                None,
                Some(Rect::new(2, 1, 5, 4)),
                Some(Rect::new(-2, -2, 12, 12)),
            ] {
                let mut span = Surface::new(12, 9).unwrap();
                let mut one = Surface::new(12, 9).unwrap();
                span.set_clip(clip);
                one.set_clip(clip);
                span.track(true);
                one.track(true);
                blit(&mut span, &pic, x, y);
                for sy in 0..7u32 {
                    for sx in 0..9u32 {
                        let Some(px) = pic.pixel(sx, sy) else {
                            continue;
                        };
                        if px[3] == 0 {
                            continue;
                        }
                        if let (Ok(dx), Ok(dy)) = (
                            u32::try_from(i64::from(x) + i64::from(sx)),
                            u32::try_from(i64::from(y) + i64::from(sy)),
                        ) {
                            one.blend_premultiplied(dx, dy, px);
                        }
                    }
                }
                assert_eq!(span.touched(), one.touched(), "origin ({x}, {y})");
                assert_eq!(
                    span.into_frame().rgba8,
                    one.into_frame().rgba8,
                    "origin ({x}, {y}), clip {clip:?}"
                );
            }
        }
    }

    #[test]
    fn a_recast_runs_down_left_to_right_and_counts_whole_seconds() {
        let full = Cooldown {
            remaining_ms: 2000,
            total_ms: 2000,
        };
        assert_eq!(cooldown_view(full), (0.0, 2));
        let half = Cooldown {
            remaining_ms: 1000,
            total_ms: 2000,
        };
        assert_eq!(cooldown_view(half), (0.5, 1));
        let nearly = Cooldown {
            remaining_ms: 200,
            total_ms: 2000,
        };
        let (elapsed, seconds) = cooldown_view(nearly);
        assert!((elapsed - 0.9).abs() < 1e-6, "the grey has almost gone");
        assert_eq!(seconds, 1, "a part second still reads 1");
        assert_eq!(
            cooldown_view(Cooldown {
                remaining_ms: 0,
                total_ms: 2000
            }),
            (1.0, 0),
            "ready: no grey left and no number"
        );
    }

    #[test]
    fn the_command_row_is_ten_buttons_at_the_spec_positions() {
        let commands: Vec<Area> = button_areas()
            .into_iter()
            .filter(|(a, _)| matches!(a, HudAction::Command(_)))
            .map(|(_, r)| r)
            .collect();
        assert_eq!(commands.len(), 10);
        // Local x = 197 + 50 i, y = 191, 46 x 46; the panel's top edge is 527.
        for (i, r) in commands.iter().enumerate() {
            assert_eq!(*r, (197 + 50 * i as i32, 527 + 191, 46, 46));
        }
        let small: Vec<i32> = button_areas()
            .into_iter()
            .filter(|(a, _)| {
                matches!(
                    a,
                    HudAction::Monument | HudAction::Formation | HudAction::Inventory
                )
            })
            .map(|(_, r)| r.0)
            .collect();
        assert_eq!(small, vec![731, 764, 797]);
    }

    #[test]
    fn one_formation_button_cycles_the_kinds() {
        use sf_view::formation::kind;
        let formation: Vec<Area> = button_areas()
            .into_iter()
            .filter(|(a, _)| matches!(a, HudAction::Formation))
            .map(|(_, r)| r)
            .collect();
        assert_eq!(formation, vec![(764, 527 + 191, 28, 46)]);
        assert_eq!(next_formation_kind(kind::LOOSE), kind::CIRCLE);
        assert_eq!(next_formation_kind(kind::CIRCLE), kind::TWO_ROWS);
        assert_eq!(next_formation_kind(kind::TWO_ROWS), kind::SEMICIRCLE);
        assert_eq!(next_formation_kind(kind::SEMICIRCLE), kind::BLOCK);
        assert_eq!(next_formation_kind(kind::BLOCK), kind::LOOSE);
        assert_eq!(
            next_formation_kind(0),
            kind::LOOSE,
            "a kind outside the cycle starts at loose"
        );
    }

    #[test]
    fn quick_select_slots_follow_the_spec() {
        assert_eq!(hero_slot(0), (80, 31, 43, 52));
        assert_eq!(hero_slot(4), (252, 31, 43, 52));
        assert_eq!(group_slot(0), (752, 31, 43, 43));
        assert_eq!(group_slot(5), (967, 31, 43, 43));
        assert_eq!(OPTIONS_BUTTON, (908, 3, 98, 18));
        assert_eq!(CLOCK, (794, 3, 109, 18));
    }

    /// 0x009F0DD0's attack arm: the scale from 11 cells on, and the state texts per column.
    #[test]
    fn the_attack_cell_shrinks_later_than_a_spell_and_says_its_state() {
        let cell = |excess, ready| QuickAttack {
            row: 0,
            excess,
            ready,
        };
        assert_eq!(cell(10, true).scale(), 1.0);
        assert!((cell(40, true).scale() - 0.6).abs() < 1e-6);
        assert_eq!(cell(90, true).scale(), 0.33);
        let tip = |c: QuickAttack, avatar| c.tip_id(avatar, false, true);
        assert_eq!(tip(cell(0, true), true), Some(0xBF));
        assert_eq!(tip(cell(40, true), true), Some(0xAF));
        assert_eq!(tip(cell(0, false), true), Some(0x201));
        assert_eq!(tip(cell(0, true), false), Some(0xBF));
        assert_eq!(tip(cell(40, true), false), Some(0xB4));
        assert_eq!(tip(cell(0, false), false), Some(0xB1));
        assert_eq!(cell(0, true).tip_id(true, true, false), Some(0x202));
        assert_eq!(cell(5, true).tip_id(true, true, true), None);
    }

    #[test]
    fn a_quick_cell_shrinks_with_the_distance_outside_the_range_and_greys_far_out() {
        // 0x009F0DD0: in range full size; 1..=50 by 1 - d/50 within 0.33..0.8; from 51 on 0.33, greyed.
        assert_eq!(quick_reach_look(0), (1.0, true));
        assert_eq!(quick_reach_look(1), (0.8, true));
        assert!((quick_reach_look(25).0 - 0.5).abs() < 1e-6);
        assert_eq!(quick_reach_look(45), (0.33, true));
        assert_eq!(quick_reach_look(50), (0.33, true));
        assert_eq!(quick_reach_look(51), (0.33, false));
    }

    #[test]
    fn the_quick_spell_bar_is_twelve_rows_of_six_cells() {
        // The avatar's column is one 38-px row lower than the heroes' (CUiMain 0x009DF550).
        assert_eq!(quick_spell_cell(0, 0), (23, 93, 38, 38));
        assert_eq!(quick_spell_cell(0, 11), (23, 93 + 38 * 11, 38, 38));
        // The five hero columns line up under the hero slots (x = 82 + 43 i, y = 83).
        assert_eq!(quick_spell_cell(1, 0), (82, 83, 38, 38));
        assert_eq!(quick_spell_cell(5, 0), (82 + 43 * 4, 83, 38, 38));
        assert_eq!(quick_spell_cell(5, 11), (82 + 43 * 4, 83 + 38 * 11, 38, 38));
        assert_eq!(QUICK_SPELL_COLUMNS, 6);
        assert_eq!(QUICK_SPELL_ROWS, 12);
    }

    #[test]
    fn the_global_build_button_sits_exactly_below_the_worker_icon() {
        // The owner's round-36 finding: the build icon hangs under the **occupied** worker slot,
        // centred on the 43-px icon - not under slot 0 (the human race sits in slot 5, so slot 0
        // is empty in the campaign). The row fills from the right (`WORKER_SLOT_RACES`).
        for slot in 0..WORKER_SLOTS {
            let worker = group_slot(slot);
            let build = build_button(slot);
            let inset = (GROUP_SLOT_SIZE - build.2 as i32) / 2;
            assert_eq!(build.0, worker.0 + inset, "slot {slot}: centred");
            assert!(
                build.0 + build.2 as i32 <= worker.0 + GROUP_SLOT_SIZE,
                "slot {slot}: inside the worker icon"
            );
            assert_eq!(
                build.1,
                worker.1 + GROUP_SLOT_SIZE,
                "slot {slot}: one worker row below it"
            );
            assert_eq!((build.2, build.3), BUILD_BUTTON_SIZE);
        }
        // The probe's anchor is the primary (human) slot, the row's last.
        assert_eq!(BUILD_BUTTON, build_button(WORKER_SLOTS - 1));
    }

    #[test]
    fn the_detail_view_rune_power_indicator_sits_in_the_detail_window() {
        // The icon and its label are inside the detail view (4, 600, 166, 145), the label to the
        // right of the 26-px icon (CUiMainDetailView 0x00A43510: x = 72 and x = 119).
        for (x, y, w, h) in [
            (
                DETAIL_RUNE_ICON.0,
                DETAIL_RUNE_ICON.1,
                DETAIL_RUNE_ICON.2 as i32,
                DETAIL_RUNE_ICON.3 as i32,
            ),
            (DETAIL_RUNE_LABEL.0, DETAIL_RUNE_LABEL.1, 0, 0),
        ] {
            assert!(
                x >= DETAIL_WINDOW.0
                    && y >= DETAIL_WINDOW.1
                    && x + w <= DETAIL_WINDOW.0 + DETAIL_WINDOW.2 as i32
                    && y + h <= DETAIL_WINDOW.1 + DETAIL_WINDOW.3 as i32,
                "({x}, {y}) is inside the detail window"
            );
        }
        assert!(DETAIL_RUNE_LABEL.0 > DETAIL_RUNE_ICON.0 + DETAIL_RUNE_ICON.2 as i32);
        // D1: right above the hero name, clear of it.
        assert!(DETAIL_RUNE_ICON.1 + DETAIL_RUNE_ICON.3 as i32 <= DETAIL_NAME_Y);
        assert!(DETAIL_NAME_Y - (DETAIL_RUNE_ICON.1 + DETAIL_RUNE_ICON.3 as i32) < 20);
    }

    #[test]
    fn the_resource_slots_do_not_overlap() {
        for i in 0..6 {
            let icon_end = RESOURCE_ICON_X[i] + 21;
            let next_icon = RESOURCE_ICON_X[i + 1];
            assert!(RESOURCE_LABEL_RIGHT[i] > icon_end && RESOURCE_LABEL_RIGHT[i] < next_icon);
        }
    }

    #[test]
    fn the_click_through_ranges_give_the_click_to_the_world() {
        // Bottom panel: the top 67 rows and the middle window are the world's.
        assert!(!blocks_pointer(500, 527 + 10, false));
        assert!(!blocks_pointer(500, 527 + 100, false));
        assert!(!blocks_pointer(174, 527 + 67, false));
        // The left block, the right block and the strip below the window are the panel's.
        assert!(blocks_pointer(80, 527 + 100, false));
        assert!(blocks_pointer(173, 527 + 100, false));
        assert!(blocks_pointer(850, 527 + 100, false));
        assert!(blocks_pointer(500, 527 + 188, false));
        assert!(blocks_pointer(500, 527 + 240, false));
        // Above the panel is the world.
        assert!(!blocks_pointer(500, 526, false));
        // The window's last row (local y 187) is still the world's, the next one is not.
        assert!(!blocks_pointer(500, 527 + 187, false));
    }

    #[test]
    fn the_top_bar_blocks_only_its_upper_strip_and_its_buttons() {
        // y < 29 belongs to the bar, except the 98 x 18 hole at (908, 3).
        assert!(blocks_pointer(300, 10, false));
        assert!(blocks_pointer(907, 10, false));
        assert!(blocks_pointer(910, 10, false), "the options button");
        assert!(blocks_pointer(1010, 10, false));
        // Below the strip the world gets the click ...
        assert!(!blocks_pointer(500, 40, false));
        assert!(!blocks_pointer(500, 90, false));
        // ... except on the quick-select buttons.
        assert!(blocks_pointer(30, 40, false), "avatar button");
        assert!(!blocks_pointer(70, 40, false), "between avatar and heroes");
    }

    #[test]
    fn the_minimap_blocks_clicks_and_a_dialog_blocks_the_whole_panel() {
        assert!(blocks_pointer(900, 700, false));
        assert!(blocks_pointer(1023, 767, false));
        assert!(!blocks_pointer(700, 600, false));
        assert!(blocks_pointer(500, 527 + 100, true));
        assert!(blocks_pointer(500, 527 + 10, true));
    }

    #[test]
    fn bars_fill_in_proportion_and_clamp() {
        assert_eq!(fill_width(163, 50, 100), 81);
        assert_eq!(fill_width(163, 100, 100), 163);
        assert_eq!(fill_width(163, 150, 100), 163);
        assert_eq!(fill_width(163, -5, 100), 0);
        assert_eq!(fill_width(163, 5, 0), 0);
    }

    #[test]
    fn the_avatar_bars_show_the_avatars_fill_not_an_empty_trough() {
        // Golden triage (2026-11-23) read the 4-px-block downscale of a 1-px full line as an
        // "empty trough". The lines over the avatar portrait are filled in proportion to the
        // avatar's own life and mana, on any canvas scale.
        for scale in [UiScale::IDENTITY, UiScale::filling(1280, 720)] {
            let mut surface = Surface::new(1280, 800).unwrap();
            draw_thin_bar(&mut surface, scale, AVATAR_LIFE, (50, 100), LIFE_COLOUR);
            draw_thin_bar(&mut surface, scale, AVATAR_MANA, (100, 100), MANA_COLOUR);
            let (lx, ly, lw, _) = scaled_rect(AVATAR_LIFE, scale);
            let (mx, my, mw, _) = scaled_rect(AVATAR_MANA, scale);
            let at = |x: i32, y: i32| {
                surface
                    .pixel(u32::try_from(x).unwrap(), u32::try_from(y).unwrap())
                    .unwrap()
            };
            let lw = i32::try_from(lw).unwrap();
            let mw = i32::try_from(mw).unwrap();
            assert_eq!(at(lx + 1, ly)[..3], LIFE_COLOUR[..3], "life fill, left");
            assert_ne!(at(lx + lw - 2, ly)[..3], LIFE_COLOUR[..3], "life is half");
            assert_eq!(at(mx + 1, my)[..3], MANA_COLOUR[..3], "mana fill, left");
            assert_eq!(at(mx + mw - 1, my)[..3], MANA_COLOUR[..3], "mana full");
        }
    }

    #[test]
    fn portrait_windows_scale_with_the_surface() {
        // The detail window is the frame's inner rectangle, 166 x 166 (round 43).
        assert_eq!(
            portrait_pixels(DETAIL_WINDOW, UiScale::IDENTITY),
            (166, 166)
        );
        let big = UiScale::filling(3840, 2160);
        let (w, h) = portrait_pixels(DETAIL_WINDOW, big);
        assert!((w as i32 - 622).abs() <= 2 && (h as i32 - 467).abs() <= 2);
    }

    /// UI-01-195: the dialog's two squares are the engine's 167 x 167 views at (3, 597) and
    /// (854, 597) on the 1024 x 768 canvas, stretched with the layout (UI-01-02: each axis on its
    /// own). At 1024 x 768 the quads read back verbatim; the other two sizes are the ones the
    /// owner plays and the scenario captures.
    #[test]
    fn the_dialog_squares_are_the_engines_167_px_views() {
        assert_eq!(
            scaled_rect(DIALOG_PORTRAIT_LEFT, UiScale::IDENTITY),
            (3, 597, 167, 167)
        );
        assert_eq!(
            scaled_rect(DIALOG_PORTRAIT_RIGHT, UiScale::IDENTITY),
            (854, 597, 167, 167)
        );
        // 1920 x 1080: x and width by 1.875, y and height by 1.40625 (rounded edges).
        let hd = UiScale::filling(1920, 1080);
        assert_eq!(scaled_rect(DIALOG_PORTRAIT_LEFT, hd), (6, 840, 313, 234));
        assert_eq!(
            scaled_rect(DIALOG_PORTRAIT_RIGHT, hd),
            (1601, 840, 313, 234)
        );
        // 1280 x 720 (the dialog_portraits capture): 1.25 and 0.9375.
        let hd720 = UiScale::filling(1280, 720);
        assert_eq!(scaled_rect(DIALOG_PORTRAIT_LEFT, hd720), (4, 560, 209, 156));
        assert_eq!(
            scaled_rect(DIALOG_PORTRAIT_RIGHT, hd720),
            (1068, 560, 208, 156)
        );
        // The busts are rendered at the square's own pixel size, as the detail window's are.
        for (area, scale) in [
            (DIALOG_PORTRAIT_LEFT, UiScale::IDENTITY),
            (DIALOG_PORTRAIT_RIGHT, UiScale::IDENTITY),
            (DIALOG_PORTRAIT_LEFT, hd),
            (DIALOG_PORTRAIT_RIGHT, hd),
        ] {
            let (_, _, w, h) = scaled_rect(area, scale);
            assert_eq!(portrait_pixels(area, scale), (w, h));
        }
    }

    #[test]
    fn the_status_icons_flow_from_the_windows_right_edge() {
        let right = DETAIL_WINDOW.0 + DETAIL_WINDOW.2 as i32;
        // The first column's right edge is the engine's 3 px inside the window edge, on every row.
        for k in 0..STATUS_ICONS {
            let a = status_slot(k);
            assert_eq!(a.0 + a.2 as i32, right - 3, "slot {k}");
            assert_eq!(
                a.1,
                STATUS_Y + STATUS_PITCH * k as i32,
                "slot {k}: rows stack down"
            );
        }
        // The next column sits one pitch to its left, in the same rows.
        let (first, second) = (status_slot(0), status_slot(STATUS_ICONS));
        assert_eq!(second.0, first.0 - STATUS_PITCH);
        assert_eq!(second.1, first.1);
        // Everything stays inside the window and clear of its left half's spell strip.
        for k in 0..2 * STATUS_ICONS {
            let a = status_slot(k);
            assert!(
                a.0 > DETAIL_WINDOW.0 + 80,
                "slot {k} stays in the right half"
            );
            assert!(
                a.1 + a.3 as i32 <= XP_FRAME.1,
                "slot {k} stays above the experience bar"
            );
        }
    }
}

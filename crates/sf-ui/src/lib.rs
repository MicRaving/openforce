// SPDX-License-Identifier: GPL-3.0-or-later
//! `sf-ui`: the menu and panel framework and the game's screens, drawn with the original art
//! (owner decision: original layout and art; `docs/spec/UI-01.md`).
//!
//! # Shape
//!
//! * [`widget`]: a [`Screen`] is a flat widget tree (image, label, button) on the 1024x768
//!   canvas, with pointer handling (hit test, press/release, click) and drawing onto a
//!   `sf_render::hud::Surface`, the same CPU surface the HUD and the PNG capture path use.
//! * [`skin`] / [`assets`]: skins are the flat quads of the `.msb` meshes (`UI-01-03`);
//!   textures and meshes come from an [`AssetSource`] (a directory or the mounted VFS).
//! * [`text`]: UI strings (chunks 2058 -> 2016) and the engine's font faces.
//! * [`viewport`]: the canvas and its scaling into a window (scaling is **draft**).
//! * [`addons`] / [`main_menu`]: which expansions are installed, and the main menu itself.
//! * [`charcreate`]: the character-creation screen (`UI-01-21`): name, school, attributes and
//!   the saved characters.
//! * [`hud`] / [`dialog`]: the in-game HUD over the 3D view, and the dialog window (turn state
//!   machine and box).
//!
//! # Hosting a screen
//!
//! The app owns the window and the event loop. Per frame it
//!
//! 1. maps the pointer with [`Viewport::to_canvas`] and calls [`Screen::pointer_move`],
//!    [`Screen::pointer_down`] and [`Screen::pointer_up`] (the last returns the screen's action,
//!    for the main menu a [`MenuAction`], which the app handles);
//! 2. clears a `Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT)`, calls [`Screen::draw`], and shows
//!    `Viewport::present(&canvas)` (or uploads the canvas) in the window.
//!
//! [`render_png`] does the same offscreen for captures and tests.
//!
//! Nothing here reads the simulation; a screen is built from the install's data and holds only
//! pointer state.

#![cfg_attr(
    test,
    allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)
)]

pub mod addons;
pub mod assets;
pub mod barfill;
pub mod buildmenu;
pub mod bust;
pub mod bustjob;
pub mod charcreate;
pub mod charwin;
pub mod cmdstrip;
pub mod combo;
pub mod cursor;
pub mod custom;
pub mod dialog;
pub mod endgame;
pub mod extra_hints;
pub mod frame_fit;
pub mod freegame;
pub mod game_speed;
pub mod hintbar;
pub mod hud;
mod hud_cutout;
pub mod infobox;
pub mod inventory;
pub mod itemsort;
pub mod itemtip;
pub mod keymap;
pub mod lanmods;
pub mod loading;
pub mod main_menu;
pub mod minimap;
pub mod mod_layout;
pub mod mod_ui;
pub mod modelcam;
pub mod modspage;
pub mod netbox;
pub mod numbers;
pub mod options;
pub mod options_ambient;
pub mod options_birds;
pub mod options_cloth;
pub mod options_collapse;
pub mod options_dialogcam;
pub mod options_expert;
pub mod options_gfxperf;
pub mod options_health;
pub mod options_language;
pub mod options_levels;
pub mod options_mods;
pub mod options_normalmaps;
pub mod options_sound;
pub mod options_statusicons;
pub mod options_traces;
pub mod options_variety;
pub mod own_text;
pub mod paint;
pub mod pregame;
pub mod quest_maps;
pub mod questbook;
pub mod rtspanel;
pub mod save_load;
pub mod scrollbar;
pub mod skin;
pub mod spans;
mod spellicons;
pub mod spelltip;
pub mod statistics;
pub mod text;
pub mod tipdata;
pub mod tooltip;
pub mod trade;
pub mod travel;
pub mod tree;
#[cfg(test)]
mod uifix_tests;
pub mod viewport;
pub mod widget;

use std::path::Path;

use sf_render::hud::Surface;
use sf_render::R;

pub use addons::AddOns;
pub use assets::{
    band_stats, hd_sheet_cost, hd_sheet_counts, hd_sheet_matches, texture_bytes,
    texture_candidates, trim_bands, AssetLoader, AssetSource, DirSource, HdSheets, LooseOver,
    OverlaySource, SheetCache, Texture,
};
pub use buildmenu::{BarHit, BuildEntry, BuildMenuArt, BuildMenuView, PanelPlace};
pub use bust::Bust;
pub use charcreate::{AbilityNames, CharAction, CharCreate, CharEntry, CharOutcome, Side};
pub use charwin::{
    AbilityLine, CharEvent, CharTexts, CharView, CharWindow, ItemArt, ItemRow, LootClick, StatLine,
};
pub use cmdstrip::{CommandMode, StripState};
pub use combo::{ComboArt, ComboBox};
pub use cursor::{CursorArt, GameCursor};
pub use dialog::{
    DialogCmd, DialogController, DialogView, DialogWords, Speaker, TalkStep, VoiceStatus,
};
pub use endgame::{EndKind, SessionEnd, TeamPlayer};
pub use freegame::{
    FreeGameAction, FreeGameEvent, FreeGamePanel, FreeGameSetup, MapEntry, SeatInfo, SlotKind,
};
pub use hud::{
    alert_colour, alliance_colour, next_formation_kind, Cooldown, DotKind, FormationUi, Hud,
    HudAction, HudScene, HudState, MapAlert, MapDot, PlayerRow, SpellSlotState, WorkerSlot,
    ALLIANCE_COLOURS, FORMATION_CYCLE, MAP_ALERT_SECONDS,
};
pub use inventory::{InventoryPanel, InventoryRow, InventoryView};
pub use keymap::{
    action_label, action_name, info, key_name, parse_key, Action, Binding, KeyMap, Scope, ACTIONS,
};
pub use main_menu::{Campaign, MainMenuOptions, MenuAction};
pub use minimap::{CameraMark, MinimapInputs, MinimapView};
pub use options::{
    Context as OptionsContext, OptionsEvent, OptionsPicture, OptionsWindow, Settings,
};
pub use paint::{Paint, TextAlign};
pub use pregame::{ImportEntry, PreTitle, Pregame, PregameAction};
pub use questbook::{Page, QuestEntry, QuestTexts, QuestWindow, QuestbookData, Tab, WindowClick};
pub use save_load::{
    format_stamp, mod_mismatch, ListStyle, SaveLoadEvent, SaveLoadMode, SaveLoadPicture,
    SaveLoadWindow, SaveLook, SaveRow, SaveTuning,
};
pub use scrollbar::{ScrollBarArt, ScrollBarParts, ScrollHit};
pub use skin::{Skin, SkinCache, SkinQuad, UiScale};
pub use text::{FontSet, TagTexts, UiStrings};
pub use tooltip::Tip;
pub use trade::{
    ClickKeys, Side as TradeSide, TradeAction, TradeRow, TradeTexts, TradeView, TradeWindow,
};
pub use travel::{TravelArt, TravelClick, TravelRow, TravelWindow};
pub use viewport::{Viewport, CANVAS_HEIGHT, CANVAS_WIDTH};
pub use widget::{
    Align, Button, ButtonSkins, ButtonState, DrawReport, Image, Label, Overflow, Screen, Widget,
    WidgetMark,
};

/// Draw a screen onto a fresh canvas-sized surface (opaque black underneath).
pub fn render_canvas<A: Copy>(screen: &Screen<A>, fonts: &FontSet) -> R<(Surface, DrawReport)> {
    let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT)?;
    canvas.fill([0, 0, 0, 255]);
    let report = screen.draw(&mut canvas, fonts);
    Ok((canvas, report))
}

/// Draw a screen and write it as a PNG through the renderer's capture path.
pub fn render_png<A: Copy>(screen: &Screen<A>, fonts: &FontSet, path: &Path) -> R<DrawReport> {
    let (canvas, report) = render_canvas(screen, fonts)?;
    sf_render::write_png(path, &canvas.into_frame())?;
    Ok(report)
}

/// Draw a screen directly at window resolution: the 1024x768 layout is stretched to fill
/// `width` x `height` (each axis on its own, as the original does on a widescreen display;
/// `UI-01-02`). `fonts` should be loaded for `height` (see [`FontSet::load`]).
pub fn render_filling<A: Copy>(
    screen: &Screen<A>,
    fonts: &FontSet,
    width: u32,
    height: u32,
) -> R<(Surface, DrawReport)> {
    let mut surface = Surface::new(width, height)?;
    surface.fill([0, 0, 0, 255]);
    let report = screen.draw_scaled(&mut surface, fonts, UiScale::filling(width, height));
    Ok((surface, report))
}

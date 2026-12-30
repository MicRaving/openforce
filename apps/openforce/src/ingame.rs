// SPDX-License-Identifier: GPL-3.0-or-later
//! The in-game UI: the HUD over the 3D view and the dialog window (`docs/spec/UI-01.md`,
//! `docs/spec/DIALOG-01.md`).
//!
//! [`GameUi`] sits next to the [`crate::play::Game`]: the game steps the world and pumps the
//! scripts, then hands the UI the same world and script host. The UI
//!
//! * starts a dialog when the world says the hero reached its NPC (`GameEvent::DialogStarted`,
//!   DIALOG-01-08) by sending the script the *begin* message (0x1F5A);
//! * turns the script's talk steps (command 0x1F5C) into [`TalkStep`]s with the localised text of
//!   their tags, and drives the turn state machine of `sf-ui` once per tick;
//! * carries out what the state machine asks: IS_TALKING on the speaker's figure, the *answer*
//!   (0x1F5D) and *end* (0x1F5B) messages to the script; speech playback is left to the shell
//!   (it owns the sound system) through [`GameUi::take_audio`] / [`GameUi::set_voice`];
//! * routes the pointer: a click on the HUD, or any click while a dialog runs, is the UI's and
//!   never orders the hero (`UI-01-31` click-through ranges).
//!
//! The HUD frame is built on the CPU at the window's size, with premultiplied alpha, and laid over
//! the 3D frame by the renderer; it is rebuilt only when something it shows changes.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

/// Makes the loader the spell icons are read with ([`GameUi::set_spell_art`]): a source shared by
/// every call, so a re-listed bar does not mount the install's paks again.
pub type SpellArtLoader = std::sync::Arc<dyn Fn() -> sf_ui::AssetLoader + Send + Sync>;
use std::sync::Arc;

use sf_game::figure::figure_flags;
use sf_game::fog::FogOfWar;
use sf_game::handlers::GameEvent;
use sf_game::loot::{split_money, LootEvent};
use sf_game::stats::AttributeId;
use sf_game::units::UnitCatalog;
use sf_game::{Cell, World};
use sf_render::figure_anim::ClipKind;
use sf_render::gpu::Frame;
use sf_render::hud::{Rect, Surface};
use sf_render::HudLayer;
use sf_scriptapi::dialog::{DialogEvent, DialogOut, Talk, TalkLine};
use sf_scriptapi::ScriptApi;
use sf_ui::dialog::{AnswerOption, DialogView, Line, ShownLine};
use sf_ui::itemtip::{ItemStats, WeaponStats};
use sf_ui::{
    hud::FrameWindow, AbilityLine, AbilityNames, Bust, CharEvent, CharView, CharWindow, DialogCmd,
    DialogController, DotKind, FontSet, Hud, HudAction, HudScene, HudState, InventoryPanel,
    ItemRow, MapDot, MinimapInputs, MinimapView, Page, QuestEntry, QuestTexts, QuestbookData,
    Speaker, StatLine, TagTexts, TalkStep, UiScale, Viewport, VoiceStatus, WindowClick,
};

mod ctrlgroups;
mod dialog;
mod hud_cache;
mod hud_frame;
pub use self::hud_cache::{last_sweep, repaint_stats};
pub use self::hud_frame::hud_mismatch_pixels;
mod hud_minimap;
mod input;
pub(crate) use input::{charwin_presses, reset_charwin_presses};
mod language;
mod loot;
mod menu;
mod minimap;
mod pings;
mod plantips;
pub use plantips::{plan_names, PlanNames};
pub(crate) mod planrow;
pub use pings::PingKind;
pub(crate) mod bustanim;
mod portraits;
mod quests;
mod quickrange;
mod spellbook;
pub use quickrange::AttackTarget;
pub(crate) use spellbook::listable_spells;
pub use spellbook::BarFilter;
#[cfg(test)]
pub(crate) mod tests;
mod tooltips;
mod trade;
mod travel;
mod windows;

pub use self::ctrlgroups::ButtonFace;
pub use self::dialog::*;
pub use self::hud_cache::*;
pub use self::minimap::*;
pub use self::portraits::*;
pub use self::quests::*;
pub use self::tooltips::*;
pub use self::trade::*;
pub use self::windows::*;

/// A source of the HUD's font faces for a window height (the faces change with the height,
/// `UI-01-05`).
pub type FontSource = Box<dyn Fn(u32) -> Option<FontSet> + Send>;

/// The two bust renders and the pixel sizes they were made for: avatar, then detail view.
type BustPair = ((u32, u32), Surface, (u32, u32), Surface);

/// The low bits of the day fraction the HUD ignores: the clock and the minimap veil move in steps
/// of 128 (28 ticks).
const DAY_STEP_MASK: u16 = 127;

/// Canvas pixels around a hovered control that are repainted with it.
const HOT_MARGIN: i32 = 8;

/// How long a save or load notice stays on the HUD (5 s at 10 ticks per second).
const NOTICE_TICKS: u32 = 50;

/// How long a minimap alert rings (3 s at 10 ticks per second; ours, see
/// [`sf_ui::MAP_ALERT_SECONDS`]).
const MAP_ALERT_TICKS: u16 = 30;

/// A click on the global build menu's queue row (ours, bqueue21): the place and what it asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueAction {
    /// Left click: look at the plan's ghost or site.
    Centre(usize),
    /// A press on one place released over another: the plan moves there.
    Move { from: usize, to: usize },
}

/// The in-game UI state.
/// What the equipment page's render jobs were asked for: the epoch, the detail view's pixels
/// and the avatar button's.
type InvAsked = (u32, (u32, u32), (u32, u32));

/// The pictures the spell row, the quick bar and the hero columns were last listed with (mesh
/// names), so a re-list of the same pictures repaints nothing (PERF-01-R27-perf240-1).
pub(super) type SpellListed = (
    Vec<Option<String>>,
    Vec<Option<String>>,
    Vec<Vec<Option<String>>>,
);

pub struct GameUi {
    hud: Hud,
    fonts: FontSet,
    texts: TagTexts,
    controller: DialogController,
    /// The NPC of the running dialog: its figure slot and its script id.
    npc: Option<(u16, u32)>,
    /// The cell of the scripted map object the running dialog is with (the dialog camera's
    /// talker when there is no figure, DIALOG-01-19).
    talk_object_cell: Option<(u16, u16)>,
    /// The script id the running dialog's messages go to (an NPC's, or the map object's: an
    /// object talk has no figure, but its script still gets the answers and the end).
    talk_script_id: Option<u32>,
    voice: VoiceStatus,
    audio: Vec<DialogCmd>,
    /// The UI samples the clicks and notices of this tick asked for (the shell plays them).
    sounds: Vec<sf_sound::UiCue>,
    actions: Vec<HudAction>,
    /// The mod UI's scripted buttons clicked since the last call: the Lua handler names.
    mod_ui_actions: Vec<String>,
    /// A press on a mod UI button is held: its release belongs to the mod UI, not the HUD.
    mod_ui_pressed: bool,
    centre: Option<(u16, u16)>,
    /// The pointer in canvas pixels, when it is over the canvas.
    pointer: Option<(i32, i32)>,
    /// The same pointer in **window** pixels, kept for the cursor's own draw: the canvas mapping
    /// floors, so the round-trip back to a surface position would trail the OS pointer by up to a
    /// canvas pixel (the owner's round-36 "the cursor lags behind the pointer").
    pointer_window: Option<(f32, f32)>,
    /// The primary button went down on the minimap and is still held: the pointer drags the
    /// camera along (INPUT-01-18).
    minimap_held: bool,
    cache: Option<HudCache>,
    /// Where the kept picture was dropped last (`OPENFORCE_PROFILE`: the whole-picture repaint
    /// that follows is counted against it, perf15).
    cache_dropped_at: Option<&'static std::panic::Location<'static>>,
    /// The HUD picture as it was when the game menu opened (menuperf-r59): closing the menu
    /// restores it and repaints what changed since, instead of painting the whole HUD again.
    menu_under: Option<Box<HudCache>>,
    /// What the HUD picture shows of the open menu (menu::MenuPainted).
    menu_painted: Option<menu::MenuPainted>,
    /// The window size the menu's dialog was sampled for ([GameUi::prewarm_menu]).
    menu_prewarmed: Option<(u32, u32)>,
    /// Counts the window interactions whose effect the windows' key does not see (a press, a
    /// release, a wheel step on a window): each is one more repaint of the windows' rectangles.
    windows_epoch: u64,
    /// The picture of the open dialog the window lays over the HUD, and its revision counter
    /// (menuperf2-r59). `menu_gpu` is off with `OPENFORCE_MENU_CPU=1`: the dialog is then painted
    /// into the HUD picture, as before (the oracle of the equality check).
    menu_pic: Option<menu::MenuPic>,
    menu_rev: u64,
    menu_gpu: bool,
    /// The backgrounds kept for repaints ([`GameUi::ensure_backdrop`]).
    backdrops: Vec<Backdrop>,
    /// The revision of the last HUD picture made; it only grows, so the window can tell pictures
    /// apart across a cache that was dropped.
    hud_rev: u64,
    /// The self-check of the partial repaints is on, and the pixels it found wrong.
    hud_verify: bool,
    /// `OPENFORCE_PROFILE`: report the repaints that take a millisecond or more.
    hud_profile: bool,
    hud_mismatches: u64,
    sweep_hovers: u32,
    /// A transient line the HUD shows in the name slot (save and load results), with the ticks
    /// it has left.
    notice: Option<(String, u32)>,
    /// The script's info text with the window it is laid out for (UI-01-361).
    info: Option<(sf_ui::infobox::InfoBox, (u32, u32))>,
    /// The player clicked the info text away.
    info_closed: bool,
    /// Lines waiting behind it: the engine's message queue (`0x0057FCD0` shows one entry at a
    /// time, UI-01-MSGQ), which 0x00593E30 needs when a player's and a team's line fall in one
    /// pass.
    notice_queue: std::collections::VecDeque<String>,
    /// Whether the line on screen came through the queue (an ordinary hint gives way to one).
    notice_queued: bool,
    /// The in-game chat and the player list (NET-02): the lines the HUD draws and the input
    /// line while it is open (`Game::feed_mp_hud`).
    chat: Vec<String>,
    chat_input: Option<(u16, String)>,
    players: Option<Vec<sf_ui::PlayerRow>>,
    /// The minimap alerts (SCRIPT-02's `SetMinimapAlert`, a player figure's sighting): the cell,
    /// the ring's tint, the ticks left and the script's alert type (UI-01-54).
    alerts: Vec<(Cell, [u8; 3], u16, Option<u32>)>,
    /// The throttle of the minimap's pings (UI-01-85).
    pings: pings::PingLog,
    /// The inventory panel's art, when the install has it.
    inventory: Option<InventoryPanel>,
    inventory_open: bool,
    /// The inventory window around the panel, with the quest book page (QUEST-01).
    window: Option<CharWindow>,
    /// The unit catalogue (item stat words) the equip actions use.
    pub(crate) units: Option<std::sync::Arc<UnitCatalog>>,
    /// The hero's ability slots `{school, specialisation, level}` (the hero block of the save or
    /// the new character's sheet).
    abilities: Vec<[u8; 3]>,
    ability_names: AbilityNames,
    /// Item requirements `(skill, sub-skill, level)` by item (chunk 2017).
    item_reqs: BTreeMap<u16, Vec<(u8, u8, u8)>>,
    /// The corpse whose loot window is open: (looter, corpse).
    loot: Option<(u16, u16)>,
    /// The map's chests, and the one whose loot window is open (LOOT-01-9).
    chests: Vec<crate::looting::Chest>,
    chest_open: Option<usize>,
    /// Take everything on arrival instead of opening the loot window (the smoke runs).
    auto_loot: bool,
    /// The world writes the UI asked for, as commands (MP-01-17): the handlers queue, the
    /// game applies them at a tick's start - in a session the same values travel to every
    /// peer. Drained by [`Game::drain_ui_commands`].
    pending: Vec<sf_game::Command>,
    /// The quest table's rows (parent, flag, texts) by quest id.
    quest_meta: BTreeMap<u32, QuestMeta>,
    quest_texts: QuestTexts,
    /// The words of the "questbook updated" notice (UI string 0x1B2C).
    quest_notice_text: String,
    /// The quests the script's book holds: state, solved counter and book order.
    quest_seen: BTreeMap<u32, QuestSeen>,
    /// Whether the book was looked at before (the first look of a loaded game is silent).
    quest_baseline: bool,
    /// The baseline sync ran in the load before the HUD's warm paint (PERF-01-R27-perf240-1): the
    /// first real sync is as silent as a first look.
    quest_warmed: bool,
    quest_next_order: u32,
    quest_log: Vec<QuestEvent>,
    /// The quest book's next-step maps (HINTS-01-04), kept over the book's rebuilds.
    quest_maps: Option<std::sync::Arc<sf_ui::quest_maps::QuestMaps>>,
    /// The tick of the last quest notice (the engine shows one at most every 5 s).
    quest_notice_tick: Option<u64>,
    quest_data: QuestbookData,
    /// Quests the player deleted from the book (UIG-10): kept across the script's rebuilds so a
    /// deleted row does not come back with the next `QuestSolve`.
    quest_deleted: std::collections::BTreeSet<u32>,
    /// Item names by item id (chunk 2003 through the text chunk).
    item_names: BTreeMap<u16, String>,
    /// The spell-scroll placeholders (chunk 2003 `ItemType1` 11, LOOT-01-11): nameless in the
    /// data, replaced by a real scroll on the take; the UI names them "Spell Scroll" so a loot
    /// row and its tooltip do not fall back to the raw id (LOOT-01-14).
    scroll_placeholders: std::collections::BTreeSet<u16>,
    /// Every loot event the UI has seen (the smoke run reports them), oldest first.
    loot_log: Vec<LootEvent>,
    /// The spell events of the world (mana paid, spells resolved, refusals), oldest first; the
    /// smoke run reports them.
    spell_log: Vec<GameEvent>,
    /// The faces for the window's height (the HUD is drawn at window resolution).
    font_source: Option<FontSource>,
    hud_fonts: Option<(u32, FontSet)>,
    /// What the player has seen (FOG-01).
    fog: Option<FogOfWar>,
    /// The seat the world tracks for this UI, and the world's fog revision last mirrored.
    fog_seat: Option<u16>,
    fog_world_rev: u64,
    fog_rev: u64,
    /// Day and night sight of each race (chunk 2022): `(day, night)` cells.
    sight: BTreeMap<u8, (u8, u8)>,
    /// The hero's bust and its renders for the current window.
    bust: Option<Bust>,
    busts: Option<BustPair>,
    /// The selected figure's bust and its detail-view render for the current window size.
    sel_bust: Option<(u16, Bust)>,
    sel_pic: Option<(u16, (u32, u32), Surface)>,
    /// The off-frame bust renderer and the animation state of the bottom-left pictures (round 44).
    bust_worker: sf_ui::bustjob::BustWorker,
    pics_pending: bool,
    anim_hero: u16,
    bust_step: u32,
    /// The clip the detail portrait was last posed in and the figure it showed (round 25,
    /// UIG-18: the figure's own drawn movie; the scenario probe reads it).
    detail_clip: Option<(u16, ClipKind)>,
    sel_step: u32,
    hero_step: u32,
    /// Counts the hero's models: the quick-select avatar button's still head is due once for each.
    avatar_look: u32,
    /// The [`Self::avatar_look`] that button's picture shows.
    avatar_step: u32,
    cell_step: Vec<u32>,
    portrait_epoch: u32,
    /// The time left of the lasting effects, for the extended status icons (UI-01-81b).
    effect_clocks: portraits::EffectClocks,
    asked: BTreeMap<u64, bustanim::Asked>,
    /// Counts the pictures the worker finished: a change repaints the detail zone.
    pics_rev: u64,
    /// Counts the avatar button's picture changes (`TAG_AVATAR`): the avatar zone repaints only
    /// with these, not with every bust step (perf-r68; the head is still, UI-01-89c).
    avatar_rev: u64,
    /// The box the detail bust's last pictures differ in (bust pixels, from the window's
    /// origin): a partial repaint of the zone covers this box instead of the whole zone.
    bust_diff: Option<sf_render::hud::Rect>,
    /// The detail view's next picture repaints the whole zone, whatever `bust_diff` holds: a new
    /// selection, its first picture, a new picture size or a multi-selection cell (O5-8/O5-10: a
    /// box left by earlier steps cut a new figure's picture to it). Cleared, with `bust_diff`, by
    /// the repaint that covers the zone.
    bust_whole: bool,
    /// The window size the closed inventory window was last painted for nothing at (O5-5: its
    /// first paint at a size scales every picture it shows; `CharWindow::warm_paint`).
    inv_paint_warm: Option<(u32, u32)>,
    /// Whether the inventory's dressed hero and character faces were made once while the window
    /// was closed (O5-5: three synchronous model loads on the press that opened it).
    inv_hero_warm: bool,
    /// The bust of the NPC in the running dialog, and its render for the current window size.
    /// Both play per step while the dialog runs (round 47, talk-r47 item 1).
    npc_bust: Option<Bust>,
    npc_pic: Option<((u32, u32), Surface)>,
    npc_step: u32,
    /// The hero's bust for the dialog's right square, and its render for the current window
    /// size (UI-01-195: 0x00A422E0 puts the player's avatar in <>dvDetailViewRight). It plays
    /// per step like the NPC's while the dialog runs.
    dialog_hero_pic: Option<((u32, u32), Surface)>,
    dialog_hero_step: u32,
    /// The groups of a multi-selection, their pictures by cell and the cell a press began on.
    portraits: Vec<portraits::Portrait>,
    /// More than twelve groups are selected: the detail view shows `imgOverflow` (0x00A48780).
    portraits_overflow: bool,
    portrait_pics: Vec<((u32, u32), Option<Surface>)>,
    portrait_press: Option<usize>,
    portrait_clicks: Vec<(usize, bool)>,
    /// The dressed hero of the equipment page: the worn items it was made for, its model and its
    /// picture at the detail view's current pixel size.
    inv_hero: Option<(Vec<u16>, Option<Bust>)>,
    /// The equipment page's pictures: what they were made for (pixel size, epoch) and the
    /// character buttons' faces of the current epoch. They render on the bust worker; the
    /// epoch changes whenever the worn items or the characters change.
    inv_pic: Option<((u32, u32), u32)>,
    inv_asked: Option<InvAsked>,
    inv_epoch: u32,
    inv_face_pics: Vec<Option<Surface>>,
    /// The equipment page's renders still on the bust worker (a capture waits for them).
    inv_pics_outstanding: usize,
    hero_name: String,
    /// Where the camera looks and which way.
    camera: Option<sf_ui::CameraMark>,
    /// The figure a left click selected; the HUD shows it instead of the hero (INPUT-01-12).
    selected: Option<u16>,
    /// Unit names by unit id (chunk 2024 through the text chunk), for the selected figure.
    unit_names: BTreeMap<u16, String>,
    /// The name of a race's workers, which have no unit row (their unit item's text).
    worker_names: BTreeMap<u8, String>,
    /// The other players' avatars by figure slot, each under its player's name (the engine names
    /// a kind-10 figure after its player, 0x006FDECB -> 0x006A2770): the free game's computer
    /// seats (freegame-r68).
    avatar_names: BTreeMap<u16, String>,
    /// The race quick-access buttons last set by the world (UI-01-51).
    worker_slots: [Option<sf_ui::hud::WorkerSlot>; sf_ui::hud::WORKER_SLOTS],
    /// The auto-set button's build, the session's kit index (UI-01-305).
    autoset_build: u8,
    /// Whether the avatar's points are the auto-set's alone (UI-01-312).
    autoset_only: bool,
    /// The session runs the tutorial, whose character page lists one ability line only until
    /// a school-1 line is owned (UI-01-312, `+0xE64B`).
    tutorial: bool,
    /// The control groups' member counts, selected slots and leaders' busts (INPUT-01-13).
    control_groups: [Option<u16>; sf_ui::hud::CONTROL_GROUPS],
    control_group_active: [bool; sf_ui::hud::CONTROL_GROUPS],
    control_group_busts: [Option<Bust>; sf_ui::hud::CONTROL_GROUPS],
    control_group_pics: Vec<((u32, u32), Option<Surface>)>,
    /// The hero quick-select buttons: the figure each shows, its bust, its rendered face.
    hero_button_figs: [Option<u16>; sf_ui::hud::HERO_BUTTONS],
    hero_button_busts: [Option<Bust>; sf_ui::hud::HERO_BUTTONS],
    /// The avatar's bust and the character buttons of the inventory (UI-01-79).
    inv_avatar_bust: Option<Bust>,
    /// The faces of the heroes that wait on the rune board unsummoned, by place (UI-01-79).
    inv_board_busts: [Option<Bust>; 5],
    inv_characters: ([bool; sf_ui::charwin::CHARACTER_BUTTONS], usize),
    /// A figure the character buttons ask to select (taken by the game).
    select_request: Option<u16>,
    /// The rune-board place of the **waiting** hero the inventory's character pages show (the
    /// button click on a place that holds a hero rune but no summoned figure): its paperdoll
    /// edits go through `World::equip_waiting_hero` (SCRIPT-02-16). Cleared lazily: the place
    /// must still hold the rune and no summon.
    inv_waiting: Option<u8>,
    hero_button_pics: Vec<((u32, u32), Option<Surface>)>,
    hero_button_facts: [Option<sf_ui::hud::HeroButton>; sf_ui::hud::HERO_BUTTONS],
    /// The cutscene screen (letterbox, subtitles and the speaker's portrait), while a cutscene
    /// runs (CUTSCENE-01-03, -05b).
    cutscene: Option<crate::cutscene::CutsceneScreen>,
    /// The cutscene speakers' busts, prepared before their lines show (CUTSCENE-01-05b): the
    /// script's speakers on the map and any speaker a line names. Keyed by figure slot.
    cutscene_busts: BTreeMap<u16, Bust>,
    /// The figure slots the running cutscene may show a portrait of (its script's speakers).
    cutscene_speakers: Vec<u16>,
    /// The portrait shown now: its speaker slot, the pixel size it was rendered for and its
    /// picture (the HUD's own renderer, centred on the detail view's cut-out 141 x 113).
    cutscene_pic: Option<(u16, (u32, u32), Surface)>,
    /// The animation step `cutscene_pic` holds, and the serial of its render jobs.
    cutscene_step: u32,
    cutscene_epoch: u32,
    cutscene_pic_rev: u64,
    /// The last cutscene portrait job asked for: (epoch, slot, step, size).
    cutscene_asked: Option<(u32, u16, u32, (u32, u32))>,
    /// What the cutscene bust was last posed for: (slot, line talk key, speaking), so a new line
    /// or speaker poses at once even within one animation step.
    cutscene_pose_key: Option<(u16, u64, bool)>,
    /// The spell-bar slot whose spell the cast tool holds (UI-01-44).
    armed_slot: Option<u8>,
    /// What each spell-bar slot shows now (castable, recast left, the red tooltip lines); set by
    /// the game each frame (UI-01-44, SPELL-01-07).
    spell_states: Vec<sf_ui::SpellSlotState>,
    /// The RTS commands for the selection (UI-01-45) and the clicks on them.
    rts_view: sf_ui::rtspanel::RtsView,
    /// The in-game confirm box while a question is up (UI-01-370), over everything but the menu.
    confirm: Option<sf_ui::rtspanel::ConfirmBox>,
    /// A worker's plan row longer than one page of the building window: every plan button (the
    /// view above holds the shown page) and the page (O-F10, UI-01-127).
    plan_all: Option<Vec<sf_ui::rtspanel::RtsButton>>,
    plan_page: usize,
    /// The quick bar's sight fields, by (caster x, caster y, min range, max range): a cost cache
    /// for the entry test's sight leg (QUICKSPELL-01-02b, ours).
    quick_sight_cache: std::collections::BTreeMap<(u16, u16, u16, u16), sf_game::ai::SightField>,
    /// The target cell the sight cache was built for; a new target drops it.
    quick_sight_target: Option<sf_game::Cell>,
    rts_actions: Vec<sf_ui::rtspanel::RtsAction>,
    /// The monument window's art (UI-01-48).
    monument_art: Option<sf_ui::rtspanel::MonumentArt>,
    /// The global build menu (UI-01-52): its entries and the entry a press began on.
    build_menu: Option<sf_ui::BuildMenuView>,
    build_menu_art: Option<sf_ui::BuildMenuArt>,
    build_press: Option<usize>,
    /// The board's own bar's thumb being dragged: the press's y and the scroll it began at
    /// (ours, round 31).
    build_bar_drag: Option<(i32, i32)>,
    /// The queue place of the global build menu a press began on (ours, bqueue21): released over
    /// the same place it centres the camera, over another it moves the plan there.
    queue_press: Option<usize>,
    /// The queue row's clicks since the last call ([`GameUi::take_queue_actions`]).
    queue_actions: Vec<QueueAction>,
    /// The cells of the player's waiting plans, drawn on the minimap as the player's own plan
    /// marks (ours, bqueue21).
    plan_marks: Vec<(u16, u16)>,
    /// The RTS command button the pointer holds down (drawn with its pressed face).
    rts_press: Option<usize>,
    /// The sweep's stand-in for a changing world: raises the first resource and moves a unit dot
    /// (0 outside the sweep).
    sweep_tweak: u32,
    /// The tooltip of the figure or building under the pointer in the 3D view (UI-01-44), set by
    /// the live game each frame.
    world_tip: Option<sf_ui::Tip>,
    worker_wait: Option<sf_game::rts::hints::WorkerWait>,
    /// The spell tooltips of the scrolls by item id, for the spellbook page.
    item_spell_tips: BTreeMap<u16, sf_ui::Tip>,
    /// The hero tables the rune tooltips read (O3-2).
    rune_catalog: Option<std::sync::Arc<sf_game::heroes::HeroCatalog>>,
    /// The names the plan tooltips print and the facts they show (O3-4, ours).
    plan_names: PlanNames,
    plan_facts: Option<BTreeMap<u16, plantips::PlanFacts>>,
    /// The modifier keys of the current click, for a merchant's stacks (UI-01-180).
    click_keys: sf_ui::ClickKeys,
    /// The merchant window, its art and the deal it shows (ITEM-01-8).
    trade: trade::TradeUi,
    /// The description of each item set (chunk 2072) for item tooltips.
    set_texts: BTreeMap<u8, String>,
    /// The names and descriptions of the spell lines and the items' effects (chunks 2054, 2014),
    /// for the item and figure tooltips.
    effect_texts: tooltips::EffectTexts,
    /// The dialog window's own words, and the name of the NPC it speaks with (DIALOG-01-17).
    dialog_words: sf_ui::DialogWords,
    speaker_name: String,
    /// The game menu and the options dialog (UI-01-26).
    menu: menu::MenuUi,
    /// The bind-point travel window (`CUiTravel`, CAMPAIGN-01-14) and the row a click chose.
    travel: sf_ui::TravelWindow,
    travel_requests: Vec<sf_ui::TravelRow>,
    /// Where the spell icons come from and the icon mesh of each spell item, to redraw the
    /// HUD's command row when the memory changes (SPELL-01-25).
    spell_art: Option<spellbook::SpellArt>,
    /// Whether the bottom spell row currently shows the avatar's spells. The row belongs to the
    /// selected figure (`Game::sync_spell_row`); kept so a spell event only redraws a shown row
    /// and the icons are reloaded only when the row changes.
    spell_row_shown: bool,
    /// Whose own memory the bottom row lists: `Some(0)` the avatar, `Some(place + 1)` a selected
    /// summoned hero, `None` nothing (a plain unit selected).
    spell_filter: Option<u8>,
    /// Per quick-bar column the memory index each shown row came from (the lists are compacted
    /// while a target filter hides spells; a click maps back through it).
    quick_map: [Vec<usize>; 6],
    /// The quick spell bar's own filter: it may also follow a hover while a character is
    /// selected (the owner's round-47 finding), the bottom row's never does.
    quick_filter: Option<(BarFilter, u8)>,
    /// Per quick-bar column its attack on the selected enemy and whether the character sees it
    /// (QUICKSPELL-01-10); the row is the listing's ([`GameUi::set_quick_ranges`]).
    quick_attack: [Option<(sf_ui::hud::QuickAttack, bool)>; 6],
    /// The quick bar the spell row was last drawn for (a change redraws the hero columns).
    quick_seen: Option<[Option<sf_game::quickbar::QuickColumn>; 6]>,
    /// The pictures the spell row, the quick bar and the hero columns were last listed with
    /// (mesh names: the spell row, the avatar's quick column, the hero columns), so a re-list of
    /// the same pictures repaints nothing (PERF-01-R27-perf240-1).
    spell_listed: Option<SpellListed>,
    /// The command strip state last given to the HUD (H10, H11).
    strip_state: sf_ui::StripState,
    /// The cursor art and the kind the game shows now (UI-01-35); either `None` shows no drawn
    /// cursor (the OS cursor stays).
    cursor_art: Option<sf_ui::CursorArt>,
    cursor_kind: Option<sf_ui::GameCursor>,
    /// The pause key holds the game ([`GameUi::set_paused`]).
    paused: bool,
}

impl GameUi {
    /// A copy of the HUD picture last made, for a frozen background (the save/load window): its
    /// own pixels, so the HUD's cache stays the picture's only holder and repaints in place.
    pub(crate) fn hud_snapshot(&self) -> Option<sf_render::HudLayer> {
        self.cache.as_ref().map(|cache| {
            let layer = cache.layer();
            sf_render::HudLayer {
                frame: std::sync::Arc::new((*layer.frame).clone()),
                ..layer
            }
        })
    }

    /// The sizes of the UI's collections, for the long-run probe (`OPENFORCE_PROFILE`).
    pub(crate) fn probe_sizes(&self) -> Vec<(&'static str, usize)> {
        vec![
            ("ui.alerts", self.alerts.len()),
            ("ui.backdrops", self.backdrops.len()),
            ("ui.quest_log", self.quest_log.len()),
            ("ui.loot_log", self.loot_log.len()),
            ("ui.spell_log", self.spell_log.len()),
            ("ui.portraits", self.portraits.len()),
            ("ui.chests", self.chests.len()),
        ]
    }
}

impl GameUi {
    /// The world writes the UI asked for since the last drain (MP-01-17).
    pub(crate) fn take_pending(&mut self) -> Vec<sf_game::Command> {
        std::mem::take(&mut self.pending)
    }

    /// Whether the UI queued any world write (the drain skips the sync when not).
    pub(crate) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn new(hud: Hud, fonts: FontSet, texts: TagTexts) -> Self {
        Self {
            hud,
            fonts,
            texts,
            controller: DialogController::new(),
            npc: None,
            talk_object_cell: None,
            talk_script_id: None,
            voice: VoiceStatus::Absent,
            audio: Vec::new(),
            sounds: Vec::new(),
            actions: Vec::new(),
            mod_ui_actions: Vec::new(),
            mod_ui_pressed: false,
            centre: None,
            pointer: None,
            pointer_window: None,
            minimap_held: false,
            cache: None,
            menu_under: None,
            menu_painted: None,
            menu_prewarmed: None,
            windows_epoch: 0,
            cache_dropped_at: None,
            menu_pic: None,
            menu_rev: 0,
            menu_gpu: std::env::var_os("OPENFORCE_MENU_CPU").is_none(),
            backdrops: Vec::new(),
            hud_rev: 0,
            hud_verify: std::env::var_os("OPENFORCE_HUD_VERIFY").is_some(),
            hud_mismatches: 0,
            sweep_hovers: 0,
            hud_profile: std::env::var_os("OPENFORCE_PROFILE").is_some(),
            notice: None,
            info: None,
            info_closed: false,
            notice_queue: std::collections::VecDeque::new(),
            notice_queued: false,
            chat: Vec::new(),
            chat_input: None,
            players: None,
            alerts: Vec::new(),
            pings: pings::PingLog::default(),
            inventory: None,
            inventory_open: false,
            window: None,
            units: None,
            abilities: Vec::new(),
            ability_names: AbilityNames::default(),
            item_reqs: BTreeMap::new(),
            loot: None,
            chests: Vec::new(),
            chest_open: None,
            auto_loot: false,
            pending: Vec::new(),
            quest_meta: BTreeMap::new(),
            quest_texts: QuestTexts::default(),
            quest_notice_text: "Your questbook has been updated".to_string(),
            quest_seen: BTreeMap::new(),
            quest_baseline: false,
            quest_warmed: false,
            quest_next_order: 0,
            quest_log: Vec::new(),
            quest_maps: None,
            quest_notice_tick: None,
            quest_data: QuestbookData::default(),
            quest_deleted: std::collections::BTreeSet::new(),
            item_names: BTreeMap::new(),
            scroll_placeholders: std::collections::BTreeSet::new(),
            loot_log: Vec::new(),
            spell_log: Vec::new(),
            font_source: None,
            hud_fonts: None,
            fog: None,
            fog_seat: None,
            fog_world_rev: u64::MAX,
            fog_rev: 0,
            sight: BTreeMap::new(),
            bust: None,
            busts: None,
            bust_diff: None,
            bust_whole: true,
            inv_paint_warm: None,
            inv_hero_warm: false,
            sel_bust: None,
            sel_pic: None,
            bust_worker: sf_ui::bustjob::BustWorker::new(),
            pics_pending: false,
            anim_hero: u16::MAX,
            bust_step: 0,
            detail_clip: None,
            sel_step: u32::MAX,
            hero_step: u32::MAX,
            avatar_look: 0,
            avatar_step: 0,
            cell_step: Vec::new(),
            portrait_epoch: 0,
            effect_clocks: portraits::EffectClocks::default(),
            asked: BTreeMap::new(),
            pics_rev: 0,
            avatar_rev: 0,
            npc_bust: None,
            npc_pic: None,
            npc_step: u32::MAX,
            dialog_hero_pic: None,
            dialog_hero_step: u32::MAX,
            portraits: Vec::new(),
            portraits_overflow: false,
            portrait_pics: Vec::new(),
            portrait_press: None,
            portrait_clicks: Vec::new(),
            inv_hero: None,
            inv_pic: None,
            inv_asked: None,
            inv_epoch: 0,
            inv_face_pics: Vec::new(),
            inv_pics_outstanding: 0,
            hero_name: String::new(),
            camera: None,
            cutscene: None,
            cutscene_busts: BTreeMap::new(),
            cutscene_speakers: Vec::new(),
            cutscene_pic: None,
            cutscene_step: u32::MAX,
            cutscene_epoch: 0,
            cutscene_pic_rev: 0,
            cutscene_asked: None,
            cutscene_pose_key: None,
            selected: None,
            unit_names: BTreeMap::new(),
            worker_names: BTreeMap::new(),
            avatar_names: BTreeMap::new(),
            worker_slots: [None; sf_ui::hud::WORKER_SLOTS],
            autoset_build: sf_game::autoset::CAMPAIGN_BUILD,
            autoset_only: false,
            tutorial: false,
            control_groups: [None; sf_ui::hud::CONTROL_GROUPS],
            control_group_active: [false; sf_ui::hud::CONTROL_GROUPS],
            control_group_busts: std::array::from_fn(|_| None),
            control_group_pics: Vec::new(),
            hero_button_figs: [None; sf_ui::hud::HERO_BUTTONS],
            hero_button_busts: std::array::from_fn(|_| None),
            inv_avatar_bust: None,
            inv_board_busts: std::array::from_fn(|_| None),
            inv_characters: ([true, false, false, false, false, false], 0),
            select_request: None,
            inv_waiting: None,
            hero_button_pics: Vec::new(),
            hero_button_facts: Default::default(),
            armed_slot: None,
            spell_states: Vec::new(),
            rts_view: sf_ui::rtspanel::RtsView::default(),
            confirm: None,
            plan_all: None,
            plan_page: 0,
            quick_sight_cache: std::collections::BTreeMap::new(),
            quick_sight_target: None,
            rts_actions: Vec::new(),
            monument_art: None,
            build_menu: None,
            build_menu_art: None,
            build_press: None,
            build_bar_drag: None,
            queue_press: None,
            queue_actions: Vec::new(),
            plan_marks: Vec::new(),
            rts_press: None,
            sweep_tweak: 0,
            world_tip: None,
            worker_wait: None,
            item_spell_tips: BTreeMap::new(),
            rune_catalog: None,
            plan_names: PlanNames::default(),
            plan_facts: None,
            click_keys: sf_ui::ClickKeys::default(),
            trade: trade::TradeUi::default(),
            set_texts: BTreeMap::new(),
            effect_texts: tooltips::EffectTexts::default(),
            dialog_words: sf_ui::DialogWords::default(),
            speaker_name: String::new(),
            menu: menu::MenuUi::default(),
            travel: sf_ui::TravelWindow::default(),
            travel_requests: Vec::new(),
            spell_art: None,
            spell_row_shown: true,
            spell_filter: None,
            quick_map: Default::default(),
            quick_filter: None,
            quick_attack: Default::default(),
            quick_seen: None,
            spell_listed: None,
            strip_state: sf_ui::StripState::default(),
            cursor_art: None,
            cursor_kind: None,
            paused: false,
        }
    }

    /// The game's cursor art (the shipped `cursor/` set, UI-01-35), loaded with the HUD.
    pub fn set_cursor_art(&mut self, art: sf_ui::CursorArt) {
        self.cursor_art = Some(art);
    }

    /// The cursor kind the game shows now (the play side computes it per frame).
    pub fn set_cursor(&mut self, kind: Option<sf_ui::GameCursor>) {
        self.cursor_kind = kind;
    }

    /// The pause key holds the game: the HUD shows the pause banner (FEATURE-004).
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// The picture of the cursor the game shows now, for the window's own pointer (I8).
    pub fn cursor_image(&self) -> Option<std::sync::Arc<sf_render::CursorImage>> {
        self.pointer?;
        self.cursor_art.as_ref()?.image(self.cursor_kind?)
    }

    /// Whether the game composes the cursor into the HUD picture itself (a scenario run, whose
    /// captures hold no system pointer); otherwise the window's own pointer shows it.
    pub fn software_cursor(&self) -> bool {
        !sf_render::hardware_cursor()
    }

    /// Whether the game has a cursor picture for this frame (the OS arrow gives way to it).
    pub fn cursor_drawn(&self) -> bool {
        self.cursor_kind.is_some()
            && self.pointer.is_some()
            && self
                .cursor_kind
                .is_some_and(|kind| self.cursor_art.as_ref().is_some_and(|a| a.loaded(kind)))
    }

    /// Whether the control under the pointer is disabled (the disabled cursor, UI-01-06).
    pub fn hovered_disabled(&self) -> bool {
        self.pointer
            .is_some_and(|(x, y)| self.hud.hovered_disabled(x, y))
    }

    /// The cursor kind the game shows now, as the art's name (`""` when none draws).
    pub fn cursor_kind(&self) -> Option<&'static str> {
        self.cursor_kind.map(sf_ui::GameCursor::name)
    }

    /// The RTS commands of the selection (UI-01-45); a change redraws the HUD.
    pub fn set_rts_view(&mut self, view: sf_ui::rtspanel::RtsView) {
        let view = self.paged_plans(view);
        if self.rts_view != view {
            self.rts_view = view;
            // The panel's text, detail window and buttons repaint from their own zone keys.
        }
    }

    /// The question the confirm box shows (`None` takes it down).
    pub fn set_confirm(&mut self, ask: Option<sf_ui::rtspanel::ConfirmBox>) {
        self.confirm = ask;
    }

    /// The question on the screen (the scenario probe `ui.confirm`).
    pub fn confirm_text(&self) -> Option<&str> {
        self.confirm.as_ref().map(|c| c.text.as_str())
    }

    /// The building window shows eight plans a page (`btnBuilding0..7`, 0x009A2A00) and pages the
    /// rest through its navigator (UI-01-127): a worker's plan row of more than eight keeps the
    /// page's slice and remembers the whole row. Every other view passes untouched. A change of
    /// the page count shows or hides the navigator, which no button key sees: the panel repaints
    /// its box (A7: a ninth plan unlocked left the arrows undrawn, and 9 -> 8 left a dead arrow).
    ///
    /// A **rebuilt row starts on its first page** (buildq20): the page is the player's turn
    /// through *this* row. It used to be kept across any change of the row that still needed
    /// pages, so once the player had turned to the second page, another worker's (or another
    /// race's) plans - or the same board after a plan was given - were drawn from their ninth
    /// plan on: the bar showed the plans in a different order and the first eight were missing,
    /// which reads as a scrambled plan order. Only the order of the plans is compared, never
    /// their faces, so a change of stock or a refusal does not turn the page back.
    fn paged_plans(&mut self, mut view: sf_ui::rtspanel::RtsView) -> sf_ui::rtspanel::RtsView {
        let pages = self.plan_pages();
        if !planrow::needs_pages(&view.buttons) {
            self.plan_all = None;
            self.plan_page = 0;
        } else {
            let all = std::mem::take(&mut view.buttons);
            let same_row = self
                .plan_all
                .as_ref()
                .is_some_and(|old| planrow::same_plans(old, &all));
            if !same_row {
                self.plan_page = 0;
            }
            self.plan_page = planrow::turned(&all, self.plan_page, 0);
            view.buttons = planrow::page_of(&all, self.plan_page);
            self.plan_all = Some(all);
        }
        if self.plan_pages() != pages {
            self.invalidate_areas([self.pager_area()], 2);
        }
        view
    }

    /// How many pages the worker's plan row has (0: it fits one page, no navigator).
    pub fn plan_pages(&self) -> usize {
        self.plan_all.as_ref().map_or(0, |all| planrow::pages(all))
    }

    /// The building types on the command row as it is drawn now: the shown page of a worker's
    /// plan row (the scenario probe `rts.row`).
    pub fn row_plans(&self) -> Vec<u8> {
        self.rts_view
            .buttons
            .iter()
            .filter_map(|b| match b.action {
                sf_ui::rtspanel::RtsAction::Place(kind) => Some(kind),
                _ => None,
            })
            .collect()
    }

    /// The page the plan row shows.
    pub fn row_page(&self) -> usize {
        self.plan_page
    }

    /// Turn the plan row's page (`-1` back, `1` on), clamped; the row's buttons follow.
    pub fn flip_plans(&mut self, dir: i32) -> bool {
        let Some(all) = self.plan_all.as_ref() else {
            return false;
        };
        let page = planrow::turned(all, self.plan_page, dir);
        if page == self.plan_page {
            return false;
        }
        self.rts_view.buttons = planrow::page_of(all, page);
        self.plan_page = page;
        // The row's buttons and its pager lie in the panel: those boxes (O5-43).
        self.damage_zones(|z| vec![z.selection]);
        true
    }

    /// The plan-row navigator's whole area in canvas pixels (the two arrows and the page number
    /// between them): 87 x 40 at (604, 196) of the bottom panel (0x009A2A00) beside the row's
    /// first button, which sits at (197, 191) of the same panel.
    fn pager_area(&self) -> sf_ui::hud::Area {
        let first = sf_ui::rtspanel::button_area(0);
        (first.0 + (604 - 197), first.1 + (196 - 191), 87, 40)
    }

    /// The navigator's arrow areas (back, on) in canvas pixels while the row has pages: the
    /// arrows are 37 x 40 at (0, 0) and (50, 0) in the navigator ([`GameUi::pager_area`]).
    pub fn plan_pager_areas(&self) -> Option<(sf_ui::hud::Area, sf_ui::hud::Area)> {
        if self.plan_pages() < 2 {
            return None;
        }
        let (x, y, _, _) = self.pager_area();
        Some(((x, y, 37, 40), (x + 50, y, 37, 40)))
    }

    /// The pager arrow under a canvas position: `-1` back, `1` on.
    pub fn plan_pager_hit(&self, x: i32, y: i32) -> Option<i32> {
        let (back, on) = self.plan_pager_areas()?;
        let inside = |a: sf_ui::hud::Area| {
            x >= a.0 && y >= a.1 && x < a.0 + a.2 as i32 && y < a.1 + a.3 as i32
        };
        if inside(back) {
            Some(-1)
        } else if inside(on) {
            Some(1)
        } else {
            None
        }
    }

    /// The monument window's art (loaded with the HUD).
    pub fn set_monument_art(&mut self, art: sf_ui::rtspanel::MonumentArt) {
        self.monument_art = Some(art);
        // The monument window's art fills the detail view, and the claim, bind, upgrade and
        // worker pictures are the command row's faces: the whole bottom panel repaints (B5;
        // today only the load sets this, before the first picture).
        self.damage_zones(|z| vec![z.panel]);
    }

    /// The global build menu's art.
    pub fn set_build_menu_art(&mut self, art: sf_ui::BuildMenuArt) {
        self.build_menu_art = Some(art);
        // The menu's button, the open menu and the plan row's pager draw it; the first two lie
        // outside the bottom panel, so their boxes join (B5).
        self.damage_zones(|z| vec![z.panel]);
        self.damage_build_extent();
    }

    /// Show the global build menu (or close it): the app builds the entries from the plans.
    pub fn set_build_menu(&mut self, menu: Option<sf_ui::BuildMenuView>) {
        self.hud.set_mod_build_open(menu.is_some());
        if self.build_menu != menu {
            // A held press ends only when what lies under it changed: the plan buttons, or the
            // queue's places. The view also carries a site's progress and builders, which change
            // while the button is down; dropping the press for those lost the click (bqueue21).
            let buttons = |m: &Option<sf_ui::BuildMenuView>| {
                m.as_ref()
                    .map(|m| (m.race, m.entries.iter().map(|e| e.kind).collect::<Vec<_>>()))
            };
            let places = |m: &Option<sf_ui::BuildMenuView>| {
                m.as_ref().map(|m| {
                    m.queue
                        .iter()
                        .map(|i| (i.kind, i.progress.is_some()))
                        .collect::<Vec<_>>()
                })
            };
            if buttons(&self.build_menu) != buttons(&menu) {
                self.build_press = None;
            }
            if places(&self.build_menu) != places(&menu) {
                self.queue_press = None;
            }
            self.build_bar_drag = None;
            self.build_menu = menu;
            // The menu lies at the top right, over the world: its own key ([`GameUi::build_key`])
            // repaints its box, old and new, with the windows' (O5-43).
        }
    }

    /// The command button and the build menu entry the pointer holds down (the scenario probe).
    pub fn pressed_commands(&self) -> (Option<usize>, Option<usize>) {
        (self.rts_press, self.build_press)
    }

    /// The queue place under the pointer in the open global build menu.
    pub fn queue_slot_under_pointer(&self) -> Option<usize> {
        let (x, y) = self.pointer?;
        self.build_menu.as_ref()?.queue_hit(x, y)
    }

    /// The queue row's clicks since the last call.
    pub fn take_queue_actions(&mut self) -> Vec<QueueAction> {
        std::mem::take(&mut self.queue_actions)
    }

    /// The waiting plans' cells for the minimap's plan marks (the dots repaint when they change).
    pub fn set_plan_marks(&mut self, cells: Vec<(u16, u16)>) {
        self.plan_marks = cells;
    }

    /// The entry under a canvas position in the global build menu.
    pub fn build_menu_hit(&self, x: i32, y: i32) -> Option<usize> {
        self.build_menu.as_ref()?.hit(x, y)
    }

    /// Whether a canvas position is over the global build menu.
    pub fn build_menu_contains(&self, x: i32, y: i32) -> bool {
        self.build_menu.as_ref().is_some_and(|m| m.contains(x, y))
    }

    /// The RTS buttons clicked since the last call.
    pub fn take_rts_actions(&mut self) -> Vec<sf_ui::rtspanel::RtsAction> {
        std::mem::take(&mut self.rts_actions)
    }

    /// The spell-bar slot the cast tool holds (`None`: none); the HUD frames it.
    pub fn set_armed_slot(&mut self, slot: Option<u8>) {
        if self.armed_slot != slot {
            let was = self.armed_slot;
            self.armed_slot = slot;
            self.hud.set_armed(slot);
            // The armed slot frames its cell of the spell row - the panel's selection box carries
            // that (`zone.selection`, O5-43) - and its quick-bar cell shows the pressed face
            // instead of the plain ground (`Hud::draw_quick_spells`), which the selection's box
            // does not reach: both cells' boxes repaint, the old one and the new. Without it the
            // quick bar's cell kept the other face until something else reached it: 122 px at the
            // cell's rounded corner at 4K, the alpha one level off (PERF-01-79).
            self.damage_zones(|z| {
                let mut boxes = vec![z.selection];
                for slot in [was, slot].into_iter().flatten() {
                    boxes.push(hud_cache::surface_rect(
                        sf_ui::hud::quick_spell_cell(0, usize::from(slot)),
                        2,
                        z.scale,
                    ));
                }
                boxes
            });
        }
    }

    /// What each spell-bar slot shows now: castable, the recast left, the tooltip's red lines.
    /// The HUD repaints the command row when a countdown step changes.
    pub fn set_spell_states(&mut self, states: &[sf_ui::SpellSlotState]) {
        if self.spell_states != states {
            self.spell_states.clear();
            self.spell_states.extend_from_slice(states);
            self.hud.set_spell_states(states);
        }
    }

    /// What the spell bar shows now (the scenario probe reads it).
    pub fn spell_states(&self) -> &[sf_ui::SpellSlotState] {
        &self.spell_states
    }

    /// The tooltip the last painted HUD frame showed (the scenario probe reads it).
    pub fn shown_tip(&self) -> Option<sf_ui::Tip> {
        self.cache.as_ref().and_then(|c| c.tip_content.clone())
    }

    /// What the formation buttons show now.
    pub fn formation_buttons(&self) -> sf_ui::FormationUi {
        self.hud.formation()
    }

    /// What the formation buttons show for the selection (FORMATION-01-08).
    pub fn set_formation(&mut self, formation: sf_ui::FormationUi) {
        if self.hud.formation() != formation {
            self.hud.set_formation(formation);
            self.invalidate_panel();
        }
    }

    /// Whether the equipment page draws the grey ground of slot `slot` (only an empty slot
    /// keeps it; the owner's seventh playtest).
    pub fn equipment_placeholder(&self, world: &World, hero: u16, slot: u8) -> Option<bool> {
        let window = self.window.as_ref()?;
        let view = self.char_view(world, hero);
        Some(window.equipment_placeholder(&view, slot))
    }

    /// Give the UI the names of the races' workers.
    pub fn set_worker_names(&mut self, names: BTreeMap<u8, String>) {
        if self.worker_names != names {
            self.worker_names = names;
            // The names print in the window's rows and the tips (O5-43).
            self.touch_windows();
        }
    }

    /// The session's kit index (UI-01-305). A kit the sheet tables do not hold (the
    /// add-on's seventh and eighth hero) keeps the campaign's build (ours).
    pub fn set_autoset_only(&mut self, only: bool) {
        self.autoset_only = only;
    }

    /// The tutorial's ability limit (UI-01-312, `+0xE64B`).
    pub fn set_tutorial(&mut self, tutorial: bool) {
        self.tutorial = tutorial;
    }

    pub fn set_autoset_build(&mut self, kit: u8) {
        let held = sf_game::autoset::attribute_target(kit, 0, 1).is_some();
        self.autoset_build = if held {
            kit
        } else {
            sf_game::autoset::CAMPAIGN_BUILD
        };
    }

    /// The race quick-access buttons (UI-01-51): their counts and the hit test.
    pub fn set_worker_slots(
        &mut self,
        slots: [Option<sf_ui::hud::WorkerSlot>; sf_ui::hud::WORKER_SLOTS],
    ) {
        if self.worker_slots != slots {
            self.worker_slots = slots;
            self.hud.set_worker_slots(slots);
            // The six buttons are a zone of their own (`ZoneKeys::worker`): a count changing
            // while an army walks repaints those buttons, not the whole HUD picture.
        }
    }

    /// The race quick-access buttons as last given (the scenario harness reads their counters).
    pub fn worker_slots(&self) -> &[Option<sf_ui::hud::WorkerSlot>; sf_ui::hud::WORKER_SLOTS] {
        &self.worker_slots
    }

    /// The global build button's rectangle as the player sees it: under the rightmost occupied
    /// worker slot, so it depends on the race (G4-NEW-3: the scenario target reads this).
    pub fn build_button_area(&self) -> sf_ui::hud::Area {
        self.hud.build_button_area()
    }

    /// Whether the global build button is on the HUD (a worker is owned and the option is on).
    pub fn build_button_shown(&self) -> bool {
        self.hud.build_button_shown()
    }

    /// Where a mod UI places the floating build panel (`build.panel`, UI-MOD-23), if it does.
    pub fn build_panel_place(&self) -> Option<sf_ui::PanelPlace> {
        self.hud.mod_build_place()
    }

    /// The name of a summoned hero other than the avatar: the name its hero record carries
    /// (HERO-01-12; the original's figure-name rule reads the player record's hero name for a
    /// hero figure, 0x006FDECB). `None` for any other figure.
    pub(crate) fn hero_title(world: &World, slot: u16) -> Option<String> {
        world
            .hero_record_of(slot)
            .map(|r| r.name.trim().to_string())
            .filter(|n| !n.is_empty())
    }

    /// The name a figure carries itself, whatever its unit type: a summoned hero's
    /// ([`GameUi::hero_title`]) or, for an illusion (Self Illusion, Mirage), its **player's** -
    /// the avatar's copies so read like the avatar (0x006FDECB tests the figure flag 0x20000000
    /// after the hero and the avatar kinds and before the unit row). `None` for any other figure
    /// and for the copy of a figure whose owner is no player: the original leaves that one
    /// without a name, ours calls it by its creature.
    pub(crate) fn given_name(&self, world: &World, slot: u16, hero: u16) -> Option<String> {
        Self::hero_title(world, slot).or_else(|| {
            let f = world
                .figure(slot)
                .filter(|f| f.has_flag(sf_game::spells::illusion::ILLUSION))?;
            let avatar = world.avatar_of(f.owner)?;
            if avatar == hero {
                (!self.hero_name.is_empty()).then(|| self.hero_name.clone())
            } else {
                self.avatar_names.get(&avatar).cloned()
            }
        })
    }

    /// The name of a figure of unit type `unit_id` and race `race`: the trade an employed worker
    /// took up at its building (RTS-01-07), else the unit row's text, else the race's worker
    /// name (a unit-less worker is made from a creature), else - for another player's avatar -
    /// its player's name (0x006FDECB, kind 10 -> 0x006A2770), else empty: the original shows no
    /// name at all when none of those exists (round 2 rest239; "Figure N" was ours).
    pub(crate) fn figure_name(
        &self,
        unit_id: u16,
        race: u8,
        worker: bool,
        slot: u16,
        role: Option<&str>,
    ) -> String {
        role.map(str::to_string)
            .or_else(|| self.unit_names.get(&unit_id).cloned())
            .or_else(|| {
                (unit_id == 0 && worker)
                    .then(|| self.worker_names.get(&race))
                    .flatten()
                    .cloned()
            })
            .or_else(|| {
                (unit_id == 0 && !worker)
                    .then(|| self.avatar_names.get(&slot))
                    .flatten()
                    .cloned()
            })
            .unwrap_or_default()
    }

    /// The other players' avatars and their players' names (see `avatar_names`).
    pub fn set_avatar_names(&mut self, names: BTreeMap<u16, String>) {
        self.avatar_names = names;
        // The other avatars' names label their cells and the detail view (O5-43).
        self.damage_zones(|z| vec![z.detail, z.selection]);
    }

    /// Give the UI the unit names the HUD shows for a selected figure.
    pub fn set_unit_names(&mut self, names: BTreeMap<u16, String>) {
        self.unit_names = names;
        // The names show in the detail view's title and the panel (O5-43).
        self.damage_zones(|z| vec![z.detail, z.selection]);
    }

    /// The display name of a unit id (chunk 2024's `StringID` through the text table), as the HUD
    /// and the dev menu show it (J2 item 3).
    pub(crate) fn unit_name(&self, unit_id: u16) -> Option<&str> {
        self.unit_names.get(&unit_id).map(String::as_str)
    }

    /// The figure the player selected (`None`: the hero is shown).
    pub fn set_selected(&mut self, slot: Option<u16>) {
        if self.selected != slot {
            self.selected = slot;
            // The selection's zones repaint by their own key (`sel_key`), not the whole picture
            // (PERF-01-70); a dialog, cutscene or window still keys it into the full repaint.
            self.invalidate_selection();
        }
    }

    /// The selected figure when it is a live figure other than the hero.
    fn selected_other(&self, world: &World, hero: u16) -> Option<u16> {
        self.selected
            .filter(|s| *s != hero)
            .filter(|s| world.figure(*s).is_some_and(|f| !f.is_free()))
    }

    /// Whether the detail view has anything to show: a live selected figure, the avatar included,
    /// or the cells of a selected building's crew (the engine's building mode shows the same grid
    /// the multi-selection does, 0x00A48780 cases 3/4). With nothing selected it stays empty
    /// (the owner's round-37 finding D3).
    pub(crate) fn detail_shown(&self, world: &World, hero: u16) -> bool {
        self.selected_other(world, hero).is_some()
            || self.selected == Some(hero)
            || (self.selected.is_none() && !self.portraits.is_empty())
    }

    /// Give the UI a way to load the HUD's faces for the window's height.
    pub fn set_font_source(&mut self, source: FontSource) {
        self.font_source = Some(source);
        self.hud_fonts = None;
        self.clear_cache();
    }

    /// Show or hide the global build menu button (the options row `GlobalBuildMenu`, D13).
    pub fn set_global_build_menu(&mut self, on: bool) {
        // The same value again (the settings applied after a load whose warm paint already drew
        // it; PERF-01-R27-perf240-1): nothing is shown differently, nothing is owed.
        if self.hud.global_build() == on {
            return;
        }
        self.hud.set_global_build(on);
        // The button sits below the worker slots' row: that row's boxes (O5-43).
        self.damage_zones(|z| {
            let mut out: Vec<Rect> = (0..sf_ui::hud::WORKER_SLOTS)
                .map(|i| surface_rect(sf_ui::hud::group_slot(i), 2, z.scale))
                .collect();
            out.push(z.build_row);
            out
        });
    }

    /// Show or hide the command strip (the options row `UserInterface/CommandBar`, ours).
    pub fn set_command_bar(&mut self, on: bool) {
        // Unchanged: nothing to repaint (PERF-01-R27-perf240-1).
        if self.hud.command_bar() == on {
            return;
        }
        self.hud.set_command_bar(on);
        // The strip's own box, as its state does ([`ZoneKeys::strip`], O5-43).
        self.damage_zones(|z| vec![z.strip]);
    }

    /// Whether the command strip is offered (the scenario probe).
    pub fn command_bar(&self) -> bool {
        self.hud.command_bar()
    }

    /// The hero's name for the detail view.
    pub fn set_hero_name(&mut self, name: impl Into<String>) {
        self.hero_name = name.into();
        // The name is drawn in the detail view's title (O5-43).
        self.damage_zones(|z| vec![z.detail, z.selection]);
    }

    /// The hero's display name (the save's, the prologue template's, the creation screen's).
    pub fn hero_name(&self) -> &str {
        &self.hero_name
    }

    /// Show `text` in the HUD for [`NOTICE_TICKS`] ticks.
    pub fn set_notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        // The same line set again (the load's warm paint already shows "Loaded", the load's end
        // sets it once more; PERF-01-R27-perf240-1) only restarts its time: the notice log keeps
        // one entry.
        let same = self
            .notice
            .as_ref()
            .is_some_and(|(shown, _)| *shown == text);
        if !same {
            // The playtest's notice log (`notices`, `scenario/observe.rs`).
            crate::scenario::observe::note_notice(&text);
        }
        self.notice = Some((text, NOTICE_TICKS));
        self.notice_queued = false;
    }

    /// Queue `text` behind a queued line on screen (the engine's message queue `0x0057FCD0` shows one
    /// entry at a time; the free-game trigger can post a player's and a team's line in one pass).
    /// With nothing but an ordinary hint on screen it shows at once.
    pub fn queue_notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        crate::scenario::observe::note_notice(&text);
        if self.notice.is_none() || !self.notice_queued {
            self.notice = Some((text, NOTICE_TICKS));
            self.notice_queued = true;
        } else {
            self.notice_queue.push_back(text);
        }
    }
    /// The transient notice currently on screen, if any (UI-01-54).
    pub fn notice_text(&self) -> Option<&str> {
        self.notice.as_ref().map(|(text, _)| text.as_str())
    }

    /// The script's info text in its box, laid out for `viewport` (UI-01-361).
    pub fn set_info(&mut self, info: Option<sf_ui::infobox::InfoBox>, viewport: (u32, u32)) {
        self.info = info.map(|b| (b, viewport));
    }

    /// What the info text's box says while it is up.
    pub fn info(&self) -> Option<&sf_ui::infobox::InfoBox> {
        self.info.as_ref().map(|(b, _)| b)
    }

    /// Whether the player clicked the info text away since the last call.
    pub fn take_info_closed(&mut self) -> bool {
        std::mem::take(&mut self.info_closed)
    }

    /// The info text's box when it is drawn and lies under the canvas point.
    fn info_at(&self, x: i32, y: i32) -> Option<&sf_ui::infobox::InfoBox> {
        let (info, viewport) = self.info.as_ref()?;
        if self.hud.dialog_mode() {
            return None;
        }
        let fonts = self.hud_fonts.as_ref().map_or(&self.fonts, |(_, f)| f);
        let scale = sf_ui::skin::UiScale::filling(viewport.0, viewport.1);
        let r = info.rect(fonts, scale)?;
        let (px, py) = (scale.x(x) - r.x, scale.y(y) - r.y);
        let inside = |at: i32, len: u32| u32::try_from(at).is_ok_and(|v| v < len);
        (inside(px, r.w) && inside(py, r.h)).then_some(info)
    }

    /// The session's chat lines and its open input line (NET-02).
    pub fn set_chat(&mut self, lines: Vec<String>, input: Option<(u16, String)>) {
        self.chat = lines;
        self.chat_input = input;
    }

    /// The player list's rows, or `None` to hide the panel (NET-02).
    pub fn set_player_list(&mut self, rows: Option<Vec<sf_ui::PlayerRow>>) {
        self.players = rows;
    }

    /// The chat lines the HUD draws (the probe and the tests read them).
    pub fn chat_lines(&self) -> &[String] {
        &self.chat
    }

    /// The player list's rows while it is shown.
    pub fn player_rows(&self) -> Option<&[sf_ui::PlayerRow]> {
        self.players.as_deref()
    }

    /// Ring a minimap cell for [`MAP_ALERT_TICKS`] (SCRIPT-02's `SetMinimapAlert`, and a player
    /// figure's sighting of an enemy; UI-01-54). A second alert of the same cell and colour
    /// refreshes that ring; another colour at the same cell is a ring of its own (the player's
    /// neutral sighting under an enemy scout's yellow report at one cell, SOUND-01-56).
    pub fn add_map_alert(&mut self, cell: Cell, colour: [u8; 3]) {
        self.add_map_alert_kind(cell, colour, None);
    }

    /// [`GameUi::add_map_alert`] carrying the script's `SetMinimapAlert` type (`0x00A2F7D0`):
    /// kind 8 has its own fixed square and alpha (round 2 rest239).
    pub fn add_map_alert_kind(&mut self, cell: Cell, colour: [u8; 3], kind: Option<u32>) {
        if let Some(alert) = self
            .alerts
            .iter_mut()
            .find(|(c, k, _, t)| *c == cell && *k == colour && *t == kind)
        {
            alert.2 = MAP_ALERT_TICKS;
            return;
        }
        self.alerts.push((cell, colour, MAP_ALERT_TICKS, kind));
        if self.alerts.len() > 16 {
            self.alerts.remove(0);
        }
    }

    /// The alerts the HUD shows now, oldest first.
    pub fn map_alerts(&self) -> Vec<sf_ui::MapAlert> {
        self.alerts
            .iter()
            .map(|(cell, colour, left, kind)| sf_ui::MapAlert {
                cell: (cell.x, cell.y),
                colour: *colour,
                age: MAP_ALERT_TICKS.saturating_sub(*left),
                kind: *kind,
            })
            .collect()
    }

    /// Whether the detail view's level row is shown for the current selection (0x00A48A70,
    /// round 2 rest239): the avatar's and a hostile figure's, not an own/friendly/neutral unit's.
    pub fn detail_level_row(&self, world: &World, hero: u16) -> bool {
        sf_ui::hud::detail_level_row(&self.state(world, hero))
    }

    /// The HUD state: the hero's numbers, the selected name and level, the clock, the camera
    /// and the transient notice.
    /// The selected figure's portrait status icons (UI-01-81), as (buffs, debuffs) line ids, for
    /// the scenario probe.
    pub fn portrait_status(&self, world: &World, hero: u16) -> (Vec<u16>, Vec<u16>) {
        let state = self.state(world, hero);
        (state.buffs, state.debuffs)
    }

    /// The status icons as drawn (UI-01-81 / -81b), for the scenario probe: how many icons
    /// show, how many carry a time-left bar, and the bars' (left, total) ticks in drawing order.
    pub fn status_icons_drawn(&self, world: &World, hero: u16) -> (usize, usize, Vec<(u32, u32)>) {
        let state = self.state(world, hero);
        if !self.hud.extended_status() {
            let shown = state.buffs.len().min(sf_ui::hud::STATUS_ICONS)
                + state.debuffs.len().min(sf_ui::hud::STATUS_ICONS);
            return (shown, 0, Vec::new());
        }
        let (buffs, debuffs) = sf_ui::hud::extended_slots(state.buffs.len(), state.debuffs.len());
        let clocks: Vec<(u32, u32)> = state
            .buff_clocks
            .iter()
            .take(buffs.len())
            .chain(state.debuff_clocks.iter().take(debuffs.len()))
            .flatten()
            .map(|c| (c.left, c.total))
            .collect();
        (buffs.len() + debuffs.len(), clocks.len(), clocks)
    }

    fn state(&self, world: &World, hero: u16) -> HudState {
        let mut state = self.selected_state(world, hero);
        // The status icons' time left (UI-01-81b), only while the extended icons are on.
        let shown = self
            .selected_other(world, hero)
            .filter(|s| world.figure(*s).is_some())
            .unwrap_or(hero);
        self.fill_effect_clocks(&mut state, world, shown, shown == hero);
        state.nothing_selected = !self.detail_shown(world, hero);
        if !self.hero_name.is_empty() && self.selected_other(world, hero).is_none() {
            state.name = self.hero_name.clone();
        }
        if let Some((text, _)) = &self.notice {
            state.notice = text.clone();
        }
        state.info = self.info.as_ref().map(|(b, _)| b.clone());
        // The session's chat and player list (NET-02).
        state.chat = self.chat.clone();
        state.chat_input = self.chat_input.clone();
        state.players = self.players.clone();
        state.day_fraction = crate::scenario::day_fraction(world.tick);
        state.paused = self.paused;
        // The resource bar: the player's goods (RTS-01-01). The bank is the player's resource
        // flag byte (`+0x131`, set by a produced worker's side, 0x006BA2A0): bit 0 light, bit 1
        // dark; a player with no flag yet falls back to its monument's race, then the hero's.
        if world.figure(hero).is_some() {
            state.resources = Self::resources_of(world, hero);
            state.resources_dark = Self::resources_dark_of(world, hero);
        }
        if self.sweep_tweak > 0 {
            state.resources[0] += self.sweep_tweak * 7;
            state.resources[4] = self.sweep_tweak;
        }
        state.camera = self.camera;
        state.multi = self.multi_cells(world);
        state.multi_overflow = self.portraits_overflow && !state.multi.is_empty();
        // The detail view's rune power indicator (`CUiMainDetailView` 0x00A43510: `imgIconRunePower`
        // and `lbRunePower`; the owner's round-35 finding). The player's rune power in percent,
        // shown while a figure of the player is the selection.
        state.rune_power = Self::rune_power_percent(world, hero, self.selected);
        state.worker_slots = self.worker_slots;
        state.control_groups = self.control_groups;
        state.control_group_active = self.control_group_active;
        // The minimap's dots (the HUD shows only those on visible cells).
        state.dots = self.map_dots(world, hero);
        state.alerts = self.map_alerts();
        state.dialog_open = self.controller.is_open();
        if self.sweep_tweak > 0 {
            let t = u16::try_from(self.sweep_tweak % 60).unwrap_or(0);
            state.dots.push(sf_ui::MapDot {
                cell: (100 + t, 120 + t),
                kind: sf_ui::DotKind::Unit,
                colour: sf_ui::minimap::DOT_OTHER,
            });
        }
        state
    }

    // ----- the per-tick step -------------------------------------------------------------------

    /// One tick, after the world stepped and the scripts pumped: start a dialog the world began,
    /// take the script's talk steps, advance the turn state machine and carry out its commands.
    pub fn step(&mut self, world: &mut World, script: &mut Option<ScriptApi>, hero: u16) {
        crate::cutscene::tick(&mut self.cutscene, world.tick);
        // The letterbox is gone (the end slid out, or a cutscene ended without its end event):
        // its portrait and the prepared busts go with it.
        if self.cutscene.is_none()
            && (!self.cutscene_busts.is_empty()
                || !self.cutscene_speakers.is_empty()
                || self.cutscene_pic.is_some())
        {
            self.reset_cutscene_portrait(true);
        }
        if let Some((_, left)) = self.notice.as_mut() {
            *left = left.saturating_sub(1);
            if *left == 0 {
                self.notice = self
                    .notice_queue
                    .pop_front()
                    .map(|text| (text, NOTICE_TICKS));
                self.notice_queued = self.notice.is_some();
            }
        }
        for alert in &mut self.alerts {
            alert.2 = alert.2.saturating_sub(1);
        }
        self.alerts.retain(|a| a.2 > 0);
        for event in world.take_events() {
            // The figure the dialog is with (none for a scripted map object) and its script id.
            let mut object_cell = None;
            let (figure, npc_id) = match event {
                GameEvent::DialogStarted { npc, .. } => {
                    (Some(npc), world.figure(npc).map_or(0, |f| f.npc_id))
                }
                // The avatar reached a scripted map object it was sent to talk to (INPUT-01-07):
                // the script gets the same dialog begin, and nothing speaks.
                GameEvent::ObjectDialogStarted {
                    script_id, object, ..
                } => {
                    object_cell = world
                        .map_objects
                        .object(object)
                        .map(|o| (o.cell.x, o.cell.y));
                    (None, script_id)
                }
                GameEvent::ManaPaid { .. }
                | GameEvent::SpellResolved { .. }
                | GameEvent::Healed { .. }
                | GameEvent::CastRefused { .. } => {
                    if matches!(event, GameEvent::CastRefused { caster, .. } if caster == hero) {
                        // Message 0x21 (SPELL-01-04): the hero lacks the mana.
                        self.set_notice("Not enough mana");
                    }
                    if self.spell_log.len() < 4096 {
                        self.spell_log.push(event);
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(script) = script.as_mut() {
                // Message 0x1F5A: the player talks to the NPC. A machine with no handler for it
                // in its current state (the NPC fights, or the script took the dialog away)
                // offers no talk: no window opens that nothing would ever fill (DIALOG-01-27).
                if !script.dialog_latch(npc_id, DialogEvent::Begin) {
                    // The latch flags are hashed figure state: the clear is a command
                    // (MP-01-17), applied with the tick's other writes.
                    if let Some(slot) = figure {
                        self.pending
                            .push(sf_game::Command::ClearDialogLatch { figure: slot });
                    }
                    eprintln!("spellforce: npc {npc_id} has no dialog to begin now; no window");
                    continue;
                }
                self.npc = figure.map(|slot| (slot, npc_id));
                self.talk_object_cell = object_cell;
                self.talk_script_id = Some(npc_id);
                self.controller.open();
                self.hud.set_dialog(true);
                // The dialog's key repaints what it takes away ([`ZoneKeys::dialog_on`], O5-43).
                eprintln!("spellforce: dialog with npc {npc_id} (figure {figure:?}) begins");
            }
        }
        self.update_fog(world, hero);
        self.loot_notices(world, hero);
        self.refresh_trade(world, hero);
        self.sync_quests(script, world.tick);
        let mut cmds = Vec::new();
        let mut talked = false;
        if let Some(script) = script.as_mut() {
            for out in script.take_dialog() {
                match out {
                    DialogOut::Talk { talk, .. } => {
                        talked = true;
                        if std::env::var_os("OPENFORCE_DIALOG_LOG").is_some() {
                            eprintln!(
                                "spellforce: dialog talk t{} line '{}' answers {}",
                                world.tick,
                                talk.message.tag,
                                talk.answers.len()
                            );
                        }
                        cmds.extend(self.controller.on_talk(self.step_of(&talk)));
                    }
                    DialogOut::End { .. } => cmds.extend(self.controller.script_end()),
                }
            }
        }
        // The speaker died or vanished while the window waits for the script's next step: the
        // script owes nothing to a dead NPC, the conversation ends (DIALOG-01-27).
        if !talked && self.controller.is_open() && self.controller.close_refused(true) {
            let gone = self.npc.is_some_and(|(slot, _)| {
                world
                    .figure(slot)
                    .is_none_or(|f| f.is_free() || f.has_flag(figure_flags::DEAD))
            });
            if gone {
                cmds.extend(self.controller.script_end());
            }
        }
        // A turn that began this step starts counting at the next one: the clip status the shell
        // reported belongs to the turn before it.
        if self.controller.is_open() && !talked {
            cmds.extend(self.controller.tick(self.voice));
        }
        self.apply(cmds, world, script, hero);
    }

    // ----- pointer -----------------------------------------------------------------------------

    // ----- drawing -----------------------------------------------------------------------------

    /// The seven resource-bar amounts of the hero's player (RTS-01-01): the goods bank selected
    /// by the player's `+0x131` flags (bit 0 light, bit 1 dark; set by producing a worker of the
    /// side, 0x006BA2A0), falling back to the player's monument's race and then the hero's.
    pub fn resources_of(world: &World, hero: u16) -> [u32; 7] {
        let Some(f) = world.figure(hero) else {
            return [0; 7];
        };
        let side = Self::resource_side(world, hero);
        world.rts.stocks.get(f.owner).bar(side)
    }

    /// The dark bank beside the light one when the player holds **both** (flags 3): the original
    /// prints `light/dark` per slot then (0x009F2BE0), so the bar's first array is the light
    /// bank and this the dark one. `None` while one bank is in play.
    pub fn resources_dark_of(world: &World, hero: u16) -> Option<[u32; 7]> {
        let f = world.figure(hero)?;
        (world.rts.banks.get(&f.owner).copied().unwrap_or(0) & 3 == 3)
            .then(|| world.rts.stocks.get(f.owner).bar(1))
    }

    /// The goods array (0 light, 1 dark) the resource bar shows for the hero's player; the dev
    /// menu adds goods to the same one.
    pub fn resource_side(world: &World, hero: u16) -> usize {
        let Some(f) = world.figure(hero) else {
            return 0;
        };
        let owner = f.owner;
        match world.rts.banks.get(&owner).copied().unwrap_or(0) & 3 {
            // Both banks: the light one is the bar's first array, the dark one rides beside it
            // (`resources_dark_of`).
            1 | 3 => 0,
            2 => 1,
            _ => world
                .rts
                .monuments
                .values()
                .find(|m| m.owner == owner)
                .and_then(|m| world.monument_slot_race(m))
                .map(sf_game::rts::goods::side_of_race)
                .unwrap_or_else(|| sf_game::rts::goods::side_of_race(f.race.max(1))),
        }
    }

    /// The percentage beside the portrait's orange icon (`lbRunePower`). It is the **player's**
    /// rune power, not the selected figure's life or any item state: the detail view's refresh
    /// (`0x00A4A250`, single-figure branch) reads the player record's rune-power field
    /// (`0x006A27D0`, hundredths of a percent) and prints `"%i%%"` of it, never below 0. A hurt
    /// figure therefore shows the same number as a healthy one (UI-01-148).
    pub fn rune_power_percent(world: &World, hero: u16, selected: Option<u16>) -> Option<u32> {
        let player = world.figure(hero).map(|f| f.owner)?;
        // The sign is the avatar's alone: the single view of every other figure hides it
        // (0x00A48A70 -> 0x00A49520 with 0).
        if selected != Some(hero) {
            return None;
        }
        let (power, max) = world.rts.power_of(player);
        (max > 0).then(|| (power.saturating_mul(100) / max).min(100))
    }

    /// The percent the detail view's rune-power sign shows now, `None` without the sign.
    pub fn rune_sign(&self, world: &World, hero: u16) -> Option<u32> {
        Self::rune_power_percent(world, hero, self.selected)
    }

    /// What the HUD shows for this world: the hero's life and mana (current and maximum from its
    /// attribute blocks, FIG-STAT), its cell and level.
    pub fn state_of(world: &World, hero: u16) -> HudState {
        let Some(f) = world.figure(hero) else {
            return HudState::default();
        };
        let block = |id: AttributeId| {
            let a = f.stats.get(id);
            (a.current(), i32::from(a.max()))
        };
        let mut state = HudState {
            life: block(AttributeId::Life),
            mana: block(AttributeId::Mana),
            avatar_life: block(AttributeId::Life),
            avatar_mana: block(AttributeId::Mana),
            hero_cell: Some((f.cell.x, f.cell.y)),
            name: "Avatar".to_string(),
            level: f.level,
            xp: world.hero_xp_bar(hero),
            attacks: attacks_of(world, f),
            ..HudState::default()
        };
        portrait_status(&mut state, world, hero, true);
        state
    }

    /// The HUD state for the selected figure: its life, mana and name, with the hero's cell for
    /// the minimap. The hero when nothing (or a freed slot) is selected.
    fn selected_state(&self, world: &World, hero: u16) -> HudState {
        let mut state = Self::state_of(world, hero);
        let Some((slot, f)) = self
            .selected_other(world, hero)
            .and_then(|s| world.figure(s).map(|f| (s, f)))
        else {
            return state;
        };
        let block = |id: AttributeId| {
            let a = f.stats.get(id);
            (a.current(), i32::from(a.max()))
        };
        state.life = block(AttributeId::Life);
        state.mana = block(AttributeId::Mana);
        state.level = f.level;
        state.tip_facts = tooltips::tip_facts(world, slot, hero);
        state.attacks = attacks_of(world, f);
        state.xp = world.hero_xp_bar(slot);
        // Only the avatar's portrait shows the level row and the experience bar.
        state.unit_selected = true;
        state.name = self.given_name(world, slot, hero).unwrap_or_else(|| {
            self.figure_name(
                f.unit_id,
                f.race,
                world.is_worker(slot),
                slot,
                world.worker_role(slot),
            )
        });
        state.buffs.clear();
        state.debuffs.clear();
        portrait_status(&mut state, world, slot, false);
        state
    }
}

/// Fill `state`'s portrait status icons (UI-01-81) from the figure's lasting spells: the line's
/// icon in the buff or debuff column, in the figure's effect order. `avatar`: see
/// [`World::portrait_effects`].
fn portrait_status(state: &mut HudState, world: &World, figure: u16, avatar: bool) {
    for e in world.portrait_effects(figure, avatar) {
        if e.debuff {
            state.debuffs.push(e.line);
        } else {
            state.buffs.push(e.line);
        }
    }
}

/// Every unit's display name (chunk 2024 `StringID` through the text chunk), by unit id.
pub fn unit_names(db: &sf_data::Database, language: u8) -> BTreeMap<u16, String> {
    let Some(units) = db.table(2024) else {
        return BTreeMap::new();
    };
    let texts = db.text_map(language);
    units
        .iter()
        .filter_map(|r| {
            let id = r.u16("UnitID")?;
            let text = texts.get(&r.u16("StringID")?)?.clone();
            Some((id, text))
        })
        .collect()
}

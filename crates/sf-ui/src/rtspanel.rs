// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS commands in the bottom panel (UI-01-45): what a selected monument, building or group
//! of workers offers.
//!
//! The original shows these in the bottom panel's selection area and its row of ten command
//! buttons (UI-01-30, exact positions: 46 x 46 at y = 718, x = 197 + 50 i): the monument's
//! production (the worker and the unit plans), the workers' building plans, a building's state.
//! Draft: the button frames, the text rows and their placement in the selection area are ours;
//! the plan icons are the items' own pictures (chunk 2012).

use crate::charwin::ItemArt;
use crate::hud::{
    Area, BOTTOM_Y, BUTTON_ROW_Y, COMMAND_COUNT, COMMAND_PITCH, COMMAND_SIZE, COMMAND_X0,
};
use crate::paint::{Paint, TextAlign};
use crate::skin::Skin;
use sf_render::hud::Surface;

/// What a button asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RtsAction {
    /// Claim the selected monument with the hero.
    Claim,
    /// Queue a worker at the selected monument.
    QueueWorker,
    /// Queue an army unit at the selected monument.
    QueueUnit(u16),
    /// Summon the hero of a rune board slot at the selected hero monument (`0xFB1`, the hero
    /// monument's five rune buttons, 0x00A4FBB0; HERO-01-05).
    SummonHero(u8),
    /// Raise the army level of a goods side to `level` for food (command `0xFF3`, 0x007581E0 ->
    /// 0x007276D0; the button of 0x00A46AC0, art `ui_btn_unit_upgrade`; RTS-01-21).
    ArmyLevel { side: u8, level: u8 },
    /// Buy a building upgrade at the selected building (command `0xFA6`, 0x00726F40; the
    /// buttons of 0x00A46330, RTS-01-37, UI-01-79).
    Upgrade { building: u16, upgrade: u16 },
    /// Take the last production back (a click on the monument's queue, 0x006BA090).
    CancelLast,
    /// Start placing a building of this type with the selected workers.
    Place(u8),
    /// Bind to the selected bindstone (`<Ctrl>btnBindpoint`, command `0x1F95`, CAMPAIGN-01-13):
    /// its window's first command button.
    BindStone,
    /// Open the bind-point travel window (`<Ctrl>btnTravel`, CAMPAIGN-01-14): the second one.
    BindPoints,
    /// Arm the rally tool for the selected monument (INPUT-01-25, command `0xFD4`): the next
    /// left click chooses the cell its produced figures walk to.
    SetRallyPoint,
    /// A click on a worker slot of the selected building (callback 0x00A47830): a filled slot
    /// takes the building's first worker out (the engine's command `0xFF4`), an empty one sends
    /// a free worker to it (`0xFB6`); the selection stays on the building.
    WorkerSlot { filled: bool },
    /// Give the selected monument up (`<Ctrl>btnRelease`, CUiMonument 0x00A4AEE0; its click
    /// 0x00A4EA60 asks the confirm dialog, whose OK sends command `0xFCA`, UI-01-118).
    ReleaseMonument,
    /// The in-game confirm box's OK (`true`) or Cancel (0x009DE450; the OK, button code 0x20,
    /// runs the question's arm of 0x009F03A0).
    Confirm(bool),
    /// Destroy the selected own building (the command row's place 9 on a selected building,
    /// `ui_btn_bottom_delete_building`, 0x00A49760, hint 4553; its click asks the confirm,
    /// whose OK sends command `0xFAD`, RTS-01-98).
    DestroyBuilding,
    /// Open the rune board page of the inventory: the click of a hero monument's empty place
    /// (0x00A4EDD0: button code nibble 1 calls the window's owner callback, 0x0091B4A0; the
    /// place's hint is 0x11DA "Open Runeboard", 0x00A4FBB0).
    OpenRuneboard,
    /// An empty place of the command row: nothing is drawn there and it takes no click (the
    /// row's buttons stand at fixed places, so a button further right leaves gaps).
    Gap,
}

/// Which action picture a button shows when it is not an item's (a unit's plan or a rune).
///
/// Hashed whole by the HUD's button key: the payload is the drawn picture (`ClaimRune`'s race,
/// rune and claim state, `ClaimHeroRune`'s claim state, `WorkerCue`'s race, `Upgrade`'s id), so a payload
/// change must repaint the slot even when the kind does not (A6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionIcon {
    /// `ui_btn_bottom_bindmonument.msb`, the bindstone window's bind-point button
    /// (`<Ctrl>btnBindpoint`, 0x00A4AEE0; CAMPAIGN-01-14).
    BindPoint,
    /// `ui_btn_bottom_travelmonument.msb`, the bindstone window's travel button
    /// (`<Ctrl>btnTravel`, 0x00A4AEE0; CAMPAIGN-01-14).
    Travel,
    /// The claim of an unclaimed monument: the bottom bar's own monument button
    /// (`<>btToggleMonumentM`, 0x00A4AEE0 and CUiBottom 0x009CC110) — the shipped
    /// `ui_btn_bottom_monument_{default,pressed,disabled}` triple, each quad 28 x 46
    /// (`ui_btn15` crop u 0.238..0.348, v 0.219..0.398), the button rect 28 x 46 in the
    /// builder's own floats (728, 191, 28, 46). The statue fills the art; drawing it at its
    /// authored size is the original's look (the r62 scaling of the 166 x 166 window
    /// background into the slot shrank the statue to a quarter of it).
    ClaimMonument,
    /// An unclaimed race monument's button (0x00A4FBB0, monument types below 6): the race's rune
    /// place, `ui_btn_rune_slot_<race>_default` while the player's rune board holds a rune of
    /// the race, else `..._empty`; drawn at alpha 1.0 while the claim test 0x006B8D60 passes
    /// (`possible`), 0.7 while it is refused. `race` is the engine race 1..6. A place holding a
    /// rune claims; an empty place opens the rune board (0x00A4EDD0, code nibble 1).
    ClaimRune {
        race: u8,
        rune: bool,
        possible: bool,
    },
    /// One of an unclaimed hero monument's five buttons (0x00A4FBB0, monument type 6), one per
    /// hero place of the player's rune board: `ui_btn_rune_slot_hero_default` while the place
    /// holds a rune, else `ui_btn_rune_slot_hero_empty`; alpha 1.0 while the claim test
    /// (0x006B8D60) passes (`possible`), 0.7 while it is refused. A place holding a rune claims
    /// while the test passes; an empty place opens the rune board (code nibble 1).
    ClaimHeroRune { rune: bool, possible: bool },
    /// The race's worker picture on the monument's production button, engine race 1..6:
    /// `ui_btn_race_<race>.msb` (0x00A4FBB0; the queue rows show `ui_btn_race_<race>_cue_big`).
    WorkerCue(u8),
    /// `ui_btn_rune_slot_hero_empty.msb`: a hero place with no rune on the board (0x00A4FBB0).
    HeroEmpty,
    /// The rally tool's button (`ui_oth_mouse_setrallypoint_{enabled,disabled}.msb`): arm the
    /// rally tool for the monument the window shows (INPUT-01-25).
    SetRallyPoint,
    /// The picture of a building upgrade (chunk 2036 `MeshName`, 0x00A46330), by upgrade id.
    Upgrade(u16),
    /// The same for an upgrade the player holds: the picture with `checkmark1.msb` over it.
    UpgradeHeld(u16),
    /// `ui_btn_bottom_releasemonument.msb`, the monument's Abandon button (`<Ctrl>btnRelease`,
    /// 0x00A4AEE0: at (647, 191), 46 x 46, over the command row's faces; hint 0x11CF).
    ReleaseMonument,
    /// `ui_btn_bottom_delete_building.msb`: the building window's destroy button (0x00A49760,
    /// the row's place 9).
    DestroyBuilding,
}

/// One command button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtsButton {
    /// The item whose picture the button shows (a plan), if any.
    pub icon: Option<u16>,
    /// An action picture instead of an item's (the workers' Build hammer).
    pub action_icon: Option<ActionIcon>,
    /// A hero's rendered face, drawn over `ui_btn_qs_bg_heroavatar_blue` (the hero monument's
    /// five buttons, 0x00A4FBB0: the hero's picture on the knot-work background, not the rune
    /// item).
    pub portrait: Option<Surface>,
    /// A short caption when there is no picture.
    pub caption: String,
    /// The tooltip line (name and cost).
    pub tip: String,
    /// The requirements that are not met (the tooltip's red lines: a missing resource or
    /// building). Empty while the button may be used.
    pub alerts: Vec<String>,
    pub enabled: bool,
    /// The extended tooltip (chunk 2059 key) that describes what the button builds or claims.
    pub ext: Option<u16>,
    /// A number in the corner (queued productions).
    pub count: Option<u16>,
    pub action: RtsAction,
}

/// A click on a command-row button: the action, and the refusal of a disabled one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtsPress {
    pub action: RtsAction,
    /// Whether the button may be used (`RtsButton::enabled`).
    pub enabled: bool,
    /// Why a disabled button refuses: its `alerts` lines, else its tooltip line. The engine greys
    /// the face and answers the click with the same words the tooltip shows (UI-01-06, UI-01-52);
    /// ours posted them only on hover, so a click did nothing and said nothing (pt-free4 F4-11,
    /// F4-15).
    pub refusal: String,
}

impl RtsPress {
    /// The refusal as one notice line.
    pub fn reason(&self) -> String {
        self.refusal.clone()
    }
}

/// What the panel shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RtsView {
    pub title: String,
    pub lines: Vec<String>,
    /// A progress bar (percent), e.g. construction or the production in progress.
    pub progress: Option<u8>,
    pub buttons: Vec<RtsButton>,
    /// The picture of the selected building: its plan board item, the same UI picture the
    /// building's plan button shows (the owner's D7: the detail view had no portrait).
    pub picture: Option<u16>,
    /// The selected building's kind (r48): the key the rendered portrait is asked for by. A
    /// selected monument or bindstone carries its engine object kind here instead (0x301,
    /// 0x303..=0x309; UI-01-R28-monsel-3): the one rendered picture the detail view fills with.
    pub building_kind: Option<u16>,
    /// The selected building's rendered portrait (r48, ours): the building's own mesh seen
    /// from the game's angle, rendered like a bust; `None` keeps the plan board tile. A selected
    /// monument or bindstone fills the same field with its own model (UI-01-R28-monsel-3).
    /// Shared behind an `Arc`: the panel is set every tick and the picture is a full-size
    /// surface, so the client must not clone its pixels per tick.
    pub building: Option<std::sync::Arc<Surface>>,
    /// A revision of the picture in [`RtsView::building`], counted by the producer: the HUD's
    /// detail key sees a new picture by this, never by the `Arc`'s address, which a later render
    /// of the same kind can get back (B1).
    pub building_rev: u64,
    /// The monument's view in the detail window (UI-01-48), when a claimed monument is selected.
    pub monument: Option<MonumentPanel>,
    /// The worker slots over a finished building's picture (0x00A49760); `None` while the
    /// building is not complete or is not a workplace.
    pub worker_row: Option<WorkerRow>,
    /// The install's word for "Level" (UI string `0x1149`, "Level" / "Stufe"): the production
    /// line above the queue head reads `"<word> <n>"` (UIG-13).
    pub level_word: String,
}

/// How many worker slots a building's picture carries at most (the five `btSpecialist` buttons
/// of the detail view's `cntSpecialist` container, built by 0x00A43510).
pub const WORKER_ROW_SLOTS: usize = 5;

/// The worker slot row of a finished building (0x00A49760): slot `i` is shown while `i` is
/// below the record's maximum worker count (`+0x32`), and carries the race's worker picture
/// while `i` is below its assigned worker count (`+0x31`); the other shown slots are empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerRow {
    /// The building record's race byte (`+0x0B`), 1..6: names the picture.
    pub race: u8,
    /// The record's maximum worker count (`+0x32`).
    pub max: u8,
    /// The record's assigned worker count (`+0x31`).
    pub assigned: u8,
}

impl WorkerRow {
    /// How many slots show: the maximum, at most the five buttons the view builds.
    pub fn shown(&self) -> usize {
        usize::from(self.max).min(WORKER_ROW_SLOTS)
    }

    /// Whether slot `i` carries a worker's picture.
    pub fn filled(&self, i: usize) -> bool {
        i < usize::from(self.assigned)
    }
}

/// The canvas rectangle of worker slot `i`: a 29 x 29 button at x = 3 + 33 i, y = 110 of the
/// detail view (0x00A43510 `<Ctrl>btSpecialist%u`; the view's origin is
/// `(0, hud::DETAIL_ORIGIN_Y)`).
pub fn worker_slot(i: usize) -> Area {
    let i = i32::try_from(i).unwrap_or(0);
    (3 + 33 * i, crate::hud::DETAIL_ORIGIN_Y + 110, 29, 29)
}

/// The picture's rectangle inside a slot: the button's own 27 x 27 inset of 1.
pub fn worker_slot_picture(i: usize) -> Area {
    let (x, y, w, h) = worker_slot(i);
    (x + 1, y + 1, w - 2, h - 2)
}

/// One production of a monument's queue: the picture the row shows (a unit's picture, or the
/// race's worker bust for a worker), its name and level.
///
/// The original's row art (CUiMonument 0x00A4AEE0, update 0x00A4FBB0): the head
/// (`<Ctrl>imgQueueHead`, 47 x 47) and the six waiting places (`imgQueueHead0..5`, 22 x 22) are
/// image lists filled with a production picture. For a worker the picture is the race's cue:
/// `ui_btn_race_<race>_cue_big.msb` for the head and `ui_btn_race_<race>_cue.msb` for a waiting
/// place (0x00A4E720 builds those names when the entry's unit word is 0). A unit gets its own
/// UI picture (`ui_btn_unit_<race>_<type>`, the same art as its plan, UI-01-47). A hero summon
/// gets the waiting figure's rendered face (the hero monument's 0x00A4FBB0 draws it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueueEntry {
    pub icon: Option<u16>,
    pub name: String,
    pub level: u8,
    /// The summoned hero's picture, rendered at the head's size (47 x 47) and scaled into the
    /// waiting slots. `None` for a worker or a unit, or when the figure has no model.
    pub portrait: Option<Surface>,
    /// The race whose worker bust the row shows (1 human, 2 elf, 3 dwarf, 4 orc, 5 troll,
    /// 6 dark elf) for a worker production; `None` for a unit or a hero.
    pub cue: Option<u8>,
}

/// What the monument window (`CUiMonument`, built by 0x00A4AEE0) shows in the detail view: the
/// monument's type, the race's workers and the side's army against their caps, the rune power,
/// the production in progress (picture, name, level, progress bar) and the six waiting behind it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MonumentPanel {
    /// `lbMonumentType`.
    pub kind: String,
    /// `(count, cap)` of the race's workers (`lbAbility2` beside the axe); `None` on the hero
    /// monument, whose window sets these labels for the worker and unit monuments only
    /// (monument types below 6; 0x00A4FBB0).
    pub civilians: Option<(u16, u16)>,
    /// `(count, cap)` of the side's army (`lbAbility` beside the sword); `None` as above.
    pub army: Option<(u16, u16)>,
    /// The rune power in percent (`lbRunePowerM`).
    pub power: u32,
    /// The queue, front first (at most 7: the head and `imgQueueHead0..5`).
    pub queue: Vec<QueueEntry>,
    /// How far the production in progress is (percent, the `Slider`).
    pub progress: u8,
    /// The monument's race (1 human, 2 elf, 4 orc; the panel art is `ui_cnt_monument_*`), when
    /// the window has one. A copied faction that plays a shipped race's tables wears that
    /// race's pictures (FACTION-01), so this is the art race; the game race the panel's
    /// production commands run with is [`MonumentPanel::monument_race`].
    pub race: Option<u8>,
    /// The game race whose workers the panel's production commands make (the monument slot's
    /// race row, RTS-01-05), when the window has one. A tooltip reads the worker rune from it:
    /// the art race above resolves to the copied-from race's creature, not this race's.
    pub monument_race: Option<u8>,
}

/// The monument window's art (0x00A4AEE0): the queue frame `ui_cnt_monument_cue`, its progress
/// bar `ui_oth_monument_cue_progressbar`, the icons `ui_oth_icon_axe`, `ui_oth_icon_sword`,
/// `ui_oth_icon_runepower`. Each is `None` when it does not load.
#[derive(Clone, Default)]
pub struct MonumentArt {
    pub cue: Option<Skin>,
    pub bar: Option<Skin>,
    pub axe: Option<Skin>,
    pub sword: Option<Skin>,
    pub rune: Option<Skin>,
    /// The army-level button's picture, `ui_btn_unit_upgrade.msb` (0x00A46AC0).
    pub upgrade: Option<Skin>,
    /// The bindstone window's bind-point button, `ui_btn_bottom_bindmonument.msb`
    /// (`<Ctrl>btnBindpoint`, 0x00A4AEE0; at (197, 191), 46 x 46).
    pub bind_point: Option<Skin>,
    /// The unclaimed monument's claim button (`<>btToggleMonumentM`, CUiMonument 0x00A4AEE0):
    /// `ui_btn_bottom_monument_{default,pressed,disabled}` (28 x 46 each). `[default, pressed,
    /// disabled]` — the disabled face while the hero is out of reach.
    pub claim_monument: [Option<Skin>; 3],
    /// The bindstone window's travel button, `ui_btn_bottom_travelmonument.msb`
    /// (`<Ctrl>btnTravel`, 0x00A4AEE0; at (247, 191), 46 x 46).
    pub travel: Option<Skin>,
    /// The Abandon button's picture, `ui_btn_bottom_releasemonument.msb` (`<Ctrl>btnRelease`,
    /// 0x00A4AEE0; at (647, 191), 46 x 46).
    pub release: Option<Skin>,
    /// The destroy-building button's picture, `ui_btn_bottom_delete_building.msb` (0x00A49760).
    pub destroy: Option<Skin>,
    /// The Abandon confirm's box and button face: the game menu's confirm art
    /// (`ui_savegame_menu_dialogue`, `ui_btn_standardgold_small_default`; ours, UI-01-118).
    pub confirm_box: Option<Skin>,
    pub confirm_button: Option<Skin>,
    /// The race's monument panel picture, `ui_cnt_monument_{human,elf,orc}.msb` (0x00A4AEE0's
    /// `<Ctrl>imgBackground`): the statue behind the window's labels and queue.
    pub monument: [Option<Skin>; 3],
    /// The race's worker busts for the queue's head (`ui_btn_race_<race>_cue_big`) and its
    /// waiting places (`ui_btn_race_<race>_cue`), indexed by engine race 1..6 (human, elf,
    /// dwarf, orc, troll, dark elf; 0x00A4E720).
    pub worker_cue_big: [Option<Skin>; 6],
    pub worker_cue: [Option<Skin>; 6],
    /// The race's worker picture for the monument's production button, `ui_btn_race_<race>.msb`
    /// (0x00A4FBB0 sets `ui_btn_race_%s.msh` on the first monument button of an own worker or
    /// unit monument; the `..._worker_advanced_cue` art belongs to a *building's* worker row,
    /// 0x00A49760 - the owner's round-37 D9), indexed by engine race 1..6.
    pub worker_command_cue: [Option<Skin>; 6],
    /// The picture of a building's filled worker slot, `ui_btn_unit_<race>_worker_advanced_cue`
    /// (0x00A49760), indexed by engine race 1..6.
    pub worker_slot_cue: [Option<Skin>; 6],
    /// The slot button's faces, `ui_btn_bottom_buttons_cue_{default,pressed}` (0x00A43510).
    pub worker_slot_face: [Option<Skin>; 2],
    /// The command row's button faces, `ui_btn_bottom_buttons_{default,pressed,disabled}`
    /// (0x00A4AEE0, 0x009CC110).
    pub command_face: [Option<Skin>; 3],
    /// An unclaimed race monument's rune place, `ui_btn_rune_slot_<race>_{default,empty}`
    /// (0x00A4FBB0), by engine race 1..6: `[default, empty]`.
    pub rune_slot: [[Option<Skin>; 2]; 6],
    /// The building upgrades' pictures by upgrade id (chunk 2036 `MeshName`; see
    /// [`MonumentArt::load_upgrades`]).
    pub upgrade_art: std::collections::BTreeMap<u16, Skin>,
    /// The mark over a held upgrade, `checkmark1.msb` (0x00A46330).
    pub checkmark: Option<Skin>,
    /// The knot-work background under a hero's face (`ui_btn_qs_bg_heroavatar_blue`).
    pub hero_bg: Option<Skin>,
    /// An empty hero place (`ui_btn_rune_slot_hero_empty`).
    pub hero_empty: Option<Skin>,
    /// A hero place holding a rune on an unclaimed hero monument
    /// (`ui_btn_rune_slot_hero_default`, 0x00A4FBB0).
    pub hero_default: Option<Skin>,
    /// The rally tool's button art (`ui_oth_mouse_setrallypoint_{enabled,disabled}.msb`):
    /// `[enabled, disabled]`, the disabled face while the tool cannot be armed.
    pub rally: [Option<Skin>; 2],
    /// The shape mask of the command row's plan/unit pictures (I3, UI-01-78), loaded but not
    /// applied: the owner's round-47 finding, item 14 - NO bottom-bar icon is cut out, the
    /// original draws them square (the round-40 lane's cut made the buildings round).
    /// button (`0x00979560`, `ui_btn_qs_plans.msb`).
    pub mask: Option<crate::skin::AlphaMask>,
}

/// The six races' stems in the cue art's names, in engine race order (1..6).
///
/// The figure race numbering (chunk 2005 `Race`, RACE-01): 1 human, 2 dwarf, 3 elf, 4 troll,
/// 5 orc, 6 dark elf. The engine names the race art from its name table (human, dwarf, elf,
/// orc, troll, dark elf; the strings at 0x00D83908 and 0x00D8D808) through the race-to-index
/// table at 0x00C06A88 (1->0, 2->1, 3->2, 4->4, 5->3, 6->5), read by the quick-select and
/// group buttons (0x009E5380, 0x009E6A40). Until r67 this list ran human, elf, dwarf, orc,
/// troll, so every race but the human and the dark elf drew another race's art.
pub const CUE_RACES: [&str; 6] = ["human", "dwarf", "elf", "troll", "orc", "darkelf"];

impl MonumentArt {
    /// The race's worker bust for a queue place: the head's big picture or a waiting place's
    /// small one (`None` for an unknown race).
    pub fn cue_of(&self, race: u8, head: bool) -> Option<&Skin> {
        let i = usize::from(race).checked_sub(1)?;
        let art = if head {
            &self.worker_cue_big
        } else {
            &self.worker_cue
        };
        art.get(i).and_then(Option::as_ref)
    }

    /// The race's worker picture for the monument's command row button (`WorkerCue`).
    pub fn command_cue_of(&self, race: u8) -> Option<&Skin> {
        let i = usize::from(race).checked_sub(1)?;
        self.worker_command_cue.get(i).and_then(Option::as_ref)
    }
}

impl MonumentArt {
    /// Load the upgrade buttons' pictures: `(upgrade id, MeshName)` of the chunk-2036 rows; the
    /// art is `<MeshName>.msb`.
    pub fn load_upgrades<'a>(
        &mut self,
        loader: &mut crate::assets::AssetLoader,
        rows: impl IntoIterator<Item = (u16, &'a str)>,
    ) {
        for (id, mesh) in rows {
            if let Ok(skin) = Skin::load(loader, &format!("{mesh}.msb")) {
                self.upgrade_art.insert(id, skin);
            }
        }
    }

    pub fn load(loader: &mut crate::assets::AssetLoader) -> MonumentArt {
        let mut get = |name: &str| Skin::load(loader, name).ok();
        MonumentArt {
            checkmark: get("checkmark1.msb"),
            upgrade_art: std::collections::BTreeMap::new(),
            cue: get("ui_cnt_monument_cue.msh"),
            bar: get("ui_oth_monument_cue_progressbar.msh"),
            axe: get("ui_oth_icon_axe.msb"),
            sword: get("ui_oth_icon_sword.msb"),
            rune: get("ui_oth_icon_runepower.msb"),
            upgrade: get("ui_btn_unit_upgrade.msb"),
            bind_point: get("ui_btn_bottom_bindmonument.msb"),
            claim_monument: [
                get("ui_btn_bottom_monument_default.msb"),
                get("ui_btn_bottom_monument_pressed.msb"),
                get("ui_btn_bottom_monument_disabled.msb"),
            ],
            travel: get("ui_btn_bottom_travelmonument.msb"),
            release: get("ui_btn_bottom_releasemonument.msb"),
            destroy: get("ui_btn_bottom_delete_building.msb"),
            confirm_box: get("ui_savegame_menu_dialogue"),
            confirm_button: get("ui_btn_standardgold_small_default"),
            monument: [
                get("ui_cnt_monument_human.msb"),
                get("ui_cnt_monument_elf.msb"),
                get("ui_cnt_monument_orc.msb"),
            ],
            worker_cue_big: CUE_RACES.map(|race| get(&format!("ui_btn_race_{race}_cue_big.msb"))),
            worker_cue: CUE_RACES.map(|race| get(&format!("ui_btn_race_{race}_cue.msb"))),
            worker_command_cue: CUE_RACES.map(|race| get(&format!("ui_btn_race_{race}.msb"))),
            worker_slot_cue: CUE_RACES
                .map(|race| get(&format!("ui_btn_unit_{race}_worker_advanced_cue.msb"))),
            worker_slot_face: [
                get("ui_btn_bottom_buttons_cue_default.msb"),
                get("ui_btn_bottom_buttons_cue_pressed.msb"),
            ],
            command_face: [
                get("ui_btn_bottom_buttons_default.msb"),
                get("ui_btn_bottom_buttons_pressed.msb"),
                get("ui_btn_bottom_buttons_disabled.msb"),
            ],
            rune_slot: CUE_RACES.map(|race| {
                ["default", "empty"].map(|k| get(&format!("ui_btn_rune_slot_{race}_{k}.msb")))
            }),
            hero_bg: get("ui_btn_qs_bg_heroavatar_blue.msb"),
            hero_empty: get("ui_btn_rune_slot_hero_empty.msb"),
            hero_default: get("ui_btn_rune_slot_hero_default.msb"),
            rally: [
                get("ui_oth_mouse_setrallypoint_enabled.msb"),
                get("ui_oth_mouse_setrallypoint_disabled.msb"),
            ],
            mask: crate::skin::AlphaMask::load(loader, "ui_btn_alpha_actionspell"),
        }
    }
}

/// The index into [`MonumentArt::monument`] (human, elf, orc) for a monument's **engine** race
/// (1 human, 2 dwarf, 3 elf, 4 troll, 5 orc, 6 dark elf, 0x0071D810). The install ships the
/// statue for those three races only (RACE-016); the others keep the human one. The table was
/// once keyed by the rune board's numbering (2 elf, 4 orc), which showed the dwarf monument
/// with the elf statue and the troll's with the orc's (races12).
pub fn monument_art_index(race: Option<u8>) -> usize {
    match race {
        Some(3) => 1,
        Some(5) => 2,
        _ => 0,
    }
}

/// The detail view of the bottom panel (canvas rectangle, `hud::DETAIL_WINDOW` and the XP bar's
/// row below it): what the monument window covers.
pub const MONUMENT_AREA: Area = (4, 600, 166, 163);
/// The monument window's background picture (`<Ctrl>imgBackground`, `ui_cnt_monument_*`, 166 x
/// 166): the statue behind the labels and the queue.
pub const MONUMENT_BACKGROUND: Area = (4, 598, 166, 166);
/// The production in progress (`<Ctrl>imgQueueHead` list at (13, 157, 47, 47) of the bottom
/// panel, 0x00A4AEE0).
pub const QUEUE_HEAD: Area = (13, BOTTOM_Y + 157, 47, 47);
/// The frame around the whole queue block, `ui_cnt_monument_cue` (147 x 73) at (13, 157): the
/// head's 47 px, the name and level at x 62, and the six waiting places below it. Drawing the
/// 147 x 73 art around the 47 x 47 head alone (before) was the wrong queue layout.
pub const QUEUE_FRAME: Area = (13, BOTTOM_Y + 157, 147, 73);
/// The waiting productions: `imgQueueHead0..5` at (13 + 25 i, 208, 22, 22) of the bottom panel.
pub fn queue_slot(i: usize) -> Area {
    let i = i32::try_from(i).unwrap_or(0);
    (13 + 25 * i, BOTTOM_Y + 208, 22, 22)
}
/// The queue's places: 0 the head, 1..=6 the waiting slots.
pub fn queue_area(i: usize) -> Area {
    if i == 0 {
        QUEUE_HEAD
    } else {
        queue_slot(i - 1)
    }
}
/// How many productions the window shows (the head and six slots: the queue limit of 7).
pub const QUEUE_PLACES: usize = 7;
/// The labels' positions in the bottom panel (0x00A4AEE0; each label's y is given as `y - top`
/// of the container that sits at bottom-panel y 68, so these are panel rows). A label's row is
/// the **centre** of its text (UI-01-67).
const TYPE_LABEL: (i32, i32) = (83, BOTTOM_Y + 96);
const CIVILIAN_ICON: Area = (9, BOTTOM_Y + 112, 18, 18);
const ARMY_ICON: Area = (9, BOTTOM_Y + 135, 18, 18);
const COUNT_X: i32 = 33;
const NAME_X: i32 = 62;
const NAME_Y: i32 = BOTTOM_Y + 173;
const LEVEL_Y: i32 = BOTTOM_Y + 191;
/// The rune power icon (132, top + 41, 26, 26) and its label, centred under it at x 145 (the
/// owner's 11-14 list: the percentage belongs under the icon; `lbRunePowerM`'s own rect in
/// 0x00A4AEE0's builder is unread, so the row is ours: the icon's bottom edge + 9).
const RUNE_ICON: Area = (132, BOTTOM_Y + 109, 26, 26);
const RUNE_LABEL: (i32, i32) = (145, BOTTOM_Y + 144);
/// How far a count's hover area reaches from its icon's left edge (the icon, the gap and the
/// widest number `99/99`; ours, the label's own width is unread) and how far the rune power's
/// reaches below its icon.
const COUNT_ROW_WIDTH: u32 = 70;
const RUNE_LABEL_HEIGHT: u32 = 18;
/// The count labels' centre rows (`lbAbility2` 125, `lbAbility` 147; slot `0x2C` is a centre).
const CIVILIAN_ROW: i32 = BOTTOM_Y + 125;
const ARMY_ROW: i32 = BOTTOM_Y + 147;
/// The progress bar sits in the groove the cue frame itself carries beside the head: the frame
/// art (`ui_cnt_monument_cue`, texture `ui_cnt26`) has a bordered groove at frame columns 50..=146,
/// rows 38..=46, so the bar's interior is 95 x 7 at (51, 39) of the frame (read from the texels;
/// the owner's D8: the old rectangle ran through the name and level text).
///
/// Public: the bar's own HUD zone is taken from it (A2: a hand-typed rectangle started two
/// canvas rows below the bar's first row and kept a stepped top edge).
pub const QUEUE_BAR: Area = (13 + 51, BOTTOM_Y + 157 + 39, 95, 7);
const PANEL_BACK: [u8; 4] = [16, 13, 9, 255];
const SLOT_BACK: [u8; 4] = [30, 25, 18, 255];

const FONT: u8 = 6;
const WHITE: [u8; 3] = [230, 220, 190];
const GREY: [u8; 3] = [130, 125, 110];
/// The height of a building's construction bar in the detail view (draft; the bar spans the
/// window above the name band).
const BAR: Area = (20, BOTTOM_Y + 160, 130, 8);

/// The canvas rectangles a titled detail view (a building's, or an unclaimed monument's) draws
/// over its picture: the dark band behind the text, the title's row, the state lines' rows and,
/// when the view carries construction progress, the bar above the band.
///
/// [`RtsView::draw_panel`] places its text by these, and the HUD's zones that repaint one of them
/// take them from the same call ([`RtsView::detail_band`]), so a zone cannot drift from what is
/// drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DetailBand {
    /// The dark fill behind the title and the state lines.
    pub band: Area,
    /// The title's row.
    pub title: Area,
    /// The state lines' rows (empty without a line).
    pub lines: Area,
    /// The construction bar's box (the fill lies inside it); `None` without progress.
    pub bar: Option<Area>,
}

fn inside(a: Area, x: i32, y: i32) -> bool {
    let (bx, by, w, h) = a;
    x >= bx && y >= by && x < bx + w as i32 && y < by + h as i32
}

/// The session flags that decide whether the save/load shortcuts are refused
/// (0x009EF770 the F7 quicksave, 0x009EF1B0 the F12 save menu, 0x009EF3A0 the F9 quickload;
/// UI-01-378). `single_player` is the network mode word (`CNetMain +0x40 == 1`, held in
/// `CUiMain +0x88FC`), `free_game` the session's free-game/lobby flag (`GameInfo +0x230`) and
/// `free_game_session` its free-game session flag (`GameInfo +0x234`, set by the free-game
/// result code 8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SaveMode {
    pub single_player: bool,
    pub free_game: bool,
    pub free_game_session: bool,
}

impl SaveMode {
    /// Single-player campaign (neither free-game flag).
    pub fn campaign_single_player(self) -> bool {
        self.single_player && !self.free_game && !self.free_game_session
    }

    /// F7 quicksave refused: `(not single player and not free game) or the free-game session
    /// flag` - the box kind 0x14, text 0x1C78.
    pub fn refuses_quicksave(self) -> bool {
        (!self.single_player && !self.free_game) || self.free_game_session
    }

    /// F12 save menu refused: `not single player and not free game` - the box kind 0x14.
    pub fn refuses_save_menu(self) -> bool {
        !self.single_player && !self.free_game
    }

    /// F9 quickload refused: anything but a single-player campaign - the box kind 0x15,
    /// text 0x1C7B.
    pub fn refuses_quickload(self) -> bool {
        !self.campaign_single_player()
    }
}

/// The in-game confirm box: CUiMain's `ConfirmDialog` (0x009DE450) with the text of the asked
/// kind and its OK and Cancel. Kinds 0, 1 and 2 give a monument up (0x11A6 a race monument,
/// 0x11A7 one with units of the race, 0x11A8 the hero monument; UI-01-118), 7 kills the selected
/// figures (0x11AF), 10 destroys a building (0x196A), 11 loads the quicksave (0x1BB8;
/// UI-01-370), 0x14 refuses a save (0x1C78) and 0x15 a load (0x1C7B; UI-01-378). Drawn over a
/// black veil of opacity 0.2 (0x009DE450's
/// layer at 0x3E4CCCCD) with the game menu's confirm box (`ui_savegame_menu_dialogue`, the
/// [`crate::options::CONFIRM_BOX`] places; the dialog's own layout is unread - ours).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ConfirmBox {
    pub text: String,
    pub ok: String,
    pub cancel: String,
}

/// The confirm's veil: 0.2 x 255 (0x009DE450).
const CONFIRM_VEIL: u8 = 51;

/// The confirm's OK and Cancel buttons (the scenario harness clicks them).
pub fn confirm_area(ok: bool) -> Area {
    if ok {
        crate::options::CONFIRM_OK
    } else {
        crate::options::CONFIRM_CANCEL
    }
}

/// The button of the open confirm box under a canvas position: OK (`true`) or Cancel.
pub fn confirm_hit(x: i32, y: i32) -> Option<bool> {
    [true, false]
        .into_iter()
        .find(|ok| inside(confirm_area(*ok), x, y))
}

/// Draw the confirm box over the whole canvas.
pub fn draw_confirm(p: &mut Paint, c: &ConfirmBox, art: Option<&MonumentArt>) {
    p.fill(
        (
            0,
            0,
            crate::viewport::CANVAS_WIDTH,
            crate::viewport::CANVAS_HEIGHT,
        ),
        [0, 0, 0, CONFIRM_VEIL],
    );
    // The box is the art alone (`<>imgBackground`, 0x009ACE70): the frame's textures
    // (`ui_savegame_menu0`/`14`) have alpha 0 inside and the material blends ONE / INVSRCALPHA
    // (render mode 6, RENDER-01-03), so the world shows through the frame under the 0.2 veil
    // only. Round 68 filled the inside with a near-black panel the original does not draw
    // (the owner's "transparent black background", r69).
    let boxed = with_art(art.and_then(|a| a.confirm_box.as_ref()), |b| {
        p.skin_in(b, crate::options::CONFIRM_BOX);
    })
    .is_some();
    if !boxed {
        // Without the art: its frame's lines only, the inside left clear like the art's.
        let (x, y, w, h) = crate::options::CONFIRM_BOX;
        let edge = [184, 164, 75, 255];
        p.fill((x, y, w, 2), edge);
        p.fill((x, y + h as i32 - 2, w, 2), edge);
        p.fill((x, y, 2, h), edge);
        p.fill((x + w as i32 - 2, y, 2, h), edge);
    }
    let text = crate::options::CONFIRM_TEXT;
    let lh = p.line_height(FONT).max(12);
    let mut y = text.1;
    for line in wrap_words(p, &c.text, text.2) {
        p.text(
            FONT,
            text.0 + text.2 as i32 / 2,
            y,
            &line,
            [255, 215, 120],
            TextAlign::Centre,
        );
        y += lh;
    }
    for ok in [true, false] {
        // Whether the face is loaded, not whether the clipped draw wrote texels: under a HUD
        // partial repaint's clip the clip can cover only a transparent part of the art, and a
        // `skin_in(..) > 0` test then painted the fallback fill where a full repaint drew the art
        // (the confirm box's gold corner, stalewindow175, UI-01-370).
        let area = confirm_area(ok);
        if with_art(art.and_then(|a| a.confirm_button.as_ref()), |face| {
            p.skin_in(face, area);
        })
        .is_none()
        {
            p.fill(area, [60, 48, 20, 255]);
        }
        let caption = if ok { &c.ok } else { &c.cancel };
        p.text(
            FONT,
            area.0 + area.2 as i32 / 2,
            area.1 + (area.3 as i32 - lh) / 2,
            caption,
            [30, 20, 10],
            TextAlign::Centre,
        );
    }
}

/// Break `text` into lines no wider than `width` canvas pixels (at word ends).
fn wrap_words(p: &Paint, text: &str, width: u32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let trial = if line.is_empty() {
            word.to_string()
        } else {
            format!("{line} {word}")
        };
        if !line.is_empty() && p.text_width(FONT, &trial) > width {
            lines.push(std::mem::take(&mut line));
            line = word.to_string();
        } else {
            line = trial;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The command-row place of a monument's Abandon button: `<Ctrl>btnRelease` stands at x 647
/// (0x00A4AEE0), the row's place 9 (197 + 9 x 50).
pub const RELEASE_PLACE: usize = 9;

/// An empty place of the command row ([`RtsAction::Gap`]).
pub fn gap_button() -> RtsButton {
    RtsButton {
        icon: None,
        action_icon: None,
        portrait: None,
        caption: String::new(),
        tip: String::new(),
        alerts: Vec::new(),
        enabled: false,
        ext: None,
        count: None,
        action: RtsAction::Gap,
    }
}

/// Put a monument's Abandon button at its own place of the row ([`RELEASE_PLACE`]), the places
/// between the row's buttons and it left empty. A row already reaching that place keeps its
/// buttons and gets none (`false`).
pub fn place_release(buttons: &mut Vec<RtsButton>, release: RtsButton) -> bool {
    if buttons.len() > RELEASE_PLACE {
        return false;
    }
    buttons.resize_with(RELEASE_PLACE, gap_button);
    buttons.push(release);
    true
}

/// Command button `i` (exact, UI-01-30).
pub fn button_area(i: usize) -> Area {
    let i = i32::try_from(i).unwrap_or(0);
    (
        COMMAND_X0 + COMMAND_PITCH * i,
        BOTTOM_Y + BUTTON_ROW_Y,
        COMMAND_SIZE,
        COMMAND_SIZE,
    )
}

impl RtsView {
    /// The line height the detail band's rows are laid out with, from the faces the panel
    /// measures with (the canvas height's, [`crate::paint::Paint::line_height`]).
    pub fn detail_line(fonts: &crate::text::FontSet) -> i32 {
        fonts
            .get(FONT)
            .map_or(12, |face| i32::from(face.table().line_height()))
            .max(12)
    }

    /// The band a titled detail view (a building's or an unclaimed monument's) draws its title,
    /// its state lines and its construction bar in, in canvas pixels: the same `top`
    /// [`RtsView::draw_panel`] places them by, so a zone that repaints one of them cannot drift
    /// from where it is drawn (A1: the zones sat at the top of the detail window while the band
    /// is drawn at its bottom). `None` while this is not a titled view (the monument window and
    /// an empty view draw their own text).
    pub fn detail_band(&self, line: i32) -> Option<DetailBand> {
        if self.monument.is_some() || self.title.is_empty() {
            return None;
        }
        let line = line.max(1);
        let window = crate::hud::DETAIL_WINDOW;
        let rows = i32::try_from(self.lines.len()).unwrap_or(0);
        let bottom = window.1 + i32::try_from(window.3).unwrap_or(0);
        // A finished building's name row is `lbItemType`'s (its text ends at detail row 161,
        // below the worker slots at 110..139; 0x00A48A70 writes the name there and
        // 0x00A49520(0) hides `lbCharName`, whose row 132 lies in the slots: UI-01-304).
        // With state lines (ours) the name starts right under the slots and the lines follow;
        // otherwise the band holds the title and every state line at the window's foot. A
        // building that shows **no** slot (a headquarters, a swarm hut) keeps its lines at the
        // foot: under the empty row's place a third line (the running upgrade) left the canvas.
        let slots_show = self.worker_row.is_some_and(|r| r.shown() > 0);
        let top = if slots_show {
            let slots = worker_slot(0);
            let under = slots.1 + i32::try_from(slots.3).unwrap_or(0) + 1;
            let name = if rows == 0 {
                crate::hud::DETAIL_ITEM_TYPE_Y - line
            } else {
                under
            };
            name - 3
        } else {
            bottom - ((rows + 1) * line + 6)
        };
        let row = |y: i32, h: i32| (window.0, y, window.2, u32::try_from(h.max(0)).unwrap_or(0));
        // A running bar stands above the band; with worker slots above the slots.
        let bar_above = if slots_show { worker_slot(0).1 } else { top };
        Some(DetailBand {
            band: row(top, bottom - top),
            title: row(top + 3, line),
            lines: row(top + 3 + line, rows * line),
            bar: self
                .progress
                .map(|_| (window.0 + 8, bar_above - 12, window.2 - 16, BAR.3)),
        })
    }

    /// Whether the view has anything to show.
    pub fn is_empty(&self) -> bool {
        self.title.is_empty() && self.buttons.is_empty()
    }

    /// The button under a canvas position.
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.buttons.len().min(COMMAND_COUNT)).find(|&i| {
            inside(button_area(i), x, y)
                && self
                    .buttons
                    .get(i)
                    .is_some_and(|b| b.action != RtsAction::Gap)
        })
    }

    /// The queue place under a canvas position (0 the production in progress), when the
    /// monument window shows a production there.
    pub fn queue_hit(&self, x: i32, y: i32) -> Option<usize> {
        let m = self.monument.as_ref()?;
        (0..m.queue.len().min(QUEUE_PLACES)).find(|&i| inside(queue_area(i), x, y))
    }

    /// The extended tooltip of a part of the monument window that is no button (0x00A4AEE0): the
    /// production in progress, a waiting one, the progress bar, the workers' and the units'
    /// counts, the rune power; and of a bindstone's detail view.
    pub fn part_tip(&self, x: i32, y: i32) -> Option<u16> {
        use crate::tipdata::rts as t;
        let Some(m) = &self.monument else {
            let bindstone = self
                .buttons
                .iter()
                .any(|b| b.action_icon == Some(ActionIcon::BindPoint));
            return (bindstone && inside(MONUMENT_AREA, x, y)).then_some(t::BINDSTONE);
        };
        if let Some(i) = self.queue_hit(x, y) {
            return Some(if i == 0 { t::QUEUE_HEAD } else { t::QUEUE });
        }
        if m.progress > 0 && inside(QUEUE_BAR, x, y) {
            return Some(t::QUEUE_BAR);
        }
        // An icon with its number: from the icon to the label's end.
        let row = |icon: Area| (icon.0, icon.1, COUNT_ROW_WIDTH, icon.3);
        if m.civilians.is_some() && inside(row(CIVILIAN_ICON), x, y) {
            return Some(t::WORKERS);
        }
        if m.army.is_some() && inside(row(ARMY_ICON), x, y) {
            return Some(t::UNITS);
        }
        let rune = (
            RUNE_ICON.0,
            RUNE_ICON.1,
            RUNE_ICON.2,
            RUNE_ICON.3 + RUNE_LABEL_HEIGHT,
        );
        inside(rune, x, y).then_some(t::RUNE_POWER)
    }

    /// The shown worker slot under a canvas position (0x00A43510's `btSpecialist` buttons).
    pub fn worker_slot_hit(&self, x: i32, y: i32) -> Option<usize> {
        let row = self.worker_row?;
        (0..row.shown()).find(|&i| inside(worker_slot(i), x, y))
    }

    /// Whether the panel takes a click at a canvas position (a button, a queue place or a
    /// worker slot).
    pub fn takes(&self, x: i32, y: i32) -> bool {
        self.hit(x, y).is_some()
            || self.queue_hit(x, y).is_some()
            || self.worker_slot_hit(x, y).is_some()
    }

    /// The action of the enabled button under a canvas position; a click on the queue takes
    /// the last production back (the queue's click handler, 0x006BA090 removes the last); a
    /// click on a worker slot takes a worker out of a filled slot or sends one to an empty one
    /// (0x00A47830).
    pub fn action_at(&self, x: i32, y: i32) -> Option<RtsAction> {
        self.press_at(x, y).filter(|p| p.enabled).map(|p| p.action)
    }

    /// What a click on a command-row button does: the button's action whether it is enabled or
    /// not, so that a disabled one can name its requirement instead of swallowing the click.
    /// The engine's disabled face "greys out and ignores clicks" (UI-01-06) and the requirements
    /// live in the button's own tooltip (UI-01-52, RTS-01-52); a player who clicks instead of
    /// hovering gets no other chance, so the click's refusal is handed back with the same words.
    /// The queue and the worker slots have no disabled state: their clicks always act.
    pub fn press_at(&self, x: i32, y: i32) -> Option<RtsPress> {
        if self.queue_hit(x, y).is_some() {
            return Some(RtsPress {
                action: RtsAction::CancelLast,
                enabled: true,
                refusal: String::new(),
            });
        }
        if let (Some(i), Some(row)) = (self.worker_slot_hit(x, y), self.worker_row) {
            return Some(RtsPress {
                action: RtsAction::WorkerSlot {
                    filled: row.filled(i),
                },
                enabled: true,
                refusal: String::new(),
            });
        }
        let b = self.buttons.get(self.hit(x, y)?)?;
        let refusal = if b.alerts.is_empty() {
            b.tip.clone()
        } else {
            b.alerts.join("; ")
        };
        Some(RtsPress {
            action: b.action,
            enabled: b.enabled,
            refusal,
        })
    }

    /// Draw the monument window over the detail view.
    fn draw_monument(
        &self,
        p: &mut Paint,
        m: &MonumentPanel,
        icons: Option<&ItemArt>,
        art: Option<&MonumentArt>,
    ) {
        let line = p.line_height(FONT).max(12);
        let half = line / 2;
        p.fill(MONUMENT_AREA, PANEL_BACK);
        // The race's monument picture fills the detail view (0x00A4AEE0 `<Ctrl>imgBackground`).
        // The install ships `ui_cnt_monument_*` for the human, elf and orc only (no dwarf, troll
        // or dark-elf file, and no per-race id in GameData or the UI Lua names another one:
        // RACE-016, searched 2026-11-20 round 2), so the other three races show the human
        // statue - ours, as no original picture exists for them.
        let race_index = monument_art_index(m.race);
        if let Some(skin) = art
            .and_then(|a| a.monument.get(race_index))
            .and_then(Option::as_ref)
        {
            p.skin_in(skin, MONUMENT_BACKGROUND);
        }
        p.text(
            FONT,
            TYPE_LABEL.0,
            TYPE_LABEL.1 - half,
            &m.kind,
            WHITE,
            TextAlign::Centre,
        );
        let icon = |p: &mut Paint, skin: Option<&Skin>, area: Area| match skin {
            Some(s) => p.skin_in(s, area),
            None => {
                p.fill(area, SLOT_BACK);
                0
            }
        };
        icon(p, art.and_then(|a| a.rune.as_ref()), RUNE_ICON);
        if let Some((count, cap)) = m.civilians {
            icon(p, art.and_then(|a| a.axe.as_ref()), CIVILIAN_ICON);
            p.text(
                FONT,
                COUNT_X,
                CIVILIAN_ROW - half,
                &format!("{count}/{cap}"),
                WHITE,
                TextAlign::Left,
            );
        }
        if let Some((count, cap)) = m.army {
            icon(p, art.and_then(|a| a.sword.as_ref()), ARMY_ICON);
            p.text(
                FONT,
                COUNT_X,
                ARMY_ROW - half,
                &format!("{count}/{cap}"),
                WHITE,
                TextAlign::Left,
            );
        }
        p.text(
            FONT,
            RUNE_LABEL.0,
            RUNE_LABEL.1 - half,
            &format!("{}%", m.power),
            WHITE,
            TextAlign::Centre,
        );
        if let Some(cue) = art.and_then(|a| a.cue.as_ref()) {
            p.skin_in(cue, QUEUE_FRAME);
        }
        // The production in progress: its picture (a worker's race bust, a hero summon's
        // portrait, else the item's picture).
        if let Some(head) = m.queue.first() {
            let area = QUEUE_HEAD;
            draw_queue_picture(p, head, area, true, icons, art);
            // The bar under the head (`ui_oth_monument_cue_progressbar`, 146 x 7).
            let w = u32::from(m.progress.min(100)) * QUEUE_BAR.2 / 100;
            match art.and_then(|a| a.bar.as_ref()) {
                Some(bar) if w > 0 => {
                    p.skin_in_changing(bar, (QUEUE_BAR.0, QUEUE_BAR.1, w.max(1), QUEUE_BAR.3));
                }
                _ => p.fill(
                    (QUEUE_BAR.0, QUEUE_BAR.1, w, QUEUE_BAR.3),
                    [200, 160, 60, 255],
                ),
            }
            p.text(
                FONT,
                NAME_X,
                NAME_Y - half,
                &head.name,
                WHITE,
                TextAlign::Left,
            );
            p.text(
                FONT,
                NAME_X,
                LEVEL_Y - half,
                &format!(
                    "{} {}",
                    if self.level_word.is_empty() {
                        "Level"
                    } else {
                        &self.level_word
                    },
                    head.level
                ),
                GREY,
                TextAlign::Left,
            );
        }
        for i in 1..QUEUE_PLACES {
            let area = queue_area(i);
            p.fill(area, SLOT_BACK);
            let Some(entry) = m.queue.get(i) else {
                continue;
            };
            if draw_queue_picture(p, entry, area, false, icons, art) {
                continue;
            }
            let caption: String = entry.name.chars().take(2).collect();
            p.text(
                FONT,
                area.0 + area.2 as i32 / 2,
                area.1 + area.3 as i32 / 2 - line / 2,
                &caption,
                WHITE,
                TextAlign::Centre,
            );
        }
    }

    /// The worker slots over the building's picture (0x00A49760): the slot's button face, and
    /// the race's worker picture in the filled ones.
    fn draw_worker_row(&self, p: &mut Paint, row: &WorkerRow, art: Option<&MonumentArt>) {
        let Some(art) = art else {
            return;
        };
        let race = usize::from(row.race).checked_sub(1);
        for i in 0..row.shown() {
            let (x, y, w, h) = worker_slot(i);
            match art.worker_slot_face.first().and_then(Option::as_ref) {
                Some(face) => {
                    p.skin_in(face, (x, y, w, h));
                }
                None => p.fill((x, y, w, h), [24, 20, 14, 235]),
            }
            if row.filled(i) {
                if let Some(cue) = race
                    .and_then(|r| art.worker_slot_cue.get(r))
                    .and_then(Option::as_ref)
                {
                    p.skin_in(cue, worker_slot_picture(i));
                }
            }
        }
    }

    /// Draw the text block and the buttons.
    pub fn draw(&self, p: &mut Paint, icons: Option<&ItemArt>) {
        self.draw_with(p, icons, None);
    }

    /// [`RtsView::draw`] with the monument window's art.
    pub fn draw_with(&self, p: &mut Paint, icons: Option<&ItemArt>, art: Option<&MonumentArt>) {
        self.draw_pressed(p, icons, art, None);
    }

    /// [`RtsView::draw_with`] with the command button the pointer holds down (`pressed`).
    pub fn draw_pressed(
        &self,
        p: &mut Paint,
        icons: Option<&ItemArt>,
        art: Option<&MonumentArt>,
        pressed: Option<usize>,
    ) {
        self.draw_panel(p, icons, art, pressed);
    }

    fn draw_panel(
        &self,
        p: &mut Paint,
        icons: Option<&ItemArt>,
        art: Option<&MonumentArt>,
        pressed: Option<usize>,
    ) {
        if self.is_empty() {
            return;
        }
        let line = p.line_height(FONT).max(12);
        if let Some(m) = &self.monument {
            self.draw_monument(p, m, icons, art);
        } else if let Some(band) = self.detail_band(line) {
            // A building or an unclaimed monument: the whole detail window shows the building's
            // own picture (the plan board's `ui_btn_build_*` tile, the only building art the
            // install has, fitted to the window like the portrait of a unit), its name and state
            // lines over a dark band at the bottom, a running bar above the band (UI-01-67 D7).
            // The building's workers are the five slot buttons over the picture (0x00A49760,
            // UI-01-105), drawn by `draw_worker_row`. The rows come from
            // [`RtsView::detail_band`], which the HUD's zones read too (A1).
            let window = crate::hud::DETAIL_WINDOW;
            p.fill(window, PANEL_BACK);
            if let Some(pic) = &self.building {
                // The rendered building fills the window (the picture is made at its aspect).
                p.surface_in(pic, window);
            } else if let (Some(item), Some(icons)) = (self.picture, icons) {
                let _ = icons.draw_picture_filled(p, item, window);
            }
            p.fill(band.band, [0, 0, 0, 150]);
            let centre = window.0 + window.2 as i32 / 2;
            p.text(
                FONT,
                centre,
                band.title.1,
                &self.title,
                WHITE,
                TextAlign::Centre,
            );
            for (k, l) in self.lines.iter().enumerate() {
                let y = band.lines.1 + line * (i32::try_from(k).unwrap_or(0));
                p.text(FONT, centre, y, l, WHITE, TextAlign::Centre);
            }
            if let (Some(pc), Some(bar)) = (self.progress, band.bar) {
                p.fill(bar, [20, 16, 10, 220]);
                let w = u32::from(pc.min(100)) * (bar.2 - 2) / 100;
                p.fill((bar.0 + 1, bar.1 + 1, w, bar.3 - 2), [200, 160, 60, 255]);
            }
            if let Some(row) = &self.worker_row {
                self.draw_worker_row(p, row, art);
            }
        } // Nothing else is written over the 3-D view: the original has no RTS text there (the
          // selected workers' portraits fill the detail view, the plans speak through the command
          // row's tooltips, a refused order through the interjection line).
        for (i, b) in self.buttons.iter().take(COMMAND_COUNT).enumerate() {
            if b.action == RtsAction::Gap {
                continue;
            }
            let area = button_area(i);
            let (x, y, w, h) = area;
            // An unclaimed monument's rune places carry their state in the alpha alone
            // (0x00A4FBB0 sets 1.0 / 0.7 and "no other disabled look", UI-01-113): a place the
            // claim test refuses keeps the default face. The disabled face is a near-black
            // frame, which read as "the claim button has a black frame" (polish12 hud12 c;
            // since the r66/r67 rune places took `enabled = possible` under the r65 face rule).
            let claim_place = matches!(
                b.action_icon,
                Some(ActionIcon::ClaimRune { .. } | ActionIcon::ClaimHeroRune { .. })
            );
            // The hero monument's rune-slot buttons carry their own full-slot art (the stone
            // empty slot `ui_btn_rune_slot_hero_empty`, the knot-work and the hero's face) at the
            // button's 46 x 46, with the button face drawn over it below (r70, UI-01-120) - no
            // frame fill, no edge lines, no dim. A race monument's empty rune place opens the
            // rune board too (action `OpenRuneboard`) but draws the race's own slot art.
            let rune_slot = !claim_place
                && matches!(
                    b.action,
                    RtsAction::SummonHero(_) | RtsAction::OpenRuneboard
                );
            // The button class's three faces (0x00A4AEE0 / 0x009CC110 load
            // `ui_btn_bottom_buttons_{default,pressed,disabled}`): the pressed face shows while
            // the pointer holds the button down, there is no hover face.
            let held = pressed == Some(i) && b.enabled;
            // A button that carries a picture shows it darker while it is blocked - its own art
            // at half colour, the one blocked look a spell, a unit of a race monument and a
            // hero's place share (UI-01-121: the command row's slots 0x009CC110 and every
            // `<Ctrl>btnMonument%u` 0x00A4AEE0 set the button's disabled brightness to -50, and
            // 0x0091D5F0's state 5 colours the picture by `1 + percent / 100`).
            let picture = crate::skin::picture_colour(b.enabled);
            let picture_button = b.icon.is_some() || b.portrait.is_some();
            if !rune_slot {
                let face = art.and_then(|a| {
                    let state = if !b.enabled && !claim_place {
                        2
                    } else if held {
                        1
                    } else {
                        0
                    };
                    a.command_face.get(state).and_then(Option::as_ref)
                });
                if let Some(face) = face {
                    p.skin_in(face, area);
                } else {
                    p.fill(area, [24, 20, 14, 235]);
                    let edge = if b.enabled {
                        [170, 140, 80, 255]
                    } else {
                        [70, 62, 50, 255]
                    };
                    p.fill((x, y, w, 1), edge);
                    p.fill((x, y + h as i32 - 1, w, 1), edge);
                    p.fill((x, y, 1, h), edge);
                    p.fill((x + w as i32 - 1, y, 1, h), edge);
                }
            }
            let upgrade = match (b.action, art.and_then(|a| a.upgrade.as_ref())) {
                (RtsAction::ArmyLevel { .. }, Some(skin)) => {
                    p.skin_in(skin, (x + 2, y + 2, w - 4, h - 4));
                    true
                }
                _ => false,
            };
            let action = match (b.action_icon, art) {
                (Some(ActionIcon::BindPoint), Some(skin)) => {
                    with_art(skin.bind_point.as_ref(), |bind| {
                        p.skin_in(bind, (x + 3, y + 3, w - 6, h - 6))
                    })
                    .is_some()
                }
                (Some(ActionIcon::Travel), Some(skin)) => with_art(skin.travel.as_ref(), |art| {
                    p.skin_in(art, (x + 3, y + 3, w - 6, h - 6))
                })
                .is_some(),
                (Some(ActionIcon::ClaimMonument), Some(skin)) => {
                    // The claim art's own triple (0x00A4AEE0, `<>btToggleMonumentM`): the
                    // disabled face while the hero is out of reach, else the default (the row
                    // tracks no press). Each quad is 28 x 46 and keeps its authored size,
                    // centred in the 46 x 46 slot — the engine's button itself is 28 x 46
                    // (the builder's rect floats), so nothing is scaled.
                    let face = if !b.enabled {
                        2
                    } else if held {
                        1
                    } else {
                        0
                    };
                    with_art(
                        skin.claim_monument.get(face).and_then(Option::as_ref),
                        |art| {
                            let (aw, ah) = art.size();
                            let px = x + ((w as i32 - aw as i32) / 2).max(0);
                            let py = y + ((h as i32 - ah as i32) / 2).max(0);
                            p.skin(art, px, py);
                        },
                    )
                    .is_some()
                }
                (
                    Some(ActionIcon::ClaimRune {
                        race,
                        rune,
                        possible,
                    }),
                    Some(skin),
                ) => {
                    // The rune place keeps its authored size, centred in the slot; a refused
                    // claim draws it at 0.7 (0x00A4FBB0 sets the button's alpha 0.7 / 1.0).
                    let opacity = if possible { 255 } else { 179 };
                    with_art(
                        usize::from(race)
                            .checked_sub(1)
                            .and_then(|i| skin.rune_slot.get(i))
                            .and_then(|pair| pair.get(usize::from(!rune)))
                            .and_then(Option::as_ref),
                        |art| {
                            let (aw, ah) = art.size();
                            let px = x + ((w as i32 - aw as i32) / 2).max(0);
                            let py = y + ((h as i32 - ah as i32) / 2).max(0);
                            p.skin_veiled(art, px, py, opacity);
                        },
                    )
                    .is_some()
                }
                (Some(ActionIcon::ClaimHeroRune { rune, possible }), Some(skin)) => {
                    // The hero place at its authored size, centred in the slot; the claim
                    // test alone sets the alpha (0x00A4FBB0: 1.0 / 0.7), so an empty place
                    // beside the hero is drawn at full alpha though it cannot be pressed.
                    let opacity = if possible { 255 } else { 179 };
                    with_art(
                        if rune {
                            skin.hero_default.as_ref()
                        } else {
                            skin.hero_empty.as_ref()
                        },
                        |art| {
                            let (aw, ah) = art.size();
                            let px = x + ((w as i32 - aw as i32) / 2).max(0);
                            let py = y + ((h as i32 - ah as i32) / 2).max(0);
                            p.skin_veiled(art, px, py, opacity);
                        },
                    )
                    .is_some()
                }
                (Some(ActionIcon::ReleaseMonument), Some(skin)) => {
                    with_art(skin.release.as_ref(), |art| {
                        p.skin_in(art, (x + 3, y + 3, w - 6, h - 6))
                    })
                    .is_some()
                }
                (Some(ActionIcon::DestroyBuilding), Some(skin)) => {
                    with_art(skin.destroy.as_ref(), |art| {
                        p.skin_in(art, (x + 3, y + 3, w - 6, h - 6))
                    })
                    .is_some()
                }
                (Some(ActionIcon::WorkerCue(race)), Some(skin)) => {
                    with_art(skin.command_cue_of(race), |cue| {
                        p.skin_in(cue, (x + 2, y + 2, w - 4, h - 4))
                    })
                    .is_some()
                }
                (Some(ActionIcon::Upgrade(id)), Some(skin))
                | (Some(ActionIcon::UpgradeHeld(id)), Some(skin)) => {
                    let shown = with_art(skin.upgrade_art.get(&id), |pic| {
                        p.skin_in(pic, (x + 2, y + 2, w - 4, h - 4));
                    })
                    .is_some();
                    if let (true, Some(ActionIcon::UpgradeHeld(_)), Some(mark)) =
                        (shown, b.action_icon, skin.checkmark.as_ref())
                    {
                        // The held mark sits in the button's lower right corner.
                        p.skin_in(mark, (x + w as i32 - 20, y + h as i32 - 20, 18, 18));
                    }
                    shown
                }
                (Some(ActionIcon::HeroEmpty), Some(skin)) => {
                    with_art(skin.hero_empty.as_ref(), |face| p.skin(face, x, y)).is_some()
                }
                (Some(ActionIcon::SetRallyPoint), Some(skin)) => with_art(
                    skin.rally
                        .get(usize::from(!b.enabled))
                        .and_then(Option::as_ref),
                    |face| skin_in_whole(p, face, (x + 2, y + 2, w - 4, h - 4)),
                )
                .is_some(),
                _ => false,
            };
            let hero = match (&b.portrait, art.and_then(|a| a.hero_bg.as_ref())) {
                (Some(face), bg) => {
                    // The knot-work ground and the hero's face cover the whole button (the
                    // engine draws `ui_btn_qs_bg_heroavatar_blue` as the rune button's art and
                    // the render over it; 0x00A4FBB0), the face at the button's picture colour:
                    // half brightness while the place is blocked (a hero already out, UI-01-121).
                    let slot = (x, y, w, h);
                    if let Some(bg) = bg {
                        p.skin_in_tinted(bg, slot, picture);
                    }
                    portrait_in(p, face, slot, picture);
                    true
                }
                _ => false,
            };
            let drawn = upgrade
                || hero
                || action
                || match (b.icon, icons) {
                    (Some(item), Some(art)) => art.draw_picture_tinted(
                        p,
                        item,
                        (x + 2, y + 2, w - 4, h - 4),
                        None,
                        picture,
                    ),
                    _ => false,
                };
            if !drawn {
                let colour = if b.enabled { WHITE } else { GREY };
                p.text(
                    FONT,
                    x + w as i32 / 2,
                    y + h as i32 / 2 - line / 2,
                    &b.caption,
                    colour,
                    TextAlign::Centre,
                );
            }
            // What a blocked button does *not* get back is the drawn frame (the black border the
            // round-63 fix removed).
            // The unclaimed hero monument's places carry their state in the alpha alone
            // (0x00A4FBB0 sets 1.0 / 0.7 and no other look), so they take no dim. Nor does a
            // claimed hero monument's empty place: 0x00A4FBB0 gives it
            // `ui_btn_rune_slot_hero_empty` at alpha 1.0 and never disables it (its click, code
            // nibble 1, goes to the window's "Open Runeboard" callback); the dim made the stone
            // art read as greyed out (r69, the owner's "hero monument heroes always greyed out").
            let alpha_only = matches!(
                b.action_icon,
                Some(
                    ActionIcon::ClaimRune { .. }
                        | ActionIcon::ClaimHeroRune { .. }
                        | ActionIcon::HeroEmpty
                )
            );
            // A claimed hero monument's place is a `<Ctrl>btnMonument%u` button like the rest of
            // the row (0x00A4AEE0 gives each the `ui_btn_bottom_buttons_{default,pressed,
            // disabled}` faces and a 46 x 46 rect): its picture (the empty stone, or the
            // knot-work and the hero's face) fills the whole button, and the face - a 3-px
            // frame whose inside is transparent - is drawn over it (UI-01-120). That frame
            // covers the stone art's black edge and frames a hero's face the way the Abandon
            // button is framed. A disabled place (its hero is out, 0x00A4FBB0) takes the
            // disabled face and the picture at half colour (UI-01-121, drawn above): the state
            // swaps the face and multiplies the picture's colour, it adds nothing over it.
            if rune_slot {
                let state = if !b.enabled {
                    2
                } else if held {
                    1
                } else {
                    0
                };
                if let Some(face) =
                    art.and_then(|a| a.command_face.get(state).and_then(Option::as_ref))
                {
                    p.skin_in(face, area);
                }
            }
            // A button with no picture of its own keeps the row's dim while it is blocked: its
            // caption or its small art is all the player sees, and darkening that art the way a
            // picture is darkened would leave nothing to read (`UI-01-121` covers pictures).
            if !b.enabled && !alpha_only && !rune_slot && !picture_button {
                p.fill((x + 1, y + 1, w - 2, h - 2), [0, 0, 0, 120]);
            }
            if let Some(n) = b.count.filter(|n| *n > 0) {
                p.text(
                    FONT,
                    x + w as i32 - 4,
                    y + 2,
                    &n.to_string(),
                    WHITE,
                    TextAlign::Right,
                );
            }
        }
    }
}

/// Draw `skin` with `draw` when its art is loaded: `Skin::span()` says whether the loaded skin
/// has quads, never how many texels a draw wrote. Under a HUD partial repaint's clip a draw over
/// only a transparent part of the art writes 0 texels (`skin_in(..) > 0` was false), so asking
/// `skin_in(..) > 0` to choose a fallback frame or caption painted the fallback where a full
/// repaint drew the art. `None` when the art is missing: the caller draws its fallback.
fn with_art<T>(skin: Option<&Skin>, draw: impl FnOnce(&Skin) -> T) -> Option<T> {
    let skin = skin.filter(|s| s.span().is_some())?;
    Some(draw(skin))
}

/// Draw `skin` with **all** its quads fitted into `area`. A cursor mesh (the rally button's
/// `ui_oth_mouse_setrallypoint_*`) is authored around its hotspot: its one quad spans
/// (-29, -29)..(32, 33) while [`Skin::size`] counts from the origin (32 x 33), so stretching the
/// size into the button left the flag and its pole drawn outside it, left of and above the slot
/// (the owner's 11-08 monument-row glitch, hud-r50). The quads' own extent is fitted instead.
fn skin_in_whole(p: &mut Paint, skin: &Skin, area: Area) -> u64 {
    let spans = skin.quads().iter().map(crate::skin::SkinQuad::pixel_span);
    let (mut x0, mut x1, mut y0, mut y1) = (0, 0, 0, 0);
    for (i, (a, b, c, d)) in spans.enumerate() {
        if i == 0 {
            (x0, x1, y0, y1) = (a, b, c, d);
        } else {
            (x0, x1, y0, y1) = (x0.min(a), x1.max(b), y0.min(c), y1.max(d));
        }
    }
    let (sw, sh) = skin.size();
    let (span_w, span_h) = ((x1 - x0).max(1), (y1 - y0).max(1));
    if x0 >= 0 && y0 >= 0 {
        return p.skin_in(skin, area);
    }
    // The skin's size box [0, size) sits at -x0 inside the span; scale both by the area.
    let kx = area.2 as f32 / span_w as f32;
    let ky = area.3 as f32 / span_h as f32;
    let left = area.0 + (-x0 as f32 * kx).round() as i32;
    let top = area.1 + (-y0 as f32 * ky).round() as i32;
    let w = (sw as f32 * kx).round().max(1.0) as u32;
    let h = (sh as f32 * ky).round().max(1.0) as u32;
    p.skin_in(skin, (left, top, w, h))
}

/// Draw a rendered hero face (a premultiplied surface, [`crate::bust::PORTRAIT_CELL`] square, the
/// engine's portrait atlas cell) into a canvas rectangle, each surface pixel the average of the
/// face's texels it covers. The engine draws the atlas cell as a textured quad, so the face is
/// filtered, not point-sampled: the nearest sampling of a 42-px render showed the hero monument's
/// places blocky at any window above the canvas size (the owner's "low resolution", 11-18).
fn portrait_in(p: &mut Paint, picture: &Surface, area: Area, tint: [u8; 3]) {
    let r = p.surface_rect(area);
    let (pw, ph) = (picture.width(), picture.height());
    if pw == 0 || ph == 0 || r.w == 0 || r.h == 0 {
        return;
    }
    let (x0, y0, x1, y1) = p.surface.draw_bounds();
    // The texel span of surface pixel `i` of `n` over a source of `s` texels: at least one.
    let span = |i: u32, n: u32, s: u32| {
        let a = u64::from(i) * u64::from(s) / u64::from(n);
        let b = (u64::from(i + 1) * u64::from(s)).div_ceil(u64::from(n));
        let a = u32::try_from(a).unwrap_or(0).min(s - 1);
        let b = u32::try_from(b).unwrap_or(s).clamp(a + 1, s);
        (a, b)
    };
    for row in r.y.max(y0)..r.y.saturating_add(r.h as i32).min(y1) {
        let Ok(iy) = u32::try_from(row - r.y) else {
            continue;
        };
        let (ty0, ty1) = span(iy, r.h, ph);
        for col in r.x.max(x0)..r.x.saturating_add(r.w as i32).min(x1) {
            let Ok(ix) = u32::try_from(col - r.x) else {
                continue;
            };
            let (tx0, tx1) = span(ix, r.w, pw);
            let mut sum = [0u32; 4];
            let mut n = 0u32;
            for ty in ty0..ty1 {
                for tx in tx0..tx1 {
                    if let Some(px) = picture.pixel(tx, ty) {
                        for (s, v) in sum.iter_mut().zip(px) {
                            *s += u32::from(v);
                        }
                        n += 1;
                    }
                }
            }
            if n == 0 || sum[3] == 0 {
                continue;
            }
            let mut px = sum.map(|s| u8::try_from(s / n).unwrap_or(u8::MAX));
            if tint != [255; 3] {
                // The colour multiply the engine's picture buttons take while blocked
                // (`UI-01-121`): the colour only, the alpha (and so the shape) stays.
                for (c, t) in px.iter_mut().zip(tint) {
                    *c = (u16::from(*c) * u16::from(t) / 255) as u8;
                }
            }
            if let (Ok(sx), Ok(sy)) = (u32::try_from(col), u32::try_from(row)) {
                p.surface.blend_premultiplied(sx, sy, px);
            }
        }
    }
}

/// Draw a queue place's picture: the race's worker bust for a worker, the hero's rendered face
/// for a summoned hero, else the item's picture (a unit's). `false` when there is none.
fn draw_queue_picture(
    p: &mut Paint,
    entry: &QueueEntry,
    area: Area,
    head: bool,
    icons: Option<&ItemArt>,
    art: Option<&MonumentArt>,
) -> bool {
    if let Some(race) = entry.cue {
        if let Some(skin) = art.and_then(|a| a.cue_of(race, head)) {
            p.skin_in(skin, area);
            return true;
        }
    }
    if let Some(portrait) = entry.portrait.as_ref() {
        // The hero's face on the knot-work background (0x00A4FBB0).
        if let Some(bg) = art.and_then(|a| a.hero_bg.as_ref()) {
            p.skin_in(bg, area);
        }
        portrait_in(p, portrait, area, [255; 3]);
        return true;
    }
    match (entry.icon, icons) {
        (Some(item), Some(icons)) => {
            let inner = (area.0 + 2, area.1 + 2, area.2 - 4, area.3 - 4);
            icons.draw_picture(p, item, inner)
        }
        _ => false,
    }
}

/// The engine's UiTypes table (0x00973D40 enters 266 rows of a static table at 0x00BF8838, each
/// a unit id and a 64-byte mesh name; the lookup 0x00975280 adds `.msb`): unit data id -> the
/// stem after `ui_btn_unit_` of the unit's 2-D picture. It covers the recruitable units and many
/// campaign units (skeletons, fugitives, the ice elves, the titans, the swarms). Five ids appear
/// twice (1529, 1530, 1532, 1533, 1724); the entry is written row by row, so the later row is the
/// one kept (ours: the reading of the store as an assignment).
pub const UI_TYPES: &[(u16, &str)] = &[
    (561, "darkelf_assassin"),
    (562, "darkelf_battlemaster"),
    (563, "darkelf_darkblade"),
    (564, "darkelf_deathknight"),
    (565, "darkelf_havoc"),
    (566, "darkelf_necromancer"),
    (567, "darkelf_sorcerer"),
    (568, "darkelf_warlock"),
    (569, "dwarf_battlepriest"),
    (570, "dwarf_defender"),
    (571, "dwarf_demolisher"),
    (572, "dwarf_elder"),
    (573, "dwarf_elite"),
    (574, "dwarf_militia"),
    (575, "dwarf_warrior"),
    (576, "dwarf_watchman"),
    (545, "elf_archer"),
    (546, "elf_druid"),
    (547, "elf_healer"),
    (548, "elf_magician"),
    (549, "elf_protector"),
    (550, "elf_ranger"),
    (551, "elf_wanderer"),
    (552, "elf_warder"),
    (537, "human_armsman"),
    (538, "human_cleric"),
    (539, "human_enchanter"),
    (540, "human_marksman"),
    (541, "human_mentalist"),
    (542, "human_paladin"),
    (543, "human_recruit"),
    (544, "human_scout"),
    (553, "orc_drummer"),
    (554, "orc_fighter"),
    (555, "orc_firemaster"),
    (556, "orc_swordsman"),
    (557, "orc_thug"),
    (558, "orc_totem"),
    (559, "orc_veteran"),
    (560, "orc_warsinger"),
    (577, "troll_bouncer"),
    (578, "troll_champion"),
    (579, "troll_destroyer"),
    (580, "troll_devastator"),
    (581, "troll_hurler"),
    (582, "troll_rowdy"),
    (583, "troll_smasher"),
    (584, "troll_thrower"),
    (390, "orc_veteran"),
    (388, "orc_firemaster"),
    (384, "orc_totem"),
    (386, "orc_fighter"),
    (380, "orc_swordsman"),
    (1040, "elf_archer"),
    (1041, "elf_healer"),
    (1042, "elf_warder"),
    (1043, "elf_magician"),
    (1035, "dwarf_militia"),
    (1036, "dwarf_warrior"),
    (1037, "dwarf_battlepriest"),
    (1038, "dwarf_elite"),
    (1079, "elf_titan"),
    (1047, "orc_titan"),
    (1098, "troll_titan"),
    (1101, "darkelf_titan"),
    (1100, "dwarf_titan"),
    (1099, "human_titan"),
    (873, "human_clan_order_of_dawn_knight"),
    (529, "human_clan_order_of_dawn_knight"),
    (747, "elf_ranger"),
    (1223, "human_marksman"),
    (1224, "human_mentalist"),
    (1225, "human_enchanter"),
    (1226, "human_paladin"),
    (1227, "human_cleric"),
    (1294, "darkelf_assassin"),
    (1297, "darkelf_battlemaster"),
    (1296, "darkelf_deathknight"),
    (1299, "darkelf_havoc"),
    (1295, "darkelf_necromancer"),
    (1298, "darkelf_warlock"),
    (1234, "dwarf_battlepriest"),
    (1238, "dwarf_defender"),
    (1235, "dwarf_elder"),
    (1236, "dwarf_elite"),
    (1237, "dwarf_warrior"),
    (1240, "elf_druid"),
    (1239, "elf_healer"),
    (1231, "elf_protector"),
    (1230, "elf_wanderer"),
    (1232, "elf_warder"),
    (1229, "elf_archer"),
    (1249, "orc_drummer"),
    (1246, "orc_firemaster"),
    (1247, "orc_swordsman"),
    (1245, "orc_totem"),
    (1248, "orc_veteran"),
    (1250, "orc_warsinger"),
    (1287, "troll_bouncer"),
    (1290, "troll_champion"),
    (1289, "troll_destroyer"),
    (1286, "troll_devastator"),
    (1288, "troll_hurler"),
    (1284, "troll_smasher"),
    (1285, "troll_thrower"),
    (1382, "darkelf_assassin"),
    (1379, "darkelf_battlemaster"),
    (1383, "darkelf_darkblade"),
    (1380, "darkelf_deathknight"),
    (1381, "darkelf_havoc"),
    (1252, "npc_skeleton"),
    (1253, "npc_skeleton"),
    (1254, "npc_skeleton"),
    (1255, "npc_skeleton"),
    (1256, "npc_skeleton"),
    (1257, "npc_skeleton"),
    (1258, "npc_skeleton"),
    (1259, "npc_skeleton"),
    (1260, "npc_skeleton"),
    (1261, "npc_skeleton"),
    (1262, "npc_skeleton"),
    (1263, "npc_skeleton"),
    (1264, "npc_skeleton"),
    (1265, "npc_skeleton"),
    (1266, "npc_skeleton"),
    (1267, "npc_skeleton"),
    (1268, "npc_skeleton"),
    (1269, "npc_skeleton"),
    (1270, "npc_skeleton"),
    (1271, "npc_skeleton"),
    (1272, "npc_skeleton"),
    (1273, "npc_skeleton"),
    (1274, "npc_skeleton"),
    (1275, "npc_skeleton"),
    (1276, "npc_skeleton"),
    (1277, "npc_skeleton"),
    (1278, "npc_skeleton"),
    (1279, "npc_skeleton"),
    (1280, "npc_skeleton"),
    (1281, "npc_skeleton"),
    (457, "elf_archer"),
    (1174, "elf_healer"),
    (454, "elf_warder"),
    (1173, "elf_magician"),
    (846, "elf_ranger"),
    (501, "human_utran_soldier"),
    (499, "human_utran_soldier"),
    (1435, "elf_magician"),
    (1213, "elf_worker_ghost"),
    (1471, "elf_ranger"),
    (1486, "elf_magician"),
    (1283, "giantspider_white"),
    (1535, "darkelf_worker"),
    (781, "darkelf_worker"),
    (1724, "darkelf_worker"),
    (1530, "elf_ranger"),
    (1532, "elf_warder"),
    (1529, "elf_protector"),
    (1533, "elf_magician"),
    (1693, "elf_healer"),
    (1551, "ranger_1551"),
    (1552, "ranger_1552"),
    (1553, "ranger_1553"),
    (1554, "ranger_1554"),
    (1657, "dwarf_demolisher"),
    (1829, "elf_druid_ice"),
    (1830, "elf_protector_ice"),
    (1831, "elf_healer_ice"),
    (1531, "elf_healer_ice"),
    (1529, "elf_protector_ice"),
    (1827, "elf_ranger_ice"),
    (1530, "elf_ranger_ice"),
    (1839, "elf_ranger_ice"),
    (1532, "elf_warder_ice"),
    (1840, "elf_warder_ice"),
    (1825, "elf_wintermage_ice"),
    (1533, "elf_wintermage_ice"),
    (1841, "elf_wintermage_ice"),
    (1838, "elf_healer_ice"),
    (1828, "elf_healer_ice"),
    (1536, "skerg_1536"),
    (1537, "skerg_1537"),
    (1538, "skerg_1538"),
    (1539, "skerg_1539"),
    (1540, "skerg_1540"),
    (1542, "skerg_1542"),
    (1724, "skerg_1724"),
    (1514, "fugitive_1514"),
    (1516, "fugitive_1516"),
    (1517, "fugitive_1517"),
    (1518, "fugitive_1518"),
    (1519, "fugitive_1519"),
    (1520, "fugitive_1520"),
    (1521, "fugitive_1521"),
    (1522, "fugitive_1522"),
    (1523, "fugitive_1523"),
    (1557, "human_1557"),
    (1558, "human_1558"),
    (1590, "fugitive_1590"),
    (1591, "fugitive_1591"),
    (1592, "fugitive_1592"),
    (1593, "fugitive_1593"),
    (1849, "ranger_1849"),
    (1850, "fugitive_1519"),
    (1851, "fugitive_1514"),
    (1852, "fugitive_1523"),
    (1928, "dwarf_demolisher"),
    (773, "elemental_sun"),
    (774, "elemental_moon"),
    (768, "elemental_sun"),
    (2281, "darkelf_titan"),
    (2282, "dwarf_titan"),
    (2283, "elf_titan"),
    (2284, "human_titan"),
    (2285, "orc_titan"),
    (2286, "troll_titan"),
    (2236, "human_siege"),
    (2238, "elf_siege"),
    (2239, "dwarf_siege"),
    (2244, "orc_siege"),
    (2245, "troll_siege"),
    (2249, "darkelf_siege"),
    (2220, "darkelf_swarm_bat"),
    (2221, "dwarf_swarm_ram"),
    (2222, "elf_swarm_pixie"),
    (2223, "human_swarm_dog"),
    (2224, "orc_swarm_wildboar"),
    (2225, "troll_swarm_vulture"),
    (2478, "human_paladin_ghost"),
    (2522, "human_paladin_ghost"),
    (2479, "gladiator_ghost"),
    (2523, "gladiator_ghost"),
    (2480, "elf_healer_ghost"),
    (2524, "elf_healer_ghost"),
    (2481, "elf_ranger_ghost"),
    (2525, "elf_ranger_ghost"),
    (2482, "human_mentalist_ghost"),
    (2526, "human_mentalist_ghost"),
    (2655, "golem_stone"),
    (2654, "golem_stone"),
    (2532, "female_2532"),
    (2533, "male_2533"),
    (2107, "male_2122"),
    (2102, "male_2122"),
    (2122, "male_2122"),
    (2343, "elf_healer_ghost"),
    (2344, "elf_healer_ghost"),
    (2388, "darkelf_titan"),
    (2380, "dwarf_titan"),
    (2391, "elf_titan"),
    (2389, "human_titan"),
    (2383, "orc_titan"),
    (2392, "troll_titan"),
    (2058, "human_clan_order_of_dawn_knight"),
    (2109, "male_2109"),
    (2108, "male_2108"),
    (2121, "male_2121"),
    (2581, "giant_cloth2"),
    (2705, "aryn_small"),
    (2706, "demon_lesser"),
    (2512, "darkelf_titan"),
    (2509, "dwarf_titan"),
    (2508, "elf_titan"),
    (2507, "human_titan"),
    (2510, "orc_titan"),
    (2511, "troll_titan"),
];

/// The 2-D picture a selection cell or a control-group button shows instead of a hero's face.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnitPicture {
    /// `ui_btn_unit_<stem>.msb`.
    Unit(&'static str),
    /// `ui_oth_dummy.msb`: a unit id the UiTypes table lacks.
    Dummy,
}

impl UnitPicture {
    /// The mesh file the picture is drawn from.
    pub fn mesh(&self) -> String {
        match self {
            UnitPicture::Unit(stem) => format!("ui_btn_unit_{stem}.msb"),
            UnitPicture::Dummy => "ui_oth_dummy.msb".to_string(),
        }
    }
}

/// The UiTypes stem of a unit id (the table's later row for an id entered twice).
pub fn ui_type_stem(unit: u16) -> Option<&'static str> {
    UI_TYPES
        .iter()
        .rev()
        .find(|(id, _)| *id == unit)
        .map(|(_, stem)| *stem)
}

/// The worker pictures' stems by figure race 1..6 (the `%s` of `ui_btn_unit_%s_worker` is the
/// race name, as in [`CUE_RACES`]; 0x009E6A40 takes it from the name table through 0x00C06A88):
/// `[worker, worker_advanced]`.
const WORKER_STEMS: [[&str; 2]; 6] = [
    ["human_worker", "human_worker_advanced"],
    ["dwarf_worker", "dwarf_worker_advanced"],
    ["elf_worker", "elf_worker_advanced"],
    ["troll_worker", "troll_worker_advanced"],
    ["orc_worker", "orc_worker_advanced"],
    ["darkelf_worker", "darkelf_worker_advanced"],
];

/// Every picture [`unit_picture`] can answer, for loading them up front.
pub fn unit_pictures() -> Vec<UnitPicture> {
    let mut all: Vec<UnitPicture> = UI_TYPES
        .iter()
        .map(|(_, stem)| UnitPicture::Unit(stem))
        .chain(WORKER_STEMS.iter().flatten().map(|s| UnitPicture::Unit(s)))
        .collect();
    all.push(UnitPicture::Dummy);
    all.sort_by_key(UnitPicture::mesh);
    all.dedup();
    all
}

/// What a figure is to the selection pictures (the record's kind byte, read through 0x006C4DD0:
/// 10 the avatar, 9 a rune hero, 2 a worker).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureFigure {
    /// The unit data id (record `+0x28`; 0 for the avatar, the heroes and the workers).
    pub unit_id: u16,
    /// The shipped unit the unit id plays (chunk 2034, FACTION-01): the UiTypes table is keyed by
    /// the engine's unit ids, so a faction's copied unit shows its source's picture. 0 = none
    /// (the unit id is its own).
    pub engine_unit_id: u16,
    /// The avatar or a rune hero: the cell shows the hero's quick-select face.
    pub hero: bool,
    /// A worker (kind 2).
    pub worker: bool,
    /// The engine race (1..6 name the worker pictures).
    pub race: u8,
}

/// The picture of a selection cell, by the group's first figure (0x00A48170, the 6- and the
/// 12-cell grid alike): a unit id picks its UiTypes picture, or the dummy when the table lacks
/// it; a figure without one is the hero's face (`None`: the quick-select button's picture), a
/// worker's `ui_btn_unit_<race>_worker`, or anything else `ui_btn_unit_<race>_worker_advanced`.
/// A race outside 1..6 has no worker picture: ours shows the dummy.
pub fn unit_picture(figure: PictureFigure) -> Option<UnitPicture> {
    if figure.unit_id != 0 {
        // The engine's UiTypes table first for a faction's unit (its own id may be taken in the
        // table by an unrelated shipped unit), then the id itself.
        let stem = ui_type_stem(figure.engine_unit_id).or_else(|| ui_type_stem(figure.unit_id));
        return Some(match stem {
            Some(stem) => UnitPicture::Unit(stem),
            None => UnitPicture::Dummy,
        });
    }
    if figure.hero {
        return None;
    }
    let stems = usize::from(figure.race)
        .checked_sub(1)
        .and_then(|i| WORKER_STEMS.get(i));
    Some(match stems {
        Some([worker, advanced]) => {
            UnitPicture::Unit(if figure.worker { worker } else { advanced })
        }
        None => UnitPicture::Dummy,
    })
}

/// Whether a figure's unit id is one the UiTypes table lacks (0x00975280's miss: the engine sets
/// `ui_oth_dummy` and enters the id with the debug text "ID %i (not entered in UiTypes)", so its
/// later lookups find that text and name no mesh). Ours: such a unit shows a head crop of its own
/// model instead of the red cross (owner 11-26: "error portraits"), [`crate::bust::HEAD_CROP`].
pub fn unit_picture_missing(figure: PictureFigure) -> bool {
    figure.unit_id != 0 && unit_picture(figure) == Some(UnitPicture::Dummy)
}

/// The face of a control-group button (0x009E6A40): the avatar's quick-select face when the
/// avatar is a member, else the first hero place (in place order) whose hero is a member; else
/// the picture of the unit id most members share (a tie goes to the lower id), or, when no
/// member has a unit id, the first member's worker picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupFace {
    /// The quick-select face of hero place `n` (0 the avatar, 1..=5 the rune heroes' places).
    Hero(u8),
    Picture(UnitPicture),
}

/// [`GroupFace`] of a group: `members` in the group's order, `hero_place` the quick-select place
/// of a member (0 the avatar, 1..=5 a hero), `None` for any other figure.
pub fn group_face(members: &[(PictureFigure, Option<u8>)]) -> Option<GroupFace> {
    if let Some(place) = members.iter().filter_map(|m| m.1).min() {
        return Some(GroupFace::Hero(place));
    }
    let mut counts: std::collections::BTreeMap<u16, u32> = std::collections::BTreeMap::new();
    for (figure, _) in members {
        if figure.unit_id != 0 {
            *counts.entry(figure.unit_id).or_default() += 1;
        }
    }
    // The ascending walk keeps the first of the largest counts: the lower id wins a tie.
    let mut best: Option<(u16, u32)> = None;
    for (id, n) in counts {
        if best.is_none_or(|(_, m)| n > m) {
            best = Some((id, n));
        }
    }
    let first = members.first()?.0;
    let figure = match best {
        // A member of that unit: a faction's unit keeps its source's picture.
        Some((unit_id, _)) => members
            .iter()
            .map(|m| m.0)
            .find(|f| f.unit_id == unit_id)
            .unwrap_or(first),
        // No unit id: the first member's worker art (a hero cannot reach this: it took a place).
        None => PictureFigure {
            unit_id: 0,
            engine_unit_id: 0,
            hero: false,
            ..first
        },
    };
    unit_picture(figure).map(GroupFace::Picture)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_monument_statue_follows_the_engine_race() {
        // 1 human, 2 dwarf, 3 elf, 4 troll, 5 orc, 6 dark elf: the install ships human, elf and
        // orc statues only (RACE-016); the dwarf must not borrow the elf's (races12).
        assert_eq!(monument_art_index(Some(1)), 0);
        assert_eq!(monument_art_index(Some(2)), 0, "dwarf: the human statue");
        assert_eq!(monument_art_index(Some(3)), 1, "elf");
        assert_eq!(monument_art_index(Some(4)), 0, "troll: not the orc's");
        assert_eq!(monument_art_index(Some(5)), 2, "orc");
        assert_eq!(monument_art_index(Some(6)), 0);
        assert_eq!(monument_art_index(None), 0);
    }

    fn fig(unit_id: u16, hero: bool, worker: bool, race: u8) -> PictureFigure {
        PictureFigure {
            unit_id,
            engine_unit_id: 0,
            hero,
            worker,
            race,
        }
    }

    /// UI-01-139c: only a unit id the UiTypes table lacks gets the head crop; a table unit, a
    /// worker and a hero keep their own picture.
    #[test]
    fn only_a_unit_the_ui_types_table_lacks_is_missing_its_picture() {
        assert!(unit_picture_missing(fig(475, false, false, 1)));
        assert_eq!(
            unit_picture(fig(475, false, false, 1)),
            Some(UnitPicture::Dummy)
        );
        assert!(!unit_picture_missing(fig(537, false, false, 1)));
        assert!(!unit_picture_missing(fig(0, false, true, 1)));
        assert!(!unit_picture_missing(fig(0, true, false, 1)));
    }

    #[test]
    fn a_cell_takes_the_ui_types_picture_or_the_dummy() {
        // 537 is the human armsman; 1724 is entered twice and the later row (skerg) is kept.
        assert_eq!(UI_TYPES.len(), 266);
        assert_eq!(
            unit_picture(fig(537, false, false, 1)),
            Some(UnitPicture::Unit("human_armsman"))
        );
        assert_eq!(ui_type_stem(1724), Some("skerg_1724"));
        assert_eq!(
            unit_picture(fig(9, false, false, 1)),
            Some(UnitPicture::Dummy)
        );
        assert_eq!(UnitPicture::Dummy.mesh(), "ui_oth_dummy.msb");
    }

    #[test]
    fn a_factions_copied_unit_shows_its_engine_units_picture() {
        // FACTION-01: a copied unit id is not in the UiTypes table (and may even be taken there
        // by an unrelated shipped unit); the shipped unit it plays names the picture. Unit 7 is
        // the editor's copy of the human recruit 543, unit 11 of the human titan 1099.
        let copy = |unit_id: u16, engine_unit_id: u16| PictureFigure {
            unit_id,
            engine_unit_id,
            hero: false,
            worker: false,
            race: 7,
        };
        assert_eq!(
            unit_picture(copy(7, 543)),
            Some(UnitPicture::Unit("human_recruit"))
        );
        assert_eq!(ui_type_stem(7), None, "the copied id is not the engine's");
        assert_eq!(
            unit_picture(copy(11, 1099)),
            Some(UnitPicture::Unit("human_titan"))
        );
        // Without an engine unit the copied id answers itself (the shipped behaviour).
        assert_eq!(unit_picture(copy(7, 0)), Some(UnitPicture::Dummy));
    }

    #[test]
    fn creature_cells_the_table_lacks_are_the_red_cross_dummy_not_a_load_failure() {
        // UI-01-110 / UI-INGAME-001 (parity): wolves (750), the squad scenarios' 1002 and 1402
        // have no UiTypes row, so the original's cell shows `ui_oth_dummy` (a red cross). The
        // golden triage (2026-11-23) read it as a defect; it is the rule, and a picture the
        // table does name is never the dummy.
        for id in [750u16, 1002, 1402] {
            assert_eq!(ui_type_stem(id), None, "unit {id}");
            assert_eq!(
                unit_picture(fig(id, false, false, 1)),
                Some(UnitPicture::Dummy)
            );
        }
        assert!(UI_TYPES
            .iter()
            .all(|(id, _)| unit_picture(fig(*id, false, false, 1)) != Some(UnitPicture::Dummy)));
    }

    #[test]
    fn a_cell_without_a_unit_id_is_a_face_or_a_worker() {
        assert_eq!(unit_picture(fig(0, true, false, 1)), None);
        assert_eq!(
            unit_picture(fig(0, false, true, 3)),
            Some(UnitPicture::Unit("elf_worker"))
        );
        // Figure race 2 is the dwarf, 4 the troll, 5 the orc (0x00C06A88 / 0x00D83908).
        assert_eq!(
            unit_picture(fig(0, false, true, 2)),
            Some(UnitPicture::Unit("dwarf_worker"))
        );
        assert_eq!(
            unit_picture(fig(0, false, true, 4)),
            Some(UnitPicture::Unit("troll_worker"))
        );
        assert_eq!(
            unit_picture(fig(0, false, true, 5)),
            Some(UnitPicture::Unit("orc_worker"))
        );
        assert_eq!(
            unit_picture(fig(0, false, false, 6)),
            Some(UnitPicture::Unit("darkelf_worker_advanced"))
        );
        assert!(unit_pictures().contains(&UnitPicture::Unit("troll_worker")));
    }

    #[test]
    fn a_group_shows_its_hero_or_its_most_common_unit() {
        let armsman = (fig(537, false, false, 1), None);
        let scout = (fig(544, false, false, 1), None);
        // The avatar wins over a hero place and over any unit.
        let hero = (fig(0, true, false, 1), Some(2));
        let avatar = (fig(0, true, false, 1), Some(0));
        assert_eq!(
            group_face(&[armsman, hero, avatar]),
            Some(GroupFace::Hero(0))
        );
        assert_eq!(group_face(&[armsman, hero]), Some(GroupFace::Hero(2)));
        // Two scouts beat one armsman; one of each goes to the lower id.
        assert_eq!(
            group_face(&[armsman, scout, scout]),
            Some(GroupFace::Picture(UnitPicture::Unit("human_scout")))
        );
        assert_eq!(
            group_face(&[scout, armsman]),
            Some(GroupFace::Picture(UnitPicture::Unit("human_armsman")))
        );
        // Workers only: the first member's worker picture.
        assert_eq!(
            group_face(&[(fig(0, false, true, 3), None)]),
            Some(GroupFace::Picture(UnitPicture::Unit("elf_worker")))
        );
        assert_eq!(group_face(&[]), None);
    }

    #[test]
    fn buttons_are_hit_in_the_command_row() {
        let view = RtsView {
            title: "Human Monument".into(),
            buttons: vec![
                RtsButton {
                    portrait: None,
                    icon: None,
                    action_icon: None,
                    caption: "W".into(),
                    tip: String::new(),
                    alerts: Vec::new(),
                    enabled: true,
                    ext: None,
                    count: None,
                    action: RtsAction::QueueWorker,
                },
                RtsButton {
                    portrait: None,
                    icon: None,
                    action_icon: None,
                    caption: "X".into(),
                    tip: String::new(),
                    alerts: Vec::new(),
                    enabled: false,
                    ext: None,
                    count: None,
                    action: RtsAction::CancelLast,
                },
            ],
            ..RtsView::default()
        };
        assert_eq!(view.action_at(200, 720), Some(RtsAction::QueueWorker));
        assert_eq!(
            view.action_at(250, 720),
            None,
            "a disabled button does nothing"
        );
        assert_eq!(view.action_at(400, 720), None);
        assert_eq!(view.hit(250, 720), Some(1));
    }

    #[test]
    fn a_worker_row_asks_for_its_race_cue_art() {
        assert_eq!(
            CUE_RACES,
            ["human", "dwarf", "elf", "troll", "orc", "darkelf"]
        );
        // The figure race of each monument type (0x0071D810) names that monument's art.
        for (kind, name) in [
            (0x303, "human"),
            (0x304, "dwarf"),
            (0x305, "elf"),
            (0x306, "darkelf"),
            (0x307, "orc"),
            (0x308, "troll"),
        ] {
            let race = sf_game::rts::objects::monument_race(kind).unwrap_or(0);
            assert_eq!(
                usize::from(race)
                    .checked_sub(1)
                    .and_then(|i| CUE_RACES.get(i)),
                Some(&name),
                "monument {kind:#x}"
            );
        }
        let art = MonumentArt::default();
        assert!(art.cue_of(0, true).is_none(), "race 0 has no cue");
        assert!(art.cue_of(7, false).is_none(), "race 7 has no cue");
        assert!(
            art.cue_of(1, true).is_none(),
            "nothing loaded in an empty set"
        );
    }

    /// UI-01-304: a building's name takes `lbItemType`'s row under the worker slots,
    /// never the row the slots cover, with and without a state line under it.
    #[test]
    fn a_buildings_name_stays_clear_of_its_worker_slots() {
        let slot = worker_slot(0);
        let slots_bottom = slot.1 + slot.3 as i32;
        let window_bottom = crate::hud::DETAIL_WINDOW.1 + crate::hud::DETAIL_WINDOW.3 as i32;
        for lines in [vec![], vec!["Life 40/40".to_string()]] {
            for line in 12..=14 {
                let view = RtsView {
                    title: "Woodcutter's Hut".into(),
                    lines: lines.clone(),
                    worker_row: Some(WorkerRow {
                        race: 1,
                        max: 5,
                        assigned: 2,
                    }),
                    ..RtsView::default()
                };
                let band = view.detail_band(line).expect("a titled view");
                assert!(band.title.1 >= slots_bottom, "{band:?}");
                let end = band.title.1 + line * (1 + lines.len() as i32);
                assert!(end <= window_bottom, "{band:?}");
                if lines.is_empty() {
                    assert_eq!(
                        band.title.1 + line,
                        crate::hud::DETAIL_ITEM_TYPE_Y,
                        "the name's lower edge is lbItemType's"
                    );
                }
            }
        }
    }

    /// A building showing no worker slot (a headquarters, a swarm hut) with its life and the
    /// running upgrade's line keeps every line inside the canvas.
    #[test]
    fn a_building_with_no_slot_keeps_the_upgrade_line_on_the_canvas() {
        let window_bottom = crate::hud::DETAIL_WINDOW.1 + crate::hud::DETAIL_WINDOW.3 as i32;
        for line in 12..=16 {
            let view = RtsView {
                title: "Large Headquarters".into(),
                lines: vec!["Life 500/500".into(), "Upgrading: Human Titan".into()],
                worker_row: Some(WorkerRow {
                    race: 1,
                    max: 0,
                    assigned: 0,
                }),
                ..RtsView::default()
            };
            let band = view.detail_band(line).expect("a titled view");
            assert!(band.title.1 + line * 3 <= window_bottom, "{band:?}");
        }
    }
    #[test]
    fn a_click_on_the_queue_takes_the_last_production_back() {
        let view = RtsView {
            monument: Some(MonumentPanel {
                queue: vec![QueueEntry::default(), QueueEntry::default()],
                ..MonumentPanel::default()
            }),
            buttons: vec![RtsButton {
                portrait: None,
                icon: None,
                action_icon: None,
                caption: "W".into(),
                tip: String::new(),
                alerts: Vec::new(),
                enabled: true,
                ext: None,
                count: None,
                action: RtsAction::QueueWorker,
            }],
            ..RtsView::default()
        };
        // The head at (13, 684), the first waiting slot at (13, 735) (0x00A4AEE0).
        assert_eq!(view.queue_hit(20, 690), Some(0));
        assert_eq!(view.queue_hit(20, 740), Some(1));
        assert_eq!(view.queue_hit(45, 740), None, "only two productions queued");
        assert_eq!(view.action_at(20, 690), Some(RtsAction::CancelLast));
        assert!(view.takes(20, 740));
        assert_eq!(queue_area(6), (13 + 125, 527 + 208, 22, 22));
    }
    // Retired (r70): `an_impossible_rune_slot_greys_and_a_possible_one_does_not` (r63, item 18)
    // pinned our black veil over a disabled hero place; the button's disabled state swaps the face
    // only (0x0091D5F0 state 5, UI-01-120), now `a_hero_place_wears_the_button_face_over_its_picture`.

    /// A claimed hero monument's empty place is drawn at full alpha with no disabled dim
    /// (0x00A4FBB0: `ui_btn_rune_slot_hero_empty`, alpha 1.0, never disabled). Base (r68): the
    /// empty place read about 135 on white (dimmed). Its r69 second half - "a place whose hero is
    /// out keeps the dim" - is retired (r70): it protected our veil, which the button's disabled
    /// state does not draw (0x0091D5F0 state 5 swaps the face only; UI-01-120).
    #[test]
    fn an_empty_hero_place_is_not_dimmed() {
        let place = |action_icon: Option<ActionIcon>| RtsButton {
            portrait: None,
            icon: None,
            action_icon,
            caption: String::new(),
            tip: String::new(),
            alerts: Vec::new(),
            enabled: false,
            ext: None,
            count: None,
            action: RtsAction::SummonHero(0),
        };
        let view = RtsView {
            buttons: vec![place(Some(ActionIcon::HeroEmpty)), place(None)],
            ..RtsView::default()
        };
        let fonts = crate::text::FontSet::new();
        let mut surface = sf_render::hud::Surface::new(1024, 768).expect("surface");
        surface.fill_rect(
            sf_render::hud::Rect::new(0, 0, 1024, 768),
            [255, 255, 255, 255],
        );
        let mut paint = crate::paint::Paint::canvas(&mut surface, &fonts);
        view.draw(&mut paint, None);
        let at = |i: usize| {
            let a = button_area(i);
            ((a.0 + 6).max(0) as u32, (a.1 + 6).max(0) as u32)
        };
        let (x, y) = at(0);
        let empty = paint.surface.pixel(x, y).expect("pixel");
        assert!(empty[0] > 240, "the empty place is not dimmed: {empty:?}");
    }

    /// A solid skin of `size` x `size` with a frame `edge` px wide in `colour` and a transparent
    /// inside: the shape of `ui_btn_bottom_buttons_*` (a 3-px frame, alpha 0 inside).
    fn frame_skin(colour: [u8; 3], size: u32, edge: u32) -> Skin {
        let mut rgba = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let rim = x < edge || y < edge || x >= size - edge || y >= size - edge;
                if rim {
                    rgba.extend_from_slice(&[colour[0], colour[1], colour[2], 255]);
                } else {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
        let texture = crate::assets::Texture::from_rgba(size, size, rgba).expect("texture");
        Skin::from_texture("frame", std::sync::Arc::new(texture), size, size)
    }

    // Retired (herobtn14): `a_hero_place_wears_the_button_face_over_its_picture` (r70) pinned the
    // picture inside a blocked place at its own colour ("the picture not veiled"), with the
    // original's disabled look of a picture button unread. It is read now: the button's disabled
    // state colours the picture by its disabled brightness (0x0091D5F0 state 5, -50 for every
    // `<Ctrl>btnMonument%u`, 0x00A4AEE0; UI-01-121), and the face assertions it carried live on in
    // `a_blocked_hero_place_shows_a_darker_face`.

    /// A blocked hero place - its hero is already out (0x00A4FBB0) - shows the row's disabled
    /// face *and* its own picture darker: half colour, the same disabled brightness the command
    /// row's spell slots and a race monument's blocked unit buttons take (UI-01-121: -50 percent
    /// through the button's vtable +0x2D0, `0x00932600`; coloured in 0x0091D5F0's state 5). The
    /// face is a frame with a transparent inside, so the frame pixel reads the face and the
    /// inside reads the darkened picture.
    #[test]
    fn a_blocked_hero_place_shows_a_darker_face() {
        let blue = {
            let mut s = Surface::new(crate::bust::PORTRAIT_CELL, crate::bust::PORTRAIT_CELL)
                .expect("surface");
            s.fill_rect(
                sf_render::hud::Rect::new(
                    0,
                    0,
                    crate::bust::PORTRAIT_CELL,
                    crate::bust::PORTRAIT_CELL,
                ),
                [0, 0, 255, 255],
            );
            s
        };
        let place = |enabled: bool| RtsButton {
            portrait: Some(blue.clone()),
            icon: None,
            action_icon: None,
            caption: String::new(),
            tip: String::new(),
            alerts: Vec::new(),
            enabled,
            ext: None,
            count: None,
            action: RtsAction::SummonHero(0),
        };
        let view = RtsView {
            buttons: vec![place(true), place(false)],
            ..RtsView::default()
        };
        let art = MonumentArt {
            command_face: [
                Some(frame_skin([255, 0, 0], 46, 3)),
                Some(frame_skin([0, 255, 0], 46, 3)),
                Some(frame_skin([200, 200, 200], 46, 3)),
            ],
            ..MonumentArt::default()
        };
        let fonts = crate::text::FontSet::new();
        let mut surface = Surface::new(1024, 768).expect("surface");
        let mut paint = crate::paint::Paint::canvas(&mut surface, &fonts);
        view.draw_with(&mut paint, None, Some(&art));
        let px = |paint: &crate::paint::Paint, i: usize, dx: i32, dy: i32| {
            let a = button_area(i);
            paint
                .surface
                .pixel((a.0 + dx) as u32, (a.1 + dy) as u32)
                .expect("pixel")
        };
        // The frame is the face's, the inside the hero's picture at its own colour.
        assert_eq!(
            px(&paint, 0, 1, 1)[..3],
            [255, 0, 0],
            "default face over the picture"
        );
        assert_eq!(
            px(&paint, 0, 23, 23)[..3],
            [0, 0, 255],
            "a summonable hero's picture"
        );
        // The blocked place: the disabled face, the picture at half colour (255 x 128 / 255).
        assert_eq!(px(&paint, 1, 1, 1)[..3], [200, 200, 200], "disabled face");
        assert_eq!(
            px(&paint, 1, 23, 23)[..3],
            [0, 0, 128],
            "a blocked hero's picture is a darker version of itself"
        );
    }

    /// polish12 hud12 (c): an unclaimed monument's rune place the claim test refuses keeps the
    /// default face (alpha alone shows the refusal, UI-01-113), not the near-black disabled one.
    #[test]
    fn a_refused_claim_place_keeps_the_default_face() {
        let place = |enabled: bool| RtsButton {
            portrait: None,
            icon: None,
            action_icon: Some(ActionIcon::ClaimHeroRune {
                rune: true,
                possible: enabled,
            }),
            caption: String::new(),
            tip: String::new(),
            alerts: Vec::new(),
            enabled,
            ext: None,
            count: None,
            action: RtsAction::Claim,
        };
        let view = RtsView {
            buttons: vec![place(true), place(false)],
            ..RtsView::default()
        };
        let art = MonumentArt {
            command_face: [
                Some(frame_skin([255, 0, 0], 46, 3)),
                Some(frame_skin([0, 255, 0], 46, 3)),
                Some(frame_skin([10, 10, 10], 46, 3)),
            ],
            ..MonumentArt::default()
        };
        let fonts = crate::text::FontSet::new();
        let mut surface = Surface::new(1024, 768).expect("surface");
        let mut paint = crate::paint::Paint::canvas(&mut surface, &fonts);
        view.draw_with(&mut paint, None, Some(&art));
        for i in 0..2 {
            let a = button_area(i);
            let p = paint.surface.pixel((a.0 + 1) as u32, (a.1 + 1) as u32);
            assert_eq!(p.expect("pixel")[..3], [255, 0, 0], "place {i}");
        }
    }

    /// The hero's face is filtered into its button, not point-sampled: the 128-texel atlas cell
    /// (0x007DEED0 level 9 / 4) of 1-texel black and white stripes reads mid grey in a 46-px
    /// button. Base (r69, nearest sampling): each pixel read 0 or 255.
    #[test]
    fn a_hero_face_is_filtered_into_its_button() {
        let cell = crate::bust::PORTRAIT_CELL;
        assert_eq!(cell, 128);
        let mut stripes = Surface::new(cell, cell).expect("surface");
        for x in (0..cell).step_by(2) {
            stripes.fill_rect(
                sf_render::hud::Rect::new(x as i32, 0, 1, cell),
                [255, 255, 255, 255],
            );
        }
        let fonts = crate::text::FontSet::new();
        let mut surface = Surface::new(1024, 768).expect("surface");
        let mut paint = crate::paint::Paint::canvas(&mut surface, &fonts);
        portrait_in(&mut paint, &stripes, (100, 100, 46, 46), [255; 3]);
        for x in 101..145 {
            let v = paint.surface.pixel(x, 120).expect("pixel")[0];
            // A pixel covers 2 or 3 texels (128 / 46), one or two of them white.
            assert!(
                (60..=200).contains(&v),
                "pixel {x} reads {v}, not a filtered grey"
            );
        }
    }

    /// UI-01-378: the three refusal rules of the save/load shortcuts (0x009EF770, 0x009EF1B0,
    /// 0x009EF3A0) over the session flags.
    #[test]
    fn the_save_load_shortcut_refusals_follow_the_session_flags() {
        let campaign = SaveMode {
            single_player: true,
            free_game: false,
            free_game_session: false,
        };
        assert!(!campaign.refuses_quicksave());
        assert!(!campaign.refuses_save_menu());
        assert!(!campaign.refuses_quickload());
        // A single-player free game: +0x230 and +0x234 both set.
        let free = SaveMode {
            single_player: true,
            free_game: true,
            free_game_session: true,
        };
        assert!(
            free.refuses_quicksave(),
            "free game: quicksave refused (flag +0x234)"
        );
        assert!(!free.refuses_save_menu(), "free game: the save menu opens");
        assert!(free.refuses_quickload(), "free game: quickload refused");
        // LAN campaign: not single player, no free-game flag.
        let lan_campaign = SaveMode {
            single_player: false,
            free_game: false,
            free_game_session: false,
        };
        assert!(lan_campaign.refuses_quicksave());
        assert!(lan_campaign.refuses_save_menu());
        assert!(lan_campaign.refuses_quickload());
        // LAN free game: the lobby's free-game flag is set, the start flag is not.
        let lan_free = SaveMode {
            single_player: false,
            free_game: true,
            free_game_session: false,
        };
        assert!(!lan_free.refuses_quicksave());
        assert!(!lan_free.refuses_save_menu());
        assert!(lan_free.refuses_quickload(), "LAN never quickloads");
    }

    /// The Abandon confirm draws its box as the art alone over the 0.2 veil: inside the frame
    /// the ground shows through, darkened by the veil only (0x009ACE70 `<>imgBackground`, the
    /// frame textures' alpha 0 inside, blend mode 6). Base (r68): a near-black panel (alpha 235)
    /// filled the frame, the pixel read about 20.
    #[test]
    fn the_abandon_confirm_has_no_panel_inside_its_frame() {
        let ask = ConfirmBox {
            text: "Release?".into(),
            ok: "OK".into(),
            cancel: "Cancel".into(),
        };
        let fonts = crate::text::FontSet::new();
        let mut surface = sf_render::hud::Surface::new(1024, 768).expect("surface");
        surface.fill_rect(
            sf_render::hud::Rect::new(0, 0, 1024, 768),
            [255, 255, 255, 255],
        );
        let mut paint = crate::paint::Paint::canvas(&mut surface, &fonts);
        draw_confirm(&mut paint, &ask, None);
        let b = crate::options::CONFIRM_BOX;
        // Inside the frame, left of the text and above the buttons.
        let inside = paint
            .surface
            .pixel((b.0 + 30) as u32, (b.1 + 40) as u32)
            .expect("pixel");
        let outside = paint.surface.pixel(100, 100).expect("pixel");
        assert!(
            inside[0] > 190 && inside[0] == outside[0],
            "the box's inside is veiled like the screen, no panel: inside {inside:?}, outside {outside:?}"
        );
        assert!(outside[0] < 230, "the 0.2 veil is drawn: {outside:?}");
    }

    /// Whether the confirm box has its art is asked of the loaded skin, not of how many texels a
    /// clipped draw wrote: a HUD partial repaint clipped to the box art's transparent corner drew
    /// the fallback gold frame there while a full repaint drew none (the gold corner of
    /// stalewindow175, UI-01-370).
    #[test]
    fn a_clipped_confirm_draw_matches_a_full_one_over_a_transparent_art_corner() {
        let ask = ConfirmBox {
            text: "Load?".into(),
            ok: "OK".into(),
            cancel: "Cancel".into(),
        };
        let b = crate::options::CONFIRM_BOX;
        // A 4 x 4 picture whose top-left quarter is transparent: stretched over the box, the
        // box's top-left quarter stays clear while the rest is opaque.
        let mut rgba = vec![0u8; 4 * 4 * 4];
        for y in 0..4u32 {
            for x in 0..4u32 {
                if x < 2 && y < 2 {
                    continue;
                }
                let i = usize::try_from((y * 4 + x) * 4).unwrap_or(0);
                rgba[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let texture = crate::assets::Texture::from_rgba(4, 4, rgba).expect("texture");
        let art = MonumentArt {
            confirm_box: Some(Skin::from_texture(
                "confirm-box",
                std::sync::Arc::new(texture),
                b.2,
                b.3,
            )),
            ..MonumentArt::default()
        };
        let fonts = crate::text::FontSet::new();
        let draw = |clip: Option<sf_render::hud::Rect>| {
            let mut surface = sf_render::hud::Surface::new(1024, 768).expect("surface");
            surface.fill_rect(
                sf_render::hud::Rect::new(0, 0, 1024, 768),
                [255, 255, 255, 255],
            );
            let mut paint = crate::paint::Paint::canvas(&mut surface, &fonts);
            paint.surface.set_clip(clip);
            draw_confirm(&mut paint, &ask, Some(&art));
            paint.surface.set_clip(None);
            surface
        };
        let corner = sf_render::hud::Rect::new(b.0, b.1, 13, 5);
        let full = draw(None);
        let clipped = draw(Some(corner));
        for y in b.1..b.1 + 5 {
            for x in b.0..b.0 + 13 {
                let (Ok(xu), Ok(yu)) = (u32::try_from(x), u32::try_from(y)) else {
                    continue;
                };
                assert_eq!(
                    clipped.pixel(xu, yu),
                    full.pixel(xu, yu),
                    "pixel ({x}, {y}) of the clipped draw differs from a full one"
                );
            }
        }
    }

    /// The command row's action icon fallback follows the loaded skin too: clipped to the
    /// transparent part of the icon art, a partial repaint must draw what a full repaint draws
    /// (no caption under the art), and the caption must still appear when the art is missing.
    #[test]
    fn a_clipped_command_row_cell_matches_a_full_draw_over_a_transparent_art_corner() {
        let b = button_area(0);
        // A 4 x 4 picture: transparent except its bottom-right texel, so over the icon area the
        // top-left quarter is transparent and the opaque part lies in the button's lower right.
        let mut rgba = vec![0u8; 4 * 4 * 4];
        let red = (3 * 4 + 3) * 4;
        if let Some(slice) = rgba.get_mut(red..red + 4) {
            slice.copy_from_slice(&[255, 0, 0, 255]);
        }
        let texture = crate::assets::Texture::from_rgba(4, 4, rgba).expect("texture");
        let art = MonumentArt {
            release: Some(Skin::from_texture(
                "release",
                std::sync::Arc::new(texture),
                b.2,
                b.3,
            )),
            ..MonumentArt::default()
        };
        let view = RtsView {
            buttons: vec![RtsButton {
                action: RtsAction::ReleaseMonument,
                action_icon: Some(ActionIcon::ReleaseMonument),
                caption: "Abandon".into(),
                enabled: true,
                ..gap_button()
            }],
            ..RtsView::default()
        };
        // A synthetic face whose every cell has one ink texel and a bar (text::tests::rgba_sheet)
        // so the fallback caption draws pixels inside the clip.
        let sheet = 512u32;
        let cell = 32u32;
        let mut px = vec![0u8; (sheet * sheet * 4) as usize];
        for index in 0..224u32 {
            let (x0, y0) = ((index % 16) * cell, (index / 16) * cell);
            let ink = usize::try_from(((y0 + 2) * sheet + x0 + 2) * 4 + 3).unwrap_or(0);
            if let Some(a) = px.get_mut(ink) {
                *a = 255;
            }
            for step in 0..9u32 {
                let i =
                    usize::try_from(((y0 + cell - 1) * sheet + x0 + 4 + step) * 4 + 3).unwrap_or(0);
                if let Some(a) = px.get_mut(i) {
                    *a = 255;
                }
            }
        }
        let mut fonts = crate::text::FontSet::new();
        fonts.insert(
            FONT,
            sf_render::hud::FontAtlas::from_rgba("test", 512, 512, &px).expect("font"),
        );
        let draw = |art: Option<&MonumentArt>, clip: Option<sf_render::hud::Rect>| {
            let mut surface = sf_render::hud::Surface::new(1024, 768).expect("surface");
            surface.fill_rect(
                sf_render::hud::Rect::new(0, 0, 1024, 768),
                [255, 255, 255, 255],
            );
            let mut paint = crate::paint::Paint::canvas(&mut surface, &fonts);
            paint.surface.set_clip(clip);
            view.draw_pressed(&mut paint, None, art, None);
            paint.surface.set_clip(None);
            surface
        };
        // The caption's middle: the transparent part of the icon art, well clear of the opaque
        // texel's lower-right corner (the 4 x 4 picture's bilinear sampling reaches it only in
        // the icon area's last quarter).
        let clip = sf_render::hud::Rect::new(b.0 + 3, b.1 + 3, 20, 20);
        let same = |a: &sf_render::hud::Surface, c: &sf_render::hud::Surface| {
            (clip.y..clip.y + clip.h as i32).all(|y| {
                (clip.x..clip.x + clip.w as i32).all(|x| {
                    let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
                        return true;
                    };
                    a.pixel(x, y) == c.pixel(x, y)
                })
            })
        };
        let full = draw(Some(&art), None);
        let clipped = draw(Some(&art), Some(clip));
        assert!(
            same(&clipped, &full),
            "the clipped command-row cell differs from a full repaint in its clip"
        );
        let fallback = draw(None, None);
        assert!(
            !same(&fallback, &full),
            "the fallback caption draws ink inside the clip"
        );
    }

    /// `<Ctrl>btnRelease` stands at x 647 (0x00A4AEE0): the row's place 9, the places between
    /// the hero monument's five buttons and it empty and inert (UI-01-118).
    #[test]
    fn the_abandon_button_takes_the_rows_last_place() {
        assert_eq!(button_area(RELEASE_PLACE).0, 647);
        let mut buttons: Vec<RtsButton> = (0..5)
            .map(|i| RtsButton {
                action: RtsAction::SummonHero(i),
                enabled: true,
                ..gap_button()
            })
            .collect();
        let release = RtsButton {
            action: RtsAction::ReleaseMonument,
            action_icon: Some(ActionIcon::ReleaseMonument),
            enabled: true,
            ..gap_button()
        };
        assert!(place_release(&mut buttons, release.clone()));
        assert_eq!(buttons.len(), RELEASE_PLACE + 1);
        let view = RtsView {
            title: "Hero Monument".into(),
            buttons,
            ..RtsView::default()
        };
        let centre = |a: Area| (a.0 + 10, a.1 + 10);
        let (x, y) = centre(button_area(7));
        assert_eq!(view.hit(x, y), None, "a gap takes no click");
        let (x, y) = centre(button_area(RELEASE_PLACE));
        assert_eq!(view.action_at(x, y), Some(RtsAction::ReleaseMonument));
        // A row that already reaches the place keeps its buttons.
        let mut full = vec![gap_button(); RELEASE_PLACE + 1];
        assert!(!place_release(&mut full, release));
        assert_eq!(full.len(), RELEASE_PLACE + 1);
    }

    /// The army-level command takes the command row's **first place** (UI-01-49, RTS-01-21): the
    /// building detail view `0x00A49760` calls the builder `0x00A46AC0` with slot 0 and then fills
    /// the building's upgrade buttons (`0x00A46330`) from the next place, so the ten-button array
    /// (`+0x488`) holds it at place 0 - x 197, 46 x 46 (UI-01-30). The rect is the engine's.
    #[test]
    fn the_army_level_command_takes_the_rows_first_place() {
        let army = RtsButton {
            action: RtsAction::ArmyLevel { side: 0, level: 1 },
            enabled: true,
            ..gap_button()
        };
        let upgrade = RtsButton {
            action: RtsAction::Upgrade {
                building: 2,
                upgrade: 5,
            },
            enabled: true,
            ..gap_button()
        };
        let view = RtsView {
            title: "Small Headquarters".into(),
            buttons: vec![army, upgrade],
            ..RtsView::default()
        };
        // The row's place 0: x = COMMAND_X0 + 0, the button row's y, 46 x 46 (0x00A49760).
        assert_eq!(
            button_area(0),
            (197, 527 + 191, 46, 46),
            "the engine's first command place"
        );
        let (x, y) = (197 + 20, 527 + 191 + 20);
        assert_eq!(
            view.action_at(x, y),
            Some(RtsAction::ArmyLevel { side: 0, level: 1 })
        );
        // The upgrade follows at place 1, not place 0 (0x00A46330's start slot).
        let (x, y) = (197 + 50 + 20, 527 + 191 + 20);
        assert_eq!(
            view.action_at(x, y),
            Some(RtsAction::Upgrade {
                building: 2,
                upgrade: 5
            })
        );
    }
}

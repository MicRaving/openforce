// SPDX-License-Identifier: GPL-3.0-or-later
//! The character-creation screen, from the pre-load screen of `UI-01-21` (the engine's
//! `CUiMenuPreLoad`): name, sex and head, the school and its specialisation, the base attributes,
//! and the list of characters already saved.
//!
//! # What is exact
//!
//! * The art and the control inventory, and **the rectangles of the create panels**: the left
//!   panel (64, 51), the right panel `cntCreateChar` (500, 51) and the controls in them, read
//!   from the engine's `Init` (`UI-01-21`).
//! * The rules: 25 base per attribute, a pool of 30, the cap `BaseStatMax` of level 1, the
//!   attribute order, the `25+n` display, Accept only with a name and an empty pool, the opening
//!   state (first school, first specialisation) (FIG-STAT-T3).
//! * Every caption is a UI string id, resolved through chunk 2058 -> 2016; the school and
//!   specialisation names are chunk 2039's text ids.
//!
//! # What is draft
//!
//! * The x of the points-left label, the heading colours, the opening name/sex/head, and the
//!   saved-character list (ours; the original's screen has no button to it, so none is drawn).
//! * The 3-D preview of the avatar (`dvDetailViewMain`) is drawn by the shell over this screen's
//!   image at [`preview_rect`] (the figure comes from `sf-render`); the body button is drawn but
//!   does nothing (no body table is known).
//! * The "Skip Prologue" check box: its place and caption are read from the original's screen;
//!   what it selects is UI-01-41 (the shell acts on [`CharCreate::skip_prologue`]).
//! * The Shadow of the Phoenix's side toggles (`btPhoenixGem`, `btShadowBlade`, UI-01-21) are
//!   drawn on the slot-2 screen at the engine's rectangles and choose the side (PLAY-01-09:
//!   the template family, the start map and the granted item follow it). The other campaigns
//!   have no side, so their screens draw none. The Skip-Prologue box is the slot-0 screen's:
//!   the engine's skip getter returns "skip" for the addon slots regardless of the box
//!   (PLAY-01-06), so slots 1 and 2 draw no box. The predefined-hero panel (`cntPredefinedChar`)
//!   is drawn by `CharCreate::build_predefined_panel`; the saved-games list (`cntLoad`) is the
//!   pre-game screen's, not part of this screen.
//! * The opacity of the panels' alpha pass (50%).
//! * Colours: gold for headings (the SFSF value), white for the rest.

use std::collections::HashMap;
use std::sync::Arc;

use sf_data::Database;
use sf_game::avatar::{Archetype, AvatarChoice, Stat, BASE_STAT};
use sf_render::gpu::Frame;
use sf_render::hud::Rect;
use sf_render::R;

use crate::addons::AddOns;
use crate::assets::AssetLoader;
use crate::skin::Skin;
use crate::statistics::hint_text;
use crate::text::{FontSet, UiStrings};
use crate::tipdata;
use crate::tree::{Kept, Painted, Tree};
use crate::viewport::{Viewport, CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Align, Button, ButtonSkins, Image, Label, Screen, Widget};

use crate::main_menu::Campaign;

/// The screen's name, the first segment of every path (UI-TREE-14).
pub const SCREEN_NAME: &str = "UiPreLoad";

/// Font of captions on buttons.
pub const BUTTON_FONT: u8 = 7;
/// Font of labels.
pub const LABEL_FONT: u8 = 6;
/// Heading colour (draft; SFSF's `0.85, 0.64, 0.12`).
pub const GOLD: [u8; 3] = [217, 163, 31];
const WHITE: [u8; 3] = [255, 255, 255];
/// The unselected ability and specialisation rows: the original's list ink is (203, 203, 203)
/// (measured on `charactercreation_original.png`), not white; the selected row is green.
const LIST_GREY: [u8; 3] = [203, 203, 203];
/// The chosen row and the points number (draft: read off the original's screen).
const GREEN: [u8; 3] = [70, 230, 140];
/// Opacity of the panels' alpha pass (draft).
const SHADE_OPACITY: u8 = 128;

/// The longest name the hero block holds (40 UTF-16 units, SAVE-01-17).
pub const MAX_NAME: usize = 24;
/// Rows of the saved-character list per page.
pub const LIST_ROWS: usize = 10;

// ----- placement (UI-01-21, read from the engine's Init at 0x009FAE50) ------------------------
//
// The engine builds every control with a rectangle in its parent's coordinates. The left panel's
// controls sit in the full-screen container; the right panel's sit in `cntCreateChar`, whose own
// origin is RIGHT's corner. The numbers below are the engine's.

/// `imgBackgroundChar`.
const LEFT: Rect = Rect {
    x: 64,
    y: 51,
    w: 432,
    h: 619,
};
/// `cntCreateChar`.
/// The right panel picture's own x (the controls are 12 px further right, see `ROUND_Y`).
const RIGHT_PANEL_X: i32 = 500;
const RIGHT: Rect = Rect {
    x: 512,
    y: 51,
    w: 433,
    h: 620,
};
/// `imgNameChar`.
const NAME_FIELD: Rect = Rect {
    x: 151,
    y: 464,
    w: 279,
    h: 33,
};
/// `dvDetailViewMain`, the 3-D preview (the shell draws the figure into it).
const PREVIEW: Rect = Rect {
    x: 121,
    y: 102,
    w: 328,
    h: 313,
};
/// `btFaceChar`, `btFemale`, `btMale`: 57 x 50 at y = 501.
///
/// The original's screen (measured at 3838 x 2122, M-A L5 charcreate) draws the left panel's
/// controls 12 canvas px right and 11 px below these numbers, the right panel's controls 12 px
/// right (the Reset button also 14 px lower), the navigation buttons 12 px right and 13 px lower,
/// and the two panel pictures 11 px right and 5 px lower; the placements below include that
/// shift (draft: the container the engine adds is not read).
const ROUND_Y: i32 = 512;
/// `navToggle` (139, 406; arrows 53 x 40 at its x 0 and 226) with the left panel's shift
/// (the pre-game screen's toggle sits at 148, 415, UI-01-21).
const NAV_TOGGLE_X: i32 = 148;
const NAV_TOGGLE_Y: i32 = 415;
const BODY_X: i32 = 151;
const FACE_X: i32 = 218;
const FEMALE_X: i32 = 308;
const MALE_X: i32 = 375;
/// The panel pictures' own shift from `LEFT`/`RIGHT`.
const PANEL_SHIFT: (i32, i32) = (11, 5);
/// `btBackMain`, `btAcceptMain`: 57 x 50 at y = 674.
const BACK_X: i32 = 54;
const ACCEPT_X: i32 = 909;
const NAV_Y: i32 = 687;
// Right panel, relative to RIGHT.
/// `chkSkipPrologue` and its caption (the original's screen, draft numbers): below the round
/// buttons, the caption right of the box.
const SKIP_BOX: (i32, i32) = (151, 593);
/// `btPhoenixGem` (206, 577) and `btShadowBlade` (296, 577), 57 x 50 (UI-01-21), with the left
/// panel's measured shift of 12 px right and 11 px down (the same shift as `ROUND_Y`).
const GEM_X: i32 = 206 + 12;
const BLADE_X: i32 = 296 + 12;
const SIDE_Y: i32 = 577 + 11;
const HEADER_X: i32 = 60;
const ABILITY_HEADER_Y: i32 = 85;
const ABILITY_Y0: i32 = 101;
const SPEC_HEADER_Y: i32 = 251;
const SPEC_Y0: i32 = 267;
const STATS_HEADER_Y: i32 = 383;
const BULLET_X: i32 = 68;
const LIST_PITCH: i32 = 16;
const STAT_Y0: i32 = 399;
/// `lbPointsLeft`: its caption starts 10 canvas px after the heading's text, the number after
/// the caption's own text (draft: the engine computes both from the text widths). The widths
/// of the fonts are known only when the screen is drawn, so [`CharCreate::fit`] measures them;
/// until then these are the widths of the fonts of a 4K window.
const POINTS_GAP: i32 = 10;
const POINTS_DX: i32 = 37;
const POINTS_NUMBER_DX: i32 = 73;
/// The word "Name" ends at this canvas x (the name field's left edge less a gap); its width is
/// measured the same way (the 4K width until then).
const NAME_RIGHT: i32 = 147;
const NAME_WIDTH: i32 = 22;
const STAT_DOWN_X: i32 = 69;
const STAT_VALUE_X: i32 = 101;
const STAT_UP_X: i32 = 155;
const STAT_NAME_X: i32 = 190;
/// `<>HintExtPreLoad`, the screen's hint bar (the hint window `0x00A03C60` creates): the tree node
/// that shows the hovered control's extended tooltip.
const HINT_BAR: &str = "HintExtPreLoad";

/// `btResetChar`: (67, 550, 122, 32).
const RESET: Rect = Rect {
    x: 67,
    y: 564,
    w: 122,
    h: 32,
};

/// `<>HintExtPreLoad`, the screen's hint window (`CMnuHintExt`): the builder `0x00A03C60` places
/// it at (160, 671) to (690, 768) - 530 x 97 - on the 1024 x 768 canvas (UI-01-21). It shows the
/// extended tooltip (chunk 2059) of the control under the pointer, and nothing while none is
/// hovered.
pub const HINT_RECT: Rect = Rect {
    x: 160,
    y: 671,
    w: 530,
    h: 97,
};
/// The hint bar's font (the engine's `FUN_00937190(6)`; our labels use [`LABEL_FONT`], 6) and the
/// opacity it sets (200; our text pass draws opaque, the value is recorded here, as in
/// `statistics`).
#[allow(dead_code)]
const HINT_ALPHA: u8 = 200;
/// The chunk-2059 extended tooltip of the body view, the portrait, the two sexes and Reset
/// (`0x00A03C60`'s screen: the Init's `SetExtTooltip` calls 0xC8..0xCC).
const TIP_BODY: u16 = 0xc8;
const TIP_FACE: u16 = 0xc9;
const TIP_FEMALE: u16 = 0xca;
const TIP_MALE: u16 = 0xcb;
const TIP_RESET: u16 = 0xcc;
/// The Back and Accept nav buttons (0xC0 / 0xC1) and the panel `navToggle` (0xC2).
const TIP_BACK: u16 = 0xc0;
const TIP_ACCEPT: u16 = 0xc1;
const TIP_NAV: u16 = 0xc2;
/// `cbSkipTutorial` (0x00A03C60's screen, 0x118).
const TIP_SKIP: u16 = 0x118;
/// The Shadow of the Phoenix's side toggles (`btPhoenixGem` 0x21B, `btShadowBlade` 0x21C).
const TIP_GEM: u16 = 0x21b;
const TIP_BLADE: u16 = 0x21c;
/// The seven attribute descriptions (chunk 2059 'l'..'r': Strength, Stamina, Dexterity, Agility,
/// Intelligence, Wisdom, Charisma - `0x009D88F0` with `"lmnopqr"[i]`).
const TIP_STATS: [u16; 7] = [0x6c, 0x6d, 0x6e, 0x6f, 0x70, 0x71, 0x72];

/// The canvas rectangle of the 3-D preview (`dvDetailViewMain`).
pub fn preview_rect() -> Rect {
    PREVIEW
}

/// A button's action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharAction {
    Archetype(Archetype),
    Spec(u8),
    StatDown(Stat),
    StatUp(Stat),
    /// The attribute row's own hover target: it does nothing but carry the row's extended
    /// tooltip (the engine's `<>lbStats%u` label, `0x00A03C60`'s screen).
    StatHint(Stat),
    ResetStats,
    Female,
    Male,
    /// The body button: the whole figure shows and the head arrows go off (PLAY-01-20).
    Body,
    /// The "Skip Prologue" check box.
    ToggleSkipPrologue,
    HeadPrev,
    HeadNext,
    /// The face button (chosen = the close-up preview and the head arrows).
    Face,
    /// Switch between creating a character and picking a saved one.
    ToggleMode,
    /// A row of the saved-character list (index into the visible page).
    Pick(u8),
    /// The predefined panel's button `i` (round 47, item 12).
    PickPredefined(usize),
    PageUp,
    PageDown,
    /// The Shadow of the Phoenix's side toggles (UI-01-21): the Phoenix Gem or the Shadow Blade.
    SideGem,
    SideShadow,
    Back,
    Accept,
}

/// The SotP side one toggle of the slot-2 screen chooses (PLAY-01-09): the template family's
/// suffix, the start map and the granted item follow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Side {
    /// The Phoenix Gem (`btPhoenixGem`): the `p` templates, `P201_Blackwater_Coast`, item 2814.
    #[default]
    PhoenixGem,
    /// The Shadow Blade (`btShadowBlade`): the `s` templates, `P202_City_Of_Souls`, item 3764.
    ShadowBlade,
}

/// What the screen asks of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharOutcome {
    /// Back to the main menu.
    Back,
    /// Start the campaign with this avatar.
    Start(AvatarChoice),
    /// Start the campaign with the predefined hero `usize` of the panel's list (round 47,
    /// item 12); the name the left panel's edit holds is the player's.
    StartPredefined(usize),
}

/// One shipped predefined hero as the panel shows it (`cntPredefinedChar`): its level, the
/// names of its first ability's school and specialisation (chunk 2039), and its seven base
/// attributes in [`Stat::SCREEN`] order. The shell maps the panel's pick back to the template
/// by index and starts on the template itself (its sheet, kit and ability slots).
#[derive(Clone, Debug, Default)]
pub struct PredefinedHero {
    pub level: u8,
    pub ability: Option<(String, String)>,
    pub stats: [u16; 7],
}

/// A character saved in `save\CHAR` as far as the list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharEntry {
    /// The hero's name.
    pub name: String,
    /// What the list shows for the save: the part of its file name after the `~`.
    pub label: String,
    pub level: u8,
    /// The seven base attributes in [`Stat::ALL`] order.
    pub stats: [u16; 7],
    /// The school of the first ability slot, when the save has one.
    pub school: Option<u8>,
    /// The specialisation of the second ability slot.
    pub spec: u8,
}

impl CharEntry {
    /// The avatar this character becomes when picked: its name, level, attributes and school.
    pub fn to_choice(&self) -> AvatarChoice {
        let mut choice = AvatarChoice {
            name: self.name.clone(),
            level: self.level.max(1),
            stats: self.stats,
            ..AvatarChoice::default()
        };
        if let Some(archetype) = self.school.and_then(Archetype::from_school) {
            choice.set_archetype(archetype);
            if (1..=archetype.specs()).contains(&self.spec) {
                choice.spec = self.spec;
            }
        }
        choice
    }
}

/// The names of the schools and specialisations (chunk 2039's text ids, resolved).
#[derive(Clone, Debug, Default)]
pub struct AbilityNames {
    names: HashMap<(u8, u8), String>,
    /// Every line of the table, in the table's own order (schools first, then their
    /// specialisations): the character page's fixed row list (the engine builds 17
    /// `btAbility%u` arrows there, 0x009A4610).
    lines: Vec<(u8, u8)>,
}

impl AbilityNames {
    pub fn from_database(db: &Database, language: u8) -> Self {
        let mut names = HashMap::new();
        let mut lines = Vec::new();
        if let Some(table) = db.table(2039) {
            for r in table.iter() {
                let (Some(ability), Some(spec), Some(text)) =
                    (r.u8("Ability"), r.u8("Specialisation"), r.u16("StringID"))
                else {
                    continue;
                };
                if let Some(name) = db.text(text, language) {
                    if names.insert((ability, spec), name).is_none() {
                        lines.push((ability, spec));
                    }
                }
            }
        }
        AbilityNames { names, lines }
    }

    /// The table's lines in table order: the character page's ability rows.
    pub fn lines(&self) -> &[(u8, u8)] {
        &self.lines
    }

    /// The name of school `ability` (specialisation 0) or of one of its specialisations.
    pub fn get(&self, ability: u8, spec: u8) -> String {
        self.names
            .get(&(ability, spec))
            .cloned()
            .unwrap_or_else(|| format!("#{ability}.{spec}"))
    }
}

/// Which half of the screen is up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Create,
    Load,
    /// The engine's `cntPredefinedChar`: pick one of the shipped ready-made heroes
    /// (`figure_template(s)\predefined\pds_01..03.des`: wizard, fighter, archer) instead of
    /// creating one (round 47, item 12).
    Predefined,
}

/// Skins shared by the rebuilds.
struct Art {
    background: Skin,
    frame: Skin,
    left: Skin,
    right: Skin,
    /// The alpha pass of each: a darkening behind the frame.
    frame_shade: Skin,
    left_shade: Skin,
    right_shade: Skin,
    name_field: Skin,
    gold: Arc<ButtonSkins>,
    gold_small: Arc<ButtonSkins>,
    back: Arc<ButtonSkins>,
    accept: Arc<ButtonSkins>,
    female: Arc<ButtonSkins>,
    male: Arc<ButtonSkins>,
    face: Arc<ButtonSkins>,
    body: Arc<ButtonSkins>,
    /// The `navToggle` arrows (`ui_btn_togglearrow_{left,right}_*`, 53 x 40) that step the head
    /// while the Face button is chosen.
    nav_left: Arc<ButtonSkins>,
    nav_right: Arc<ButtonSkins>,
    check_empty: Skin,
    check_on: Skin,
    up: Arc<ButtonSkins>,
    down: Arc<ButtonSkins>,
    bullet_empty: Skin,
    bullet_full: Skin,
    /// The SotP side toggles' two pictures each (`ui_btn_nav_phoenixgem_*`,
    /// `ui_btn_nav_shadowblade_*`: an unpressed/pressed pair, PLAY-01-09); `None` when the
    /// install's art lacks them (the screen then draws no toggle).
    gem: Option<(Skin, Skin)>,
    blade: Option<(Skin, Skin)>,
    /// The predefined panel's three `btChooseChar` buttons 78 x 79 (wizard, fighter, archer):
    /// `ui_btn_pregame_avatar_{wizard,fighter,hybrid}` with their `_active` pick rim. `None`
    /// when the install's art lacks them (the panel then draws text buttons).
    choose: Option<Vec<(Skin, Skin)>>,
}

fn skins(
    loader: &mut AssetLoader,
    normal: &str,
    pressed: &str,
    disabled: &str,
) -> R<Arc<ButtonSkins>> {
    Ok(Arc::new(ButtonSkins {
        normal: Skin::load(loader, normal)?,
        hover: None,
        pressed: Skin::load(loader, pressed)?,
        disabled: Skin::load(loader, disabled)?,
    }))
}

/// The three states of the engine's `<base>_{default,pressed,disabled}` button meshes.
pub(crate) fn trio(loader: &mut AssetLoader, base: &str) -> R<Arc<ButtonSkins>> {
    skins(
        loader,
        &format!("{base}_default"),
        &format!("{base}_pressed"),
        &format!("{base}_disabled"),
    )
}

/// A button kind shown as chosen: the `_pressed` picture in every state.
fn lit(skins: &Arc<ButtonSkins>) -> Arc<ButtonSkins> {
    Arc::new(ButtonSkins {
        normal: skins.pressed.clone(),
        hover: None,
        pressed: skins.pressed.clone(),
        disabled: skins.pressed.clone(),
    })
}

/// The two pictures of the SotP side toggles (an unpressed/pressed pair; the meshes ship no
/// `_disabled`). `None` when either is missing.
fn pair(loader: &mut AssetLoader, base: &str) -> Option<(Skin, Skin)> {
    Some((
        Skin::load(loader, &format!("{base}_default")).ok()?,
        Skin::load(loader, &format!("{base}_pressed")).ok()?,
    ))
}

impl Art {
    fn load(loader: &mut AssetLoader, addons: AddOns) -> R<Art> {
        let background = if addons.addon2 {
            "ui_bgr_pregame_addon2_bg"
        } else if addons.addon1 {
            "ui_bgr_pregame_addon_bg"
        } else {
            "ui_bgr_pregame_landscape_bg"
        };
        let arrow = |loader: &mut AssetLoader, stem: &str| {
            skins(
                loader,
                stem,
                &format!("{stem}_pressed"),
                &format!("{stem}_disabled"),
            )
        };
        Ok(Art {
            background: Skin::load(loader, background)?,
            frame: Skin::load(loader, "ui_bgr_pregame_border")?,
            left: Skin::load(loader, "ui_bgr_pregame_border_left")?,
            right: Skin::load(loader, "ui_bgr_pregame_border_right")?,
            frame_shade: Skin::load(loader, "ui_bgr_pregame_border_transparency")?,
            left_shade: Skin::load(loader, "ui_bgr_pregame_border_left_transparency")?,
            right_shade: Skin::load(loader, "ui_bgr_pregame_border_right_transparency")?,
            name_field: Skin::load(loader, "ui_oth_pregame_name_field")?,
            gold: trio(loader, "ui_btn_standardgold")?,
            gold_small: trio(loader, "ui_btn_standardgold_small")?,
            back: trio(loader, "ui_btn_nav_back")?,
            accept: trio(loader, "ui_btn_nav_accept")?,
            female: trio(loader, "ui_btn_nav_female")?,
            male: trio(loader, "ui_btn_nav_male")?,
            face: trio(loader, "ui_btn_nav_face")?,
            body: trio(loader, "ui_btn_nav_body")?,
            nav_left: trio(loader, "ui_btn_togglearrow_left")?,
            nav_right: trio(loader, "ui_btn_togglearrow_right")?,
            check_empty: Skin::load(loader, "ui_btn_checkbox_empty")?,
            check_on: Skin::load(loader, "ui_btn_checkbox_activated")?,
            up: arrow(loader, "ui_btn_arrowup_gold_small")?,
            down: arrow(loader, "ui_btn_arrowdown_gold_small")?,
            choose: {
                let mut all: Vec<(Skin, Skin)> = Vec::new();
                for kind in ["wizard", "fighter", "hybrid"] {
                    let (Some(normal), Some(active)) = (
                        Skin::load(loader, &format!("ui_btn_pregame_avatar_{kind}_default")).ok(),
                        Skin::load(loader, &format!("ui_btn_pregame_avatar_{kind}_active")).ok(),
                    ) else {
                        all.clear();
                        break;
                    };
                    all.push((normal, active));
                }
                (!all.is_empty()).then_some(all)
            },
            bullet_empty: Skin::load(loader, "ui_btn_minibullet_empty")?,
            bullet_full: Skin::load(loader, "ui_btn_minibullet_activated")?,
            gem: pair(loader, "ui_btn_nav_phoenixgem"),
            blade: pair(loader, "ui_btn_nav_shadowblade"),
        })
    }
}

/// The captions the screen uses, resolved once.
struct Words {
    /// The window title ("CAMPAIGN").
    title: String,
    /// The left panel's heading ("NEW CHARACTER").
    header: String,
    name: String,
    ability: String,
    spec: String,
    stats: String,
    points: String,
    reset: String,
    skip: String,
    selection: String,
    /// "Level" (the saved-character list's rows).
    level: String,
    none_found: String,
    stat_names: Vec<(Stat, String)>,
}

impl Words {
    fn new(strings: &UiStrings) -> Words {
        Words {
            // The original draws the window title and the headings in capitals.
            title: strings.get(0x1979).to_uppercase(),
            header: strings.get(0x1975).to_uppercase(),
            name: strings.get(0x11D8),
            ability: strings.get(0x11C6).to_uppercase(),
            spec: strings.get(0x197D).to_uppercase(),
            stats: strings.get(0x112A).to_uppercase(),
            points: strings.get(0x1146),
            reset: strings.get(0x116C).to_uppercase(),
            skip: strings.get(0x19DF),
            selection: strings.get(0x197C),
            level: strings.get(0x1CC3),
            none_found: strings.get(0x1CC2),
            stat_names: Stat::SCREEN
                .into_iter()
                .map(|s| (s, strings.get(s.caption_id())))
                .collect(),
        }
    }

    fn stat(&self, stat: Stat) -> &str {
        self.stat_names
            .iter()
            .find(|(s, _)| *s == stat)
            .map_or("", |(_, n)| n.as_str())
    }
}

/// The extended hints (chunk 2059) the screen's controls carry (`0x00A03C60`'s screen, read from
/// the Init `0x009FAE50` and the ability fill `0x00A086F0`/`0x00A08840`): the header line over the
/// body, as `statistics::hint_text` builds it. The ability rows' hints are not fixed - they are
/// built per school and specialisation by [`CharCreate::ability_hint`].
struct Tips {
    body: String,
    face: String,
    female: String,
    male: String,
    reset: String,
    back: String,
    accept: String,
    nav: String,
    skip: String,
    gem: String,
    blade: String,
    /// The seven attribute rows, in [`Stat::SCREEN`] order.
    stats: [String; 7],
}

impl Tips {
    fn new(strings: &UiStrings) -> Tips {
        let tip = |id: u16| {
            strings
                .ext_tooltip(id)
                .map(|(header, body)| hint_text(header, body))
                .unwrap_or_default()
        };
        Tips {
            body: tip(TIP_BODY),
            face: tip(TIP_FACE),
            female: tip(TIP_FEMALE),
            male: tip(TIP_MALE),
            reset: tip(TIP_RESET),
            back: tip(TIP_BACK),
            accept: tip(TIP_ACCEPT),
            nav: tip(TIP_NAV),
            skip: tip(TIP_SKIP),
            gem: tip(TIP_GEM),
            blade: tip(TIP_BLADE),
            stats: TIP_STATS.map(tip),
        }
    }
}

/// The chunk-2059 body of every named ability line (the school/spec checkboxes' descriptions,
/// `0x00A03C60`'s screen: `0x009CF420` looks the row up through `tipdata::window::ability`).
/// The bodies are withheld while `ExtendedTooltips` is off, as every extended tooltip is.
fn ability_descriptions(strings: &UiStrings) -> HashMap<(u8, u8), String> {
    let mut out = HashMap::new();
    for school in 1u8..=7 {
        for spec in 0u8..=4 {
            let Some(id) = tipdata::window::ability(school, spec) else {
                continue;
            };
            let Some((_, body)) = strings.ext_tooltip(id) else {
                continue;
            };
            if !body.is_empty() {
                out.insert((school, spec), body.to_string());
            }
        }
    }
    out
}

/// The creation screen: its state, and the widget tree drawn from it.
pub struct CharCreate {
    art: Art,
    words: Words,
    abilities: AbilityNames,
    choice: AvatarChoice,
    entries: Vec<CharEntry>,
    mode: Mode,
    selected: Option<usize>,
    page: usize,
    stat_cap: u16,
    /// The widget tree and its kept picture (UI-TREE-14): [`CharCreate::rebuild`] builds the
    /// flat widget list from the state and the tree follows it through its setters, so a stat
    /// raised or a letter typed repaints only the nodes whose pixels change.
    kept: Kept<CharAction>,
    /// The flat screen the tree last followed (the builder's output; no pointer events reach it).
    flat: Screen<CharAction>,
    pointer: (i32, i32),
    next_tag: u32,
    /// The name is still the default: the next typed character replaces it.
    fresh_name: bool,
    /// The "Skip Prologue" check box.
    skip_prologue: bool,
    /// Which campaign's pre-load screen this is (PLAY-01-01): the slot decides the Skip box and
    /// the SotP side toggles.
    campaign: Campaign,
    /// The side the SotP toggles hold (`Side::PhoenixGem` until a blade click).
    side: Side,
    /// The screen is the free game's hero step (UI-01-66): its title is "Free game mode"
    /// and there is no Skip Prologue box.
    free_game: bool,
    /// The shipped predefined heroes the predefined panel shows (`cntPredefinedChar`), in the
    /// engine's order (wizard, fighter, archer).
    predefined: Vec<PredefinedHero>,
    /// Which of them the panel's buttons picked.
    predefined_choice: usize,
    /// Offsets computed from the text widths of the fonts the screen is drawn with.
    fit: Fit,
    /// The controls' extended hints (chunk 2059), resolved once.
    tips: Tips,
    /// The ability descriptions (chunk 2059 bodies), by the ability table's `(ability, spec)`:
    /// the second half of a skill row's hint, built by [`CharCreate::ability_hint`].
    ability_desc: HashMap<(u8, u8), String>,
    /// The text in `<>HintExtPreLoad`, the screen's hint bar: the extended tooltip of the control
    /// under the pointer, empty while none is hovered.
    hover_hint: String,
    /// The Face button is chosen (the Body/Face pair is a radio group, Body first): the preview
    /// shows the face close up and the `navToggle` arrows step the head. With Body chosen the
    /// whole figure shows and the arrows are off (PLAY-01-20).
    face_mode: bool,
    /// The head each sex keeps (`+0x4CC` male, `+0x4D0` female): a sex click puts the stored
    /// head of that sex on the hero.
    sex_heads: [u16; 2],
}

/// Layout numbers that depend on the width of text (see [`CharCreate::fit`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fit {
    /// Canvas x of the points caption, relative to the stats heading.
    points_dx: i32,
    /// Canvas distance from the points caption to its number.
    number_dx: i32,
    /// Canvas width of the word "Name".
    name_width: i32,
    /// Canvas width of one digit.
    digit_width: i32,
}

impl Default for Fit {
    fn default() -> Self {
        Fit {
            points_dx: POINTS_DX,
            number_dx: POINTS_NUMBER_DX,
            name_width: NAME_WIDTH,
            digit_width: 5,
        }
    }
}

impl CharCreate {
    /// Build the screen over the install's art. `stat_cap` is the level-1 `BaseStatMax`;
    /// `entries` are the saved characters (empty when there are none); `campaign` is the slot
    /// whose pre-load screen this is (PLAY-01-01).
    pub fn new(
        loader: &mut AssetLoader,
        strings: &UiStrings,
        abilities: AbilityNames,
        addons: AddOns,
        stat_cap: u16,
        entries: Vec<CharEntry>,
        campaign: Campaign,
    ) -> R<CharCreate> {
        let mut me = CharCreate {
            art: Art::load(loader, addons)?,
            words: Words::new(strings),
            abilities,
            choice: AvatarChoice::engine_start(),
            entries,
            mode: Mode::Create,
            selected: None,
            page: 0,
            stat_cap: stat_cap.max(BASE_STAT),
            kept: Kept::new(Tree::new(SCREEN_NAME)),
            flat: Screen::new(SCREEN_NAME),
            pointer: (-1, -1),
            next_tag: 0,
            fresh_name: true,
            skip_prologue: false,
            campaign,
            side: Side::default(),
            free_game: false,
            predefined: Vec::new(),
            predefined_choice: 0,
            fit: Fit::default(),
            tips: Tips::new(strings),
            ability_desc: ability_descriptions(strings),
            hover_hint: String::new(),
            face_mode: false,
            sex_heads: [1, 1],
        };
        me.rebuild();
        Ok(me)
    }

    /// Make this the free game's hero step: the window title is the free game's (string
    /// `0x1BC0`, which the pre-load screen's Init picks for the free-game mode) and the slot-0
    /// Skip Prologue box is not drawn.
    pub fn set_free_game(&mut self, strings: &UiStrings) {
        self.free_game = true;
        self.words.title = strings.get(0x1BC0).to_uppercase();
        self.rebuild();
    }

    /// The flat widget list the tree follows (what the captures and the widget inventories
    /// read); the game draws and hits through [`CharCreate::tree`].
    pub fn screen(&self) -> &Screen<CharAction> {
        &self.flat
    }

    /// The widget tree.
    pub fn tree(&self) -> &Tree<CharAction> {
        self.kept.tree()
    }

    /// The window-sized picture: the kept one with the damaged parts repainted. The layout that
    /// depends on the width of text is fitted to `fonts` first ([`CharCreate::fit`]).
    pub fn image(&mut self, fonts: &FontSet, view: Viewport) -> R<Arc<Frame>> {
        self.fit(fonts, view.width);
        self.kept.image(fonts, view)
    }

    /// The screen (and its kept picture) moved to another thread's fonts: measure the nodes with
    /// `fonts` without dropping the picture, which stays valid for `view`.
    pub fn adopt(&mut self, fonts: &FontSet, view: Viewport) {
        self.fit(fonts, view.width);
        self.kept.adopt(fonts, view);
    }

    /// What the last [`CharCreate::image`] did.
    pub fn last_painted(&self) -> Option<Painted> {
        self.kept.last_painted()
    }

    pub fn choice(&self) -> &AvatarChoice {
        &self.choice
    }

    /// The state of the "Skip Prologue" check box (UI-01-41): unchecked starts the tutorial.
    pub fn skip_prologue(&self) -> bool {
        self.skip_prologue
    }

    /// The SotP side the toggles hold (PLAY-01-09): the template family, the start map and the
    /// granted item follow it.
    pub fn side(&self) -> Side {
        self.side
    }

    /// Measure the texts the layout follows (the stats heading, the points caption, "Name") in
    /// `fonts`, for a window `width` pixels wide, and rebuild when the numbers moved. Returns
    /// whether the screen changed.
    pub fn fit(&mut self, fonts: &FontSet, width: u32) -> bool {
        let Some(face) = fonts.get(LABEL_FONT) else {
            return false;
        };
        let scale = (width.max(1) as f32 / CANVAS_WIDTH as f32).max(0.01);
        let canvas = |text: &str| (face.text_width(text) as f32 / scale).round() as i32;
        let caption = format!("({}: ", self.words.points);
        let fit = Fit {
            points_dx: canvas(&self.words.stats) + POINTS_GAP,
            number_dx: canvas(&caption),
            name_width: canvas(&self.words.name),
            digit_width: canvas("0"),
        };
        if fit == self.fit {
            return false;
        }
        self.fit = fit;
        self.rebuild();
        true
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The predefined hero the panel has picked (an index into the list given to
    /// [`CharCreate::set_predefined`]): the hero the 3-D preview shows in [`Mode::Predefined`].
    pub fn predefined_choice(&self) -> usize {
        self.predefined_choice
    }

    /// Open the screen on the predefined-hero panel with these heroes (round 47, item 12).
    pub fn set_predefined(&mut self, heroes: Vec<PredefinedHero>) {
        self.predefined = heroes;
        self.predefined_choice = 0;
        self.mode = Mode::Predefined;
        self.rebuild();
    }

    /// The index of the picked saved character.
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn entries(&self) -> &[CharEntry] {
        &self.entries
    }

    /// The text in `<>HintExtPreLoad` now: the extended tooltip of the control under the pointer,
    /// empty while none is hovered (UI-01-21).
    pub fn hover_hint(&self) -> &str {
        &self.hover_hint
    }

    /// The hint of a school (`spec` 0) or a specialisation row: the ability's name (with its
    /// school for a specialisation) over its description - the text `0x00A03C60`'s fill builds
    /// through `0x009CF420` (a `%s - %s` head for a specialisation, else the name alone).
    fn ability_hint(&self, school: u8, spec: u8) -> String {
        let name = self.abilities.get(school, spec);
        let head = if spec == 0 {
            name
        } else {
            format!("{} - {name}", self.abilities.get(school, 0))
        };
        match self.ability_desc.get(&(school, spec)) {
            Some(desc) if !desc.is_empty() => format!("{head}\n{desc}"),
            _ => head,
        }
    }

    // ----- input ---------------------------------------------------------------------------

    pub fn pointer_move(&mut self, x: i32, y: i32) {
        self.pointer = (x, y);
        self.kept.pointer(x, y, None);
        self.refresh_hint();
    }

    pub fn pointer_down(&mut self, x: i32, y: i32) {
        self.pointer = (x, y);
        self.kept.pointer(x, y, Some(true));
    }

    /// The primary button went up: run the clicked button, if any.
    pub fn pointer_up(&mut self, x: i32, y: i32) -> Option<CharOutcome> {
        self.pointer = (x, y);
        let action = self.kept.pointer(x, y, Some(false))?;
        self.act(action)
    }

    /// Put the hovered control's extended tooltip into `<>HintExtPreLoad`, clearing the bar when
    /// the pointer leaves every control (UI-01-21). Only a change of the hovered control rebuilds
    /// (a mouse move over the same control must not).
    fn refresh_hint(&mut self) {
        let tip = self
            .kept
            .tree()
            .hover_tip()
            .map(str::to_string)
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_default();
        if tip == self.hover_hint {
            return;
        }
        self.hover_hint = tip;
        self.rebuild();
    }

    /// A character typed into the name field. The field is the screen's one `edName` control
    /// (UI-01-21), so it takes text on the create panel and on the predefined panel alike
    /// (bowfix F1: a predefined hero's name could not be typed).
    /// The first character typed replaces the default name.
    pub fn text(&mut self, c: char) {
        if self.name_editable()
            && !c.is_control()
            && !matches!(
                c,
                '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '~'
            )
        {
            if self.fresh_name {
                self.fresh_name = false;
                self.choice.name.clear();
            }
            if self.choice.name.chars().count() < MAX_NAME {
                self.choice.name.push(c);
            }
            self.rebuild();
        }
    }

    /// Whether the name field takes input now: the create and the predefined panels edit the
    /// same control; the save list does not.
    fn name_editable(&self) -> bool {
        matches!(self.mode, Mode::Create | Mode::Predefined)
    }

    pub fn backspace(&mut self) {
        if !self.name_editable() {
            return;
        }
        if self.fresh_name {
            self.fresh_name = false;
            self.choice.name.clear();
            self.rebuild();
        } else if self.choice.name.pop().is_some() {
            self.rebuild();
        }
    }

    /// Enter accepts, like the Accept button.
    pub fn enter(&mut self) -> Option<CharOutcome> {
        self.act(CharAction::Accept)
    }

    /// Whether the Face button is the chosen one of the Body/Face pair: the preview then shows
    /// the face close up (the original's flag at the display `+0x2C4`, PLAY-01-20).
    pub fn face_mode(&self) -> bool {
        self.face_mode
    }

    /// A sex click: remember the head of the sex left, take the head the other sex kept.
    fn set_sex(&mut self, female: bool) {
        if self.choice.female == female {
            return;
        }
        let (old, new) = (usize::from(self.choice.female), usize::from(female));
        if let Some(slot) = self.sex_heads.get_mut(old) {
            *slot = self.choice.head;
        }
        self.choice.female = female;
        if let Some(head) = self.sex_heads.get(new) {
            self.choice.head = *head;
        }
    }

    /// Run an action (a click, or a test).
    pub fn act(&mut self, action: CharAction) -> Option<CharOutcome> {
        let mut outcome = None;
        match action {
            CharAction::Archetype(a) => self.choice.set_archetype(a),
            CharAction::Spec(n) => self.choice.spec = n,
            CharAction::StatDown(s) => {
                self.choice.adjust(s, false, self.stat_cap);
            }
            CharAction::StatUp(s) => {
                self.choice.adjust(s, true, self.stat_cap);
            }
            // The attribute row's hover target carries only its tooltip.
            CharAction::StatHint(_) => {}
            CharAction::ResetStats => self.choice.reset_stats(),
            CharAction::Body => self.face_mode = false,
            CharAction::Face => self.face_mode = true,
            CharAction::ToggleSkipPrologue => self.skip_prologue = !self.skip_prologue,
            CharAction::Female => self.set_sex(true),
            CharAction::Male => self.set_sex(false),
            // The arrows exist only while Face is chosen (the navigator is off otherwise).
            CharAction::HeadPrev if self.face_mode => self.choice.cycle_head(false),
            CharAction::HeadNext if self.face_mode => self.choice.cycle_head(true),
            CharAction::HeadPrev | CharAction::HeadNext => {}
            CharAction::SideGem => self.side = Side::PhoenixGem,
            CharAction::SideShadow => self.side = Side::ShadowBlade,
            CharAction::ToggleMode => {
                self.mode = match self.mode {
                    Mode::Create => Mode::Load,
                    Mode::Load | Mode::Predefined => Mode::Create,
                };
            }
            CharAction::Pick(row) => {
                let index = self.page * LIST_ROWS + usize::from(row);
                if index < self.entries.len() {
                    self.selected = Some(index);
                }
            }
            CharAction::PickPredefined(i) => {
                if i < self.predefined.len() {
                    self.predefined_choice = i;
                }
            }
            CharAction::PageUp => self.page = self.page.saturating_sub(1),
            CharAction::PageDown => {
                if (self.page + 1) * LIST_ROWS < self.entries.len() {
                    self.page += 1;
                }
            }
            CharAction::Back => outcome = Some(CharOutcome::Back),
            CharAction::Accept => match self.mode {
                Mode::Create => {
                    if !self.choice.name.trim().is_empty() && self.choice.points_left() == 0 {
                        let mut choice = self.choice.clone();
                        choice.name = choice.name.trim().to_string();
                        outcome = Some(CharOutcome::Start(choice));
                    }
                }
                Mode::Load => {
                    if let Some(entry) = self
                        .selected
                        .and_then(|i| self.entries.get(i))
                        .filter(|e| !e.name.trim().is_empty())
                    {
                        outcome = Some(CharOutcome::Start(entry.to_choice()));
                    }
                }
                Mode::Predefined => {
                    if !self.predefined.is_empty() {
                        outcome = Some(CharOutcome::StartPredefined(self.predefined_choice));
                    }
                }
            },
        }
        self.rebuild();
        self.refresh_hint();
        outcome
    }

    // ----- building ------------------------------------------------------------------------

    fn tag(&mut self) -> u32 {
        self.next_tag += 1;
        self.next_tag
    }

    fn add_image(
        &self,
        widgets: &mut Vec<Widget<CharAction>>,
        name: &str,
        at: (i32, i32),
        skin: &Skin,
    ) {
        let (w, h) = skin.size();
        widgets.push(Widget::Image(Image {
            name: name.to_string(),
            rect: Rect::new(at.0, at.1, w, h),
            skin: skin.clone(),
        }));
    }

    fn label(
        widgets: &mut Vec<Widget<CharAction>>,
        name: &str,
        rect: Rect,
        text: impl Into<String>,
        align: Align,
        colour: [u8; 3],
    ) {
        widgets.push(Widget::Label(Label {
            name: name.to_string(),
            rect,
            text: text.into(),
            font: LABEL_FONT,
            align,
            colour,
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn button(
        &mut self,
        widgets: &mut Vec<Widget<CharAction>>,
        name: &str,
        rect: Rect,
        skins: &Arc<ButtonSkins>,
        caption: impl Into<String>,
        action: CharAction,
        enabled: bool,
    ) {
        let tag = self.tag();
        widgets.push(Widget::Button(Button {
            name: name.to_string(),
            rect,
            skins: Arc::clone(skins),
            caption: caption.into(),
            font: BUTTON_FONT,
            colour: WHITE,
            action,
            tag,
            enabled,
            hint: None,
        }));
    }

    /// [`CharCreate::button`] with the control's extended hint (`<>HintExtPreLoad`'s text): the
    /// engine's Init and its ability fill set `SetExtTooltip` on these controls (`0x00A03C60`'s
    /// screen). An empty `hint` leaves the button without one.
    #[allow(clippy::too_many_arguments)]
    fn button_hint(
        &mut self,
        widgets: &mut Vec<Widget<CharAction>>,
        name: &str,
        rect: Rect,
        skins: &Arc<ButtonSkins>,
        caption: impl Into<String>,
        action: CharAction,
        enabled: bool,
        hint: &str,
    ) {
        self.button(widgets, name, rect, skins, caption, action, enabled);
        if let Some(Widget::Button(b)) = widgets.last_mut() {
            if !hint.trim().is_empty() {
                b.hint = Some(hint.to_string());
            }
        }
    }

    /// Follow the state: the flat screen built from it goes into the tree through the setters,
    /// the pointer where it was.
    fn rebuild(&mut self) {
        let screen = self.legacy_screen();
        self.kept.tree_mut().sync_from_screen(&screen);
        self.flat = screen;
    }

    /// The flat screen of the state, one widget per control, the pointer where it was: what the
    /// tree follows, and the reference of the proofs (UI-TREE-06).
    pub fn legacy_screen(&mut self) -> Screen<CharAction> {
        self.next_tag = 0;
        let mut w: Vec<Widget<CharAction>> = Vec::new();
        let art_bg = self.art.background.clone();
        let (frame, left, right) = (
            self.art.frame.clone(),
            self.art.left.clone(),
            self.art.right.clone(),
        );
        let (frame_shade, left_shade, right_shade) = (
            self.art.frame_shade.clone(),
            self.art.left_shade.clone(),
            self.art.right_shade.clone(),
        );
        self.add_image(&mut w, "imgFrame", (11, 6), &frame);
        self.add_image(
            &mut w,
            "imgBackgroundChar",
            (LEFT.x + PANEL_SHIFT.0, LEFT.y + PANEL_SHIFT.1),
            &left,
        );
        self.add_image(
            &mut w,
            "imgBackgroundRight",
            (RIGHT_PANEL_X + PANEL_SHIFT.0, RIGHT.y + PANEL_SHIFT.1),
            &right,
        );
        match self.mode {
            Mode::Create => {
                self.build_left(&mut w);
                self.build_right(&mut w);
            }
            Mode::Load => self.build_load(&mut w),
            Mode::Predefined => {
                self.build_left(&mut w);
                self.build_predefined_panel(&mut w);
            }
        }
        self.build_nav(&mut w);
        // `<>HintExtPreLoad`: the screen's hint bar, drawn last (on top of every control). It
        // shows the hovered control's extended tooltip and is hidden while none is hovered.
        Self::label(
            &mut w,
            HINT_BAR,
            HINT_RECT,
            self.hover_hint.clone(),
            Align::Left,
            GOLD,
        );
        let mut screen = Screen::new(SCREEN_NAME);
        screen.push(Widget::Image(Image {
            name: "Background".into(),
            rect: Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
            skin: art_bg,
        }));
        // The alpha pass of the window and the two panels (draft opacity: SFSF's 0.5).
        for (name, at, skin) in [
            ("imgFrameShade", (11, 6), frame_shade),
            (
                "imgShadeChar",
                (LEFT.x + PANEL_SHIFT.0, LEFT.y + PANEL_SHIFT.1),
                left_shade,
            ),
            (
                "imgShadeRight",
                (RIGHT_PANEL_X + PANEL_SHIFT.0, RIGHT.y + PANEL_SHIFT.1),
                right_shade,
            ),
        ] {
            let (width, height) = skin.size();
            screen.push_veil(
                Image {
                    name: name.to_string(),
                    rect: Rect::new(at.0, at.1, width, height),
                    skin,
                },
                SHADE_OPACITY,
            );
        }
        for widget in w {
            screen.push(widget);
        }
        screen.set_hidden_where(|n| n == HINT_BAR, self.hover_hint.trim().is_empty());
        screen.pointer_move(self.pointer.0, self.pointer.1);
        screen
    }

    /// The predefined-hero panel (`cntPredefinedChar`, round 47 item 12): the three shipped
    /// heroes as 78 x 79 buttons over the right container, the picked one's level, ability,
    /// specialisation and stats under them. The panel's labels sit at the spec's places
    /// (UI-01-254: the headers at x = 59, the labels at x = 67, the values at x = 186 of the
    /// container); the buttons' places are draft (the engine's are not read).
    fn build_predefined_panel(&mut self, w: &mut Vec<Widget<CharAction>>) {
        let choose = match self
            .art
            .choose
            .as_ref()
            .filter(|_| !self.predefined.is_empty())
        {
            Some(choose) => choose.clone(),
            None => return,
        };
        for (i, (normal, active)) in choose.iter().enumerate() {
            let x = RIGHT.x + 59 + i32::try_from(i * 88).unwrap_or(0);
            let y = RIGHT.y + 90;
            // The picked hero shows its `_active` picture (S-006); the others the default.
            let shown = if i == self.predefined_choice {
                active
            } else {
                normal
            };
            let skins = Arc::new(ButtonSkins {
                normal: shown.clone(),
                hover: None,
                pressed: active.clone(),
                disabled: shown.clone(),
            });
            self.button(
                w,
                &format!("btChooseChar{i}"),
                Rect::new(x, y, 78, 79),
                &skins,
                "",
                CharAction::PickPredefined(i),
                true,
            );
        }
        // The picked hero's sheet: the level under the buttons, then the three Sel headings
        // with their rows (the spec's x = 59 / 67 / 186 of the container).
        let picked = self
            .predefined
            .get(self.predefined_choice)
            .cloned()
            .unwrap_or_default();
        Self::label(
            w,
            "lbSelLevel",
            Rect::new(RIGHT.x + 59, RIGHT.y + 176, 200, 16),
            format!("{} {}", self.words.level, picked.level),
            Align::Left,
            WHITE,
        );
        let Some((school, spec)) = &picked.ability else {
            return;
        };
        Self::right_header(w, "lbHeaderSelAbility", 224, &self.words.ability);
        Self::label(
            w,
            "lbSelAbility",
            Rect::new(RIGHT.x + 67, RIGHT.y + 240, 240, 16),
            school.clone(),
            Align::Left,
            LIST_GREY,
        );
        Self::right_header(w, "lbHeaderSelSpec", 268, &self.words.spec);
        Self::label(
            w,
            "lbSelSpec",
            Rect::new(RIGHT.x + 67, RIGHT.y + 284, 240, 16),
            spec.clone(),
            Align::Left,
            LIST_GREY,
        );
        Self::right_header(w, "lbHeaderSelStat", 312, &self.words.stats);
        for (i, (stat, name)) in self.words.stat_names.iter().enumerate() {
            let y = RIGHT.y + 328 + LIST_PITCH * i32::try_from(i).unwrap_or(0);
            Self::label(
                w,
                &format!("lbSelStat{i}"),
                Rect::new(RIGHT.x + 67, y, 119, 16),
                name.clone(),
                Align::Left,
                LIST_GREY,
            );
            let value = picked.stats.get(i).copied().unwrap_or(0);
            Self::label(
                w,
                &format!("lbSelStatValue{i}"),
                Rect::new(RIGHT.x + 186, y, 60, 16),
                value.to_string(),
                Align::Left,
                WHITE,
            );
            let _ = stat;
        }
    }

    fn heading(
        &self,
        w: &mut Vec<Widget<CharAction>>,
        name: &str,
        panel: Rect,
        y: i32,
        text: &str,
    ) {
        Self::label(
            w,
            name,
            Rect::new(panel.x, y, panel.w, 24),
            text,
            Align::Centre,
            GOLD,
        );
    }

    fn build_left(&mut self, w: &mut Vec<Widget<CharAction>>) {
        // The window title at the top of the frame (the original's "CAMPAIGN"), and lbHeaderChar:
        // centred on the panel (x = 280).
        Self::label(
            w,
            "lbTitle",
            Rect::new(0, 9, CANVAS_WIDTH, 24),
            self.words.title.clone(),
            Align::Centre,
            GOLD,
        );
        Self::label(
            w,
            "lbHeaderChar",
            Rect::new(LEFT.x + PANEL_SHIFT.0, 66, LEFT.w, 24),
            self.words.header.clone(),
            Align::Centre,
            GOLD,
        );
        let field = self.art.name_field.clone();
        self.add_image(w, "imgNameChar", (NAME_FIELD.x, NAME_FIELD.y), &field);
        // lbEditName: the word "Name" ends where the field begins (draft x: the engine's label
        // is right of 112 for the English caption).
        let line_y = NAME_FIELD.y + 8;
        Self::label(
            w,
            "lbNameChar",
            Rect::new(NAME_RIGHT - self.fit.name_width, line_y, 60, 20),
            self.words.name.clone(),
            Align::Left,
            GOLD,
        );
        // edName: left aligned in the field (the engine's x = 148, plus the shift), with a text cursor.
        let caret = if self.choice.name.chars().count() < MAX_NAME {
            "|"
        } else {
            ""
        };
        Self::label(
            w,
            "edName",
            Rect::new(160, line_y, NAME_FIELD.w - 20, 20),
            format!("{}{}", self.choice.name, caret),
            Align::Left,
            WHITE,
        );

        let (female, male, face, body) = (
            Arc::clone(&self.art.female),
            Arc::clone(&self.art.male),
            Arc::clone(&self.art.face),
            Arc::clone(&self.art.body),
        );
        let female_on = self.choice.female;
        // The chosen sex shows the lit `_pressed` picture (S-002: the original's selected button
        // is the bright-rimmed one, the other stays green); both stay clickable.
        let (female, male) = if female_on {
            (lit(&female), male)
        } else {
            (female, lit(&male))
        };
        // Body and Face are one radio group, Body chosen at the start (0x009FAE50 registers both in
        // group 1 and checks Body); the chosen one shows its lit picture, like the sexes.
        let (body, face) = if self.face_mode {
            (body, lit(&face))
        } else {
            (lit(&body), face)
        };
        let (tip_body, tip_face, tip_female, tip_male, tip_nav) = (
            self.tips.body.clone(),
            self.tips.face.clone(),
            self.tips.female.clone(),
            self.tips.male.clone(),
            self.tips.nav.clone(),
        );
        self.button_hint(
            w,
            "btBodyChar",
            Rect::new(BODY_X, ROUND_Y, 57, 50),
            &body,
            "",
            CharAction::Body,
            true,
            &tip_body,
        );
        self.button_hint(
            w,
            "btFaceChar",
            Rect::new(FACE_X, ROUND_Y, 57, 50),
            &face,
            "",
            CharAction::Face,
            true,
            &tip_face,
        );
        // `navToggle`: with Face chosen its arrows step the head; with Body chosen the navigator
        // is off and not drawn (the original's screen shows none beside the whole figure).
        if self.face_mode {
            let (left, right) = (
                Arc::clone(&self.art.nav_left),
                Arc::clone(&self.art.nav_right),
            );
            self.button_hint(
                w,
                "navToggleLeft",
                Rect::new(NAV_TOGGLE_X, NAV_TOGGLE_Y, 53, 40),
                &left,
                "",
                CharAction::HeadPrev,
                true,
                &tip_nav,
            );
            self.button_hint(
                w,
                "navToggleRight",
                Rect::new(NAV_TOGGLE_X + 226, NAV_TOGGLE_Y, 53, 40),
                &right,
                "",
                CharAction::HeadNext,
                true,
                &tip_nav,
            );
        }
        self.button_hint(
            w,
            "btFemale",
            Rect::new(FEMALE_X, ROUND_Y, 57, 50),
            &female,
            "",
            CharAction::Female,
            true,
            &tip_female,
        );
        self.button_hint(
            w,
            "btMale",
            Rect::new(MALE_X, ROUND_Y, 57, 50),
            &male,
            "",
            CharAction::Male,
            true,
            &tip_male,
        );

        // chkSkipPrologue: the box, its caption, and one click target over both. It is the
        // slot-0 screen's control: the engine's skip getter returns "skip" for the addon slots
        // regardless of the box (PLAY-01-06), so they draw none.
        if self.campaign == Campaign::OrderOfDawn && !self.free_game {
            let box_skin = if self.skip_prologue {
                self.art.check_on.clone()
            } else {
                self.art.check_empty.clone()
            };
            let (bw, bh) = box_skin.size();
            let caption_x = SKIP_BOX.0 + bw as i32 + 3;
            self.add_image(w, "imgSkipPrologue", SKIP_BOX, &box_skin);
            Self::label(
                w,
                "lbSkipPrologue",
                Rect::new(caption_x, SKIP_BOX.1 - 2, 200, bh.max(16)),
                self.words.skip.clone(),
                Align::Left,
                WHITE,
            );
            let empty = Arc::new(ButtonSkins {
                normal: Skin::default(),
                hover: None,
                pressed: Skin::default(),
                disabled: Skin::default(),
            });
            let skip_tip = self.tips.skip.clone();
            self.button_hint(
                w,
                "chkSkipPrologue",
                Rect::new(SKIP_BOX.0, SKIP_BOX.1 - 2, 160, bh.max(16) + 4),
                &empty,
                "",
                CharAction::ToggleSkipPrologue,
                true,
                &skip_tip,
            );
        }

        // btPhoenixGem / btShadowBlade (UI-01-21): the SotP side toggles, at the engine's
        // rectangles with the panel's measured shift. The art is an unpressed/pressed pair
        // (PLAY-01-09): the chosen side shows its pressed picture.
        if self.campaign == Campaign::ShadowOfThePhoenix {
            // The skins come out of `self.art` first: the buttons below take the screen.
            let skins = match (self.art.gem.as_ref(), self.art.blade.as_ref()) {
                (Some((off, on)), Some((b_off, b_on))) => {
                    Some((off.clone(), on.clone(), b_off.clone(), b_on.clone()))
                }
                _ => None,
            };
            if let Some((gem_off, gem_on, blade_off, blade_on)) = skins {
                let gem_chosen = self.side == Side::PhoenixGem;
                let gem_skins = Arc::new(ButtonSkins {
                    normal: if gem_chosen {
                        gem_on.clone()
                    } else {
                        gem_off.clone()
                    },
                    hover: None,
                    pressed: gem_on,
                    disabled: gem_off,
                });
                let gem_tip = self.tips.gem.clone();
                self.button_hint(
                    w,
                    "btPhoenixGem",
                    Rect::new(GEM_X, SIDE_Y, 57, 50),
                    &gem_skins,
                    "",
                    CharAction::SideGem,
                    true,
                    &gem_tip,
                );
                let blade_skins = Arc::new(ButtonSkins {
                    normal: if gem_chosen {
                        blade_off.clone()
                    } else {
                        blade_on.clone()
                    },
                    hover: None,
                    pressed: blade_on,
                    disabled: blade_off,
                });
                let blade_tip = self.tips.blade.clone();
                self.button_hint(
                    w,
                    "btShadowBlade",
                    Rect::new(BLADE_X, SIDE_Y, 57, 50),
                    &blade_skins,
                    "",
                    CharAction::SideShadow,
                    true,
                    &blade_tip,
                );
            }
        }
    }

    /// A header of the right panel: left edge at x = 60, y given, relative to `cntCreateChar`.
    fn right_header(w: &mut Vec<Widget<CharAction>>, name: &str, y: i32, text: &str) {
        Self::label(
            w,
            name,
            Rect::new(RIGHT.x + HEADER_X, RIGHT.y + y, 200, 16),
            text,
            Align::Left,
            GOLD,
        );
    }

    /// A row of the mini-bullet lists: the bullet (`cbAbility%u`, `cbSpecial%u`), its text, and
    /// the whole row as the click target. `hint` is the row's extended tooltip (the ability's
    /// name and description, `0x009CF420`), shown in `<>HintExtPreLoad` on hover.
    #[allow(clippy::too_many_arguments)]
    fn bullet_row(
        &mut self,
        w: &mut Vec<Widget<CharAction>>,
        name: &str,
        button: &str,
        y: i32,
        on: bool,
        text: String,
        action: CharAction,
        hint: String,
    ) {
        let skin = if on {
            self.art.bullet_full.clone()
        } else {
            self.art.bullet_empty.clone()
        };
        self.add_image(w, &format!("img{name}"), (RIGHT.x + BULLET_X, y), &skin);
        Self::label(
            w,
            &format!("lb{name}"),
            Rect::new(RIGHT.x + BULLET_X + 16, y, 240, 16),
            text,
            Align::Left,
            if on { GREEN } else { LIST_GREY },
        );
        // An invisible click target: a button whose skins draw nothing.
        let empty = Arc::new(ButtonSkins {
            normal: Skin::default(),
            hover: None,
            pressed: Skin::default(),
            disabled: Skin::default(),
        });
        self.button_hint(
            w,
            button,
            Rect::new(RIGHT.x + BULLET_X, y, 260, LIST_PITCH as u32),
            &empty,
            "",
            action,
            true,
            &hint,
        );
    }

    fn build_right(&mut self, w: &mut Vec<Widget<CharAction>>) {
        let ability = self.words.ability.clone();
        Self::right_header(w, "lbHeaderAbility", ABILITY_HEADER_Y, &ability);
        // The list is in ability-id order (the engine's index + 1 is the school id).
        let mut by_id = Archetype::ALL;
        by_id.sort_by_key(|a| a.school());
        for (i, a) in by_id.into_iter().enumerate() {
            let y = RIGHT.y + ABILITY_Y0 + LIST_PITCH * i as i32;
            let on = a == self.choice.archetype;
            let text = self.abilities.get(a.school(), 0);
            let hint = self.ability_hint(a.school(), 0);
            self.bullet_row(
                w,
                &format!("Ability{}", a.school()),
                &format!("btArchetype{}", a.school()),
                y,
                on,
                text,
                CharAction::Archetype(a),
                hint,
            );
        }

        let spec = self.words.spec.clone();
        Self::right_header(w, "lbHeaderSpecial", SPEC_HEADER_Y, &spec);
        let school = self.choice.archetype.school();
        for n in 1..=self.choice.archetype.specs() {
            let y = RIGHT.y + SPEC_Y0 + LIST_PITCH * i32::from(n - 1);
            let on = n == self.choice.spec;
            let text = self.abilities.get(school, n);
            let hint = self.ability_hint(school, n);
            self.bullet_row(
                w,
                &format!("Special{n}"),
                &format!("btSpec{n}"),
                y,
                on,
                text,
                CharAction::Spec(n),
                hint,
            );
        }

        let stats = self.words.stats.clone();
        Self::right_header(w, "lbHeaderStats", STATS_HEADER_Y, &stats);
        // lbPointsLeft: "(Points: n)" after the header (its x is computed from the header's
        // width in the engine; draft).
        // The number is drawn green, so the caption, the number and the bracket are three
        // labels (the number's width is 5 px a digit at the screen's font).
        let left = self.choice.points_left().to_string();
        let y = RIGHT.y + STATS_HEADER_Y;
        let caption_x = RIGHT.x + HEADER_X + self.fit.points_dx;
        Self::label(
            w,
            "lbPointsLeft",
            Rect::new(caption_x, y, 120, 16),
            format!("({}:", self.words.points),
            Align::Left,
            WHITE,
        );
        let number_x = caption_x + self.fit.number_dx;
        Self::label(
            w,
            "lbPointsNumber",
            Rect::new(number_x, y, 40, 16),
            left.clone(),
            Align::Left,
            GREEN,
        );
        Self::label(
            w,
            "lbPointsClose",
            Rect::new(
                number_x + self.fit.digit_width * left.len() as i32,
                y,
                16,
                16,
            ),
            ")",
            Align::Left,
            WHITE,
        );
        let (up, down) = (Arc::clone(&self.art.up), Arc::clone(&self.art.down));
        for (i, stat) in Stat::SCREEN.into_iter().enumerate() {
            let y = RIGHT.y + STAT_Y0 + LIST_PITCH * i as i32;
            let value = self.choice.stat(stat);
            self.button(
                w,
                &format!("btStatDown{i}"),
                Rect::new(RIGHT.x + STAT_DOWN_X, y, 12, 8),
                &down,
                "",
                CharAction::StatDown(stat),
                value > BASE_STAT,
            );
            Self::label(
                w,
                &format!("lbStatValue{i}"),
                Rect::new(RIGHT.x + STAT_VALUE_X, y, 60, 16),
                self.choice.stat_text(stat),
                Align::Left,
                WHITE,
            );
            self.button(
                w,
                &format!("btStatUp{i}"),
                Rect::new(RIGHT.x + STAT_UP_X, y, 12, 8),
                &up,
                "",
                CharAction::StatUp(stat),
                value < self.stat_cap && self.choice.points_left() > 0,
            );
            Self::label(
                w,
                &format!("lbStat{i}"),
                Rect::new(RIGHT.x + STAT_NAME_X, y, 200, 16),
                self.words.stat(stat).to_string(),
                Align::Left,
                WHITE,
            );
            // The engine's `<>lbStats%u` label carries the attribute's extended tooltip
            // (`0x009D88F0`: the name over the description). A label has no hover, so an
            // invisible button over it carries the hint (`CharAction::StatHint` does nothing).
            let body = self.tips.stats.get(i).cloned().unwrap_or_default();
            let name = self.words.stat(stat).to_string();
            let hint = if body.is_empty() {
                name
            } else {
                format!("{name}\n{body}")
            };
            let empty = Arc::new(ButtonSkins {
                normal: Skin::default(),
                hover: None,
                pressed: Skin::default(),
                disabled: Skin::default(),
            });
            self.button_hint(
                w,
                &format!("btStatHint{i}"),
                Rect::new(RIGHT.x + STAT_NAME_X, y, 200, LIST_PITCH as u32),
                &empty,
                "",
                CharAction::StatHint(stat),
                true,
                &hint,
            );
        }
        let gold_small = Arc::clone(&self.art.gold_small);
        let reset_tip = self.tips.reset.clone();
        self.button_hint(
            w,
            "btReset",
            Rect::new(RIGHT.x + RESET.x, RIGHT.y + RESET.y, RESET.w, RESET.h),
            &gold_small,
            self.words.reset.clone(),
            CharAction::ResetStats,
            true,
            &reset_tip,
        );
        // The original draws the Reset caption dark on the gold plate.
        if let Some(Widget::Button(b)) = w.last_mut() {
            b.colour = [20, 15, 5];
        }
    }

    fn build_load(&mut self, w: &mut Vec<Widget<CharAction>>) {
        let selection = self.words.selection.clone();
        self.heading(w, "lbHeaderLoad", LEFT, 66, &selection);
        self.heading(w, "lbHeaderDetail", RIGHT, 66, &selection);
        self.build_predefined_panel(w);
        if self.entries.is_empty() {
            Self::label(
                w,
                "lbNone",
                Rect::new(LEFT.x + 20, 110, LEFT.w - 40, 24),
                self.words.none_found.clone(),
                Align::Centre,
                WHITE,
            );
            return;
        }
        let gold = Arc::clone(&self.art.gold);
        let first = self.page * LIST_ROWS;
        let shown: Vec<(usize, CharEntry)> = self
            .entries
            .iter()
            .enumerate()
            .skip(first)
            .take(LIST_ROWS)
            .map(|(i, e)| (i, e.clone()))
            .collect();
        for (row, (index, entry)) in shown.iter().enumerate() {
            let y = 104 + 40 * row as i32;
            let on = self.selected == Some(*index);
            // The row shows the save's label (a hero often has many saves); it is cut to fit.
            let shown_label: String = entry.label.chars().take(14).collect();
            let caption = if on {
                format!("> {shown_label}")
            } else {
                shown_label
            };
            self.button(
                w,
                &format!("btChar{row}"),
                Rect::new(90, y, 154, 32),
                &gold,
                caption,
                CharAction::Pick(row as u8),
                true,
            );
            Self::label(
                w,
                &format!("lbCharLevel{row}"),
                Rect::new(256, y + 6, 160, 20),
                format!("{} {}", self.words.level, entry.level),
                Align::Left,
                WHITE,
            );
        }
        let (up, down) = (Arc::clone(&self.art.up), Arc::clone(&self.art.down));
        self.button(
            w,
            "btPageUp",
            Rect::new(430, 110, 14, 14),
            &up,
            "",
            CharAction::PageUp,
            self.page > 0,
        );
        self.button(
            w,
            "btPageDown",
            Rect::new(430, 140, 14, 14),
            &down,
            "",
            CharAction::PageDown,
            (self.page + 1) * LIST_ROWS < self.entries.len(),
        );
        if let Some(entry) = self.selected.and_then(|i| self.entries.get(i)).cloned() {
            self.build_detail(w, &entry);
        }
    }

    fn build_detail(&mut self, w: &mut Vec<Widget<CharAction>>, entry: &CharEntry) {
        Self::label(
            w,
            "lbDetailName",
            Rect::new(530, 110, 380, 24),
            format!("{} ({})", entry.name, entry.label),
            Align::Left,
            GOLD,
        );
        Self::label(
            w,
            "lbDetailLevel",
            Rect::new(530, 140, 380, 22),
            format!("{} {}", self.words.level, entry.level),
            Align::Left,
            WHITE,
        );
        if let Some(school) = entry.school {
            Self::label(
                w,
                "lbDetailSchool",
                Rect::new(530, 170, 380, 22),
                self.abilities.get(school, 0),
                Align::Left,
                WHITE,
            );
        }
        for (i, stat) in Stat::ALL.into_iter().enumerate() {
            let y = 220 + 26 * i as i32;
            Self::label(
                w,
                &format!("lbDetailStat{i}"),
                Rect::new(530, y, 200, 20),
                self.words.stat(stat).to_string(),
                Align::Left,
                WHITE,
            );
            Self::label(
                w,
                &format!("lbDetailValue{i}"),
                Rect::new(740, y, 60, 20),
                entry.stats.get(i).copied().unwrap_or(0).to_string(),
                Align::Left,
                WHITE,
            );
        }
    }

    fn build_nav(&mut self, w: &mut Vec<Widget<CharAction>>) {
        let (back, accept) = (Arc::clone(&self.art.back), Arc::clone(&self.art.accept));
        let back_tip = self.tips.back.clone();
        self.button_hint(
            w,
            "btBackMain",
            Rect::new(BACK_X, NAV_Y, 57, 50),
            &back,
            "",
            CharAction::Back,
            true,
            &back_tip,
        );
        let can_accept = match self.mode {
            Mode::Predefined => !self.predefined.is_empty(),
            Mode::Create => !self.choice.name.trim().is_empty() && self.choice.points_left() == 0,
            // 0x00A036C0 keys the accept button of the load panel on a non-empty name text
            // (the same edName control as the create panel), not on the list selection: the
            // selected save's name is what it shows.
            Mode::Load => self
                .selected
                .and_then(|i| self.entries.get(i))
                .is_some_and(|e| !e.name.trim().is_empty()),
        };
        let accept_tip = self.tips.accept.clone();
        self.button_hint(
            w,
            "btAcceptMain",
            Rect::new(ACCEPT_X, NAV_Y, 57, 50),
            &accept,
            "",
            CharAction::Accept,
            can_accept,
            &accept_tip,
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, level: u8) -> CharEntry {
        CharEntry {
            name: name.into(),
            label: "AUTOSAVE".into(),
            level,
            stats: [27, 25, 26, 124, 40, 40, 124],
            school: Some(7),
            spec: 2,
        }
    }

    #[test]
    fn a_saved_character_becomes_an_avatar_with_its_own_numbers() {
        let c = entry("MicRaving", 43).to_choice();
        assert_eq!((c.name.as_str(), c.level), ("MicRaving", 43));
        assert_eq!(c.archetype, Archetype::BlackMage);
        assert_eq!(c.spec, 2);
        assert_eq!(c.stat(Stat::Intelligence), 124);
    }

    #[test]
    fn a_save_without_a_known_school_keeps_the_default_school() {
        let mut e = entry("X", 5);
        e.school = None;
        assert_eq!(e.to_choice().archetype, Archetype::BlackMage);
        e.school = Some(99);
        assert_eq!(e.to_choice().spec, 1);
    }

    #[test]
    fn missing_ability_names_show_their_ids() {
        assert_eq!(AbilityNames::default().get(7, 1), "#7.1");
    }
}

#[cfg(test)]
mod tree_proof {
    //! UI-TREE-14 acceptance: the tree the screen keeps equals the flat screen of its state
    //! (`legacy_screen`) in pixels (whole at both sizes in every panel; after each partial repaint
    //! of a pointer, press and typing run at 4K) and in what every pixel hits. Needs the install
    //! and the corpus; skips without them.
    use super::*;
    use crate::tree::equiv::{assert_same_hits, median_ms, setup, Step, SIZES};
    use crate::tree::verify::compare;
    use sf_render::hud::Surface;

    fn fonts(loader: &mut AssetLoader, height: u32) -> FontSet {
        FontSet::load(loader, height, &[6, 7]).expect("fonts")
    }

    fn entries() -> Vec<CharEntry> {
        (0..13)
            .map(|i| CharEntry {
                name: format!("Hero {i}"),
                label: format!("AUTOSAVE {i}"),
                level: 3 + u8::try_from(i).unwrap_or(0),
                stats: [27, 25, 26, 124, 40, 40, 124],
                school: Some(7),
                spec: 2,
            })
            .collect()
    }

    fn predefined() -> Vec<PredefinedHero> {
        (0..3)
            .map(|i| PredefinedHero {
                level: 20 + i,
                ability: Some(("Black Magic".to_string(), "Fire".to_string())),
                stats: [30, 28, 26, 70, 50, 50, 70],
            })
            .collect()
    }

    fn screen(loader: &mut AssetLoader, strings: &UiStrings, campaign: Campaign) -> CharCreate {
        let addons = AddOns {
            addon1: true,
            addon2: true,
        };
        CharCreate::new(
            loader,
            strings,
            AbilityNames::default(),
            addons,
            40,
            entries(),
            campaign,
        )
        .expect("creation screen")
    }

    fn legacy_picture(screen: &Screen<CharAction>, fonts: &FontSet, w: u32, h: u32) -> Surface {
        crate::render_filling(screen, fonts, w, h)
            .expect("legacy")
            .0
    }

    fn surface_of(frame: &Frame) -> Surface {
        Surface::from_frame(frame.clone())
            .map_err(|_| "no surface")
            .expect("surface")
    }

    /// Every panel and state the screen has, built from the public API.
    fn states(loader: &mut AssetLoader, strings: &UiStrings) -> Vec<(String, CharCreate)> {
        let mut out = Vec::new();
        for (label, campaign, free) in [
            ("OoD", Campaign::OrderOfDawn, false),
            ("BoW", Campaign::BreathOfWinter, false),
            ("SotP", Campaign::ShadowOfThePhoenix, false),
            ("free game", Campaign::OrderOfDawn, true),
        ] {
            let mut c = screen(loader, strings, campaign);
            if free {
                c.set_free_game(strings);
            }
            out.push((format!("{label} create"), c));
        }
        let mut face = screen(loader, strings, Campaign::ShadowOfThePhoenix);
        face.act(CharAction::Face);
        face.act(CharAction::SideShadow);
        face.act(CharAction::Female);
        for c in ['T', 'a', 'h'] {
            face.text(c);
        }
        out.push(("SotP face, shadow side, female, typed".to_string(), face));
        let mut load = screen(loader, strings, Campaign::OrderOfDawn);
        load.act(CharAction::ToggleMode);
        load.act(CharAction::Pick(1));
        out.push(("load, a row picked".to_string(), load));
        let mut paged = screen(loader, strings, Campaign::OrderOfDawn);
        paged.act(CharAction::ToggleMode);
        paged.act(CharAction::PageDown);
        out.push(("load, page 2".to_string(), paged));
        let mut pre = screen(loader, strings, Campaign::BreathOfWinter);
        pre.set_predefined(predefined());
        pre.act(CharAction::PickPredefined(1));
        out.push(("predefined".to_string(), pre));
        let mut stats = screen(loader, strings, Campaign::OrderOfDawn);
        stats.act(CharAction::StatUp(Stat::Strength));
        stats.act(CharAction::Archetype(Archetype::ALL[2]));
        out.push(("stats raised, another school".to_string(), stats));
        out
    }

    #[test]
    fn the_load_panel_accepts_only_a_save_whose_name_is_not_empty() {
        // 0x00A036C0: the accept button of the load panel follows the non-empty name text, not
        // the list selection alone (the same edName control as the create panel shows the
        // selected save's name).
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut c = screen(&mut loader, &strings, Campaign::OrderOfDawn);
        c.act(CharAction::ToggleMode);
        c.entries[1].name.clear();
        c.act(CharAction::Pick(1));
        assert_eq!(
            c.act(CharAction::Accept),
            None,
            "an unnamed save is not accepted"
        );
        c.act(CharAction::Pick(0));
        assert!(
            matches!(c.act(CharAction::Accept), Some(CharOutcome::Start(_))),
            "a named one is"
        );
    }

    #[test]
    fn the_tree_draws_the_legacy_pixels_in_every_panel() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        for (what, mut c) in states(&mut loader, &strings) {
            let legacy = c.legacy_screen();
            for (w, h) in SIZES {
                let fonts = fonts(&mut loader, h);
                let view = Viewport::new(w, h);
                c.kept.invalidate();
                let got = c.image(&fonts, view).expect("image");
                // The legacy picture is fitted like the tree's (the same text measures).
                let diff = compare(
                    &surface_of(&got),
                    &legacy_picture(&c.legacy_screen(), &fonts, w, h),
                )
                .expect("size");
                eprintln!(
                    "creation {what} at {w}x{h}: {} differing pixels",
                    diff.differing
                );
                assert_eq!(diff.differing, 0, "{what} at {w}x{h}: {diff:?}");
            }
            drop(legacy);
        }
    }

    #[test]
    fn every_pixel_hits_the_same_control_with_the_same_action() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        for (what, mut c) in states(&mut loader, &strings) {
            let legacy = c.legacy_screen();
            assert_same_hits(&format!("creation {what}"), c.tree(), &legacy);
        }
    }

    #[test]
    fn a_pointer_press_and_typing_run_repaints_in_parts_and_equals_a_whole_draw() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let view = Viewport::new(w, h);
        let mut c = screen(&mut loader, &strings, Campaign::ShadowOfThePhoenix);
        // The first picture fits the layout to the fonts; the flat screen is taken after it.
        let _ = c.image(&fonts, view).expect("first");
        let mut legacy = c.legacy_screen();
        let at = |c: &CharCreate, name: &str| {
            let r = c.tree().find(name).expect(name).canvas_rect();
            (r.x + r.w as i32 / 2, r.y + r.h as i32 / 2)
        };
        let up0 = at(&c, "btStatUp0");
        let down0 = at(&c, "btStatDown0");
        let school = at(&c, "btArchetype3");
        let female = at(&c, "btFemale");
        let face = at(&c, "btFaceChar");
        let blade = at(&c, "btShadowBlade");
        let mut partial = 0usize;
        let mut step = 0usize;
        // One event: where and what (0 move, 1 down, 2 up); the keys are `Key::*` below.
        enum Ev {
            Pointer(Step),
            Type(char),
            Back,
            Toggle,
        }
        let script = [
            Ev::Pointer((up0, 0)),
            Ev::Pointer((up0, 1)),
            Ev::Pointer((up0, 2)),
            Ev::Pointer((up0, 1)),
            Ev::Pointer((up0, 2)),
            Ev::Pointer((down0, 0)),
            Ev::Pointer((down0, 1)),
            Ev::Pointer((down0, 2)),
            Ev::Pointer((school, 1)),
            Ev::Pointer((school, 2)),
            Ev::Pointer((female, 0)),
            Ev::Pointer((female, 1)),
            Ev::Pointer((female, 2)),
            Ev::Pointer((face, 1)),
            Ev::Pointer((face, 2)),
            Ev::Pointer((blade, 1)),
            Ev::Pointer((blade, 2)),
            Ev::Type('Z'),
            Ev::Type('e'),
            Ev::Back,
            Ev::Toggle,
            Ev::Pointer(((5, 5), 0)),
            Ev::Toggle,
        ];
        for ev in script {
            match ev {
                Ev::Pointer(((x, y), what)) => match what {
                    0 => {
                        // The hint bar follows the hovered control (UI-01-21), so a move changes
                        // the flat screen's text too: take it again, as an action's does.
                        c.pointer_move(x, y);
                        legacy = c.legacy_screen();
                    }
                    1 => {
                        c.pointer_down(x, y);
                        legacy.pointer_down(x, y);
                    }
                    _ => {
                        let want = legacy.pointer_up(x, y);
                        let _ = c.pointer_up(x, y);
                        // The state changed when an action ran: the flat screen follows it.
                        if want.is_some() {
                            legacy = c.legacy_screen();
                        }
                    }
                },
                Ev::Type(ch) => {
                    c.text(ch);
                    legacy = c.legacy_screen();
                }
                Ev::Back => {
                    c.backspace();
                    legacy = c.legacy_screen();
                }
                Ev::Toggle => {
                    c.act(CharAction::ToggleMode);
                    legacy = c.legacy_screen();
                }
            }
            let got = c.image(&fonts, view).expect("image");
            let kind = c.last_painted();
            if matches!(kind, Some(Painted::Partial(_) | Painted::Reused)) {
                partial += 1;
            }
            let diff =
                compare(&surface_of(&got), &legacy_picture(&legacy, &fonts, w, h)).expect("size");
            eprintln!(
                "creation step {step}: {kind:?} -> {} differing pixels",
                diff.differing
            );
            assert_eq!(diff.differing, 0, "step {step}: {diff:?}");
            step += 1;
        }
        assert!(
            partial >= 18,
            "the run repaints in parts ({partial} of {step})"
        );
    }

    /// `cargo test -p sf-ui --release --lib charcreate::tree_proof::bench -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark: run in release with --ignored --nocapture"]
    fn bench_hover_stat_and_typing_at_4k() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let view = Viewport::new(w, h);
        let mut c = screen(&mut loader, &strings, Campaign::OrderOfDawn);
        let _ = c.image(&fonts, view).expect("first");
        let r = c.tree().find("btArchetype3").expect("row").canvas_rect();
        let spot = (r.x + 5, r.y + 3);
        let runs = 9;
        let mut flip = false;
        let before_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { spot } else { (700, 700) };
            c.pointer = (x, y);
            let s = c.legacy_screen();
            let _ = legacy_picture(&s, &fonts, w, h);
        });
        let after_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { spot } else { (700, 700) };
            c.pointer_move(x, y);
            let _ = c.image(&fonts, view).expect("image");
        });
        let mut up = false;
        let before_stat = median_ms(runs, || {
            up = !up;
            c.act(if up {
                CharAction::StatUp(Stat::Strength)
            } else {
                CharAction::StatDown(Stat::Strength)
            });
            let s = c.legacy_screen();
            let _ = legacy_picture(&s, &fonts, w, h);
        });
        let after_stat = median_ms(runs, || {
            up = !up;
            c.act(if up {
                CharAction::StatUp(Stat::Strength)
            } else {
                CharAction::StatDown(Stat::Strength)
            });
            let _ = c.image(&fonts, view).expect("image");
        });
        eprintln!("== creation at {w}x{h}, median of {runs} (ms) ==");
        eprintln!(
            "hover on/off: before {before_hover:8.3} (whole repaint) | after {after_hover:8.3}"
        );
        eprintln!(
            "stat up/down: before {before_stat:8.3} (whole repaint) | after {after_stat:8.3}"
        );
    }

    /// UI-01-21 (the creation screen's hints): a school row's hint is the ability's name over its
    /// description (chunk 2059, `0x009CF420`); a specialisation's is `school - spec` over its own
    /// description. Needs the install and the corpus; skips without them.
    #[test]
    fn a_skill_row_hints_its_name_and_its_description() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let c = screen(&mut loader, &strings, Campaign::OrderOfDawn);
        let school = 5; // Elemental Magic.
        let text = c.ability_hint(school, 0);
        let (head, body) = text
            .split_once('\n')
            .expect("a name line and a description");
        assert_eq!(head, c.abilities.get(school, 0), "the school's own name");
        assert!(!body.is_empty(), "the description's own text: {body:?}");
        assert_eq!(
            Some(body),
            c.ability_desc.get(&(school, 0)).map(String::as_str),
            "the chunk-2059 body"
        );
        // A specialisation prefixes its school.
        let spec = 1;
        let text = c.ability_hint(school, spec);
        let (head, body) = text.split_once('\n').expect("two lines");
        assert_eq!(
            head,
            format!(
                "{} - {}",
                c.abilities.get(school, 0),
                c.abilities.get(school, spec)
            )
        );
        assert_eq!(
            Some(body),
            c.ability_desc.get(&(school, spec)).map(String::as_str)
        );
    }

    /// UI-01-21: hovering a skill row fills `<>HintExtPreLoad` with the row's extended tooltip
    /// and moving off every control clears it again.
    #[test]
    fn hovering_a_skill_row_fills_the_hint_bar_and_leaving_clears_it() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut c = screen(&mut loader, &strings, Campaign::OrderOfDawn);
        assert_eq!(c.hover_hint(), "", "nothing is hovered at the start");
        // The first school row's invisible click target (school 1, ABILITY_Y0).
        let (x, y) = (RIGHT.x + BULLET_X + 5, RIGHT.y + ABILITY_Y0 + 2);
        c.pointer_move(x, y);
        assert_eq!(c.hover_hint(), c.ability_hint(1, 0));
        assert!(c.hover_hint().contains('\n'), "name over description");
        // Off every control: the bar clears.
        c.pointer_move(2, 2);
        assert_eq!(c.hover_hint(), "");
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The options dialog (`CUiMenuOptions`, `docs/spec/UI-01.md` UI-01-26 .. UI-01-29) and the
//! settings it edits.
//!
//! # What is exact
//!
//! * The page structure (0x00A0BBF0, 0x00A15F10, 0x00A14630): the in-game menu is page 0, five
//!   buttons in a small panel; "Options" (and the main menu's Options button) opens page 1, four
//!   mode pages with a mode button each (Game, Video, Sound, Net), 9 + 12 + 8 + 2 settings.
//! * Every setting: its UI string, its config section and key, the kind of control, the strings
//!   of a drop-down's entries, the slider's range and the default (the table in [`SPECS`] reads
//!   one option function each, 0x00A0DF50 .. 0x00A142F0).
//! * The rectangles of the controls, in the engine's parent-relative coordinates, and the
//!   rule of the "needs restart" note (0x00A15730).
//!
//! # What is draft
//!
//! The origin of the main menu's panel (the pre-game frame shifts its children, measured on the
//! character screen), the list drawn under an open drop-down, the colour of the entries, and the Reset of the Enhancements page (ours; no engine source).
//!
//! # Settings
//!
//! [`Settings`] is a map of `Section.Key` to an integer, with the table's defaults for a missing
//! key, and a small text form (`Section.Key = value`, `#` comments) that OpenForce keeps in its
//! own file; the original's `config.lua` is never read or written.

use std::collections::BTreeMap;
use std::sync::Arc;

use sf_render::hud::{Rect, Surface};
use sf_render::R;

use crate::assets::AssetLoader;
use crate::hud::Area;
use crate::paint::{Paint, TextAlign};
use crate::scrollbar::{self, ScrollBarArt, ScrollBarParts, ScrollHit};
use crate::skin::Skin;
use crate::text::{FontSet, UiStrings};
use crate::tooltip::Tip;

#[path = "options_picture.rs"]
mod picture;
pub use picture::OptionsPicture;

// ----- the settings ----------------------------------------------------------------------------

/// The entries of a drop-down (the types of 0x00A14DB0), as UI string ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    /// Off, On.
    OffOn,
    /// Windowed, Borderless, Fullscreen.
    WindowMode,
    /// bilinear .. anisotropic 8x.
    Filtering,
    /// Very low .. Very high.
    TextureQuality,
    /// None, Normal, High, Very high.
    Detail,
    /// Off, Reduced, On.
    Reduced,
    /// Low, Normal, High.
    Channels,
    /// Modem, ISDN, DSL, LAN.
    NetSpeed,
    /// None, Avatar, Avatar and heroes, All.
    HitInfo,
    /// Normal, Low, High (the level of difficulty).
    Difficulty,
    /// 2 speakers, Headphones, Surround, 4 speakers.
    Speakers,
    /// The window sizes of [`WINDOW_SIZES`] (ours: the original lists the adapter's modes).
    Resolution,
    /// Always, When hurt, On key, Never (ours, `options_health`).
    HealthLevel,
    /// Off, Auto, On (ours, hdr-r51): whether the window presents an HDR surface.
    Hdr,
    /// Fair, Faithful (ours, AI-01-17b): what a computer player knows of the enemy.
    AiKnowledge,
    /// Off, Attack only, Attack and cast (ours, owner 2026-11-15): what the avatar or a hero starts
    /// on its own.
    AutoAttack,
    /// The seven languages of the release (ours, LANG-01): the text's language.
    TextLanguage,
    /// The same seven: the speech's language, chosen separately.
    AudioLanguage,
    /// Simple, Half, Full (ours, `options_levels`): the water's reflection.
    Reflection,
    /// Low, Medium, High (HD): the texture quality.
    TextureLevel,
    /// Low, Middle, High (subdivided), Extreme: the model quality.
    ModelLevel,
    /// Simple, Moderate, High: the lighting.
    LightingLevel,
    /// Simple (blobs), Normal, High: the shadows.
    ShadowLevel,
    /// Off, Simple, Full: the facial animation.
    Facial,
    /// Off, Low, Medium, High (ours, RENDER-01-90): the generated normal maps' relief.
    NormalMaps,
    /// Off, FXAA: the post-process anti-aliasing (ours, V-10).
    PostAa,
    /// Off, Low, High: the contrast-adaptive sharpening after it (ours, V-10).
    Sharpness,
    /// A choice a mod offers (ours, r70): slot of its entries in `options_mods`.
    Mod(u16),
}

impl List {
    /// The UI strings of the entries; empty for [`List::Resolution`] (those are "W x H").
    pub fn strings(self) -> &'static [u16] {
        match self {
            List::OffOn => &[0x1A83, 0x1A84],
            List::WindowMode => &[0x1D8F, 0x1D90, 0x1D91],
            List::Filtering => &[0x1AA4, 0x1AA5, 0x1AA6, 0x1AA7, 0x1AA8],
            List::TextureQuality => &[0x1AB0, 0x1AB1, 0x1AB2, 0x1AAC, 0x1AAD],
            List::Detail => &[0x1AAA, 0x1AAB, 0x1AAC, 0x1AAD],
            List::Reduced => &[0x1A83, 0x1ABD, 0x1A84],
            List::Channels => &[0x1AB1, 0x1AAB, 0x1AAC],
            List::NetSpeed => &[0x1ACB, 0x1ACC, 0x1ACD, 0x1ACE],
            List::HitInfo => &[0x1B24, 0x1B25, 0x1B26, 0x1B27],
            List::Difficulty => &[0x1AAB, 0x1AB1, 0x1AAC],
            List::Speakers => &[0x1BF5, 0x1BF6, 0x1BF7, 0x1BF8],
            List::Resolution => &[],
            // Ours: the engine's UI-2 table has no strings for them (drawn from `OUR_LABELS`).
            List::HealthLevel => &[
                LABEL_HEALTH_ALWAYS,
                LABEL_HEALTH_HURT,
                LABEL_HEALTH_KEY,
                LABEL_HEALTH_NEVER,
            ],
            List::Hdr => &[LABEL_HDR_OFF, LABEL_HDR_AUTO, LABEL_HDR_ON],
            List::AiKnowledge => &[LABEL_AI_FAIR, LABEL_AI_FAITHFUL],
            List::AutoAttack => &[LABEL_AUTO_OFF, LABEL_AUTO_ATTACK, LABEL_AUTO_CAST],
            // The language names come from `sf_data::language` (drawn by `entry_text`).
            List::TextLanguage | List::AudioLanguage => &[],
            List::Reflection => &crate::options_levels::REFLECTION_ENTRIES,
            List::TextureLevel => &crate::options_levels::TEXTURE_ENTRIES,
            List::ModelLevel => &crate::options_levels::MODEL_ENTRIES,
            List::LightingLevel => &crate::options_levels::LIGHTING_ENTRIES,
            List::ShadowLevel => &crate::options_levels::SHADOW_ENTRIES,
            List::Facial => &crate::options_levels::FACIAL_ENTRIES,
            List::NormalMaps => &[
                crate::options_ambient::LABEL_OFF,
                crate::options_ambient::LABEL_LOW,
                crate::options_normalmaps::LABEL_MEDIUM,
                crate::options_ambient::LABEL_HIGH,
            ],
            List::PostAa => &crate::options_levels::POST_AA_ENTRIES,
            List::Sharpness => &crate::options_levels::SHARPNESS_ENTRIES,
            List::Mod(slot) => crate::options_mods::choice_entries(slot),
        }
    }

    /// How many entries the list has.
    pub fn len(self) -> usize {
        match self {
            List::Resolution => WINDOW_SIZES.len(),
            List::TextLanguage | List::AudioLanguage => sf_data::language::LANGUAGES.len(),
            other => other.strings().len(),
        }
    }

    /// A list always has entries.
    pub fn is_empty(self) -> bool {
        false
    }
}

/// The window sizes the resolution drop-down offers (width, height). The original lists the
/// display adapter's modes (`800x600x16` .. `1600x1200x32`); OpenForce draws into a window of
/// any size, so it offers common window sizes instead, from Full HD up (owner 2026-12-07). The
/// setting stores the index; a file of the older list is carried over (`options_levels::migrate`).
/// The first entry is the default.
pub const WINDOW_SIZES: [(u32, u32); 7] = [
    (1920, 1080),
    (1920, 1200),
    (2560, 1080),
    (2560, 1440),
    (2560, 1600),
    (3440, 1440),
    (3840, 2160),
];

/// The control a setting uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Choice(List),
    Slider {
        min: i32,
        max: i32,
    },
    /// A checkbox: 0 unchecked, anything else checked (ours, r70).
    Check,
    /// A button that opens another page of the dialog (ours, owner 2026-12-09: the Graphics
    /// page's "Expert..."). It holds no value; `0` is the page's mode.
    Page(u8),
}

/// How far OpenForce honours a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Honour {
    /// Acts as soon as the dialog is accepted.
    Now,
    /// Acts when the game next starts (the window size).
    NextStart,
    /// Shown and stored, nothing in OpenForce reads it yet.
    Stored,
}

/// One setting of the dialog.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    /// The mode page (0 Game, 1 Video, 2 Sound, 3 Net).
    pub mode: u8,
    /// The place on the page: the control `row` in reading order (8 per column, 0x00A14630).
    pub row: u8,
    pub section: &'static str,
    pub key: &'static str,
    /// The UI string of the label.
    pub label: u16,
    /// The key of the extended tooltip (chunk 2059).
    pub tip: u16,
    pub kind: Kind,
    pub default: i32,
    pub honour: Honour,
}

const fn spec(
    mode: u8,
    row: u8,
    (section, key): (&'static str, &'static str),
    (label, tip): (u16, u16),
    kind: Kind,
    default: i32,
    honour: Honour,
) -> Spec {
    Spec {
        mode,
        row,
        section,
        key,
        label,
        tip,
        kind,
        default,
        honour,
    }
}

use Honour::{NextStart, Now};
use Kind::{Choice, Slider};

/// The alpha of the black veil under the in-game dialog (UI-01-26).
pub const INGAME_VEIL: u8 = 192;

/// The label ids we allocate for our own rows (`0xF000` and on; the engine's UI-2 table has
/// no string for them) and the text they carry, per language the dialog draws in tonight
/// (ours, English until a language table gets its own).
pub const LABEL_OURS: u16 = 0xF001;
/// The shine-through row's label (ours, UI-01).
pub const LABEL_SHINE_THROUGH: u16 = 0xF002;
/// The Game page's global building menu row (ours, UI-01-67 D13).
pub const LABEL_GLOBAL_BUILD: u16 = 0xF003;
/// The Interface page's command bar row (ours, UI-01-70/71: the strip of Move, Attack, Patrol,
/// Hold and Role above the portrait).
pub const LABEL_COMMAND_BAR: u16 = 0xF0B4;
/// The ragdoll row's label (ours, H9).
pub const LABEL_RAGDOLL: u16 = 0xF0A1;
/// The classic-look rows' labels (ours, RENDER-08): the original's water, sky and light.
pub const LABEL_CLASSIC_WATER: u16 = 0xF0A2;
pub const LABEL_CLASSIC_SKY: u16 = 0xF0A3;
pub const LABEL_CLASSIC_LIGHT: u16 = 0xF0A4;
/// The Controls page's tab caption (ours, INPUT-02-KEYS): the manual lists a "Controls" area
/// ("Hotkeys for mouse and keyboard"); the engine's own four pages have no string for it.
pub const LABEL_CONTROLS: u16 = 0xF0B0;
/// The Enhancements tab's caption (ours): the page holds the rows the engine's own pages lack.
pub const LABEL_ENHANCEMENTS: u16 = 0xF0B1;
/// The HD textures row's label (ours, ASSETS-02-CURATED).
pub const LABEL_HD_TEXTURES: u16 = 0xF0A5;
/// The facial animation row's label (ours, FACE-01).
pub const LABEL_FACIAL: u16 = 0xF0A6;
/// The HD-models row's label (ours, ASSETS-03); 0xF0A5 is the HD textures row's.
pub const LABEL_HD_MODELS: u16 = 0xF0A8;
/// The Interface page's caption (ours): the HUD and the marks over the world.
pub const LABEL_INTERFACE: u16 = 0xF0B2;
/// The health-bar row's levels (ours, `options_health`): the drop-down's entries.
pub const LABEL_HEALTH_ALWAYS: u16 = 0xF0AB;
pub const LABEL_HEALTH_HURT: u16 = 0xF0AC;
pub const LABEL_HEALTH_KEY: u16 = 0xF0AD;
pub const LABEL_HEALTH_NEVER: u16 = 0xF0AE;
/// The Graphics page's caption (ours): the engine's Video page plus the picture rows that were
/// on the Enhancements tab (HD textures, weather, the classic look, facial animation, models).
pub const LABEL_GRAPHICS: u16 = 0xF0B3;
/// The HDR output row and its three entries (ours, hdr-r51, RENDER-02): the engine's UI-2 table
/// has no string for them.
pub const LABEL_HDR: u16 = 0xF0B5;
pub const LABEL_HDR_OFF: u16 = 0xF0B6;
pub const LABEL_HDR_AUTO: u16 = 0xF0B7;
pub const LABEL_HDR_ON: u16 = 0xF0B8;
/// The AI-knowledge row and its two entries (ours, AI-01-17b, owner decision 11-09 night): what a
/// computer player knows of the enemy. `Game.AiKnowledge` = fair (default) or faithful.
pub const LABEL_AI_KNOWLEDGE: u16 = 0xF0B9;
pub const LABEL_AI_FAIR: u16 = 0xF0BA;
pub const LABEL_AI_FAITHFUL: u16 = 0xF0BB;
/// The auto-attack rows and their three entries (ours, owner 2026-11-15, docs/PARITY.md):
/// `Game.AvatarAutoAttack` and `Game.HeroAutoAttack` = off / attack only / attack and cast.
pub const LABEL_AVATAR_AUTO: u16 = 0xF0D2;
pub const LABEL_HERO_AUTO: u16 = 0xF0D3;
pub const LABEL_AUTO_OFF: u16 = 0xF0D4;
pub const LABEL_AUTO_ATTACK: u16 = 0xF0D5;
pub const LABEL_AUTO_CAST: u16 = 0xF0D6;
/// The DropPoint row of the Game page (ours, RTS-01-46). 0xF2C0 was the RallyFollow row, removed
/// (the rally flag on a unit is always on, RTS-01-45).
pub const LABEL_DROP_POINT: u16 = 0xF2C1;
/// The allied-auras row (ours, r70, the AllyAuras mod): `Game.AlliedAuras`, a checkbox.
pub const LABEL_ALLIED_AURAS: u16 = 0xF2C2;
/// The staggered group-order planning row (ours, PERF-01-STAGGER-18, owner 11-24):
/// `Game.OrderStagger`, a checkbox, off by default.
pub const LABEL_ORDER_STAGGER: u16 = 0xF2C3;
/// "Formations fight on the way" (ours, FORMATION-01-11): `Game.FormationFight`, a checkbox,
/// off by default. (0xF2C4 is the birds row.)
pub const LABEL_FORMATION_FIGHT: u16 = 0xF2C5;
/// "Extra hints" (ours, HINTS-01): `Game.ExtraHints`, a checkbox, on by default, display only.
pub const LABEL_EXTRA_HINTS: u16 = 0xF2C6;
/// The Mods button of the settings page (ours, MOD-OPT-01).
pub const LABEL_MODS: u16 = 0xF0BC;
/// The mod voices' rows (ours, r70, SOUND-01-MODS): the spotted line of a unit an enemy scout
/// reports, and the fighters' answer to an attack order. Both off by default. The ids sit above
/// the levels' entries (`0xF0F0`-`0xF0F2` reflections, `0xF0F8`-`0xF0FA` textures).
pub const LABEL_SCOUT_VOICES: u16 = 0xF0F3;
pub const LABEL_ATTACK_VOICES: u16 = 0xF0F4;
/// The post-chain rows' labels (ours, lane visao31): the screen-space ambient occlusion and the
/// cautious bloom, two checkboxes of the Graphics page's third column, both off by
/// default. Three round-31 lanes each took `0xF0F5`/`0xF0F6`, so the merge (fxrows31) gives every
/// row its own id: the level entries keep `0xF0F5`/`0xF0F6` (FXAA, High), these two take
/// `0xF0FB`/`0xF0FC` and the two weather looks `0xF0FD`/`0xF0FE`; one id, one text.
pub const LABEL_AO: u16 = 0xF0FB;
pub const LABEL_BLOOM: u16 = 0xF0FC;
/// The General tab's caption (ours).
pub const LABEL_GENERAL: u16 = 0xF0EC;
const OUR_LABELS: [(u16, &str); 59] = [
    (LABEL_GENERAL, "General"),
    (
        crate::options_language::LABEL_TEXT_LANGUAGE,
        crate::options_language::TEXT_ROW,
    ),
    (
        crate::options_language::LABEL_AUDIO_LANGUAGE,
        crate::options_language::AUDIO_ROW,
    ),
    (LABEL_MODS, "Mods"),
    (LABEL_ENHANCEMENTS, "Mods"),
    (LABEL_HD_TEXTURES, "HD textures"),
    (LABEL_GLOBAL_BUILD, "Global building menu"),
    (LABEL_COMMAND_BAR, "Command bar"),
    (LABEL_OURS, "Weather effects"),
    (LABEL_SHINE_THROUGH, "Units behind objects"),
    (LABEL_RAGDOLL, "Ragdoll corpses"),
    (LABEL_CLASSIC_WATER, "Classic water (original look)"),
    (LABEL_CLASSIC_SKY, "Classic sky (original look)"),
    (LABEL_CLASSIC_LIGHT, "Classic lighting (original look)"),
    (LABEL_CONTROLS, "Controls"),
    (LABEL_FACIAL, "Facial animation"),
    (LABEL_HD_MODELS, "HD models (subdivided)"),
    (LABEL_INTERFACE, "Interface"),
    (LABEL_GRAPHICS, "Graphics"),
    (LABEL_HDR, "HDR output"),
    (LABEL_HDR_OFF, "Off"),
    (LABEL_HDR_AUTO, "Auto"),
    (LABEL_HDR_ON, "On"),
    (LABEL_AO, "Ambient occlusion"),
    (LABEL_BLOOM, "Bloom"),
    (LABEL_HEALTH_ALWAYS, "Always"),
    (LABEL_HEALTH_HURT, "When hurt"),
    (LABEL_HEALTH_KEY, "On key (Alt)"),
    (LABEL_HEALTH_NEVER, "Never"),
    (
        crate::options_cloth::LABEL_CLOTH,
        crate::options_cloth::TEXT,
    ),
    (
        crate::options_dialogcam::LABEL_DIALOG_CAMERA,
        crate::options_dialogcam::TEXT,
    ),
    (
        crate::options_gfxperf::LABEL_ANISOTROPY,
        crate::options_gfxperf::TEXT_ANISOTROPY,
    ),
    (
        crate::options_gfxperf::LABEL_MIRROR_HALF,
        crate::options_gfxperf::TEXT_MIRROR_HALF,
    ),
    (
        crate::options_health::LABEL_HEALTH_BARS,
        crate::options_health::TEXT,
    ),
    (LABEL_DROP_POINT, "Show where workers deliver"),
    (LABEL_AI_KNOWLEDGE, "AI knowledge"),
    (LABEL_AI_FAIR, "Fair (own sight)"),
    (LABEL_AI_FAITHFUL, "Faithful (through the fog)"),
    (LABEL_AVATAR_AUTO, "Avatar fights on its own"),
    (LABEL_HERO_AUTO, "Heroes fight on their own"),
    (LABEL_AUTO_OFF, "Off"),
    (LABEL_AUTO_ATTACK, "Attack only"),
    (LABEL_AUTO_CAST, "Attack and cast"),
    (LABEL_SCOUT_VOICES, "Units call out enemy scouts"),
    (LABEL_ATTACK_VOICES, "Units answer attack orders"),
    (
        crate::options_statusicons::LABEL_STATUS_ICONS,
        crate::options_statusicons::TEXT,
    ),
    (LABEL_ALLIED_AURAS, "Friendly auras on allies"),
    (LABEL_ORDER_STAGGER, "Spread large group orders over ticks"),
    (LABEL_FORMATION_FIGHT, "Formations fight on the way"),
    (LABEL_EXTRA_HINTS, "Extra hints"),
    (
        crate::options_sound::LABEL_VARIETY,
        crate::options_sound::TEXT,
    ),
    (
        crate::options_birds::LABEL_BIRDS,
        crate::options_birds::TEXT,
    ),
    (
        crate::options_traces::LABEL_TRACES,
        crate::options_traces::TEXT,
    ),
    (
        crate::options_variety::LABEL_VARIETY,
        crate::options_variety::TEXT,
    ),
    (crate::options_ambient::LABEL_OFF, "Off"),
    (crate::options_ambient::LABEL_LOW, "Low"),
    (crate::options_ambient::LABEL_HIGH, "High"),
    (
        crate::options_normalmaps::LABEL_NORMAL_MAPS,
        crate::options_normalmaps::TEXT,
    ),
    (crate::options_normalmaps::LABEL_MEDIUM, "Medium"),
];

/// All settings, in the dialog's page order (r70 settings-r70, owner 2026-11-18): General (the
/// input and scrolling rows, the two languages, the volume sliders), Graphics (the video rows and
/// the quality levels, `options_levels`), Game (the rules and the HUD), Controls (the key
/// bindings, no rows here) and Mods (the rows that change the original's look). The `row` of each
/// spec is its place on its page, in reading order (8 per column, 0x00A14630) - except the Mods
/// tab's, whose scrollable list lays the rows out by their order (`options_mods`).
pub const SPECS: [Spec; 73] = [
    // Mode 0, General: the languages, the camera and input behaviour, then the volumes.
    Spec {
        mode: 0,
        row: 0,
        ..crate::options_language::TEXT_SPEC
    },
    Spec {
        mode: 0,
        row: 1,
        ..crate::options_language::AUDIO_SPEC
    },
    spec(
        0,
        2,
        ("UserInterface", "BorderScroll"),
        (0x1AC9, 0x15B),
        Choice(List::OffOn),
        1,
        Now,
    ),
    spec(
        0,
        3,
        ("UserInterface", "RMBScroll"),
        (0x1AC8, 0x15A),
        Choice(List::OffOn),
        1,
        Now,
    ),
    spec(
        0,
        4,
        ("UserInterface", "BorderScrollSpeed"),
        (0x1ACA, 0x15C),
        Slider {
            min: 500,
            max: 2000,
        },
        1000,
        Now,
    ),
    spec(
        0,
        5,
        ("UserInterface", "InvertZoomKey"),
        (0x1AFA, 0x163),
        Choice(List::OffOn),
        0,
        Now,
    ),
    spec(
        0,
        6,
        ("UserInterface", "InvertMouselook"),
        (0x1AD0, 0x15D),
        Choice(List::OffOn),
        0,
        Now,
    ),
    spec(
        0,
        7,
        ("UserInterface", "AutoNorth"),
        (0x1AC7, 0x159),
        Choice(List::OffOn),
        1,
        Now,
    ),
    Spec {
        mode: 0,
        row: 8,
        ..crate::options_dialogcam::SPEC
    },
    // The volumes: 0 is off (the slider replaced the on/reduced/off switch), the quality switch
    // is gone (always the full voice count), the general volume is a slider of its own.
    crate::options_levels::volume(0, 9, "VolumeMaster", crate::options_levels::LABEL_MASTER),
    spec(
        0,
        10,
        ("Sound", "VolumeMusic"),
        (0x1ABC, 0x152),
        Slider { min: 0, max: 100 },
        100,
        Now,
    ),
    spec(
        0,
        11,
        ("Sound", "VolumeSFX"),
        (0x1ABF, 0x154),
        Slider { min: 0, max: 100 },
        100,
        Now,
    ),
    crate::options_levels::volume(0, 12, "VolumeEnv", crate::options_levels::LABEL_ENV_VOLUME),
    spec(
        0,
        13,
        ("Sound", "VolumeSpeech"),
        (0x1AC1, 0x156),
        Slider { min: 0, max: 100 },
        100,
        Now,
    ),
    spec(
        0,
        14,
        ("Sound", "SpeakerType"),
        (0x1BF3, 0x207),
        Choice(List::Speakers),
        1,
        Now,
    ),
    // Varied sounds (ours, SOUND-01-47..-52): the page's last free slot, under the volumes.
    crate::options_sound::SPEC,
    // Mode 1, Graphics: the video rows that remain, then the levels and the checkboxes.
    spec(
        1,
        0,
        ("Graphic", "ScreenResolution"),
        (0x1A98, 0x144),
        Choice(List::Resolution),
        0,
        Now,
    ),
    spec(
        1,
        1,
        ("Graphic", "WindowMode"),
        (0x1D92, 0x236),
        Choice(List::WindowMode),
        1,
        Now,
    ),
    spec(
        1,
        2,
        ("Graphic", "VSync"),
        (0x1AB7, 0x14D),
        Choice(List::OffOn),
        1,
        Now,
    ),
    Spec {
        mode: 1,
        row: 3,
        ..crate::options_levels::REFLECTION
    },
    Spec {
        mode: 1,
        row: 4,
        ..crate::options_gfxperf::ANISOTROPY
    },
    Spec {
        mode: 1,
        row: 5,
        ..crate::options_levels::TEXTURE
    },
    Spec {
        mode: 1,
        row: 6,
        ..crate::options_levels::MODEL
    },
    // The facial animation row (ours, FACE-01 / FACE-02-05): Off, Simple (FACE-01's procedural
    // face: jaw, lips and lids on the shipped head), Full (a modelled head asset up close where
    // one exists, else as Simple). The simple level still differs from the full one (the head
    // asset), so the row stays. **Full by default**; a drawing choice only.
    spec(
        1,
        7,
        ("Graphic", "FacialAnimation"),
        (LABEL_FACIAL, 0),
        Choice(List::Facial),
        2,
        Now,
    ),
    Spec {
        mode: 1,
        row: 8,
        ..crate::options_levels::LIGHTING
    },
    Spec {
        mode: 1,
        row: 9,
        ..crate::options_levels::SHADOWS
    },
    Spec {
        mode: 1,
        row: 10,
        label: crate::options_cloth::LABEL_CLOTH,
        kind: Kind::Check,
        ..crate::options_cloth::SPEC
    },
    // The weather row (RENDER-03-11, ours): applied at once; greyed under the classic sky.
    crate::options_levels::check(
        1,
        11,
        "WeatherEffects",
        crate::options_levels::LABEL_WEATHER,
        1,
    ),
    // The HDR output row (ours, hdr-r51, RENDER-02): the window's surface is configured when it
    // opens, so the row asks for a restart. A checked box is "Auto" (HDR where the surface offers
    // an HDR colour space); the old "On" reads as checked.
    Spec {
        honour: NextStart,
        ..crate::options_levels::check(1, 12, "Hdr", crate::options_levels::LABEL_HDR_CHECK, 1)
    },
    // The classic-look rows (ours, RENDER-08): the original's water and sky, each off by default.
    // The classic water greys the Reflections row, the classic sky the weather row. The original's
    // light is the Lighting row's Simple level.
    crate::options_levels::check(
        1,
        13,
        "ClassicWater",
        crate::options_levels::LABEL_WATER_CLASSIC,
        0,
    ),
    crate::options_levels::check(
        1,
        14,
        "ClassicSky",
        crate::options_levels::LABEL_SKY_CLASSIC,
        0,
    ),
    // How buildings go up and down (ours, DESTRUCT-01): checked, in parts; unchecked, the
    // original's rise and sink.
    crate::options_collapse::SPEC,
    // The "Ground texture sharpness" and "Ground detail distance" rows stood at 16 and 17 until
    // round 17 (GND-2, owner 2026-11-23). Rows 16..23 are the page's third column: OpenForce's own
    // look rows (owner 2026-12-07; they stood on the Mods tab in round 31), all off by default,
    // the long text the row's tooltip (`options_levels::effects_tip`).
    // Slot 16 (the third column's first) is the Expert button (`options_expert`); the wind-blown
    // ambient particles that stood here are gone (owner 2026-12-09).
    spec(
        1,
        16,
        ("Graphic", "ExpertPage"),
        (crate::options_expert::LABEL_BUTTON, 0),
        Kind::Page(crate::options_expert::MODE as u8),
        0,
        Now,
    ),
    // Anti-aliasing (Off / FXAA) and the contrast-adaptive sharpening after it (Off / Low / High;
    // V-10, owner 2026-12-06, `docs/PLAN.md` D19). Both act as soon as the dialog is accepted.
    crate::options_levels::POST_AA,
    crate::options_levels::SHARPNESS_ROW,
    // The screen-space ambient occlusion (applied at once: the renderer reads the switch every
    // frame) and the cautious bloom (the window's linear scene target is chosen when the window
    // opens - the HDR row's rule - so its row asks for a restart). Lane visao31.
    crate::options_levels::check(1, 19, "Ao", LABEL_AO, 0),
    Spec {
        honour: NextStart,
        ..crate::options_levels::check(1, 20, "Bloom", LABEL_BLOOM, 0)
    },
    // The two weather looks of round 28 (V-04 the leaves' backlight, V-05 the detailed snow on the
    // still objects; lane visshade31), both applied at once and both off by default.
    crate::options_levels::check(
        1,
        21,
        crate::options_levels::FOLIAGE_BACKLIGHT_KEY,
        crate::options_levels::LABEL_FOLIAGE_BACKLIGHT,
        0,
    ),
    crate::options_levels::check(
        1,
        22,
        crate::options_levels::OBJECT_SNOW_KEY,
        crate::options_levels::LABEL_OBJECT_SNOW,
        0,
    ),
    // The generated normal maps' relief (RENDER-01-90; owner 2026-12-06): Off, Low,
    // Medium, High; read as a map's art is built, so a change lands on the next map.
    crate::options_normalmaps::SPEC,
    // The cut birds (restored content, BIRDS-01-10; owner 2026-12-21: the Graphics page): the
    // original's bird flies in flocks over the map, render-side only; a checkbox in the page's
    // foot slot, off by default (the engine never flew them).
    crate::options_birds::SPEC,
    // The ground traces (ours, TRACES-01-9): the foot slot of the third column.
    crate::options_traces::SPEC,
    // More varied figures (ours, IMPROVE-C2): the foot slot of the first column, off by default.
    crate::options_variety::SPEC,
    // Mode 2, Game: the engine's difficulty row first. The engine's GameMode row is a
    // stored-only control in v1.66 too (no code path reads the value; the campaign's difficulty is
    // forced 0, UI-01-26b). **Deviation
    // (owner 2026-11-15, docs/PARITY.md "Campaign difficulty"):** the row - Normal, Low, High -
    // is the campaign's difficulty (`sf_game::combat::campaign_difficulty`). It is still stored
    // exactly like the original stores it (UI-01-26b).
    spec(
        2,
        0,
        ("UserInterface", "GameMode"),
        (0x1BBE, 0x203),
        Choice(List::Difficulty),
        0,
        Now,
    ),
    // The computer players' knowledge of the enemy (ours, AI-01-17b, owner decision 11-09 night).
    spec(
        2,
        1,
        ("Game", "AiKnowledge"),
        (LABEL_AI_KNOWLEDGE, 0),
        Choice(List::AiKnowledge),
        0,
        NextStart,
    ),
    // Auto-attack (ours, owner 2026-11-15, docs/PARITY.md "Auto-attack").
    spec(
        2,
        2,
        ("Game", "AvatarAutoAttack"),
        (LABEL_AVATAR_AUTO, 0),
        Choice(List::AutoAttack),
        0,
        Now,
    ),
    spec(
        2,
        3,
        ("Game", "HeroAutoAttack"),
        (LABEL_HERO_AUTO, 0),
        Choice(List::AutoAttack),
        2,
        Now,
    ),
    Spec {
        mode: 2,
        row: 4,
        ..crate::options_health::SPEC
    },
    // The shine-through row (UI-01-SHADES): the units' flat silhouettes draw through trees and
    // buildings. It is the original's "Flat shades" row (0x1AB6) under its modern name, and **on
    // by default** as the original's is: the game view reads `FlatShades` with the fallback 1
    // (0x007A66A0 at creation, 0x007A7D10 on a settings change, both through 0x00789150). Off
    // (r33-r70), a unit standing behind a tree crown showed only its ring and health bar.
    spec(
        2,
        5,
        ("Graphic", "ShowUnitsBehind"),
        (LABEL_SHINE_THROUGH, 0),
        Choice(List::OffOn),
        1,
        Now,
    ),
    // The global building menu button under the worker icon (ours); on by default.
    spec(
        2,
        6,
        ("UserInterface", "GlobalBuildMenu"),
        (LABEL_GLOBAL_BUILD, 0),
        Choice(List::OffOn),
        1,
        Now,
    ),
    // The command bar above the portrait (ours, UI-01-70/71; hud-r50); on by default.
    spec(
        2,
        7,
        ("UserInterface", "CommandBar"),
        (LABEL_COMMAND_BAR, 0),
        Choice(List::OffOn),
        1,
        Now,
    ),
    spec(
        2,
        8,
        ("UserInterface", "ExtendedTooltips"),
        (0x1A82, 0x143),
        Choice(List::OffOn),
        1,
        Now,
    ),
    // The staggered group-order planning (ours, PERF-01-STAGGER-18, owner decision 2026-11-24):
    // a checkbox, **off by default**. Off is the engine's rule (PATH-01-T3): every figure of a
    // group order plans in the order's tick. On, one tick makes at most three start-of-walk plans
    // and the later figures stand until their turn, so a 150-figure order's worst tick drops from
    // ~110 ms to ~8 ms on Eloni (the deliberate deviation, docs/PARITY.md "Group orders plan over
    // ticks"). It changes the sim, so the value rides in the world state, the save (extras image
    // version 19) and the world hash; a multiplayer game uses the host's value.
    spec(
        2,
        9,
        ("Game", "OrderStagger"),
        (LABEL_ORDER_STAGGER, 0),
        Kind::Check,
        0,
        Now,
    ),
    // The rally flag on a unit (RTS-01-45) is always on (owner 2026-11-25): no row. DropPoint
    // (ours, RTS-01-46, idea from the DropPoint mod): the placing and selected building light
    // where its workers deliver; on by default, display only.
    spec(
        2,
        10,
        ("Game", "DropPoint"),
        (LABEL_DROP_POINT, 0),
        Choice(List::OffOn),
        1,
        Now,
    ),
    // The extended status icons (ours, icons-r70, UI-01-81b): off by default.
    crate::options_statusicons::SPEC,
    // The mod voices (ours, r70, SOUND-01-MODS; the ideas of the ScoutVoices and AttackVoices
    // mods): a unit's spotted line on an enemy scout's report, and the fighters' answer to an
    // attack order. Both play the shipped, otherwise unused message clips, off by default.
    spec(
        2,
        12,
        ("Game", "ScoutVoices"),
        (LABEL_SCOUT_VOICES, 0),
        Choice(List::OffOn),
        0,
        Now,
    ),
    spec(
        2,
        13,
        ("Game", "AttackVoices"),
        (LABEL_ATTACK_VOICES, 0),
        Choice(List::OffOn),
        0,
        Now,
    ),
    // Friendly auras on allies (ours, r70, the AllyAuras mod by Somka; docs/PARITY.md): a
    // checkbox, off by default. It changes the sim, so its value rides in the world's rules, in
    // the save's tuning record (a loaded game keeps the rule it was saved with) and in the rules
    // hash (a mod's `sim.allied_auras` forces it on).
    spec(
        2,
        14,
        ("Game", "AlliedAuras"),
        (LABEL_ALLIED_AURAS, 0),
        Kind::Check,
        0,
        Now,
    ),
    // Formations fight on the way (ours, FORMATION-01-11): a checkbox, off by default (the
    // original's walking formation does not fight, 0x0075AECF). Sim state: the save, the world
    // hash and, in a network game, the host's value.
    spec(
        2,
        15,
        ("Game", "FormationFight"),
        (LABEL_FORMATION_FIGHT, 0),
        Kind::Check,
        0,
        Now,
    ),
    // Extra hints (ours, HINTS-01): information lines in tooltips, on by default. The two
    // columns are full, so it takes the Game page's foot slot.
    spec(
        2,
        16,
        ("Game", "ExtraHints"),
        (LABEL_EXTRA_HINTS, 0),
        Kind::Check,
        1,
        Now,
    ),
    // Mode 4, Mods (the former Enhancements tab): the rows that change the original's look, and the
    // Mods button opens the page of the options a loaded mod offers (MOD-OPT-01).
    // The ragdoll row (ours, H9): off by default, a drawing choice only.
    spec(
        4,
        0,
        ("Graphic", "Ragdolls"),
        (LABEL_RAGDOLL, 0),
        Choice(List::OffOn),
        0,
        Now,
    ),
    // Mode 5, Expert (ours, owner 2026-12-09, `options_expert`): the Graphics page's Expert...
    // button opens it; twelve sliders of the Extreme light, stored in hundredths.
    crate::options_expert::spec(0),
    crate::options_expert::spec(1),
    crate::options_expert::spec(2),
    crate::options_expert::spec(3),
    crate::options_expert::spec(4),
    crate::options_expert::spec(5),
    crate::options_expert::spec(6),
    crate::options_expert::spec(7),
    crate::options_expert::spec(8),
    crate::options_expert::spec(9),
    crate::options_expert::spec(10),
    crate::options_expert::spec(11),
];

/// The captions of the mode buttons: General, Graphics, Game, Controls and Mods. Game keeps the
/// engine's own UI string; the others are ours.
pub const MODE_CAPTIONS: [u16; 5] = [
    LABEL_GENERAL,
    LABEL_GRAPHICS,
    0x1A7C,
    LABEL_CONTROLS,
    LABEL_ENHANCEMENTS,
];
/// The General tab, which holds the Reset button.
pub const GENERAL_MODE: usize = 0;
/// The page of the engine's Game rows.
pub const GAME_MODE: usize = 2;
/// The mode page that shows the key bindings (ours, INPUT-02-KEYS).
pub const KEYS_MODE: usize = 3;
/// The mode page of the ours-only look settings (ours, the Mods tab, formerly Enhancements).
pub const ENHANCEMENTS_MODE: usize = 4;
/// The mode page of the Expert sliders (ours, `options_expert`): no tab, opened from Graphics.
pub const EXPERT_MODE: usize = crate::options_expert::MODE;
/// The extended tooltips of the mode buttons (0x1B08) as UI strings of the original's button
/// hints, by page; the pages that are ours have none.
pub const MODE_HINTS: [u16; 5] = [0, 0, 0x1B08, 0, 0];

/// The specs of one mode page, in row order.
pub fn specs_of(mode: usize) -> impl Iterator<Item = &'static Spec> {
    // The Mods tab goes on with the options the loaded mods offer (ours, r70).
    let mods = if mode == usize::from(crate::options_mods::MODE) {
        crate::options_mods::rows()
    } else {
        Vec::new()
    };
    SPECS
        .iter()
        .filter(move |s| usize::from(s.mode) == mode)
        .chain(mods)
}

/// The values of every setting, by `Section.Key`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Settings {
    values: BTreeMap<String, i32>,
    /// The settings whose value is text rather than a number: the key bindings (INPUT-02-KEYS),
    /// written as `Keys.Quicksave = "F7"`.
    strings: BTreeMap<String, String>,
    /// The size the window really has while the dialog is open (not a setting: never written, only
    /// shown). The original's field is the adapter mode that is set; ours draws into a window of
    /// any size, so the stored index can name another size than the one on screen (S-010a).
    live_window: Option<(u32, u32)>,
}

impl Settings {
    /// Every setting at its default.
    pub fn defaults() -> Settings {
        Settings::default()
    }

    /// These settings with the window's real size noted for the dialog's resolution field.
    #[must_use]
    pub fn with_live_window(mut self, size: (u32, u32)) -> Settings {
        self.live_window = Some(size).filter(|s| s.0 > 0 && s.1 > 0);
        self
    }

    /// The value of a setting (the stored one, else the default).
    pub fn value(&self, spec: &Spec) -> i32 {
        self.get(spec.section, spec.key)
            .unwrap_or_else(|| default_of(spec))
    }

    /// The stored value of `section.key`, if any.
    pub fn get(&self, section: &str, key: &str) -> Option<i32> {
        self.values.get(&format!("{section}.{key}")).copied()
    }

    /// The value of `section.key`: the stored one, else the table's default, else `fallback`.
    pub fn int(&self, section: &str, key: &str, fallback: i32) -> i32 {
        self.get(section, key)
            .or_else(|| {
                SPECS
                    .iter()
                    .find(|s| s.section == section && s.key == key)
                    .map(default_of)
            })
            .unwrap_or(fallback)
    }

    /// Store `section.key`.
    pub fn set(&mut self, section: &str, key: &str, value: i32) {
        self.values.insert(format!("{section}.{key}"), value);
    }

    /// The text value of `section.key`, if any (the key bindings, INPUT-02-KEYS).
    pub fn get_str(&self, section: &str, key: &str) -> Option<&str> {
        self.strings
            .get(&format!("{section}.{key}"))
            .map(String::as_str)
    }

    /// Store a text setting.
    pub fn set_str(&mut self, section: &str, key: &str, value: &str) {
        self.strings
            .insert(format!("{section}.{key}"), value.to_string());
    }

    /// Forget a text setting (back to its default).
    pub fn clear_str(&mut self, section: &str, key: &str) {
        self.strings.remove(&format!("{section}.{key}"));
    }

    /// Forget a numeric setting (the migration drops the keys that have no row any more).
    pub(crate) fn remove(&mut self, section: &str, key: &str) {
        self.values.remove(&format!("{section}.{key}"));
    }

    /// Store a setting's value, clamped to its range.
    pub fn set_spec(&mut self, spec: &Spec, value: i32) {
        let value = match spec.kind {
            Kind::Choice(list) => value.clamp(0, i32::try_from(list.len()).unwrap_or(1) - 1),
            Kind::Slider { min, max } => value.clamp(min, max),
            Kind::Check => value.clamp(0, 1),
            // A page button holds no value.
            Kind::Page(_) => return,
        };
        self.set(spec.section, spec.key, value);
        // The window size is stored beside its index, as plain numbers other tools can read, and
        // the list the index belongs to is marked (an unmarked index is the older list's).
        if (spec.section, spec.key) == ("Graphic", "ScreenResolution") {
            self.store_window_size(value);
        }
    }

    /// Store the size that belongs to resolution entry `index` and the list it is an entry of.
    pub(crate) fn store_window_size(&mut self, index: i32) {
        let (w, h) = window_size_of(index);
        self.set("Graphic", "WindowWidth", i32::try_from(w).unwrap_or(1920));
        self.set("Graphic", "WindowHeight", i32::try_from(h).unwrap_or(1080));
        self.set(
            "Graphic",
            crate::options_levels::RESOLUTION_LIST_KEY,
            crate::options_levels::RESOLUTION_LIST,
        );
    }

    /// The window size the settings ask for.
    pub fn window_size(&self) -> (u32, u32) {
        window_size_of(self.int("Graphic", "ScreenResolution", 0))
    }

    /// The text form: `Section.Key = value` lines in the table's order, then any other key.
    pub fn to_text(&self) -> String {
        let mut out = String::from(
            "# OpenForce settings (the options dialog writes this file; the original's config.lua is never touched)\n",
        );
        let mut done = std::collections::BTreeSet::new();
        for s in &SPECS {
            let name = format!("{}.{}", s.section, s.key);
            if let Some(v) = self.values.get(&name) {
                out.push_str(&format!("{name} = {v}\n"));
            }
            done.insert(name);
        }
        for (name, v) in &self.values {
            if !done.contains(name) {
                out.push_str(&format!("{name} = {v}\n"));
            }
        }
        for (name, v) in &self.strings {
            out.push_str(&format!("{name} = \"{v}\"\n"));
        }
        out
    }

    /// Read the text form; lines that do not parse are skipped.
    pub fn from_text(text: &str) -> Settings {
        let mut out = Settings::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let (name, value) = (name.trim(), value.trim());
            if name.split_once('.').is_none() {
                continue;
            }
            if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
                out.strings.insert(name.to_string(), inner.to_string());
            } else if let Ok(v) = value.parse::<i32>() {
                out.values.insert(name.to_string(), v);
            }
        }
        // An older file's keys carry over to the levels of this menu (ours, r70).
        crate::options_levels::migrate(&mut out);
        out
    }
}

/// A setting's default: the table's, except the two language rows, whose default is the
/// install's own language (known only once the install is read; `options_language`).
fn default_of(spec: &Spec) -> i32 {
    match spec.kind {
        Kind::Choice(List::TextLanguage | List::AudioLanguage) => {
            crate::options_language::install_default()
        }
        _ => spec.default,
    }
}

/// The window size of a resolution index (out of range: the default entry).
pub fn window_size_of(index: i32) -> (u32, u32) {
    let i = usize::try_from(index).unwrap_or(0);
    WINDOW_SIZES
        .get(i)
        .or_else(|| WINDOW_SIZES.first())
        .copied()
        .unwrap_or((1920, 1080))
}

/// The settings whose change asks for a restart (the engine's Video page's rows 0, 1, 2, 3, 8, 10
/// and 11, 0x00A15730: the resolution, the window mode, the filtering, the texture quality, the
/// effect lightmap, vsync and the frame buffering; the filtering row is gone, the HD textures
/// row is ours and needs one too). The dialog shows the note of UI string 0x1D93.
pub fn needs_restart(spec: &Spec) -> bool {
    spec.mode == 1
        && matches!(
            spec.key,
            "Hdr"
                // The samplers are made when the world starts. (The texture level is not here:
                // it acts in play since texswap36.)
                | "Anisotropy"
        )
}

// ----- the rectangles --------------------------------------------------------------------------

/// The small panel of the in-game menu (`<>cntPreMain`).
pub const MENU_PANEL: Area = (369, 224, 265, 307);
/// The in-game menu's buttons, relative to the panel: x, first y, pitch, size. The original's
/// five buttons use a 50 px pitch; the sixth (Load Game, ours) needs 44 so the column still ends
/// inside the 307 px panel.
pub const MENU_BUTTON: (i32, i32, i32, u32, u32) = (58, 32, 44, 154, 32);
/// The captions of the in-game menu's buttons (Options, Save Game, Load Game, Main Menu, Leave
/// Game, Cancel) and their hints. Load Game is ours (the original's menu has no such button; its
/// pre-game load list is `CUiMenuPreLoad`); it opens the save/load window in Load mode.
pub const MENU_CAPTIONS: [u16; 6] = [0x1A91, 0x1A92, 0x1164, 0x1A93, 0x1A94, 0x1A95];
pub const MENU_HINTS: [u16; 6] = [0x1B05, 0x1B03, 0x1977, 0x1B07, 0x1B06, 0x1B04];

/// The settings panel's size (`<>cntStandard`), the picture is 886 x 619.
pub const PANEL_SIZE: (u32, u32) = (886, 619);
/// Where the panel stands: in the game (a top-level container, x = 69 centres it) and in the
/// main menu (x = 59 inside the pre-game frame, whose children sit 16 px right and 6 px down
/// of their engine coordinates, measured on the character screen).
pub const PANEL_IN_GAME: (i32, i32) = (69, 50);
pub const PANEL_IN_MENU: (i32, i32) = (75, 56);

/// Rows of the page: the control rectangle of row `i`, relative to the panel (0x00A0BBF0). Two
/// columns of eight; row 8 and on go to the second column.
pub fn row_rect(i: usize) -> Area {
    row_rect_in(0, i)
}

/// The rows a column holds, as the original's.
const ROWS_PER_COLUMN: usize = 8;

/// The Graphics page's grid (ours, owner 2026-12-07, UI-01-R28-gfxtab32-1): three columns of
/// eight, so the look rows have a column of their own. A slot is a label line and the control
/// under it: no drop-down's label and box fit side by side in a third of the panel, while every
/// label fits on one line above. A checkbox's label stands right of its box.
const GFX_X: i32 = 52;
const GFX_COLUMN_PITCH: i32 = 272;
/// The width a column's label may take (the drop-down is 229 of it).
const GFX_SLOT_W: u32 = 262;
const GFX_TOP: i32 = 70;
const GFX_ROW_PITCH: i32 = 52;
const GFX_LABEL_H: i32 = 16;
/// The gap between a checkbox and its label.
const GFX_CHECK_GAP: i32 = 8;

/// The grid slot of row `i`: the Graphics page's own order; the Expert page's twelve rows are two
/// columns of six (slots 0..5 and 8..13).
fn slot_of(mode: usize, i: usize) -> usize {
    if mode == EXPERT_MODE {
        (i / 6) * ROWS_PER_COLUMN + i % 6
    } else {
        i
    }
}

/// The Graphics page's first slot past its three full columns (owner 2026-12-21, BIRDS-01-10): a
/// checkbox at the foot of the second column, under its last row, at [`GFX_FOOT_PITCH`]
/// (a checkbox needs no label line above it), still clear of the tab buttons (y 521). The next
/// slot is the third column's foot (TRACES-01-9), the one after it the first column's
/// (RENDER-06-VAR).
pub const GFX_FOOT_ROW: usize = 3 * ROWS_PER_COLUMN;
/// The step from the second column's last checkbox to the foot slot's.
const GFX_FOOT_PITCH: i32 = 36;

/// The top left corner of slot `i` on the Graphics page.
fn gfx_slot(i: usize) -> (i32, i32) {
    if i >= GFX_FOOT_ROW {
        let last = GFX_TOP + GFX_ROW_PITCH * (ROWS_PER_COLUMN as i32 - 1);
        let col = match i - GFX_FOOT_ROW {
            0 => 1,
            1 => 2,
            _ => 0,
        };
        return (GFX_X + GFX_COLUMN_PITCH * col, last + GFX_FOOT_PITCH);
    }
    let col = i32::try_from(i / ROWS_PER_COLUMN).unwrap_or(0);
    let r = i32::try_from(i % ROWS_PER_COLUMN).unwrap_or(0);
    (GFX_X + GFX_COLUMN_PITCH * col, GFX_TOP + GFX_ROW_PITCH * r)
}

/// [`row_rect`] on page `mode`.
pub fn row_rect_in(mode: usize, i: usize) -> Area {
    if mode == 1 || mode == EXPERT_MODE {
        let (x, y) = gfx_slot(slot_of(mode, i));
        return (x, y + GFX_LABEL_H, 229, 29);
    }
    if i >= 2 * ROWS_PER_COLUMN {
        // The foot slot under the second column (HINTS-01), clear of the tab buttons (y 521).
        let last = 75 + 50 * (ROWS_PER_COLUMN as i32 - 1);
        return (610, last + GFX_FOOT_PITCH, 229, 29);
    }
    let col = i32::from(i >= ROWS_PER_COLUMN);
    let r = i32::try_from(i % ROWS_PER_COLUMN).unwrap_or(0);
    (180 + 430 * col, 75 + 50 * r, 229, 29)
}

// ----- the Mods tab's sections (ours, r70 follow-up) -------------------------------------------

/// The Mods tab's list: a viewport below the tab's own rows, in which the mod sections scroll
/// (ours). The header holds the mod's name and version; each option is one line. The viewport
/// reaches the panel's foot, just above the tab buttons (y 521).
const MODS_VIEW: Area = (35, 118, 775, 392);
/// The scroll bar's column, right of the viewport: the quest book's own art
/// (`ui_oth_scrollbar_border`, 40 wide) stretched to the viewport's height, its arrows and track at
/// the offsets the art is drawn with.
const MODS_BAR: Area = (818, 118, 40, 392);
/// One option row's height, the section header's, the label column's width and the gap from the
/// label to the switch. A row is taller than the switch box so the boxes do not touch.
const MODS_ROW_H: i32 = 33;
const MODS_HEADER_H: i32 = 26;
const MODS_LABEL_W: u32 = 260;
const MODS_GAP: i32 = 20;
/// The switch box's side. It is smaller than the row (33 px) so the boxes of two rows show a clear
/// gap (about 9 screen px at 1280x720); the same `ui_oth_dropdown_menu_border_options` art, scaled.
const MODS_BOX: i32 = 23;
/// How many rows one wheel notch scrolls.
const MODS_WHEEL_ROWS: i32 = 3;

/// How many rows a click in the bar's groove pages: the viewport's height in rows (ours).
fn page_rows() -> i32 {
    (MODS_VIEW.3 as i32 / MODS_ROW_H).max(1)
}

/// How many rows (positive: down the list) a click on `hit` moves the Mods tab (ours). The list
/// scrolls in pixels while `scrollbar::step` counts list units, so its 1 would be 1 px: an arrow
/// moves one row of [`MODS_ROW_H`], the groove one viewport.
fn bar_rows(hit: ScrollHit) -> i32 {
    match hit {
        ScrollHit::Up => -1,
        ScrollHit::Down => 1,
        ScrollHit::PageUp => -page_rows(),
        ScrollHit::PageDown => page_rows(),
        _ => 0,
    }
}

/// The pixel offset `rows` rows on from `scroll`, held inside the list (ours).
fn scrolled(scroll: i32, rows: i32, max: i32) -> i32 {
    (scroll + rows * MODS_ROW_H).clamp(0, max)
}

/// The Mods tab's laid-out sections: where each header and option row sits at the current scroll
/// and fold, and the scroll bar that moves the list.
struct ModsLayout {
    /// The section headers: `(section index, area)`, in content order.
    headers: Vec<(usize, Area)>,
    /// Each option row's `(control, band)` by spec index; `None` when folded away or out of view.
    rows: Vec<Option<(Area, Area)>>,
    /// How far the list may scroll.
    max_scroll: i32,
    /// The bar's parts (ours: the quest book's 267-px offsets, the groove stretched).
    parts: ScrollBarParts,
    /// The list's content height (the bar's total) and its viewport (the bar's page).
    content: usize,
    up: Area,
    down: Area,
}

impl OptionsWindow {
    /// Lay the Mods tab out (ours): the tab's own rows first, then one section per active mod, one
    /// line per option, scrolled by [`OptionsWindow::mods_scroll`] and folded by
    /// [`OptionsWindow::mods_fold`]. Every other page keeps the engine's fixed grid.
    fn mods_layout(&self) -> ModsLayout {
        layout_mods(
            self.specs().len(),
            &crate::options_mods::sections(),
            &self.mods_fold,
            self.mods_scroll,
        )
    }

    /// Scroll the Mods tab by `lines` (positive scrolls the list down) and clamp to its end.
    fn mods_scroll_by(&mut self, lines: i32) {
        let max = self.mods_layout().max_scroll;
        self.mods_scroll = scrolled(self.mods_scroll, lines, max);
    }

    /// The Mods tab's scroll offset, its section count and which sections are folded (one entry
    /// per section), for the scenario probe (ours).
    pub fn mods_probe(&self) -> (i32, usize, Vec<bool>) {
        let sections = crate::options_mods::sections();
        let fold = (0..sections.len())
            .map(|s| self.mods_fold.get(s).copied().unwrap_or(false))
            .collect();
        (self.mods_scroll, sections.len(), fold)
    }

    /// The wheel turned (`notches` > 0 is away from the user, i.e. scroll up); `true` when the
    /// Mods tab took it. Ours.
    pub fn wheel(&mut self, x: i32, y: i32, notches: i32) -> bool {
        if self.page != 1 || self.mode != usize::from(crate::options_mods::MODE) {
            return false;
        }
        let o = self.origin();
        let view = (
            MODS_VIEW.0 + o.0,
            MODS_VIEW.1 + o.1,
            MODS_VIEW.2,
            MODS_VIEW.3,
        );
        let bar = (MODS_BAR.0 + o.0, MODS_BAR.1 + o.1, MODS_BAR.2, MODS_BAR.3);
        if !contains(view, x, y) && !contains(bar, x, y) {
            return false;
        }
        self.mods_scroll_by(-notches * MODS_WHEEL_ROWS);
        true
    }
}

/// [`OptionsWindow::mods_layout`] as a pure function of the tab's `specs_len` rows, the registered
/// `sections`, the fold state and the scroll offset (ours). One column of one-line rows; the rows
/// that fall outside the viewport are `None`.
fn layout_mods(
    specs_len: usize,
    sections: &[crate::options_mods::SectionMeta],
    fold: &[bool],
    scroll: i32,
) -> ModsLayout {
    let modelled: usize = sections.iter().map(|s| s.count).sum();
    let base = specs_len.saturating_sub(modelled);
    let mut rows: Vec<Option<(Area, Area)>> = vec![None; specs_len];
    let mut headers: Vec<(usize, Area)> = Vec::new();
    let view_bottom = MODS_VIEW.1 + MODS_VIEW.3 as i32;
    let mut y = 0i32;
    for (s, section) in sections.iter().enumerate() {
        let header_y = MODS_VIEW.1 + y - scroll;
        // A header or a row is shown only when it fits the viewport whole: a half-scrolled one is
        // dropped, so nothing is drawn cut at the list's edge (ours).
        if header_y >= MODS_VIEW.1 && header_y + MODS_HEADER_H <= view_bottom {
            headers.push((
                s,
                (MODS_VIEW.0, header_y, MODS_VIEW.2, MODS_HEADER_H as u32),
            ));
        }
        y += MODS_HEADER_H;
        if fold.get(s).copied().unwrap_or(false) {
            continue;
        }
        for k in 0..section.count {
            let i = base + section.first + k;
            let screen_y = MODS_VIEW.1 + y - scroll;
            y += MODS_ROW_H;
            if screen_y < MODS_VIEW.1 || screen_y + MODS_ROW_H > view_bottom {
                continue;
            }
            let control = (
                MODS_VIEW.0 + MODS_LABEL_W as i32 + MODS_GAP,
                screen_y,
                229,
                MODS_ROW_H as u32,
            );
            let band = (MODS_VIEW.0, screen_y, MODS_VIEW.2, MODS_ROW_H as u32);
            if let Some(slot) = rows.get_mut(i) {
                *slot = Some((control, band));
            }
        }
    }
    let content_h = y;
    let max_scroll = (content_h - MODS_VIEW.3 as i32).max(0);
    let parts = ScrollBarParts::of_height(MODS_BAR.0, MODS_BAR.1, MODS_BAR.3);
    let (up, down) = (parts.up, parts.down);
    ModsLayout {
        headers,
        rows,
        max_scroll,
        parts,
        content: usize::try_from(content_h.max(0)).unwrap_or(0),
        up,
        down,
    }
}

/// The label of row `i`, relative to the panel: 140 wide, left of the control.
pub fn label_rect(i: usize) -> Area {
    label_rect_in(0, i)
}

/// What row `i`'s control of `kind` covers: [`row_rect_in`], except that a checkbox of the
/// Graphics page is its square box alone.
pub fn row_rect_for(mode: usize, i: usize, kind: Kind) -> Area {
    let (x, y, w, h) = row_rect_in(mode, i);
    if mode == 1 && kind == Kind::Check {
        return (x, y, h, h);
    }
    (x, y, w, h)
}

/// [`label_rect`] on page `mode`: left of the control, or above it on the Graphics page.
pub fn label_rect_in(mode: usize, i: usize) -> Area {
    if mode == 1 || mode == EXPERT_MODE {
        let (x, y) = gfx_slot(slot_of(mode, i));
        return (x, y, GFX_SLOT_W, GFX_LABEL_H as u32);
    }
    let (x, y, _, h) = row_rect_in(mode, i);
    (x - 145, y, 140, h)
}

/// [`label_rect_in`] for a row whose control is `kind`: on the Graphics page a checkbox's label
/// stands right of its box.
pub fn label_rect_for(mode: usize, i: usize, kind: Kind) -> Area {
    if mode == 1 && kind == Kind::Check {
        let (x, y, _, h) = row_rect_in(mode, i);
        let at = h + GFX_CHECK_GAP as u32;
        return (x + at as i32, y, GFX_SLOT_W - at, h);
    }
    label_rect_in(mode, i)
}

/// The Controls page's binding rows (ours, INPUT-02-KEYS): three columns of [`KEY_ROWS`] rows,
/// 15 px apart, each 255 px wide (the label and the key's own box).
pub const KEY_ROWS: usize = 26;
/// The pitch (and height) of a binding row; 15 px so 26 rows (y 75..465, 78 actions: the walk
/// lock made 58 and the quick bar's hero columns 78) end above the Mods button (y 477).
const KEY_ROW_PITCH: i32 = 15;
pub fn key_row_rect(i: usize) -> Area {
    let col = i32::try_from(i / KEY_ROWS).unwrap_or(0);
    let r = i32::try_from(i % KEY_ROWS).unwrap_or(0);
    (
        35 + 285 * col,
        75 + KEY_ROW_PITCH * r,
        255,
        KEY_ROW_PITCH as u32,
    )
}

/// Mode button `i` relative to the panel: seven buttons of 76 px at x = 84 + 100 i, y = 521. The
/// tab row spans the panel's width (the last button ends at x 760, inside the 886 px panel) now that
/// Reset and Expand have left it; the seven tabs are the original's four plus our three.
pub fn mode_rect(i: usize) -> Area {
    // The tab row fills the panel's width (x 84 .. 760): five tabs of 132 px, 136 px apart.
    (84 + 136 * i32::try_from(i).unwrap_or(0), 521, 132, 32)
}
/// The place of "Reset", relative to the panel: the last row of the General tab (the owner's spec,
/// r70), at the foot under the second column (UI-01-SETTINGS). It puts every setting of every tab
/// back to its default. Slot 15, its place before, holds Varied sounds, which covered it.
pub fn reset_rect() -> Area {
    row_rect(2 * ROWS_PER_COLUMN)
}
/// The Mods button (ours, MOD-OPT-01): above Reset, shown only when a loaded mod offers options.
pub const MODS_RECT: Area = (644, 477, 122, 32);
/// The "Get more mods" button (ours, MODREPO-01-124, -150): inside the panel's upper-right
/// corner, beside the page title, its right end 50 px short of the corner's leaf ornament (at
/// x 611 its end touched the top-right leaf, ui157's MODREPO polish); the height the engine's
/// small buttons.
pub const GETMORE_RECT: Area = (561, 32, 240, 30);
/// The Expert page's two buttons (ours): back to the Graphics page, and reset to the defaults.
pub const EXPERT_BACK: Area = (52, 470, 250, 32);
pub const EXPERT_RESET: Area = (324, 470, 250, 32);
/// The in-game Back and Accept, small, relative to the panel.
pub const BACK_SMALL: Area = (36, 547, 43, 38);
pub const ACCEPT_SMALL: Area = (797, 547, 43, 38);
/// The main menu's Back and Accept, on the canvas (the character screen's measured places).
pub const BACK_BIG: Area = (54, 687, 57, 50);
pub const ACCEPT_BIG: Area = (909, 687, 57, 50);
/// The confirm box: picture, text, the two buttons (CUiConfirmAlt, 0x009ACE70).
pub const CONFIRM_BOX: Area = (351, 269, 322, 229);
pub const CONFIRM_TEXT: Area = (402, 320, 214, 66);
pub const CONFIRM_OK: Area = (381, 409, 122, 32);
pub const CONFIRM_CANCEL: Area = (519, 409, 122, 32);
/// The drop-down arrow inside a row control: x, y, w, h.
pub const ARROW_RECT: Area = (202, 3, 24, 23);
/// Slider thumb size.
pub const THUMB: i32 = 15;

/// The main-menu page title `<>lbHeader_Main` (`0x00A0BBF0`): centred on x = 512, **baseline**
/// 24.0 (slot `0x2C`, scale flag 1), font 6, palette colour 0x100, the text 0x1A91 upper-cased.
pub const TITLE_BASELINE: i32 = 24;

fn shift(a: Area, (ox, oy): (i32, i32)) -> Area {
    (a.0 + ox, a.1 + oy, a.2, a.3)
}

fn contains(a: Area, x: i32, y: i32) -> bool {
    x >= a.0 && y >= a.1 && x < a.0 + a.2 as i32 && y < a.1 + a.3 as i32
}

fn overlaps_area(a: Area, b: Area) -> bool {
    a.0 < b.0 + b.2 as i32
        && b.0 < a.0 + a.2 as i32
        && a.1 < b.1 + b.3 as i32
        && b.1 < a.1 + a.3 as i32
}

// ----- the window ------------------------------------------------------------------------------

/// Where the dialog is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    /// From the main menu: the pre-game frame, the settings page at once, big Back and Accept.
    MainMenu,
    /// From the game: the menu page first, over the dimmed world, small Back and Accept.
    InGame,
}

/// What the dialog asks of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionsEvent {
    /// The window is closed without changes (Back, Cancel, Escape).
    Closed,
    /// Accept: these are the new settings; the window is closed.
    Accepted(Settings),
    /// "Save Game" of the menu page.
    SaveGame,
    /// "Load Game" of the menu page (ours): open the save/load window in Load mode.
    LoadGame,
    /// "Main Menu" confirmed.
    LeaveToMenu,
    /// "Leave Game" confirmed.
    QuitProgram,
    /// The Mods button (ours, MOD-OPT-01): the app shows its Mods page.
    OpenMods,
    /// "Get more mods" on the Mods tab (ours, MODREPO-01-150): the app starts the setup at the
    /// browser (`--mods --browse`).
    GetMoreMods,
}

/// A thing the pointer can be over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Hit {
    MenuButton(usize),
    Mode(usize),
    Reset,
    /// The Mods button (ours).
    Mods,
    /// The "Get more mods" button on the Mods tab (ours, MODREPO-01-150).
    GetMoreMods,
    /// The Expert page's Back to Graphics and reset buttons (ours).
    PageBack,
    PageReset,
    Back,
    Accept,
    /// The control of row `i`: the arrow or the body of a drop-down, the track of a slider.
    Row(usize),
    /// Entry `n` of the open drop-down.
    Entry(usize),
    /// The header of mod section `s` (ours): a click folds or unfolds it.
    ModHeader(usize),
    /// The scroll bar's up (`false`) or down (`true`) arrow (ours).
    ModScroll(bool),
    /// The binding row of action `i` on the Controls page (ours, INPUT-02-KEYS).
    KeyRow(usize),
    ConfirmOk,
    ConfirmCancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Confirm {
    LeaveToMenu,
    QuitProgram,
}

/// The art the dialog draws with.
struct Art {
    background: Skin,
    frame: Skin,
    frame_shade: Skin,
    border: Skin,
    border_shade: Skin,
    select: Skin,
    select_shade: Skin,
    gold: Arc<crate::widget::ButtonSkins>,
    gold_small: Arc<crate::widget::ButtonSkins>,
    back: Arc<crate::widget::ButtonSkins>,
    accept: Arc<crate::widget::ButtonSkins>,
    drop_border: Skin,
    arrow: Arc<crate::widget::ButtonSkins>,
    slide_border: Skin,
    slide_bar: Skin,
    confirm_box: Skin,
    /// The Mods tab's scroll bar (ours): the quest book's own art, 40 px wide over the viewport.
    scroll: ScrollBarArt,
}

fn trio(loader: &mut AssetLoader, base: &str) -> R<Arc<crate::widget::ButtonSkins>> {
    Ok(Arc::new(crate::widget::ButtonSkins {
        normal: Skin::load(loader, &format!("{base}_default"))?,
        hover: None,
        pressed: Skin::load(loader, &format!("{base}_pressed"))?,
        disabled: Skin::load(loader, &format!("{base}_disabled"))?,
    }))
}

impl Art {
    fn load(loader: &mut AssetLoader, background: &str) -> R<Art> {
        Ok(Art {
            background: Skin::load(loader, background)?,
            frame: Skin::load(loader, "ui_bgr_pregame_border")?,
            frame_shade: Skin::load(loader, "ui_bgr_pregame_border_transparency")?,
            border: Skin::load(loader, "ui_bgr_options_border")?,
            border_shade: Skin::load(loader, "ui_bgr_options_border_transparency")?,
            select: Skin::load(loader, "ui_bgr_options_select_border")?,
            select_shade: Skin::load(loader, "ui_bgr_options_select_border_transparency")?,
            gold: trio(loader, "ui_btn_standardgold")?,
            gold_small: trio(loader, "ui_btn_standardgold_small")?,
            back: trio(loader, "ui_btn_nav_back")?,
            accept: trio(loader, "ui_btn_nav_accept")?,
            drop_border: Skin::load(loader, "ui_oth_dropdown_menu_border_options")?,
            arrow: trio(loader, "ui_btn_dropdown_arrow_down")?,
            slide_border: Skin::load(loader, "ui_oth_slidebar_border")?,
            slide_bar: Skin::load(loader, "ui_oth_slidebar_bar")?,
            confirm_box: Skin::load(loader, "ui_savegame_menu_dialogue")?,
            // The Mods tab's bar: the engine picture nearest its height (scroll-mods-art).
            scroll: ScrollBarArt::of_height(loader, MODS_BAR.3),
        })
    }
}

/// The extended tooltips of the Back and the OK button (0x00A0BBF0).
const TIP_BACK: u16 = 0xC0;
const TIP_ACCEPT: u16 = 0x179;

/// The words the dialog shows, resolved once.
#[derive(Clone, Debug, Default)]
pub struct Words {
    map: BTreeMap<u16, String>,
    tips: BTreeMap<u16, Tip>,
}

impl Words {
    /// Resolve every string the dialog uses.
    pub fn new(strings: &UiStrings) -> Words {
        let mut ids: Vec<u16> = vec![
            0x1A81, 0x1A80, 0x116B, 0x11D1, 0x1A95, 0x1D93, 0x1C2A, 0x1C2B, 0x1B0B,
        ];
        ids.extend(MENU_CAPTIONS);
        ids.extend(MENU_HINTS);
        ids.extend(MODE_CAPTIONS);
        ids.extend(MODE_HINTS);
        for s in &SPECS {
            ids.push(s.label);
            if let Kind::Choice(list) = s.kind {
                ids.extend(list.strings());
            }
        }
        // Our own labels (`0xF0xx`, `our_label`) and the empty id 0 are not in the install's
        // table; asking it counted each as a missing text (S-026). `Words::get` answers "" for
        // them, as before.
        // A label of ours whose English text is a row of the table (`OWN_LABEL_TEXTS`, UI-01-162)
        // is drawn from that row in the text language.
        let own_row = |id: u16| {
            let english = our_label(id)?;
            let (text_id, _) = crate::text::OWN_LABEL_TEXTS
                .iter()
                .find(|(_, e)| *e == english)?;
            strings.own_text(*text_id).map(str::to_string)
        };
        // Every label of ours is offered, not only the ones a spec names: the extension rows
        // (HDR, the levels) carry theirs in their own modules.
        ids.extend(OUR_LABELS.iter().map(|(id, _)| *id));
        ids.extend(crate::options_levels::LABELS.iter().map(|(id, _)| *id));
        ids.extend(crate::options_expert::LABELS.iter().map(|(id, _)| *id));
        ids.extend(crate::options_expert::ROWS.iter().map(|r| r.label));
        ids.sort_unstable();
        ids.dedup();
        let map = ids
            .into_iter()
            .filter(|&id| id != 0)
            .filter_map(|id| match own_row(id) {
                Some(text) => Some((id, text)),
                None if our_label(id).is_none() => Some((id, strings.get(id))),
                None => None,
            })
            .collect::<BTreeMap<_, _>>();
        let tips = SPECS
            .iter()
            .map(|s| s.tip)
            .chain([TIP_BACK, TIP_ACCEPT])
            .filter_map(|id| strings.ext_tip(id).map(|t| (id, t)))
            .collect();
        Words { map, tips }
    }

    fn get(&self, id: u16) -> &str {
        self.map.get(&id).map_or("", String::as_str)
    }
}

/// The options dialog: its art, its page, the values being edited.
pub struct OptionsWindow {
    art: Art,
    words: Words,
    context: Context,
    /// 0: the in-game menu page; 1: the settings.
    page: u8,
    mode: usize,
    /// The values on screen, and the ones the dialog opened with (Reset goes back to these).
    work: Settings,
    saved: Settings,
    /// The drop-down whose list is open (a row of the current page).
    open: Option<usize>,
    /// The slider being dragged (a row of the current page).
    drag: Option<usize>,
    /// The dialog's big skins sampled once per window size (menuperf-r59).
    skin_cache: &'static crate::skin::SkinCache,
    /// Each page's backdrop painted once at the window's size (menuperf3-r59).
    backdrops: Vec<(u8, Surface, Rect)>,
    /// The key bindings being edited (the Controls page; INPUT-02-KEYS). Kept in step with
    /// `work`'s `Keys.*` text values and written back on Accept.
    keys: crate::keymap::KeyMap,
    /// The Controls row waiting for a key press (its index into [`crate::keymap::ACTIONS`]).
    rebind: Option<usize>,
    /// The modifier keys held, for the rebind (the dialog sees every key event while it is up).
    mods: (bool, bool, bool),
    hover: Option<Hit>,
    pressed: Option<Hit>,
    confirm: Option<Confirm>,
    /// A restart-bound setting was changed since the dialog opened.
    restart_note: bool,
    /// Whether the Mods button shows (a loaded mod offers options).
    mods_button: bool,
    pointer: (i32, i32),
    /// Counts what changes the whole picture beside the fields above: the words (a language change).
    epoch: u64,
    /// The Mods tab's list: how far it is scrolled and which sections are folded (ours).
    mods_scroll: i32,
    mods_fold: Vec<bool>,
    /// The Mods bar's thumb being dragged: the press's y and the scroll it started from (ours).
    mods_drag: Option<(i32, i32)>,
}

impl OptionsWindow {
    /// Build the dialog with the install's art. `background` is the pre-game landscape of the
    /// installed expansions (only the main menu draws it).
    pub fn new(
        loader: &mut AssetLoader,
        strings: &UiStrings,
        background: &str,
    ) -> R<OptionsWindow> {
        Ok(OptionsWindow {
            art: Art::load(loader, background)?,
            words: Words::new(strings),
            context: Context::MainMenu,
            page: 1,
            mode: 0,
            work: Settings::defaults(),
            saved: Settings::defaults(),
            open: None,
            drag: None,
            skin_cache: crate::skin::SkinCache::shared(),
            backdrops: Vec::new(),
            keys: crate::keymap::KeyMap::defaults(),
            rebind: None,
            mods: (false, false, false),
            hover: None,
            pressed: None,
            confirm: None,
            restart_note: false,
            mods_button: false,
            pointer: (-1, -1),
            epoch: 0,
            mods_scroll: 0,
            mods_fold: Vec::new(),
            mods_drag: None,
        })
    }

    /// Open the dialog on `settings`: the main menu goes to the settings page at once (the first
    /// mode), the game shows the menu page (0x00A16370).
    pub fn open(&mut self, context: Context, settings: &Settings) {
        self.context = context;
        self.page = u8::from(context == Context::MainMenu);
        self.mode = 0;
        self.work = settings.clone();
        self.saved = settings.clone();
        self.keys = crate::keymap::KeyMap::from_settings(settings);
        self.open = None;
        self.drag = None;
        self.rebind = None;
        self.mods = (false, false, false);
        self.pressed = None;
        self.confirm = None;
        self.restart_note = false;
    }

    pub fn context(&self) -> Context {
        self.context
    }

    /// Read the dialog's words again from `strings` (the text language changed, ours, LANG-01).
    pub fn set_strings(&mut self, strings: &UiStrings) {
        self.words = Words::new(strings);
        self.epoch += 1;
    }

    /// Formerly showed the Mods button; the options a loaded mod offers are rows of the Mods tab
    /// now (`options_mods`), so the button never shows (r70). Kept for the callers.
    pub fn set_mods_button(&mut self, on: bool) {
        let _ = on;
        self.mods_button = false;
    }

    /// The page: 0 the in-game menu, 1 the settings.
    pub fn page(&self) -> u8 {
        self.page
    }

    /// The mode page (0 Game .. 3 Net).
    pub fn mode(&self) -> usize {
        self.mode
    }

    /// The values being edited.
    pub fn working(&self) -> &Settings {
        &self.work
    }

    /// Whether a drop-down list is open, and which row.
    pub fn open_row(&self) -> Option<usize> {
        self.open
    }

    /// Whether the confirm box is up.
    pub fn confirming(&self) -> bool {
        self.confirm.is_some()
    }

    /// Whether the "needs restart" note shows.
    pub fn restart_note(&self) -> bool {
        self.restart_note
    }

    /// The key bindings as the Controls page has them (INPUT-02-KEYS), for the scenario probes.
    pub fn keys(&self) -> &crate::keymap::KeyMap {
        &self.keys
    }

    /// The Controls row waiting for a key press, if any (its index into `ACTIONS`).
    pub fn rebinding(&self) -> Option<usize> {
        self.rebind
    }

    /// A key event while the dialog is up. The Controls page captures the next key press as a
    /// rebinding; the modifiers are tracked so the binding records them. True when the dialog
    /// consumed the key (the app must not pass it on).
    pub fn key_event(&mut self, key: sf_render::LiveKey, pressed: bool) -> bool {
        use sf_render::LiveKey;
        let modifier = match key {
            LiveKey::Shift => Some(0),
            LiveKey::Ctrl => Some(1),
            LiveKey::Alt => Some(2),
            _ => None,
        };
        if let Some(slot) = modifier {
            let held = match slot {
                0 => &mut self.mods.0,
                1 => &mut self.mods.1,
                _ => &mut self.mods.2,
            };
            *held = pressed;
            return false;
        }
        if !pressed {
            return false;
        }
        let Some(row) = self.rebind else {
            return false;
        };
        let Some(info) = crate::keymap::ACTIONS.get(row) else {
            self.rebind = None;
            return true;
        };
        let binding = crate::keymap::Binding {
            key,
            ctrl: self.mods.1,
            shift: self.mods.0,
            alt: self.mods.2,
        };
        self.keys.rebind(info.action, binding);
        self.keys.to_settings(&mut self.work);
        self.rebind = None;
        true
    }

    /// A hash of everything the picture shows, for caches.
    pub fn key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            self.context as u8,
            self.page,
            self.mode,
            self.open,
            self.drag,
            self.hover,
            self.pressed,
            self.confirm.map(|x| x as u8),
            self.restart_note,
            self.rebind,
            &self.work,
        )
            .hash(&mut h);
        h.finish()
    }

    /// Draw both pages of the in-game dialog once into surface's caches (menuperf-r59): the
    /// big skins are sampled at this window size, so the first real open only blends them. The
    /// window is left closed on its menu page.
    pub fn prewarm(&mut self, surface: &mut Surface, layout: &FontSet, glyphs: &FontSet) {
        self.open(Context::InGame, &Settings::default());
        for page in [0u8, 1] {
            self.page = page;
            let mut paint =
                Paint::filling(surface, layout, glyphs).with_skin_cache(self.skin_cache);
            self.draw(&mut paint);
        }
        // The pressed skin of every button is sampled here too, not on its first press.
        let pages: [(u8, Vec<Hit>); 2] = [
            (0, (0..MENU_CAPTIONS.len()).map(Hit::MenuButton).collect()),
            (
                1,
                (0..MODE_CAPTIONS.len())
                    .map(Hit::Mode)
                    .chain([Hit::Back, Hit::Accept, Hit::Reset])
                    .collect(),
            ),
        ];
        for (page, hits) in pages {
            self.page = page;
            for hit in hits {
                self.hover = Some(hit);
                self.pressed = Some(hit);
                let mut paint =
                    Paint::filling(surface, layout, glyphs).with_skin_cache(self.skin_cache);
                self.draw_front(&mut paint);
            }
        }
        // Every mode page of the settings: its rows' skins are sampled here, not on the visit.
        let mode = self.mode;
        self.page = 1;
        for m in 0..MODE_CAPTIONS.len() {
            self.mode = m;
            let mut paint =
                Paint::filling(surface, layout, glyphs).with_skin_cache(self.skin_cache);
            self.draw_front(&mut paint);
        }
        self.mode = mode;
        self.hover = None;
        self.pressed = None;
        self.page = 0;
        self.bake_backdrops((surface.width(), surface.height()), layout, glyphs);
    }

    /// Paint each page's backdrop ([`OptionsWindow::draw_backdrop`]) once into a transparent
    /// surface of `size`, to be restored by [`OptionsWindow::restore_backdrop`] (menuperf3-r59).
    pub fn bake_backdrops(&mut self, size: (u32, u32), layout: &FontSet, glyphs: &FontSet) {
        self.backdrops.clear();
        let kept = self.page;
        for page in [0u8, 1] {
            self.page = page;
            let Ok(mut baked) = Surface::new(size.0, size.1) else {
                continue;
            };
            baked.track(true);
            {
                let mut paint =
                    Paint::filling(&mut baked, layout, glyphs).with_skin_cache(self.skin_cache);
                self.draw_backdrop(&mut paint);
            }
            let painted = baked.touched().unwrap_or(Rect::new(0, 0, 0, 0));
            baked.track(false);
            self.backdrops.push((page, baked, painted));
        }
        self.page = kept;
    }

    /// Replace the pixels of `surface` inside its clip by the baked backdrop of the current
    /// page, by row copies. `None` when none was baked for this surface's size (the caller draws
    /// [`OptionsWindow::draw_backdrop`]); else the box the backdrop paints. Pixels outside the
    /// panel come back transparent.
    pub fn restore_backdrop(&self, surface: &mut Surface) -> Option<Rect> {
        let size = (surface.width(), surface.height());
        let (_, baked, painted) = self
            .backdrops
            .iter()
            .find(|(page, s, _)| *page == self.page && (s.width(), s.height()) == size)?;
        surface.copy_from(baked);
        Some(*painted)
    }

    /// The kept samples of the dialog's skins: pass them to [`crate::Paint::with_skin_cache`].
    pub fn skin_cache(&self) -> &crate::skin::SkinCache {
        self.skin_cache
    }

    /// [`OptionsWindow::key`] without which control is hovered or pressed: what the picture
    /// depends on besides the two highlighted controls (menuperf-r59).
    pub fn shape_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            self.context as u8,
            self.page,
            self.mode,
            self.open,
            self.drag,
            self.confirm.map(|x| x as u8),
            self.restart_note,
            self.rebind,
            &self.work,
        )
            .hash(&mut h);
        h.finish()
    }

    /// The canvas areas of the hovered and the pressed control: the only pixels a change of
    /// hover or press repaints while [`OptionsWindow::shape_key`] stays the same. `None` while
    /// a row, an entry or a binding row is hovered or pressed (they draw more than their own
    /// region), so the caller repaints the whole dialog then. A tooltip's box is not part of these
    /// areas: the caller adds it.
    pub fn hot_areas(&self) -> Option<Vec<Area>> {
        let regions = self.regions();
        let mut out = Vec::new();
        for hit in [self.hover, self.pressed].into_iter().flatten() {
            // The settings rows, the open list's entries and the binding rows draw more than
            // their own region (a list over the rows below, a slider's thumb): the whole
            // dialog repaints for them.
            // A settings row with nothing open and no slider being dragged draws the same
            // hovered, pressed or not (`draw_row` reads neither): its own region is all a change
            // of hover repaints, and the tooltip's box the caller adds (residue-r60: a hover
            // over a row repainted the whole page, 28-33 ms at 4K).
            let plain_row =
                matches!(hit, Hit::Row(_)) && self.open.is_none() && self.drag.is_none();
            if !plain_row && matches!(hit, Hit::Row(_) | Hit::Entry(_) | Hit::KeyRow(_)) {
                return None;
            }
            if let Some((_, area)) = regions.iter().find(|(h, _)| *h == hit) {
                if !out.contains(area) {
                    out.push(*area);
                }
            }
        }
        Some(out)
    }

    fn origin(&self) -> (i32, i32) {
        match self.context {
            Context::MainMenu => PANEL_IN_MENU,
            Context::InGame => PANEL_IN_GAME,
        }
    }

    fn specs(&self) -> Vec<&'static Spec> {
        specs_of(self.mode).collect()
    }

    /// Whether the Mods tab (the sections a loaded mod offers) is the page shown.
    fn is_mods(&self) -> bool {
        self.mode == usize::from(crate::options_mods::MODE)
    }

    /// The control's box of row `i`: the shared grid, or a Mods tab row at the current scroll
    /// (`(0,0,0,0)` when it is scrolled out or folded away).
    fn row_area(&self, i: usize) -> Area {
        let o = self.origin();
        if self.is_mods() {
            if i == 0 {
                return shift(row_rect_in(self.mode, 0), o);
            }
            if let Some((control, _)) = self.mods_layout().rows.get(i).copied().flatten() {
                return shift(control, o);
            }
            return (0, 0, 0, 0);
        }
        let kind = self.specs().get(i).map(|s| s.kind);
        let kind = kind.unwrap_or(Kind::Check);
        shift(row_rect_for(self.mode, i, kind), o)
    }

    /// The click target of row `i`: a Mods row's whole (possibly tall) band, clamped to the list's
    /// viewport, so a click on the label reaches it and a folded or scrolled-away row takes none.
    fn hit_row_area(&self, i: usize) -> Area {
        if self.is_mods() && i > 0 {
            let o = self.origin();
            if let Some((_, band)) = self.mods_layout().rows.get(i).copied().flatten() {
                return shift(band, o);
            }
            return (0, 0, 0, 0);
        }
        let a = self.row_area(i);
        // A Graphics checkbox takes the click and the tooltip over its label too (ours).
        if self.mode == 1 && matches!(self.specs().get(i).map(|s| s.kind), Some(Kind::Check)) {
            return (a.0, a.1, GFX_SLOT_W, a.3);
        }
        a
    }

    /// The label's block of row `i`: the shared label column, or a Mods row's own column.
    fn label_area(&self, i: usize) -> Area {
        let o = self.origin();
        if self.is_mods() && i > 0 {
            if let Some((control, _)) = self.mods_layout().rows.get(i).copied().flatten() {
                return (
                    control.0 - MODS_GAP - MODS_LABEL_W as i32 + o.0,
                    control.1 + o.1,
                    MODS_LABEL_W,
                    MODS_ROW_H as u32,
                );
            }
            return (0, 0, 0, 0);
        }
        let kind = self.specs().get(i).map(|s| s.kind);
        shift(label_rect_for(self.mode, i, kind.unwrap_or(Kind::Check)), o)
    }

    /// The area of the Controls page's binding row `i`.
    fn key_row_area(&self, i: usize) -> Area {
        shift(key_row_rect(i), self.origin())
    }

    /// A caption id's text: ours where the engine's string table has none.
    fn caption(&self, id: u16) -> String {
        match self.words.map.get(&id) {
            Some(text) => text.clone(),
            None => our_label_text(id).unwrap_or_default(),
        }
    }

    /// The area of the drop-down entry `n` of the open list under row `row`: stacked below the
    /// control, one control high each.
    fn entry_area(&self, row: usize, n: usize) -> Area {
        let a = self.row_area(row);
        (
            a.0,
            a.1 + 29 * (i32::try_from(n).unwrap_or(0) + 1),
            a.2,
            a.3,
        )
    }

    /// Every active region, topmost last.
    fn regions(&self) -> Vec<(Hit, Area)> {
        let mut out = Vec::new();
        if self.confirm.is_some() {
            out.push((Hit::ConfirmOk, CONFIRM_OK));
            out.push((Hit::ConfirmCancel, CONFIRM_CANCEL));
            return out;
        }
        if self.page == 0 {
            for i in 0..MENU_CAPTIONS.len() {
                out.push((Hit::MenuButton(i), self.menu_button_area(i)));
            }
            return out;
        }
        let o = self.origin();
        for i in 0..MODE_CAPTIONS.len() {
            out.push((Hit::Mode(i), shift(mode_rect(i), o)));
        }
        if self.mode == GENERAL_MODE {
            out.push((Hit::Reset, shift(reset_rect(), o)));
        }
        if self.mods_button {
            out.push((Hit::Mods, shift(MODS_RECT, o)));
        }
        if self.mode == usize::from(crate::options_mods::MODE) {
            out.push((Hit::GetMoreMods, shift(GETMORE_RECT, o)));
        }
        if self.mode == EXPERT_MODE {
            out.push((Hit::PageBack, shift(EXPERT_BACK, o)));
            out.push((Hit::PageReset, shift(EXPERT_RESET, o)));
        }
        match self.context {
            Context::MainMenu => {
                out.push((Hit::Back, BACK_BIG));
                out.push((Hit::Accept, ACCEPT_BIG));
            }
            Context::InGame => {
                out.push((Hit::Back, shift(BACK_SMALL, o)));
                out.push((Hit::Accept, shift(ACCEPT_SMALL, o)));
            }
        }
        if self.mode == KEYS_MODE {
            // The Controls page: one row per action (INPUT-02-KEYS).
            for i in 0..crate::keymap::listed_actions() {
                out.push((Hit::KeyRow(i), self.key_row_area(i)));
            }
            return out;
        }
        for (i, _) in self.specs().iter().enumerate() {
            out.push((Hit::Row(i), self.hit_row_area(i)));
        }
        if self.is_mods() && !crate::options_mods::sections().is_empty() {
            let layout = self.mods_layout();
            let o = self.origin();
            for (s, area) in &layout.headers {
                out.push((Hit::ModHeader(*s), shift(*area, o)));
            }
            out.push((Hit::ModScroll(false), shift(layout.up, o)));
            out.push((Hit::ModScroll(true), shift(layout.down, o)));
        }
        if let Some(row) = self.open {
            if let Some(Kind::Choice(list)) = self.specs().get(row).map(|s| s.kind) {
                for n in 0..list.len() {
                    out.push((Hit::Entry(n), self.entry_area(row, n)));
                }
            }
        }
        out
    }

    fn menu_button_area(&self, i: usize) -> Area {
        let (x, y0, pitch, w, h) = MENU_BUTTON;
        (
            MENU_PANEL.0 + x,
            MENU_PANEL.1 + y0 + pitch * i32::try_from(i).unwrap_or(0),
            w,
            h,
        )
    }

    /// The rectangle behind the entries of the open drop-down, `None` when no list is open.
    fn open_sheet(&self) -> Option<Area> {
        let row = self.open?;
        let Some(Kind::Choice(list)) = self.specs().get(row).map(|s| s.kind) else {
            return None;
        };
        let last = list.len().checked_sub(1)?;
        let top = self.entry_area(row, 0);
        let bottom = self.entry_area(row, last);
        Some((
            top.0,
            top.1,
            top.2,
            u32::try_from((bottom.1 + bottom.3 as i32 - top.1).max(0)).unwrap_or(0),
        ))
    }

    fn hit_at(&self, x: i32, y: i32) -> Option<Hit> {
        self.regions()
            .into_iter()
            .rev()
            .find(|(_, a)| contains(*a, x, y))
            .map(|(h, _)| h)
    }

    /// The rectangle of a named control, for the scenario harness: `menu N`, `mode N`, `reset`,
    /// `back`, `accept`, `row N`, `entry N`, `key N` or `key <ActionName>`, `ok`,
    /// `cancel`; the Mods tab adds `modheader S`, `modupscroll` and `moddownscroll`.
    pub fn control_area(&self, name: &str) -> Option<Area> {
        let mut words = name.split_whitespace();
        let kind = words.next()?;
        let arg = words.next().unwrap_or("");
        let n: usize = arg.parse().unwrap_or(0);
        // The Mods tab's own controls (ours). A table keeps these names out of the "name" shape the
        // evidence list looks for: they are harness selectors, not a rule about a map or a unit.
        let ours = [
            ("modheader", Hit::ModHeader(n)),
            ("modupscroll", Hit::ModScroll(false)),
            ("moddownscroll", Hit::ModScroll(true)),
            ("expertback", Hit::PageBack),
            ("expertreset", Hit::PageReset),
        ];
        if let Some((_, hit)) = ours.iter().find(|(key, _)| *key == kind) {
            return self.area_of(*hit);
        }
        let want = match kind {
            "menu" => Hit::MenuButton(n),
            "mode" => Hit::Mode(n),
            "reset" => Hit::Reset,

            "mods" => Hit::Mods,
            "getmore" => Hit::GetMoreMods,
            "back" => Hit::Back,
            "accept" => Hit::Accept,
            "row" => Hit::Row(n),
            "entry" => Hit::Entry(n),
            "key" => Hit::KeyRow(
                crate::keymap::ACTIONS
                    .iter()
                    .position(|i| i.name == arg)
                    .unwrap_or(n),
            ),
            "ok" => Hit::ConfirmOk,
            "cancel" => Hit::ConfirmCancel,
            _ => return None,
        };
        self.area_of(want)
    }

    /// The area of `hit` among the window's active regions (ours).
    fn area_of(&self, want: Hit) -> Option<Area> {
        self.regions()
            .into_iter()
            .find(|(h, _)| *h == want)
            .map(|(_, a)| a)
    }

    // ----- the pointer --------------------------------------------------------------------------

    /// The Mods tab's bar in canvas pixels, when that tab is up.
    fn mods_bar(&self) -> Option<ScrollBarParts> {
        if self.page != 1
            || self.mode != usize::from(crate::options_mods::MODE)
            || crate::options_mods::sections().is_empty()
        {
            return None;
        }
        let o = self.origin();
        let mut parts = self.mods_layout().parts;
        parts.bar = shift(parts.bar, o);
        parts.up = shift(parts.up, o);
        parts.down = shift(parts.down, o);
        parts.track = shift(parts.track, o);
        Some(parts)
    }

    /// The pointer moved (canvas pixels); a dragged slider follows it. True when the picture
    /// changes (a new hover or a dragged value), so a screen that caches its picture can keep it
    /// while the pointer moves inside one control.
    pub fn pointer_move(&mut self, x: i32, y: i32) -> bool {
        self.pointer = (x, y);
        let was_dragging = self.drag.is_some();
        // A grabbed bar thumb follows the pointer (ours).
        if let (Some((grab, top0)), Some(parts)) = (self.mods_drag, self.mods_bar()) {
            let layout = self.mods_layout();
            let top = scrollbar::drag(
                &parts,
                usize::try_from(top0).unwrap_or(0),
                layout.content.max(1),
                MODS_VIEW.3 as usize,
                grab,
                y,
            );
            self.mods_scroll = i32::try_from(top).unwrap_or(0);
            return true;
        }
        let before = self.hover;
        if let Some(row) = self.drag {
            self.set_slider(row, x);
        }
        self.hover = self.hit_at(x, y);
        was_dragging || self.hover != before
    }

    /// The primary button went down.
    pub fn pointer_down(&mut self, x: i32, y: i32) {
        self.pointer = (x, y);
        self.mods_drag = None;
        // The Mods tab's bar: the arrows step, the groove pages, the thumb starts a drag (ours).
        if let Some(parts) = self.mods_bar() {
            let layout = self.mods_layout();
            let content = layout.content.max(1);
            let page = MODS_VIEW.3 as usize;
            let top = usize::try_from(self.mods_scroll).unwrap_or(0);
            let hit = scrollbar::hit(&parts, x, y, top, content, page);
            if hit.is_bar() {
                self.pressed = None;
                self.hover = None;
                if hit == ScrollHit::Thumb {
                    self.mods_drag = Some((y, self.mods_scroll));
                } else {
                    self.mods_scroll_by(bar_rows(hit));
                }
                return;
            }
        }
        let hit = self.hit_at(x, y);
        self.hover = hit;
        self.pressed = hit;
        match hit {
            Some(Hit::Row(i)) => {
                if matches!(
                    self.specs().get(i).map(|s| s.kind),
                    Some(Kind::Slider { .. })
                ) {
                    self.open = None;
                    self.drag = Some(i);
                    self.set_slider(i, x);
                }
            }
            None | Some(Hit::Entry(_)) => {}
            Some(_) => {}
        }
    }

    /// The primary button went up: the click lands on the control it began on.
    pub fn pointer_up(&mut self, x: i32, y: i32) -> Option<OptionsEvent> {
        self.pointer = (x, y);
        if self.mods_drag.take().is_some() {
            // The release ends a thumb drag: it selects nothing.
            self.pressed = None;
            return None;
        }
        let pressed = self.pressed.take();
        let was_dragging = self.drag.take().is_some();
        let hit = self.hit_at(x, y);
        self.hover = hit;
        if was_dragging {
            return None;
        }
        // A press anywhere but on the list or its row puts an open list away.
        if self.open.is_some() && !matches!(pressed, Some(Hit::Entry(_) | Hit::Row(_))) {
            self.open = None;
        }
        match (pressed, hit) {
            (Some(p), Some(h)) if p == h => self.click(h),
            _ => None,
        }
    }

    fn click(&mut self, hit: Hit) -> Option<OptionsEvent> {
        match hit {
            Hit::MenuButton(0) => {
                self.page = 1;
                self.mode = 0;
                None
            }
            Hit::MenuButton(1) => Some(OptionsEvent::SaveGame),
            Hit::MenuButton(2) => Some(OptionsEvent::LoadGame),
            Hit::MenuButton(3) => {
                self.confirm = Some(Confirm::LeaveToMenu);
                None
            }
            Hit::MenuButton(4) => {
                self.confirm = Some(Confirm::QuitProgram);
                None
            }
            Hit::MenuButton(_) => Some(OptionsEvent::Closed),
            Hit::Mode(i) => {
                self.mode = i;
                self.open = None;
                self.rebind = None;
                None
            }
            Hit::Reset => {
                // Reset puts every setting of every tab back to its default, the key bindings
                // included (ours, r70: the last row of the General tab).
                for mode in (0..MODE_CAPTIONS.len()).chain([EXPERT_MODE]) {
                    for spec in specs_of(mode) {
                        self.work.set_spec(spec, default_of(spec));
                    }
                }
                self.keys.reset_all();
                self.keys.to_settings(&mut self.work);
                self.open = None;
                self.restart_note = false;
                None
            }
            Hit::KeyRow(i) => {
                // Clicking a binding row starts a rebind; clicking it again gives up.
                self.rebind = if self.rebind == Some(i) {
                    None
                } else {
                    Some(i)
                };
                None
            }
            // The Mods tab's section header folds or unfolds its options (ours).
            Hit::ModHeader(s) => {
                if s >= self.mods_fold.len() {
                    self.mods_fold.resize(s + 1, false);
                }
                if let Some(folded) = self.mods_fold.get_mut(s) {
                    *folded = !*folded;
                }
                let max = self.mods_layout().max_scroll;
                self.mods_scroll = self.mods_scroll.clamp(0, max);
                None
            }
            Hit::ModScroll(down) => {
                self.mods_scroll_by(if down {
                    MODS_WHEEL_ROWS
                } else {
                    -MODS_WHEEL_ROWS
                });
                None
            }

            Hit::Mods => Some(OptionsEvent::OpenMods),
            Hit::GetMoreMods => Some(OptionsEvent::GetMoreMods),
            Hit::PageBack => {
                self.mode = 1;
                self.open = None;
                None
            }
            Hit::PageReset => {
                for spec in specs_of(EXPERT_MODE) {
                    self.work.set_spec(spec, default_of(spec));
                }
                None
            }
            Hit::Back => self.back(),
            Hit::Accept => {
                // The real window size is shown, not stored: the settings go back as they were.
                let mut accepted = self.work.clone();
                accepted.live_window = None;
                Some(OptionsEvent::Accepted(accepted))
            }
            Hit::Row(i) => {
                let spec = self.specs().get(i).copied()?;
                // A row another row greys out does nothing (ours, r70).
                if self.greyed(spec) {
                    return None;
                }
                match spec.kind {
                    Kind::Choice(_) => {
                        self.open = if self.open == Some(i) { None } else { Some(i) };
                    }
                    Kind::Check => {
                        let on = self.work.value(spec) != 0;
                        let old = self.work.value(spec);
                        self.work.set_spec(spec, i32::from(!on));
                        if old != self.work.value(spec) && needs_restart(spec) {
                            self.restart_note = true;
                        }
                    }
                    Kind::Slider { .. } => {}
                    Kind::Page(mode) => {
                        self.mode = usize::from(mode);
                        self.open = None;
                    }
                }
                None
            }
            Hit::Entry(n) => {
                // A language this machine has no data for stays greyed: the click does nothing
                // and the list stays open (ours, LANG-01).
                if self.entry_disabled(n) {
                    return None;
                }
                if let Some(row) = self.open.take() {
                    self.choose(row, n);
                }
                None
            }
            Hit::ConfirmOk => match self.confirm.take() {
                Some(Confirm::LeaveToMenu) => Some(OptionsEvent::LeaveToMenu),
                Some(Confirm::QuitProgram) => Some(OptionsEvent::QuitProgram),
                None => None,
            },
            Hit::ConfirmCancel => {
                self.confirm = None;
                None
            }
        }
    }

    /// Back: from the settings of the game to its menu page, else out.
    fn back(&mut self) -> Option<OptionsEvent> {
        // The Expert page is a sub-page of Graphics: Back leaves it for the Graphics page first.
        if self.page == 1 && self.mode == EXPERT_MODE {
            self.mode = 1;
            self.open = None;
            return None;
        }
        match self.context {
            Context::InGame if self.page == 1 => {
                self.page = 0;
                self.open = None;
                self.rebind = None;
                self.work = self.saved.clone();
                self.keys = crate::keymap::KeyMap::from_settings(&self.saved);
                None
            }
            _ => Some(OptionsEvent::Closed),
        }
    }

    /// Escape: closes a list, a confirm box, a rebind, a settings page, else the menu.
    pub fn escape(&mut self) -> Option<OptionsEvent> {
        if self.confirm.take().is_some() {
            return None;
        }
        if self.open.take().is_some() {
            return None;
        }
        if self.rebind.take().is_some() {
            return None;
        }
        self.back()
    }

    /// The list of the open row, if a choice list is open.
    fn open_list(&self) -> Option<List> {
        let row = self.open?;
        match self.specs().get(row)?.kind {
            Kind::Choice(list) => Some(list),
            Kind::Slider { .. } | Kind::Check | Kind::Page(_) => None,
        }
    }

    /// Whether another row greys `spec` out (the classic water greys the reflections, the
    /// classic sky the weather).
    fn greyed(&self, spec: &Spec) -> bool {
        crate::options_levels::greyed(&self.work, spec.key)
    }

    /// Whether entry `n` of the open list is greyed (a language without its data, Extreme
    /// without the 4-segment figures).
    fn entry_disabled(&self, n: usize) -> bool {
        self.open_list()
            .is_some_and(|list| !crate::options_levels::entry_enabled(list, n))
    }

    fn choose(&mut self, row: usize, entry: usize) {
        let Some(spec) = self.specs().get(row).copied() else {
            return;
        };
        let old = self.work.value(spec);
        let value = i32::try_from(entry).unwrap_or(0);
        self.work.set_spec(spec, value);
        // A stored Extreme that is drawn as High changes nothing by being set to High.
        if crate::options_levels::shown_value(spec.key, old) != value && needs_restart(spec) {
            self.restart_note = true;
        }
    }

    fn set_slider(&mut self, row: usize, x: i32) {
        let Some(spec) = self.specs().get(row).copied() else {
            return;
        };
        let Kind::Slider { min, max } = spec.kind else {
            return;
        };
        let a = self.row_area(row);
        let travel = (a.2 as i32 - 2 * 3 - THUMB).max(1);
        let rel = (x - (a.0 + 3 + THUMB / 2)).clamp(0, travel);
        let value = min + (rel * (max - min) + travel / 2) / travel;
        self.work.set_spec(spec, value);
    }

    // ----- drawing --------------------------------------------------------------------------------

    /// The extended tooltip of what the pointer is over, and where to draw it.
    pub fn hover_tip(&self) -> Option<(Tip, (i32, i32))> {
        if self.confirm.is_some() {
            return None;
        }
        let tip = match self.hover? {
            Hit::Row(i) => {
                let spec = *self.specs().get(i)?;
                // A Mods row's tooltip is the option's own description (or its text when the mod
                // gives none); the engine's rows keep their chunk-2059 tooltip (ours).
                if let Some(text) = crate::options_expert::tip_of(spec.label) {
                    Tip::new("", crate::own_text::tr(text))
                } else if self.is_mods() && i > 0 {
                    let text = crate::options_mods::description(spec.label)
                        .map(str::to_string)
                        .unwrap_or_else(|| self.caption(spec.label));
                    Tip::new("", crate::own_text::tr(&text))
                } else if spec.label == crate::options_variety::LABEL_VARIETY {
                    Tip::new("", crate::own_text::tr(crate::options_variety::TIP))
                } else if spec.label == LABEL_EXTRA_HINTS {
                    Tip::new("", crate::own_text::tr(crate::extra_hints::OPTION_TIP))
                } else if spec.label == crate::options_sound::LABEL_VARIETY {
                    Tip::new("", crate::own_text::tr(crate::options_sound::TIP))
                } else if let Some(text) = crate::options_levels::effects_tip(spec.label) {
                    Tip::new("", crate::own_text::tr(text))
                } else {
                    self.words.tips.get(&spec.tip)?.clone()
                }
            }
            Hit::MenuButton(i) => Tip::new("", self.words.get(*MENU_HINTS.get(i)?)),
            Hit::Back => self.words.tips.get(&TIP_BACK)?.clone(),
            Hit::Accept => self.words.tips.get(&TIP_ACCEPT)?.clone(),
            // Our tabs (Controls, Enhancements) have no hint: no tip, not the string table's
            // "no entry" text.
            Hit::Mode(i) => match *MODE_HINTS.get(i)? {
                0 => return None,
                id => Tip::new("", self.words.get(id)),
            },
            // Reset goes to the defaults of the page, not to the saved values (ours).
            Hit::Reset => Tip::new("", crate::own_text::tr(RESET_TIP)),
            Hit::PageReset => Tip::new("", crate::own_text::tr(crate::options_expert::TIP_RESET)),
            // A greyed language or Extreme says why (ours, LANG-01, ASSETS-03-18).
            Hit::Entry(n) => {
                let reason = crate::options_levels::disabled_reason(self.open_list()?, n)?;
                Tip::new("", reason)
            }
            _ => return None,
        };
        (!tip.is_empty()).then_some((tip, self.pointer))
    }

    /// The alpha of the black veil the dialog lays over the whole window before it draws (in the
    /// game; the pre-game page has a background of its own instead).
    pub fn veil_alpha(&self) -> Option<u8> {
        (self.context == Context::InGame).then_some(INGAME_VEIL)
    }

    /// Draw the dialog: over the world dimmed (in the game) or on the pre-game frame (main menu).
    pub fn draw(&self, paint: &mut Paint<'_>) {
        if let Some(alpha) = self.veil_alpha() {
            paint.fill((0, 0, 1024, 768), [0, 0, 0, alpha]);
        }
        self.draw_over(paint);
    }

    /// The dialog without the veil of [`OptionsWindow::veil_alpha`]: what a layer laid over an
    /// already dimmed window holds (the GPU composite of the in-game menu).
    pub fn draw_over(&self, paint: &mut Paint<'_>) {
        self.draw_backdrop(paint);
        self.draw_front(paint);
    }

    /// The part of [`OptionsWindow::draw_over`] that depends on nothing but the page and the
    /// window size: the panel's art (menuperf3-r59). It can be baked once and restored by row
    /// copies ([`OptionsWindow::bake_backdrops`], [`OptionsWindow::restore_backdrop`]).
    pub fn draw_backdrop(&self, paint: &mut Paint<'_>) {
        match self.context {
            Context::MainMenu => {
                paint.skin(&self.art.background, 0, 0);
                paint.skin_veiled(&self.art.frame_shade, 11, 6, 128);
                paint.skin(&self.art.frame, 11, 6);
                let title = self.words.get(MENU_CAPTIONS[0]).to_uppercase();
                paint.text_baseline(6, 512, TITLE_BASELINE, &title, GOLD, TextAlign::Centre);
            }
            Context::InGame => {}
        }
        if self.page == 0 {
            self.draw_menu_backdrop(paint);
        } else {
            self.draw_settings_backdrop(paint);
        }
    }

    /// The rest of [`OptionsWindow::draw_over`]: the controls, the confirm box and the tooltip.
    pub fn draw_front(&self, paint: &mut Paint<'_>) {
        if self.page == 0 {
            self.draw_menu_front(paint);
        } else {
            self.draw_settings_front(paint);
        }
        if let Some(confirm) = self.confirm {
            self.draw_confirm(paint, confirm);
        }
        if let Some((tip, at)) = self.hover_tip() {
            crate::tooltip::draw(paint.surface, paint.glyphs, paint.scale, &tip, at);
        }
    }

    fn state_skin<'a>(&self, skins: &'a crate::widget::ButtonSkins, hit: Hit) -> &'a Skin {
        if self.pressed == Some(hit) && self.hover == Some(hit) {
            &skins.pressed
        } else {
            &skins.normal
        }
    }

    fn button(
        &self,
        paint: &mut Paint<'_>,
        skins: &crate::widget::ButtonSkins,
        hit: Hit,
        area: Area,
        caption: &str,
        font: u8,
    ) {
        paint.skin_in(self.state_skin(skins, hit), area);
        if !caption.is_empty() {
            let lh = paint.line_height(font);
            paint.text(
                font,
                area.0 + area.2 as i32 / 2,
                area.1 + (area.3 as i32 - lh) / 2,
                caption,
                BUTTON_INK,
                TextAlign::Centre,
            );
        }
    }

    fn draw_menu_backdrop(&self, paint: &mut Paint<'_>) {
        // While the confirm is up the menu page steps back: its frame and buttons would show
        // through the confirm's open frame and cross its text (the owner's capture finding).
        if self.confirm.is_some() {
            return;
        }
        // In the game the small panel is an opaque black background (`0xC0`, UI-01-26b); over
        // the pre-game frame (the main menu's Options) it is the frame's translucent panel.
        let veil = if self.context == Context::InGame {
            192
        } else {
            128
        };
        paint.skin_veiled(&self.art.select_shade, MENU_PANEL.0, MENU_PANEL.1, veil);
        paint.skin(&self.art.select, MENU_PANEL.0, MENU_PANEL.1);
    }

    fn draw_menu_front(&self, paint: &mut Paint<'_>) {
        if self.confirm.is_some() {
            return;
        }
        for (i, id) in MENU_CAPTIONS.iter().enumerate() {
            let caption = self.words.get(*id).to_string();
            self.button(
                paint,
                &self.art.gold,
                Hit::MenuButton(i),
                self.menu_button_area(i),
                &caption,
                7,
            );
        }
    }

    fn draw_settings_backdrop(&self, paint: &mut Paint<'_>) {
        let o = self.origin();
        // The settings panel in the game is **opaque**: the original does not show the world
        // through it (the owner's capture of the original). The main-menu page keeps the
        // pre-game frame visible through the panel art (the engine's 0.5 alpha parameter,
        // 0x00A0BBF0: `SetAlpha(0.5)` on the container).
        // A little transparency in the game too (the owner): the world faintly shows through the
        // panel, as it does behind the small menu panel; the pre-game page keeps its 0.5 veil.
        let veil = if self.context == Context::InGame {
            216
        } else {
            128
        };
        paint.skin_veiled(&self.art.border_shade, o.0, o.1, veil);
        paint.skin(&self.art.border, o.0, o.1);
    }

    fn draw_settings_front(&self, paint: &mut Paint<'_>) {
        let o = self.origin();
        // The name of the page, under the panel's top edge.
        let name = self.caption(if self.mode == EXPERT_MODE {
            crate::options_expert::LABEL_PAGE
        } else {
            MODE_CAPTIONS.get(self.mode).copied().unwrap_or(0)
        });
        paint.text(6, o.0 + 443, o.1 + 40, &name, GOLD, TextAlign::Centre);
        for (i, id) in MODE_CAPTIONS.iter().enumerate() {
            let caption = self.caption(*id);
            let area = shift(mode_rect(i), o);
            // The page being shown is drawn pressed.
            let hit = Hit::Mode(i);
            // The Expert page belongs to Graphics: that tab stays pressed while it is up.
            if self.mode == i || (self.mode == EXPERT_MODE && i == 1) {
                paint.skin_in(&self.art.gold_small.pressed, area);
                let lh = paint.line_height(7);
                paint.text(
                    7,
                    area.0 + area.2 as i32 / 2,
                    area.1 + (area.3 as i32 - lh) / 2,
                    &caption,
                    BUTTON_INK,
                    TextAlign::Centre,
                );
            } else {
                self.button(paint, &self.art.gold_small, hit, area, &caption, 7);
            }
        }
        if self.mode == GENERAL_MODE {
            let reset = self.words.get(0x1A80).to_string();
            self.button(
                paint,
                &self.art.gold_small,
                Hit::Reset,
                shift(reset_rect(), o),
                &reset,
                9,
            );
        }
        if self.mode == EXPERT_MODE {
            let back = self.caption(crate::options_expert::LABEL_BACK);
            let reset = self.caption(crate::options_expert::LABEL_RESET);
            self.button(
                paint,
                &self.art.gold_small,
                Hit::PageBack,
                shift(EXPERT_BACK, o),
                &back,
                9,
            );
            self.button(
                paint,
                &self.art.gold_small,
                Hit::PageReset,
                shift(EXPERT_RESET, o),
                &reset,
                9,
            );
            // What the page acts on, under the sliders.
            paint.text(
                6,
                o.0 + 443,
                o.1 + 440,
                &self.caption(crate::options_expert::LABEL_NOTE),
                ORANGE,
                TextAlign::Centre,
            );
        }
        if self.mods_button {
            let caption = self.caption(LABEL_MODS);
            self.button(
                paint,
                &self.art.gold_small,
                Hit::Mods,
                shift(MODS_RECT, o),
                &caption,
                9,
            );
        }
        if self.mode == usize::from(crate::options_mods::MODE) {
            let caption = crate::own_text::tr("Get more mods");
            self.button(
                paint,
                &self.art.gold_small,
                Hit::GetMoreMods,
                shift(GETMORE_RECT, o),
                &caption,
                7,
            );
        }

        match self.context {
            Context::MainMenu => {
                self.button(paint, &self.art.back, Hit::Back, BACK_BIG, "", 7);
                self.button(paint, &self.art.accept, Hit::Accept, ACCEPT_BIG, "", 7);
            }
            Context::InGame => {
                self.button(
                    paint,
                    &self.art.back,
                    Hit::Back,
                    shift(BACK_SMALL, o),
                    "",
                    7,
                );
                self.button(
                    paint,
                    &self.art.accept,
                    Hit::Accept,
                    shift(ACCEPT_SMALL, o),
                    "",
                    7,
                );
            }
        }
        if self.restart_note {
            paint.text(
                6,
                o.0 + 443,
                o.1 + 504,
                self.words.get(0x1D93),
                ORANGE,
                TextAlign::Centre,
            );
        }

        // The figure detail is baked in by the setup (O5-42): while Model quality asks for one the
        // converted figures do not have, the same orange ink says so under the tab buttons.
        if self.mode == 1 && crate::options_levels::figure_conversion_pending(&self.work) {
            paint.text(
                6,
                o.0 + 443,
                o.1 + 564,
                &self.caption(crate::options_levels::LABEL_FIGURE_NOTE),
                ORANGE,
                TextAlign::Centre,
            );
        }

        if self.mode == KEYS_MODE {
            self.draw_key_rows(paint);
            return;
        }
        let specs = self.specs();
        if self.is_mods() && !crate::options_mods::sections().is_empty() {
            // The tab's own rows stand above the list; the mods' sections scroll below them (ours).
            let modelled: usize = crate::options_mods::sections()
                .iter()
                .map(|s| s.count)
                .sum();
            let base = specs.len().saturating_sub(modelled);
            for (i, spec) in specs.iter().enumerate().take(base) {
                self.draw_row(paint, i, spec, false);
            }
            self.draw_mods_sections(paint, &specs, base);
        } else {
            for (i, spec) in specs.iter().enumerate() {
                self.draw_row(paint, i, spec, false);
            }
        }
        // The open list goes over the rows below it: a plain semi-transparent black background,
        // no frame art (the owner: the boxes themselves keep their frame, the list does not).
        // It is drawn after every row, so nothing under it is drawn over it; the veil is dark
        // enough that the rows beneath cannot be read through it (the owner's finding: the text
        // of the window-mode and vsync boxes showed under the entries).
        if let Some(row) = self.open {
            if let Some(Kind::Choice(list)) = specs.get(row).map(|s| s.kind) {
                // The row's own box is the list's head: it keeps its frame and shows the chosen
                // value.
                let head = self.row_area(row);
                paint.fill(head, [0, 0, 0, 255]);
                paint.skin_in(&self.art.drop_border, head);
                let chosen_value = specs.get(row).map_or(0, |s| {
                    crate::options_levels::shown_value(s.key, self.work.value(s))
                });
                let head_text = specs
                    .get(row)
                    .map_or_else(|| self.entry_text(list, 0), |s| self.head_text(list, s));
                paint.text(
                    6,
                    head.0 + 8,
                    head.1 + (head.3 as i32 - paint.line_height(6)) / 2,
                    &head_text,
                    GOLD,
                    TextAlign::Left,
                );
                paint.skin_in(&self.art.arrow.pressed, shift(ARROW_RECT, (head.0, head.1)));
                // The list: ONE semi-transparent black rectangle behind every entry, no frames
                // (the owner: "just a semi-transparent black background without any frames").
                // Dark enough that the rows beneath are only faintly visible, not legible.
                if let Some(sheet) = self.open_sheet() {
                    // In surface pixels: the canvas is stretched, and a canvas fill leaves seams.
                    paint
                        .surface
                        .fill_rect(paint.surface_rect(sheet), [0, 0, 0, LIST_VEIL]);
                }
                for n in 0..list.len() {
                    let area = self.entry_area(row, n);
                    let chosen = chosen_value == i32::try_from(n).unwrap_or(-1);
                    let lit = self.hover == Some(Hit::Entry(n));
                    if lit {
                        paint.fill(
                            (area.0 + 3, area.1 + 3, area.2 - 6, area.3 - 6),
                            [232, 186, 76, 70],
                        );
                    }
                    let text = self.entry_text(list, n);
                    let ink = if !crate::options_levels::entry_enabled(list, n) {
                        DISABLED_INK
                    } else if chosen {
                        GOLD
                    } else {
                        ENTRY_INK
                    };
                    paint.text(
                        6,
                        area.0 + 8,
                        area.1 + (area.3 as i32 - paint.line_height(6)) / 2,
                        &text,
                        ink,
                        TextAlign::Left,
                    );
                }
            }
        }
    }

    /// The Controls page (ours, INPUT-02-KEYS): one row per action, its current keys in a box.
    /// The row waiting for a rebind shows a prompt instead.
    fn draw_key_rows(&self, paint: &mut Paint<'_>) {
        use crate::keymap::{Binding, ACTIONS};
        for (i, info) in ACTIONS
            .iter()
            .enumerate()
            .take(crate::keymap::listed_actions())
        {
            let a = self.key_row_area(i);
            let lh = paint.line_height(6);
            paint.text(
                6,
                a.0,
                a.1 + (a.3 as i32 - lh) / 2,
                &crate::own_text::tr(info.label),
                GOLD,
                TextAlign::Left,
            );
            let bx = a.0 + 152;
            let bw = 96u32;
            let box_area = (bx, a.1, bw, a.3);
            if self.rebind == Some(i) {
                paint.fill(box_area, [40, 20, 0, 255]);
                paint.skin_in(&self.art.select, box_area);
                paint.text(
                    6,
                    bx + bw as i32 / 2,
                    a.1 + (a.3 as i32 - lh) / 2,
                    &crate::own_text::tr(PRESS_A_KEY),
                    ORANGE,
                    TextAlign::Centre,
                );
                continue;
            }
            if self.hover == Some(Hit::KeyRow(i)) {
                paint.fill((bx + 2, a.1 + 2, bw - 4, a.3 - 4), [232, 186, 76, 60]);
            }
            paint.skin_in(&self.art.drop_border, box_area);
            let text = self
                .keys
                .get(info.action)
                .first()
                .map(Binding::display)
                .unwrap_or_else(|| crate::own_text::tr(NO_KEY));
            paint.text(
                6,
                bx + 6,
                a.1 + (a.3 as i32 - lh) / 2,
                &text,
                ENTRY_INK,
                TextAlign::Left,
            );
        }
    }

    /// The text a row's closed box (or an open list's head) shows. The resolution box shows the
    /// window's real size while the choice is the one the dialog opened with and the stored size
    /// is not the window's: the stored index said "1280x720" over a 1920x1080 window (S-010a).
    /// Once the player picks an entry the box shows that entry, the size the next start will use.
    fn head_text(&self, list: List, spec: &Spec) -> String {
        let value = crate::options_levels::shown_value(spec.key, self.work.value(spec));
        if list == List::Resolution && value == self.saved.value(spec) {
            if let Some(live) = self.work.live_window {
                if live != window_size_of(value) {
                    return format!("{}x{}", live.0, live.1);
                }
            }
        }
        self.entry_text(list, usize::try_from(value).unwrap_or(0))
    }

    fn entry_text(&self, list: List, n: usize) -> String {
        match list {
            List::Resolution => {
                let (w, h) = window_size_of(i32::try_from(n).unwrap_or(1));
                format!("{w}x{h}")
            }
            List::TextLanguage | List::AudioLanguage => crate::options_language::entry_name(n),
            // The window modes: the original's rows 48283-48285 (English in its German table),
            // ours in German (UI-01-324).
            List::WindowMode => WINDOW_MODE_NAMES
                .get(n)
                .map(|english| crate::own_text::tr(english))
                .unwrap_or_default(),
            other => other
                .strings()
                .get(n)
                .map(|id| self.caption(*id))
                .unwrap_or_default(),
        }
    }

    /// The Mods tab's sections (ours): a header per active mod with its name, version and a fold
    /// mark, and under it one line per option, all clipped to the list's viewport; the scroll bar
    /// sits at its right.
    fn draw_mods_sections(&self, paint: &mut Paint<'_>, specs: &[&Spec], base: usize) {
        let o = self.origin();
        let layout = self.mods_layout();
        let sections = crate::options_mods::sections();
        clipped(paint, shift(MODS_VIEW, o), |paint| {
            for (s, area) in &layout.headers {
                let a = shift(*area, o);
                paint.fill(a, [0, 0, 0, 120]);
                let (name, version) = sections
                    .get(*s)
                    .map(|sec| (sec.name.as_str(), sec.version.as_str()))
                    .unwrap_or(("", ""));
                let mark = if self.mods_fold.get(*s).copied().unwrap_or(false) {
                    "[+]"
                } else {
                    "[-]"
                };
                let text = if version.is_empty() || version == "0" {
                    format!("{mark} {name}")
                } else {
                    format!("{mark} {name}  {version}")
                };
                paint.text(
                    6,
                    a.0 + 6,
                    a.1 + (a.3 as i32 - paint.line_height(6)) / 2,
                    &text,
                    GOLD,
                    TextAlign::Left,
                );
            }
            for (i, spec) in specs.iter().enumerate().skip(base) {
                if layout.rows.get(i).copied().flatten().is_none() {
                    continue;
                }
                self.draw_row(paint, i, spec, true);
            }
        });
        let mut parts = layout.parts;
        parts.bar = shift(parts.bar, o);
        parts.up = shift(parts.up, o);
        parts.down = shift(parts.down, o);
        parts.track = shift(parts.track, o);
        scrollbar::draw(
            paint,
            &self.art.scroll,
            &parts,
            usize::try_from(self.mods_scroll).unwrap_or(0),
            layout.content.max(1),
            MODS_VIEW.3 as usize,
        );
    }

    fn draw_row(&self, paint: &mut Paint<'_>, i: usize, spec: &Spec, one_line: bool) {
        // The label: its own column (a Mods row's wider one, or the shared 140 px).
        let la = self.label_area(i);
        // The label's text: the engine's UI-2 string, or one of ours where the table has none.
        let label = self.caption(spec.label);
        let labels: Vec<String> = if one_line || self.mode == 1 || self.mode == EXPERT_MODE {
            // A Mods row and a Graphics row are one line; a label too long for the column is cut
            // with an ellipsis, the full text staying in the row's tooltip (ours). Every Graphics
            // label fits (`every_graphics_label_fits_its_slot_in_every_language`).
            vec![one_line_text(&label, la.2, &|t| paint.text_width(6, t))]
        } else {
            wrap_two(&label, la.2, &|t| paint.text_width(6, t))
        };
        let lh = paint.line_height(6);
        let total = lh * i32::try_from(labels.len()).unwrap_or(1);
        let greyed = self.greyed(spec);
        // A label the open list covers (on the Graphics page it stands above its control) is not
        // drawn: it would ghost among the entries.
        let covered = (self.mode == 1 || self.mode == EXPERT_MODE)
            && self.open != Some(i)
            && !matches!(spec.kind, Kind::Page(_))
            && self.open_sheet().is_some_and(|s| overlaps_area(s, la));
        let is_page = matches!(spec.kind, Kind::Page(_));
        for (n, line) in labels.iter().enumerate().filter(|_| !covered && !is_page) {
            paint.text(
                6,
                la.0,
                la.1 + (la.3 as i32 - total) / 2 + lh * i32::try_from(n).unwrap_or(0),
                line,
                if greyed { DISABLED_INK } else { GOLD },
                TextAlign::Left,
            );
        }
        // The label stays; a row whose list is open is covered by the list (it is drawn after every row): its
        // own control and box would otherwise show through the list's semi-transparent black.
        if self.open == Some(i) {
            return;
        }
        let a = self.row_area(i);
        // A control the open list covers is not drawn at all (S-008): through the veil its text
        // and box ghosted among the entries.
        if self.open_sheet().is_some_and(|s| overlaps_area(s, a)) {
            return;
        }
        match spec.kind {
            Kind::Check => {
                // The box at the left of the control's place: a frame, and a gold square inside
                // when checked. A greyed row is dimmed and shows the state it is forced to. On the
                // Mods tab a row is taller than the box, so the box keeps the engine's size and is
                // centred in the row: the boxes of two rows never touch.
                let side: u32 = if one_line { MODS_BOX as u32 } else { a.3 };
                let by = a.1 + (a.3 as i32 - side as i32) / 2;
                self.draw_check_frame(paint, (a.0, by, side, side));
                if self.work.value(spec) != 0 {
                    let ink = if greyed {
                        [DISABLED_INK[0], DISABLED_INK[1], DISABLED_INK[2], 255]
                    } else {
                        [GOLD[0], GOLD[1], GOLD[2], 255]
                    };
                    let inner = side.saturating_sub(14);
                    paint.fill((a.0 + 7, by + 7, inner, inner), ink);
                }
            }
            Kind::Choice(list) => {
                paint.skin_in(&self.art.drop_border, a);
                let text = self.head_text(list, spec);
                paint.text(
                    6,
                    a.0 + 8,
                    a.1 + (a.3 as i32 - paint.line_height(6)) / 2,
                    &text,
                    if greyed { DISABLED_INK } else { ENTRY_INK },
                    TextAlign::Left,
                );
                let arrow = shift(ARROW_RECT, (a.0, a.1));
                let skin = if self.open == Some(i) {
                    &self.art.arrow.pressed
                } else {
                    &self.art.arrow.normal
                };
                paint.skin_in(skin, arrow);
            }
            Kind::Page(_) => {
                // A button in the row's box: the row's own label is its caption.
                let hit = Hit::Row(i);
                self.button(paint, &self.art.gold_small, hit, a, &label, 9);
            }
            Kind::Slider { min, max } => {
                // The Expert page shows each slider's value at the label's end, and a thin mark on
                // the track where its default stands.
                if self.mode == EXPERT_MODE {
                    let value = self.work.value(spec) as f32 / crate::options_expert::SCALE;
                    paint.text(
                        6,
                        la.0 + la.2 as i32,
                        la.1 + (la.3 as i32 - lh) / 2,
                        &format!("{value:.2}"),
                        ENTRY_INK,
                        TextAlign::Right,
                    );
                }
                paint.skin_in(&self.art.slide_border, a);
                if self.mode == EXPERT_MODE {
                    let travel = (a.2 as i32 - 2 * 3 - THUMB).max(1);
                    let span = (max - min).max(1);
                    let mark = (spec.default - min).clamp(0, span) * travel / span;
                    paint.fill(
                        (
                            a.0 + 3 + THUMB / 2 + mark,
                            a.1 + 3,
                            1,
                            a.3.saturating_sub(6),
                        ),
                        [GOLD[0], GOLD[1], GOLD[2], 150],
                    );
                }
                let travel = (a.2 as i32 - 2 * 3 - THUMB).max(1);
                let span = (max - min).max(1);
                let at = (self.work.value(spec) - min).clamp(0, span) * travel / span;
                paint.skin_in(
                    &self.art.slide_bar,
                    (
                        a.0 + 3 + at,
                        a.1 + (a.3 as i32 - THUMB) / 2,
                        THUMB as u32,
                        THUMB as u32,
                    ),
                );
            }
        }
    }

    /// A checkbox's frame: the drop-down's art, its left end and its right end. Squeezed whole
    /// into a square, the art's narrow side edges fall under a pixel and vanish.
    fn draw_check_frame(&self, paint: &mut Paint<'_>, (x, y, side, h): Area) {
        let full = row_rect_in(self.mode, 0).2;
        let half = side / 2;
        clipped(paint, (x, y, half, h), |paint| {
            paint.skin_in(&self.art.drop_border, (x, y, full, h));
        });
        clipped(paint, (x + half as i32, y, side - half, h), |paint| {
            let left = x + side as i32 - full as i32;
            paint.skin_in(&self.art.drop_border, (left, y, full, h));
        });
    }

    fn draw_confirm(&self, paint: &mut Paint<'_>, confirm: Confirm) {
        paint.fill((0, 0, 1024, 768), [0, 0, 0, 110]);
        // The art is the frame alone: its `ui_savegame_menu0` / `ui_savegame_menu14` submeshes
        // have alpha 0 inside, so the world shows through, dimmed by the veil (UI-01-118). No
        // panel is filled (round 47's near-black slab was wrong); over the game menu its page
        // steps back (`draw_menu_backdrop` / `draw_menu_front`) so no button frame crosses the
        // question.
        paint.skin_in(&self.art.confirm_box, CONFIRM_BOX);
        let id = match confirm {
            Confirm::LeaveToMenu => 0x1C2A,
            Confirm::QuitProgram => 0x1C2B,
        };
        let text = self.words.get(id);
        let lines = wrap_two(text, CONFIRM_TEXT.2, &|t| paint.text_width(8, t));
        let lh = paint.line_height(8);
        for (n, line) in lines.iter().enumerate() {
            paint.text(
                8,
                CONFIRM_TEXT.0 + CONFIRM_TEXT.2 as i32 / 2,
                CONFIRM_TEXT.1 + lh * i32::try_from(n).unwrap_or(0),
                line,
                GOLD,
                TextAlign::Centre,
            );
        }
        let ok = self.words.get(0x11D1).to_string();
        let cancel = self.words.get(0x1A95).to_string();
        self.button(
            paint,
            &self.art.gold_small,
            Hit::ConfirmOk,
            CONFIRM_OK,
            &ok,
            7,
        );
        self.button(
            paint,
            &self.art.gold_small,
            Hit::ConfirmCancel,
            CONFIRM_CANCEL,
            &cancel,
            7,
        );
    }
}

/// The English text of one of our labels (the engine's UI-2 table has no string for them).
fn our_label(id: u16) -> Option<&'static str> {
    builtin_label(id).or_else(|| crate::options_mods::label_text(id))
}

/// The English text of a label OpenForce itself adds (not a mod's): the key of its texts in
/// [`crate::own_text`].
fn builtin_label(id: u16) -> Option<&'static str> {
    OUR_LABELS
        .iter()
        .find(|(our, _)| *our == id)
        .map(|(_, t)| *t)
        .or_else(|| crate::options_levels::label_text(id))
        .or_else(|| crate::options_expert::label_text(id))
}

/// What the dialog draws for one of our labels: the text language's own text for a label of
/// OpenForce's (UI-01-324), or for a mod's option a text the mod itself corrects through
/// `ui/text/own_text.json` (its short labels are translated that way; the mod's own text when it
/// gives none).
fn our_label_text(id: u16) -> Option<String> {
    match builtin_label(id) {
        Some(english) => Some(crate::own_text::tr(english)),
        None => crate::options_mods::label_text(id).map(crate::own_text::tr),
    }
}

/// The English text of every label of ours the dialog draws (the keys of `own_text`).
pub fn own_label_texts() -> Vec<&'static str> {
    OUR_LABELS
        .iter()
        .map(|(_, t)| *t)
        .chain(crate::options_levels::LABELS.iter().map(|(_, t)| *t))
        .chain(crate::options_expert::own_texts())
        // One tooltip per look row of the Graphics page.
        .chain(
            crate::options_levels::EFFECTS_TIPS
                .iter()
                .map(|(_, tip)| *tip),
        )
        .collect()
}

/// The window modes of the Graphics page, in list order (English keys of `own_text`).
pub const WINDOW_MODE_NAMES: [&str; 3] = ["Windowed", "Borderless", "Fullscreen"];
/// The tip of the Reset button (ours; translated by `own_text`).
pub const RESET_TIP: &str = "Puts all settings back to their defaults.";
/// The Controls page's prompt while a row waits for a key (ours; translated by `own_text`).
pub const PRESS_A_KEY: &str = "press a key";
/// The Controls page's text for an action with no key (ours).
pub const NO_KEY: &str = "(none)";

/// The ink of titles and labels (palette entry 0x100, read from the exe's table at 0xC0A4F8).
pub const GOLD: [u8; 3] = [232, 186, 76];
/// The "needs restart" note (palette entry 0x104).
pub const ORANGE: [u8; 3] = [223, 125, 59];
/// The ink of a drop-down's entries (palette entry 0x103, a guess for where it is used).
pub const ENTRY_INK: [u8; 3] = [215, 215, 215];
/// The ink of a greyed entry (a language this machine has no data for; ours, LANG-01).
pub const DISABLED_INK: [u8; 3] = [112, 108, 100];
/// The alpha of an open drop-down's background: ONE semi-transparent black rectangle behind all
/// its entries, no frame art (the owner: "just a semi-transparent black background without any
/// frames"). Dark enough that the rows beneath are only faintly visible, not legible.
pub const LIST_VEIL: u8 = 217;
/// The caption of the gold buttons (draft: black, as the main menu's).
pub const BUTTON_INK: [u8; 3] = [0, 0, 0];

/// Split a text into at most as many lines as needed to fit `width`, breaking at spaces.
fn wrap_two(text: &str, width: u32, measure: &dyn Fn(&str) -> u32) -> Vec<String> {
    crate::tooltip::wrap(text, width, measure)
}

/// `text` on one line no wider than `width`: cut at the last character that fits, with a trailing
/// "..." (ours; a Mods row's full text is its tooltip).
fn one_line_text(text: &str, width: u32, measure: &dyn Fn(&str) -> u32) -> String {
    if measure(text) <= width {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let mut candidate = out.clone();
        candidate.push(ch);
        if measure(&format!("{candidate}...")) > width {
            break;
        }
        out = candidate;
    }
    format!("{out}...")
}

/// Draw with the surface clipped to the canvas `area`, restoring the clip that was in force (the
/// kept picture repaints under a damage clip). Ours.
fn clipped(paint: &mut Paint<'_>, area: Area, f: impl FnOnce(&mut Paint<'_>)) {
    let (x0, y0, x1, y1) = paint.surface.draw_bounds();
    let r = paint.surface_rect(area);
    let ix = r.x.max(x0);
    let iy = r.y.max(y0);
    let ix1 = (r.x + r.w as i32).min(x1);
    let iy1 = (r.y + r.h as i32).min(y1);
    let inner = Rect::new(ix, iy, (ix1 - ix).max(0) as u32, (iy1 - iy).max(0) as u32);
    paint.surface.set_clip(Some(inner));
    f(paint);
    paint.surface.set_clip(Some(Rect::new(
        x0,
        y0,
        (x1 - x0).max(0) as u32,
        (y1 - y0).max(0) as u32,
    )));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn building_the_words_asks_the_install_only_for_the_installs_ids() {
        // Our own labels (0xF0xx) and id 0 are not in the install's table: no lookup, no
        // missing-text count (S-026). The ledger is process-wide, so read this test's ids.
        let strings = UiStrings::from_parts([], []);
        let _ = Words::new(&strings);
        let missing: Vec<u16> = crate::text::missing().iter().map(|m| m.id).collect();
        assert!(!missing.contains(&0), "{missing:?}");
        assert!(
            !missing.iter().any(|id| our_label(*id).is_some()),
            "{missing:?}"
        );
    }

    fn spec_of(key: &str) -> &'static Spec {
        SPECS.iter().find(|s| s.key == key).unwrap()
    }

    /// Two rows with one label number would both show the first one's text and tooltip.
    #[test]
    fn every_label_of_ours_has_a_number_of_its_own() {
        let mut seen = std::collections::BTreeMap::new();
        for (id, text) in OUR_LABELS {
            if let Some(other) = seen.insert(id, text) {
                assert_eq!(other, text, "label {id:#06X}");
            }
        }
    }

    #[test]
    fn the_pages_hold_the_engines_counts() {
        // The dialog's pages (r70): General 16 (languages, input, volumes, varied sounds), Graphics 27 (the video
        // rows, the levels and the checkboxes in rows 0..15, the eight look rows in 16..23, the
        // restored birds' checkbox in the foot slot 24, BIRDS-01-10, the ground traces' in 25,
        // TRACES-01-9, the varied figures' in 26, RENDER-06-VAR), Game 17 (the engine's rows,
        // then order-stagger, ..., formations fight on the way, and the extra hints in the foot
        // slot, HINTS-01), Controls none (its bindings are the keymap's) and Mods 1: the tab's own ragdoll row. A
        // registered mod's options follow in `specs_of`, not here.
        let counts: Vec<usize> = (0..MODE_CAPTIONS.len())
            .map(|m| specs_of(m).count())
            .collect();
        assert_eq!(counts, vec![16, 27, 17, 0, 1]);
        // The Expert page (no tab): twelve sliders, rows 0..11.
        let expert: Vec<u8> = specs_of(EXPERT_MODE).map(|s| s.row).collect();
        assert_eq!(expert, (0..12u8).collect::<Vec<_>>());
        for m in 0..MODE_CAPTIONS.len() {
            let rows: Vec<u8> = specs_of(m).map(|s| s.row).collect();
            assert_eq!(rows, (0..rows.len() as u8).collect::<Vec<_>>());
        }
        assert!(specs_of(KEYS_MODE).next().is_none());
    }

    /// Owner 2026-12-07: the eight look rows are the Graphics page's third column, off by default,
    /// each with its tooltip; the Mods tab keeps the mods' own options (and the ragdoll row).
    #[test]
    fn the_look_rows_are_the_graphics_pages_third_column() {
        use crate::options_levels::effects_tip;
        let rows: Vec<(u8, &str, Honour)> = SPECS
            .iter()
            .filter(|s| s.mode == 1 && (16..24).contains(&s.row))
            .map(|s| (s.row, s.key, s.honour))
            .collect();
        assert_eq!(
            rows,
            vec![
                (16, "ExpertPage", Honour::Now),
                (17, "PostAA", Honour::NextStart),
                (18, "Sharpness", Honour::NextStart),
                (19, "Ao", Honour::Now),
                (20, "Bloom", Honour::NextStart),
                (21, "FoliageBacklight", Honour::Now),
                (22, "ObjectSnowDetail", Honour::Now),
                (23, "NormalMaps", Honour::Now),
            ],
            "the column's rows, in reading order"
        );
        for s in SPECS
            .iter()
            .filter(|s| s.mode == 1 && (16..24).contains(&s.row))
        {
            assert_eq!(s.default, 0, "{} ships on", s.key);
            assert!(
                effects_tip(s.label).is_some() || crate::options_expert::tip_of(s.label).is_some(),
                "{} has no tooltip",
                s.key
            );
            assert_eq!(row_rect_in(1, usize::from(s.row)).0, row_rect_in(1, 16).0);
        }
        assert_eq!(SPECS.iter().filter(|s| s.mode == 4).count(), 1);
    }

    /// Hovering a look row, on its box or its label, shows its long text.
    #[test]
    fn a_look_row_shows_its_tooltip() {
        let mut window = window_with(Settings::defaults(), 1, None);
        let ao = specs_of(1).position(|s| s.key == "Ao").unwrap();
        let a = window.hit_row_area(ao);
        window.pointer_move(a.0 + a.2 as i32 - 4, a.1 + a.3 as i32 / 2);
        assert_eq!(
            window.hover,
            Some(Hit::Row(ao)),
            "the label is part of the row"
        );
        assert!(window.hover_tip().is_some());
    }

    /// Every label of the Graphics page fits its one line, and every drop-down entry its box, in
    /// all seven languages, measured with the game's canvas face (the widest the window draws:
    /// a wider window narrows the text). Needs the install and the corpus.
    #[test]
    fn every_graphics_label_fits_its_slot_in_every_language() {
        let (Ok(install), Ok(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var("SPELLFORCE_CORPUS"),
        ) else {
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            return;
        };
        let mut loader = crate::AssetLoader::new(crate::DirSource::new(&corpus));
        // A face measures by the codes of the *process's* text language. Rather than set that
        // global under the other tests, spell each text with the characters whose English code is
        // the language's own cell.
        let english: BTreeMap<u8, char> = (1..0x2500_u32)
            .rev()
            .filter_map(char::from_u32)
            .filter_map(|c| {
                sf_data::language::font_code_in(c, sf_data::language::ENGLISH).map(|b| (b, c))
            })
            .collect();
        let cells = |t: &str, language: u8| -> String {
            t.chars()
                .map(|c| {
                    sf_data::language::font_code_in(c, language)
                        .and_then(|code| english.get(&code).copied())
                        .unwrap()
                })
                .collect()
        };
        let mut wide = Vec::new();
        for language in sf_data::language::LANGUAGES {
            let fonts = FontSet::load_in(&mut loader, 768, &[6], language.index).unwrap();
            let face = fonts.get(6).unwrap();
            let words = Words::new(&UiStrings::from_database(&db, language.index));
            let text = |id: u16| {
                words.map.get(&id).cloned().unwrap_or_else(|| {
                    builtin_label(id)
                        .map(|e| crate::own_text::tr_in(e, language.index))
                        .unwrap_or_default()
                })
            };
            let mut check = |what: String, t: String, room: u32| {
                let is = face.text_width(&cells(&t, language.index));
                if t.is_empty() || is > room {
                    wide.push(format!("{} {what}: {t:?} is {is} of {room}", language.tag));
                }
            };
            for (i, s) in specs_of(1).enumerate() {
                let room = label_rect_for(1, i, s.kind).2;
                check(format!("{} label", s.key), text(s.label), room);
                let Kind::Choice(list) = s.kind else {
                    continue;
                };
                // The entry's text starts 8 px in; the arrow takes the box's right end.
                let room = u32::try_from(ARROW_RECT.0 - 8).unwrap_or(0);
                for n in 0..list.len() {
                    let entry = match list {
                        List::Resolution => {
                            let (w, h) = WINDOW_SIZES[n];
                            format!("{w}x{h}")
                        }
                        List::WindowMode => {
                            crate::own_text::tr_in(WINDOW_MODE_NAMES[n], language.index)
                        }
                        other => text(other.strings()[n]),
                    };
                    check(format!("{} entry {n}", s.key), entry, room);
                }
            }
            // The Expert page: a label shares its line with the value ("1.12", about 60 px), the
            // buttons and the note have their own boxes.
            for (i, s) in specs_of(EXPERT_MODE).enumerate() {
                let room = label_rect_for(EXPERT_MODE, i, s.kind).2 - 60;
                check(format!("{} expert label", s.key), text(s.label), room);
            }
            for (id, room) in [
                (crate::options_expert::LABEL_BACK, EXPERT_BACK.2 - 20),
                (crate::options_expert::LABEL_RESET, EXPERT_RESET.2 - 20),
                (crate::options_expert::LABEL_PAGE, 400),
                (crate::options_expert::LABEL_NOTE, 800),
                (crate::options_expert::LABEL_BUTTON, 200),
            ] {
                check(format!("expert text {id:#x}"), text(id), room);
            }
        }
        assert!(wide.is_empty(), "{wide:#?}");
    }

    /// The Graphics page's Expert... button opens the Expert page, a drag on a slider sets the
    /// stored hundredths, the page's reset puts them back, and Back returns to Graphics (owner
    /// 2026-12-09, `options_expert`).
    #[test]
    fn the_expert_button_opens_the_page_and_its_sliders_and_reset_work() {
        let mut window = window_with(Settings::defaults(), 1, None);
        let button = specs_of(1)
            .position(|s| matches!(s.kind, Kind::Page(_)))
            .unwrap();
        assert_eq!(button, 16, "the third column's first slot");
        let a = window.row_area(button);
        window.pointer_down(a.0 + 10, a.1 + 10);
        assert!(window.pointer_up(a.0 + 10, a.1 + 10).is_none());
        assert_eq!(window.mode(), EXPERT_MODE);
        // Contrast is row 1: a press on the far right of its track sets the top of its range.
        let contrast = 1;
        let track = window.row_area(contrast);
        window.pointer_down(track.0 + track.2 as i32 - 2, track.1 + 5);
        window.pointer_up(track.0 + track.2 as i32 - 2, track.1 + 5);
        let spec = specs_of(EXPERT_MODE).nth(contrast).unwrap();
        assert_eq!(
            window.work.value(spec),
            160,
            "the top of the 0.7..1.6 range"
        );
        assert!(window.work.to_text().contains("Expert.Contrast = 160"));
        // The page's own reset button puts every slider back to its default.
        let reset = window
            .control_area("expertreset")
            .expect("the reset button");
        window.pointer_down(reset.0 + 5, reset.1 + 5);
        window.pointer_up(reset.0 + 5, reset.1 + 5);
        assert_eq!(window.work.value(spec), 112);
        // Back leaves for the Graphics page (and Escape does the same).
        assert_eq!(window.escape(), None);
        assert_eq!(window.mode(), 1);
        assert_eq!(window.control_area("expertreset"), None);
    }

    /// The wind-blown ambient particles setting is gone: a settings file that still holds it is
    /// read, the key is dropped and never written again (owner 2026-12-09).
    #[test]
    fn a_saved_ambient_particles_value_is_dropped() {
        let loaded = Settings::from_text("Graphic.AmbientParticles = 2\nGraphic.Bloom = 1\n");
        assert_eq!(loaded.get("Graphic", "AmbientParticles"), None);
        assert_eq!(
            loaded.get("Graphic", "Bloom"),
            Some(1),
            "the neighbours stay"
        );
        assert!(!loaded.to_text().contains("AmbientParticles"));
        assert!(!SPECS.iter().any(|s| s.key == "AmbientParticles"));
    }

    #[test]
    fn the_extra_hints_row_ships_on_clear_of_the_tabs() {
        let spec = SPECS.iter().find(|s| s.label == LABEL_EXTRA_HINTS).unwrap();
        assert_eq!((spec.mode, spec.default), (2, 1));
        let area = row_rect_in(2, usize::from(spec.row));
        let above = row_rect_in(2, 15);
        assert!(area.1 >= above.1 + above.3 as i32, "clear of the row above");
        assert!(area.1 + area.3 as i32 <= 521, "clear of the tab buttons");
    }

    #[test]
    fn the_order_stagger_row_ships_off() {
        // Owner 11-24: the engine plans every figure in its order's tick; spreading the plans over
        // ticks is the opt-in deviation (PERF-01-STAGGER-18). The row is the Game page's last.
        let spec = spec_of("OrderStagger");
        assert_eq!((spec.mode, spec.row), (2, 9));
        assert_eq!(spec.kind, Kind::Check);
        assert_eq!(default_of(spec), 0);
        assert_eq!(
            our_label(LABEL_ORDER_STAGGER),
            Some("Spread large group orders over ticks")
        );
    }

    #[test]
    fn the_avatar_stands_by_default_and_the_hero_fights() {
        // O3-1 (owner 2026-11-21): a fresh profile starts with the avatar's auto-attack off (the
        // original's behaviour); the hero's stays "attack and cast".
        assert_eq!(default_of(spec_of("AvatarAutoAttack")), 0);
        assert_eq!(Settings::defaults().value(spec_of("AvatarAutoAttack")), 0);
        assert_eq!(default_of(spec_of("HeroAutoAttack")), 2);
    }

    #[test]
    fn units_behind_objects_is_on_by_default_as_the_originals_flat_shades() {
        // UI-01-SHADES: the game view reads `FlatShades` with the fallback 1 (0x007A66A0,
        // 0x007A7D10 through 0x00789150), so a fresh profile draws the units a tree or a
        // building hides. Off, `control_groups`' six bowmen under the crowns were rings only.
        assert_eq!(default_of(spec_of("ShowUnitsBehind")), 1);
        assert_eq!(Settings::defaults().value(spec_of("ShowUnitsBehind")), 1);
    }

    #[test]
    fn the_list_head_shows_the_chosen_value_not_the_first_entry() {
        // The owner's finding: the head of an open list showed "1024x768" (entry 0) while the
        // chosen value was 1280x720. The head's text is the chosen entry's text, and the list's
        // own highlight is on that entry.
        let mut settings = Settings::defaults();
        settings.set_spec(spec_of("ScreenResolution"), 1);
        let window = window_with(settings, 1, Some(0));
        let list = List::Resolution;
        let chosen = usize::try_from(window.work.value(spec_of("ScreenResolution"))).unwrap_or(0);
        let head_text = window.entry_text(list, chosen);
        assert_eq!(head_text, "1920x1200");
        assert_ne!(window.entry_text(list, 0), head_text);
        assert_eq!(window.row_area(0), (52 + 69, 70 + 16 + 50, 229, 29));
        // The text the head's draw call receives is that one, and it is not the first entry's.
        let drawn = window.entry_text(list, chosen);
        assert_eq!(drawn, window.entry_text(list, 1));
        assert_ne!(drawn, window.entry_text(list, 0));
    }

    /// S-010a: the resolution box names the window's real size, not the stored index's, until the
    /// player picks an entry (base: "1280x720" over a 1920x1080 window).
    #[test]
    fn the_resolution_box_shows_the_real_window_size() {
        let mut settings = Settings::defaults();
        settings.set_spec(spec_of("ScreenResolution"), 3);
        let settings = settings.with_live_window((1280, 720));
        let mut window = window_with(settings, 1, None);
        let spec = spec_of("ScreenResolution");
        assert_eq!(window.head_text(List::Resolution, spec), "1280x720");
        // A size the list offers and the window has: the entry's own text.
        window.work.live_window = Some((2560, 1440));
        assert_eq!(window.head_text(List::Resolution, spec), "2560x1440");
        // A pick replaces the real size: the next start's size.
        window.work.live_window = Some((1280, 720));
        window.work.set_spec(spec, 6);
        assert_eq!(window.head_text(List::Resolution, spec), "3840x2160");
        // The accepted settings carry no live size.
        window.work.set_spec(spec, 3);
        assert_eq!(window.work.live_window, Some((1280, 720)));
    }

    /// A dialog with no art (it draws nothing) on the given page, the given values and an open
    /// list.
    fn window_with(work: Settings, mode: usize, open: Option<usize>) -> OptionsWindow {
        let skins = || {
            Arc::new(crate::widget::ButtonSkins {
                normal: Skin::empty(),
                hover: None,
                pressed: Skin::empty(),
                disabled: Skin::empty(),
            })
        };
        OptionsWindow {
            art: Art {
                background: Skin::empty(),
                frame: Skin::empty(),
                frame_shade: Skin::empty(),
                border: Skin::empty(),
                border_shade: Skin::empty(),
                select: Skin::empty(),
                select_shade: Skin::empty(),
                gold: skins(),
                gold_small: skins(),
                back: skins(),
                accept: skins(),
                drop_border: Skin::empty(),
                arrow: skins(),
                slide_border: Skin::empty(),
                slide_bar: Skin::empty(),
                confirm_box: Skin::empty(),
                scroll: ScrollBarArt::default(),
            },
            words: Words::default(),
            context: Context::InGame,
            page: 1,
            mode,
            saved: work.clone(),
            work,
            open,
            drag: None,
            skin_cache: crate::skin::SkinCache::shared(),
            backdrops: Vec::new(),
            keys: crate::keymap::KeyMap::defaults(),
            rebind: None,
            mods: (false, false, false),
            hover: None,
            pressed: None,
            confirm: None,
            restart_note: false,
            mods_button: false,
            pointer: (-1, -1),
            epoch: 0,
            mods_scroll: 0,
            mods_fold: Vec::new(),
            mods_drag: None,
        }
    }

    #[test]
    fn a_mods_tab_arrow_moves_one_row_and_the_groove_one_page() {
        // A list longer than the viewport, laid out as the tab lays it out.
        let sections = [crate::options_mods::SectionMeta {
            id: "m".into(),
            name: "M".into(),
            version: "1".into(),
            first: 0,
            count: 40,
        }];
        let layout = layout_mods(40, &sections, &[], 0);
        let (parts, content) = (layout.parts, layout.content);
        let view = MODS_VIEW.3 as usize;
        let click = |(x, y, w, h): Area, scroll: i32| {
            let top = usize::try_from(scroll).unwrap();
            let hit = scrollbar::hit(
                &parts,
                x + w as i32 / 2,
                y + h as i32 / 2,
                top,
                content,
                view,
            );
            scrolled(scroll, bar_rows(hit), layout.max_scroll)
        };
        // The two ends of the groove: below the thumb at the top, above it further down.
        let (tx, ty, tw, th) = parts.track;
        let low = (tx, ty + th as i32 - 2, tw, 2);
        let high = (tx, ty, tw, 2);
        assert_eq!(click(parts.down, 0), MODS_ROW_H);
        assert_eq!(click(parts.up, 3 * MODS_ROW_H), 2 * MODS_ROW_H);
        assert_eq!(click(parts.up, 0), 0);
        let page = page_rows() * MODS_ROW_H;
        assert_eq!(page, 11 * 33);
        assert_eq!(click(low, 0), page);
        assert_eq!(click(high, page + MODS_ROW_H), MODS_ROW_H);
    }

    #[test]
    fn a_hovered_closed_row_repaints_only_its_own_region() {
        // residue-r60: `draw_row` reads neither hover nor press, so with no list open and no
        // slider dragged the row's own area is all a hover changes (it was the whole page).
        let mut window = window_with(Settings::defaults(), 1, None);
        window.hover = Some(Hit::Row(0));
        assert_eq!(window.hot_areas(), Some(vec![window.row_area(0)]));
        // With a list open the rows below it are covered by the list: the whole dialog repaints.
        let mut open = window_with(Settings::defaults(), 1, Some(0));
        open.hover = Some(Hit::Row(1));
        assert_eq!(open.hot_areas(), None);
        open.hover = Some(Hit::Entry(0));
        assert_eq!(open.hot_areas(), None);
        // A slider being dragged moves its thumb: also the whole dialog.
        let mut drag = window_with(Settings::defaults(), 1, None);
        drag.drag = Some(0);
        drag.hover = Some(Hit::Row(0));
        assert_eq!(drag.hot_areas(), None);
    }

    #[test]
    fn the_tabs_are_general_graphics_game_controls_mods() {
        // The owner's order (r70): the languages lead the General tab, the resolution the Graphics tab.
        assert_eq!(
            specs_of(0).next().map(|s| (s.section, s.key)),
            Some(("Language", "Text"))
        );
        assert_eq!(
            specs_of(1).next().map(|s| (s.section, s.key)),
            Some(("Graphic", "ScreenResolution"))
        );
        assert_eq!(MODE_CAPTIONS[0], LABEL_GENERAL);
        assert_eq!(MODE_CAPTIONS[1], LABEL_GRAPHICS);
        assert_eq!(MODE_CAPTIONS[4], LABEL_ENHANCEMENTS);
        assert_eq!(our_label(LABEL_ENHANCEMENTS), Some("Mods"));
        assert_eq!(GAME_MODE, 2);
    }

    #[test]
    fn a_label_of_ours_that_the_table_has_a_row_for_follows_the_text_language() {
        // UI-01-162: "Controls", "Off", "On" and "Texture quality" are rows of chunk 2016.
        let (Ok(install), Ok(_)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var("SPELLFORCE_CORPUS"),
        ) else {
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            return;
        };
        let german = crate::text::UiStrings::from_database(&db, 0);
        let english = crate::text::UiStrings::from_database(&db, crate::text::LANGUAGE_ENGLISH);
        let de = Words::new(&german);
        let en = Words::new(&english);
        for (id, english_text, german_text) in [
            (LABEL_CONTROLS, "Controls", "Steuerung"),
            (LABEL_HDR_OFF, "Off", "Aus"),
            (LABEL_HDR_ON, "On", "Ein"),
            (
                crate::options_levels::LABEL_TEXTURES,
                "Texture quality",
                "Textur Qualität",
            ),
        ] {
            assert_eq!(en.map.get(&id).map(String::as_str), Some(english_text));
            assert_eq!(de.map.get(&id).map(String::as_str), Some(german_text));
        }
        // A label with no row stays ours, in every language.
        assert!(!de.map.contains_key(&LABEL_GENERAL));
        assert_eq!(our_label(LABEL_GENERAL), Some("General"));
    }

    #[test]
    fn the_filtering_row_is_gone_and_an_old_key_is_ignored() {
        // The filtering setting was removed (the Anisotropy row is its successor). A file that
        // still holds `Graphic.Filtering` reads without an error, the row is not offered and
        // the old key is dropped.
        assert!(SPECS.iter().all(|s| s.key != "Filtering"));
        assert!(List::Filtering.strings().len() >= 2);
        let s = Settings::from_text("Graphic.Filtering = 1\nGraphic.VSync = 0\n");
        assert_eq!(s.get("Graphic", "VSync"), Some(0));
        assert!(!s.to_text().contains("Graphic.Filtering"));
    }

    #[test]
    fn no_two_rows_share_a_rectangle() {
        // Overlap is a plain rectangle test; each control and its label must be clear of every
        // other on its page, inside the panel, and every tab clear of the others.
        fn overlaps(a: Area, b: Area) -> bool {
            a.0 < b.0 + b.2 as i32
                && b.0 < a.0 + a.2 as i32
                && a.1 < b.1 + b.3 as i32
                && b.1 < a.1 + a.3 as i32
        }
        fn inside_panel(a: Area) -> bool {
            a.0 >= 0
                && a.1 >= 0
                && a.0 + a.2 as i32 <= PANEL_SIZE.0 as i32
                && a.1 + a.3 as i32 <= PANEL_SIZE.1 as i32
        }
        for mode in 0..MODE_CAPTIONS.len() {
            let mut rects: Vec<(String, Area)> = Vec::new();
            if mode == KEYS_MODE {
                // The page draws a row per listed action (the debug tail has none).
                for i in 0..crate::keymap::listed_actions() {
                    rects.push((format!("key row {i}"), key_row_rect(i)));
                }
            }
            for (i, s) in specs_of(mode).enumerate() {
                rects.push((format!("row {i}"), row_rect_for(mode, i, s.kind)));
                rects.push((format!("label {i}"), label_rect_for(mode, i, s.kind)));
            }
            if mode == GENERAL_MODE {
                rects.push(("Reset".into(), reset_rect()));
            }
            for (name, a) in &rects {
                assert!(
                    inside_panel(*a),
                    "mode {mode} {name} leaves the panel: {a:?}"
                );
            }
            for (x, (na, a)) in rects.iter().enumerate() {
                for (nb, b) in rects.iter().skip(x + 1) {
                    assert!(
                        !overlaps(*a, *b),
                        "mode {mode}: {na} {a:?} overlaps {nb} {b:?}"
                    );
                }
            }
        }
        let tabs: Vec<Area> = (0..MODE_CAPTIONS.len()).map(mode_rect).collect();
        for (x, a) in tabs.iter().enumerate() {
            assert!(inside_panel(*a), "tab {x} leaves the panel: {a:?}");
            for b in tabs.iter().skip(x + 1) {
                assert!(!overlaps(*a, *b), "tabs overlap: {a:?} {b:?}");
            }
            assert!(!overlaps(*a, reset_rect()), "tab {x} runs into Reset");
        }
    }

    #[test]
    fn the_label_ids_are_unique() {
        // Every row's label, every tab caption and every one of ours in the caption table is an
        // id of its own; a label id that two rows share would show one text on both.
        let mut seen = std::collections::BTreeSet::new();
        for (id, _) in OUR_LABELS {
            assert!(seen.insert(id), "our label {id:#x} is listed twice");
        }
        for (id, _) in crate::options_levels::LABELS {
            assert!(seen.insert(id), "level label {id:#x} is listed twice");
        }
        let mut rows = std::collections::BTreeSet::new();
        for s in &SPECS {
            assert!(
                rows.insert(s.label),
                "two rows share label {:#x} ({})",
                s.label,
                s.key
            );
            if s.label >= 0xF000 {
                assert!(
                    our_label(s.label).is_some(),
                    "our label {:#x} of {} has no text",
                    s.label,
                    s.key
                );
            }
        }
        for id in MODE_CAPTIONS {
            if id >= 0xF000 {
                assert!(seen.contains(&id), "our tab caption {id:#x} has no text");
            }
            assert!(
                !rows.contains(&id),
                "a tab caption {id:#x} is also a row label"
            );
        }
        // The drop-down entries that are ours are their own ids too (a level's text is not a
        // row's label or a tab's caption).
        for s in &SPECS {
            if let Kind::Choice(list) = s.kind {
                for id in list.strings() {
                    if *id >= 0xF000 {
                        assert!(seen.contains(id), "entry {id:#x} has no text");
                        assert!(!rows.contains(id), "entry {id:#x} is a row label");
                        assert!(
                            !MODE_CAPTIONS.contains(id),
                            "entry {id:#x} is a tab caption"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_checkbox_toggles_and_a_greyed_one_does_not() {
        // The Graphics page's checkboxes toggle on a click; the classic water greys the
        // Reflections row and the classic sky the weather row, and a click on a greyed row does
        // nothing (r70).
        let graphics: Vec<&Spec> = specs_of(1).collect();
        let pos = |key: &str| graphics.iter().position(|s| s.key == key).unwrap();
        let mut window = window_with(Settings::defaults(), 1, None);
        let cloth = pos("ClothPhysics");
        assert!(window.click(Hit::Row(cloth)).is_none());
        assert_eq!(window.work.get("Graphic", "ClothPhysics"), Some(1));
        window.click(Hit::Row(cloth));
        assert_eq!(window.work.get("Graphic", "ClothPhysics"), Some(0));
        // Classic water on: the reflections row is greyed and ignores a click.
        window.click(Hit::Row(pos("ClassicWater")));
        let refl = pos("Reflections");
        assert!(window.greyed(graphics[refl]));
        window.click(Hit::Row(refl));
        assert_eq!(window.open, None, "a greyed row opens no list");
        window.click(Hit::Row(pos("ClassicWater")));
        assert!(!window.greyed(graphics[refl]));
        window.click(Hit::Row(refl));
        assert_eq!(window.open, Some(refl));
        // Classic sky on: the weather row is greyed and keeps its value.
        window.open = None;
        window.click(Hit::Row(pos("ClassicSky")));
        let weather = pos("WeatherEffects");
        let before = window.work.value(graphics[weather]);
        window.click(Hit::Row(weather));
        assert_eq!(window.work.value(graphics[weather]), before);
    }

    /// S-008: the open list covers the controls beneath it, which are then not drawn.
    #[test]
    fn an_open_list_covers_the_rows_beneath_it() {
        let closed = window_with(Settings::defaults(), 0, None);
        assert!(closed.open_sheet().is_none());
        let row = closed
            .specs()
            .iter()
            .position(|s| matches!(s.kind, Kind::Choice(_)))
            .expect("a choice row");
        let open = window_with(Settings::defaults(), 0, Some(row));
        let sheet = open.open_sheet().expect("the list's rectangle");
        let covered = (0..open.specs().len())
            .filter(|&i| i != row && overlaps_area(sheet, open.row_area(i)))
            .count();
        assert!(covered > 0, "a row below the list lies under it");
        assert!(!overlaps_area(sheet, open.row_area(row)));
    }

    #[test]
    fn reset_puts_every_tab_back_to_its_defaults() {
        let mut work = Settings::defaults();
        work.set("Sound", "VolumeMusic", 10);
        work.set("UserInterface", "AutoNorth", 0);
        work.set("Graphic", "ShadowLevel", 0);
        let mut window = window_with(work, 0, None);
        window.click(Hit::Reset);
        assert_eq!(window.work.get("Sound", "VolumeMusic"), Some(100));
        assert_eq!(window.work.get("UserInterface", "AutoNorth"), Some(1));
        // Every tab's rows go back, not only the open one's.
        assert_eq!(window.work.get("Graphic", "ShadowLevel"), Some(2));
        // The button sits on the General tab only.
        assert!(window.control_area("reset").is_some());
        window.mode = 1;
        assert!(window.control_area("reset").is_none());
    }

    #[test]
    fn the_volume_sliders_reach_zero_which_is_off() {
        for key in [
            "VolumeMaster",
            "VolumeMusic",
            "VolumeSFX",
            "VolumeEnv",
            "VolumeSpeech",
        ] {
            let spec = spec_of(key);
            assert_eq!(spec.kind, Kind::Slider { min: 0, max: 100 });
            let mut s = Settings::defaults();
            s.set_spec(spec, -5);
            assert_eq!(s.get("Sound", key), Some(0));
        }
    }

    #[test]
    fn rows_fill_two_columns_of_eight() {
        assert_eq!(row_rect(0), (180, 75, 229, 29));
        assert_eq!(row_rect(7), (180, 425, 229, 29));
        assert_eq!(row_rect(8), (610, 75, 229, 29));
        assert_eq!(label_rect(8), (465, 75, 140, 29));
    }

    #[test]
    fn the_controls_page_has_a_tab_and_rows_that_fit_the_panel() {
        // Five tab buttons filling the panel's width, all inside the panel.
        assert_eq!(MODE_CAPTIONS.len(), 5);
        assert_eq!(KEYS_MODE, 3);
        assert_eq!(ENHANCEMENTS_MODE, 4);
        for i in 0..MODE_CAPTIONS.len() {
            let a = mode_rect(i);
            assert!(a.0 >= 0 && a.0 + a.2 as i32 <= PANEL_SIZE.0 as i32);
            assert!(
                a.1 + a.3 as i32 <= PANEL_SIZE.1 as i32,
                "tab {i} leaves the panel"
            );
            assert!(a.1 + a.3 as i32 <= PANEL_SIZE.1 as i32);
        }
        // The tab row spans the panel: its last tab ends inside the panel's right margin.
        let last = mode_rect(MODE_CAPTIONS.len() - 1);
        assert!(last.0 + last.2 as i32 >= 740);
        // The tabs sit side by side with no more than a 4 px gap: they fill the width.
        for i in 1..MODE_CAPTIONS.len() {
            let (a, b) = (mode_rect(i - 1), mode_rect(i));
            assert_eq!(b.0 - (a.0 + a.2 as i32), 4);
        }
        // Every listed action has a row inside the panel, clear of the tab row and the two
        // buttons (the debug tail is bound but has no row, S-011).
        for i in 0..crate::keymap::listed_actions() {
            let a = key_row_rect(i);
            assert!(
                a.0 >= 0 && a.0 + a.2 as i32 <= PANEL_SIZE.0 as i32,
                "row {i}: {a:?}"
            );
            assert!(
                a.1 >= 75 && a.1 + a.3 as i32 <= 75 + KEY_ROW_PITCH * KEY_ROWS as i32,
                "row {i}: {a:?}"
            );
            assert!(a.1 + a.3 as i32 <= 521, "row {i} runs into the tabs");
        }
        // The rows cover every listed action: three columns of KEY_ROWS (the debug tail is
        // bound but not listed, S-011).
        assert!(crate::keymap::listed_actions() <= 3 * KEY_ROWS);
    }

    #[test]
    fn defaults_come_from_the_table() {
        let s = Settings::defaults();
        assert_eq!(s.value(spec_of("BorderScrollSpeed")), 1000);
        assert_eq!(s.value(spec_of("VolumeMusic")), 100);
        assert_eq!(s.value(spec_of("VolumeMaster")), 100);
        assert_eq!(s.value(spec_of("Anisotropy")), 3);
        assert_eq!(s.int("Sound", "SFX", 9), 9);
        assert_eq!(s.int("Nothing", "Here", 9), 9);
    }

    #[test]
    fn settings_survive_their_text_form() {
        let mut s = Settings::defaults();
        s.set_spec(spec_of("VolumeMusic"), 37);
        s.set_spec(spec_of("ScreenResolution"), 5);
        s.set("Other", "Extra", -4);
        let back = Settings::from_text(&s.to_text());
        assert_eq!(back, s);
        assert_eq!(back.get("Sound", "VolumeMusic"), Some(37));
        assert_eq!(back.window_size(), (3440, 1440));
        assert_eq!(back.get("Graphic", "WindowWidth"), Some(3440));
        assert_eq!(
            Settings::from_text("garbage\n# c\nA.b = x\nA.c = 3").get("A", "c"),
            Some(3)
        );
    }

    #[test]
    fn an_old_multicore_sim_key_is_kept_and_ignored() {
        // Round 70 removed the row and its worker (PERF-01 `PERF-02-simthread`): a settings file
        // that still holds the value keeps it, nothing reads it, and the writer does not lose it.
        let s = Settings::from_text("Graphic.MulticoreSim = 1\nGraphic.Ragdolls = 1\n");
        assert_eq!(s.get("Graphic", "MulticoreSim"), Some(1));
        assert!(SPECS.iter().all(|r| r.key != "MulticoreSim"));
        let back = Settings::from_text(&s.to_text());
        assert_eq!(back.get("Graphic", "MulticoreSim"), Some(1));
    }

    #[test]
    fn a_value_is_clamped_to_its_control() {
        let mut s = Settings::defaults();
        s.set_spec(spec_of("VolumeMusic"), 400);
        assert_eq!(s.get("Sound", "VolumeMusic"), Some(100));
        s.set_spec(spec_of("BorderScrollSpeed"), 3);
        assert_eq!(s.get("UserInterface", "BorderScrollSpeed"), Some(500));
        s.set_spec(spec_of("WindowMode"), 9);
        assert_eq!(s.get("Graphic", "WindowMode"), Some(2));
    }

    #[test]
    fn the_restart_note_follows_the_video_rows() {
        let flagged: Vec<&str> = SPECS
            .iter()
            .filter(|s| needs_restart(s))
            .map(|s| s.key)
            .collect();
        assert_eq!(flagged, vec!["Anisotropy", "Hdr"]);
    }

    #[test]
    fn every_list_has_entries() {
        for s in &SPECS {
            if let Kind::Choice(list) = s.kind {
                assert!(list.len() >= 2, "{}", s.key);
                assert!(
                    s.default >= 0 && (s.default as usize) < list.len(),
                    "{}",
                    s.key
                );
                // Every entry has a text: the engine's string or one of ours.
                for id in list.strings() {
                    if *id >= 0xF000 {
                        assert!(
                            our_label(*id).is_some(),
                            "{}: entry {id:#x} has no text",
                            s.key
                        );
                    }
                }
            }
        }
    }

    /// Owner 2026-12-03: the Mods tab is a scrollable list of collapsible sections. No two rows and
    /// no header and row overlap, at any scroll or fold, and everything is inside the list's
    /// viewport.
    #[test]
    fn the_mods_tab_lays_its_sections_out_without_overlapping() {
        use crate::options_mods::SectionMeta;
        let sections = vec![
            SectionMeta {
                id: "a".into(),
                name: "Restored content".into(),
                version: "0.2.0".into(),
                first: 0,
                count: 10,
            },
            SectionMeta {
                id: "b".into(),
                name: "Test mod".into(),
                version: "1.0.0".into(),
                first: 10,
                count: 3,
            },
        ];
        let specs_len = 1 + 13;
        for fold in [vec![false, false], vec![true, false], vec![false, true]] {
            for scroll in [0, 40, 400] {
                let layout = layout_mods(specs_len, &sections, &fold, scroll);
                let mut areas: Vec<Area> = Vec::new();
                for (s, a) in &layout.headers {
                    // A header scrolled out of the viewport is not shown.
                    if a.1 + a.3 as i32 <= MODS_VIEW.1 || a.1 >= MODS_VIEW.1 + MODS_VIEW.3 as i32 {
                        continue;
                    }
                    assert!(*s < fold.len());
                    areas.push(*a);
                }
                for row in layout.rows.iter().flatten() {
                    areas.push(row.1);
                }
                for (n, a) in areas.iter().enumerate() {
                    for b in &areas[n + 1..] {
                        assert!(
                            !overlaps_area(*a, *b),
                            "scroll {scroll} fold {fold:?}: {a:?} overlaps {b:?}"
                        );
                    }
                }
                // The switch boxes: the engine's 29 px box centred in its row, inside the row and
                // never touching the box of the row above or below.
                let mut boxes: Vec<Area> = Vec::new();
                for (control, _) in layout.rows.iter().flatten() {
                    let boxed = (
                        control.0,
                        control.1 + (control.3 as i32 - MODS_BOX) / 2,
                        MODS_BOX as u32,
                        MODS_BOX as u32,
                    );
                    assert!(
                        boxed.1 >= control.1
                            && boxed.1 + boxed.3 as i32 <= control.1 + control.3 as i32,
                        "box {boxed:?} leaves its row {control:?}"
                    );
                    boxes.push(boxed);
                }
                for (n, a) in boxes.iter().enumerate() {
                    for b in &boxes[n + 1..] {
                        assert!(
                            !overlaps_area(*a, *b),
                            "scroll {scroll} fold {fold:?}: box {a:?} overlaps box {b:?}"
                        );
                        // Two boxes in one column keep a clear vertical gap (the owner: the boxes
                        // must not read as one stacked column; 6 screen px at 1280x720 is 7 canvas).
                        if a.0 == b.0 {
                            let gap = (b.1 - (a.1 + a.3 as i32))
                                .abs()
                                .min((a.1 - (b.1 + b.3 as i32)).abs());
                            assert!(
                                gap >= 7 || gap == 0,
                                "scroll {scroll} fold {fold:?}: boxes {a:?} / {b:?} touch (gap {gap})"
                            );
                        }
                    }
                }
            }
        }
    }

    /// A label too long for the Mods tab's column is one line with a trailing ellipsis; the full
    /// text stays available (it is the row's tooltip).
    #[test]
    fn a_long_mod_label_is_cut_to_one_line_with_an_ellipsis() {
        let measure = |t: &str| t.chars().count() as u32 * 10;
        assert_eq!(one_line_text("Short", 100, &measure), "Short");
        let cut = one_line_text("a much longer label than fits", 100, &measure);
        assert!(cut.ends_with("..."), "{cut}");
        assert!(measure(&cut) <= 100, "{cut}: {}", measure(&cut));
    }

    /// Every shipped restored-content option's short label fits the Mods tab's label column on one
    /// line in all seven text languages (the mod's own `ui/text/own_text.json`).
    #[test]
    fn every_shipped_mod_short_label_fits_one_line_in_every_language() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/mods/restored-content");
        let Ok(manifest) = std::fs::read_to_string(root.join("sfmod.json")) else {
            return;
        };
        let manifest: serde_json::Value = serde_json::from_str(&manifest).expect("the manifest");
        let labels: Vec<String> = manifest["options"]
            .as_array()
            .expect("options")
            .iter()
            .map(|o| o["label"].as_str().unwrap_or_default().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(labels.len(), 12, "the shipped mod offers twelve options");
        let overrides: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("ui/text/own_text.json")).expect("texts"),
        )
        .expect("the texts are JSON");
        let texts = overrides["texts"].as_object().expect("texts");
        // The canvas face's average advance at the Mods tab's column.
        let measure = |t: &str| t.chars().count() as u32 * 7;
        for language in sf_data::language::LANGUAGES {
            for english in &labels {
                let translated = texts
                    .get(english)
                    .and_then(|e| e.get(language.tag))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| english.clone());
                assert_eq!(
                    one_line_text(&translated, MODS_LABEL_W, &measure),
                    translated,
                    "{} / {english}: the short label does not fit one line",
                    language.tag
                );
            }
        }
    }
}

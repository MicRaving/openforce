// SPDX-License-Identifier: GPL-3.0-or-later
//! The grouped graphics levels of the Graphics tab (ours, r70 settings-r70, owner 2026-11-18,
//! `docs/spec/UI-01.md` UI-01-SETTINGS, `docs/PARITY.md`): Reflections, Texture quality, Model
//! quality, Lighting and Shadows each replace a handful of the original's switches by one level,
//! and every level maps to switches that exist ([`Graphics::of`]). The old keys are migrated when
//! a settings file is read ([`migrate`]).

use crate::options::{Honour, Kind, List, Settings, Spec};

/// The label ids of the levels' rows and entries (ours, `0xF0E0..`).
pub const LABEL_REFLECTIONS: u16 = 0xF0E0;
pub const LABEL_TEXTURES: u16 = 0xF0E1;
pub const LABEL_MODELS: u16 = 0xF0E2;
pub const LABEL_LIGHTING: u16 = 0xF0E3;
pub const LABEL_SHADOWS: u16 = 0xF0E4;
pub const LABEL_MASTER: u16 = 0xF0E5;
pub const LABEL_SKY_CLASSIC: u16 = 0xF0E7;
pub const LABEL_WATER_CLASSIC: u16 = 0xF0E8;
pub const LABEL_WEATHER: u16 = 0xF0E9;
pub const LABEL_HDR_CHECK: u16 = 0xF0EA;
pub const LABEL_ENV_VOLUME: u16 = 0xF0EB;
/// The post-AA row and the sharpening row, and the entries they need (ours, V-10, owner
/// 2026-12-06): `Graphic.PostAA` Off / FXAA and `Graphic.Sharpness` Off / Low / High.
pub const LABEL_POST_AA: u16 = 0xF0ED;
pub const LABEL_SHARPNESS: u16 = 0xF0EE;
pub const LABEL_FXAA: u16 = 0xF0F5;
pub const LABEL_SHARP_HIGH: u16 = 0xF0F6;
/// The two weather-look checkboxes (V-04/V-05, ours, owner-approved 2026-12-06): the leaves'
/// backlight term and the detailed snow cover on the still objects. Both off by default. Their
/// ids sit above the three round-31 lanes' (`0xF0F5`/`0xF0F6` are FXAA and the sharpening's High;
/// fxrows31 gave every row its own id after the merge took one pair three times).
pub const LABEL_FOLIAGE_BACKLIGHT: u16 = 0xF0FD;
pub const LABEL_OBJECT_SNOW: u16 = 0xF0FE;
/// The note under the Graphics tab while the converted figures are not the ones Model quality asks
/// for (O5-42): the figure detail is baked in by the setup, not switched in the game.
pub const LABEL_FIGURE_NOTE: u16 = 0xF0EF;

/// The entries of the five level lists and of the facial animation list, as label ids.
pub const REFLECTION_ENTRIES: [u16; 3] = [0xF0F0, 0xF0F1, 0xF0F2];
pub const TEXTURE_ENTRIES: [u16; 3] = [0xF0F8, 0xF0F9, 0xF0FA];
pub const MODEL_ENTRIES: [u16; 4] = [0xF100, 0xF101, 0xF102, 0xF103];
pub const LIGHTING_ENTRIES: [u16; 4] = [0xF108, 0xF109, 0xF10A, 0xF10B];
pub const SHADOW_ENTRIES: [u16; 3] = [0xF110, 0xF111, 0xF112];
pub const FACIAL_ENTRIES: [u16; 3] = [0xF118, 0xF119, 0xF11A];
/// The post-AA entries (Off is the shared "Off" label) and the sharpening entries.
pub const POST_AA_ENTRIES: [u16; 2] = [crate::options::LABEL_HDR_OFF, LABEL_FXAA];
pub const SHARPNESS_ENTRIES: [u16; 3] = [crate::options::LABEL_HDR_OFF, 0xF0F8, LABEL_SHARP_HIGH];

/// The captions of every label above.
pub const LABELS: [(u16, &str); 39] = [
    (
        LABEL_FIGURE_NOTE,
        "Figure detail needs the setup: run openforce-setup again",
    ),
    (LABEL_REFLECTIONS, "Reflections"),
    (LABEL_TEXTURES, "Texture quality"),
    (LABEL_MODELS, "Model quality"),
    (LABEL_LIGHTING, "Lighting"),
    (LABEL_SHADOWS, "Shadows"),
    (LABEL_MASTER, "General volume"),
    (
        crate::options_collapse::LABEL,
        crate::options_collapse::TEXT,
    ),
    (LABEL_SKY_CLASSIC, "Classic sky"),
    (LABEL_WATER_CLASSIC, "Classic water"),
    (LABEL_WEATHER, "Weather effects"),
    (LABEL_HDR_CHECK, "HDR output"),
    (LABEL_ENV_VOLUME, "Environment volume"),
    (LABEL_POST_AA, "Anti-aliasing"),
    (LABEL_SHARPNESS, "Sharpness"),
    (LABEL_FXAA, "FXAA"),
    (LABEL_SHARP_HIGH, "High"),
    (LABEL_FOLIAGE_BACKLIGHT, "Foliage backlight"),
    (LABEL_OBJECT_SNOW, "Snow detail on objects"),
    (0xF0F0, "Simple"),
    (0xF0F1, "Half"),
    (0xF0F2, "Full"),
    (0xF0F8, "Low"),
    (0xF0F9, "Medium"),
    (0xF0FA, "High (HD)"),
    (0xF100, "Low"),
    (0xF101, "Middle"),
    (0xF102, "High (subdivided)"),
    (0xF103, "Extreme (4-segment figures)"),
    (0xF108, "Simple (classic)"),
    (0xF109, "Moderate"),
    (0xF10A, "High (modern light)"),
    (0xF10B, "Extreme"),
    (0xF110, "Simple (blobs)"),
    (0xF111, "Normal"),
    (0xF112, "High"),
    (0xF118, "Off"),
    (0xF119, "Simple"),
    (0xF11A, "Full"),
];

/// The text of one of our level labels.
pub fn label_text(id: u16) -> Option<&'static str> {
    LABELS.iter().find(|(i, _)| *i == id).map(|(_, t)| *t)
}

/// Reflections: Simple (no planar mirror), Half (half-size mirror), Full.
pub const REFLECTION: Spec = level(1, 0, "Reflections", LABEL_REFLECTIONS, List::Reflection, 2);
/// Texture quality: Low (the top mip dropped), Medium (the shipped textures), High (HD textures).
pub const TEXTURE: Spec = Spec {
    // Acts in play (texswap36): Low <-> Medium moves the sampler's lowest mip, Medium <-> High
    // re-streams the scene's textures at the other tier, the old ones drawn until the new are in.
    honour: Honour::Now,
    ..level(1, 3, "TextureLevel", LABEL_TEXTURES, List::TextureLevel, 2)
};

/// The HUD line while a Texture quality switch in play streams its textures (ours, texswap36; a
/// key of `own_text`).
pub const LOADING_TEXTURES: &str = "Loading textures...";

/// The Texture quality row's tooltip: it acts at once (texswap36).
pub const TIP_TEXTURES: &str = "Low drops the top detail level of every texture, Medium draws \
     the shipped textures, High the HD textures. Takes effect at once; the new textures load \
     while the game goes on.";
/// Model quality: Low and Middle (the shipped models), High (subdivided: figures at 3 segments
/// per edge) and Extreme (the same models, figures at 4 segments per edge, O5-42).
pub const MODEL: Spec = level(1, 4, "ModelLevel", LABEL_MODELS, List::ModelLevel, 2);
/// Lighting: Simple (the original's light), Moderate (the Modern sun, moon and bounce with the
/// classic spell and fire lights), High (Moderate plus the Modern spell and fire lights) and
/// Extreme (ours, owner 2026-12-08, `sf_render::xlight`: every standing light through a world
/// light grid, shadows of fires and torches, near sun and moon shadows; the shadows only with
/// Shadows High).
pub const LIGHTING: Spec = level(
    1,
    6,
    "LightingLevel",
    LABEL_LIGHTING,
    List::LightingLevel,
    1,
);
/// Shadows: Simple (blobs, no cast shadow), Normal (the sun's map drawn once and kept, figures live),
/// High (the shipped map, following the sun smoothly, swaying crowns live).
pub const SHADOWS: Spec = level(1, 8, "ShadowLevel", LABEL_SHADOWS, List::ShadowLevel, 2);
/// Anti-aliasing: Off (the original's stair-stepped edges) or FXAA (ours, V-10, owner 2026-12-06).
/// A row of the Graphics page's third column, its page and row set here.
pub const POST_AA: Spec = level(1, 17, "PostAA", LABEL_POST_AA, List::PostAa, 0);
/// Sharpening: Off, Low or High - the contrast-adaptive mask that gives back the crispness the
/// anti-aliasing takes from the original's magnified textures (ours, V-10).
pub const SHARPNESS_ROW: Spec = level(1, 18, "Sharpness", LABEL_SHARPNESS, List::Sharpness, 0);

/// The long text of each of the look rows, the row's hover tooltip (the keys of
/// `crate::own_text`). A new look row is one line here beside its `Spec` in
/// `crate::options::SPECS`.
pub const TIP_POST_AA: &str = "Smooths the stair-stepped edges of the picture with a cheap \
     post-process pass after the scene. Off draws the original's edges.";
pub const TIP_SHARPNESS: &str = "A contrast-adaptive mask that gives back the crispness the \
     anti-aliasing takes from the original's magnified textures.";
pub const TIP_AO: &str = "A soft darkening in the corners where objects meet the ground and each \
     other, on the ambient light only.";
pub const TIP_BLOOM: &str = "The light well above white - a spell, a fire, the sun's glare - \
     spreads as a soft glow. Takes effect at the next start.";
pub const TIP_FOLIAGE_BACKLIGHT: &str = "The light shines through the leaves' edges when the sun \
     stands behind them: the crowns glow from within, the trunks and the ground do not.";
pub const TIP_OBJECT_SNOW: &str = "A detailed snow cover on the still objects: a ragged edge on a \
     sloped cap or ledge, the stone showing through more than under the smooth cover.";
pub const TIP_NORMAL_MAPS: &str = "Relief from normal maps generated from the pictures \
     themselves: ground and building walls catch the light along joints, planks and stones. \
     Needs the HD textures; the ground follows at once, buildings at the next map.";

/// The Lighting row's text: what Extreme adds and what it asks of the Shadows row (ours,
/// RENDER-01-R34-xlight34-1).
pub const TIP_LIGHTING: &str = "Extreme: every lantern and fire lights the ground and walls, \
     campfires and torches cast shadows, the sun and moon cast crisp near shadows, lit ground \
     warms what stands beside it, glowing magic and burning houses give light of their own \
     colour, strong lights show in the air, flames flicker and the exposure adapts like an eye. \
     The shadows need Shadows \
     at High; the bounced light and the exposure start with the next game start. Costs more \
     graphics power.";

/// The tooltips above, by the label id of their row.
pub const EFFECTS_TIPS: [(u16, &str); 10] = [
    (LABEL_TEXTURES, TIP_TEXTURES),
    (LABEL_LIGHTING, TIP_LIGHTING),
    (LABEL_POST_AA, TIP_POST_AA),
    (LABEL_SHARPNESS, TIP_SHARPNESS),
    (crate::options::LABEL_AO, TIP_AO),
    (crate::options::LABEL_BLOOM, TIP_BLOOM),
    (LABEL_FOLIAGE_BACKLIGHT, TIP_FOLIAGE_BACKLIGHT),
    (LABEL_OBJECT_SNOW, TIP_OBJECT_SNOW),
    (
        crate::options_normalmaps::LABEL_NORMAL_MAPS,
        TIP_NORMAL_MAPS,
    ),
    (crate::options_collapse::LABEL, crate::options_collapse::TIP),
];

/// The tooltip of a look row, by its label id.
pub fn effects_tip(id: u16) -> Option<&'static str> {
    EFFECTS_TIPS
        .iter()
        .find(|(label, _)| *label == id)
        .map(|(_, tip)| *tip)
}

/// The window sizes the resolution drop-down offered before Full HD became its first entry
/// (owner 2026-12-07); a file of that list holds its index and no list mark.
const OLD_WINDOW_SIZES: [(u32, u32); 7] = [
    (1024, 768),
    (1280, 720),
    (1280, 1024),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
];
/// The mark beside `Graphic.ScreenResolution`: which list its index counts in.
pub const RESOLUTION_LIST_KEY: &str = "ScreenResolutionList";
pub const RESOLUTION_LIST: i32 = 2;

/// Carry an index of the old list to the new one: the same size where it is still offered, else
/// Full HD, the first entry.
fn migrate_resolution(s: &mut Settings) {
    let Some(old) = s.get("Graphic", "ScreenResolution") else {
        return;
    };
    if s.get("Graphic", RESOLUTION_LIST_KEY).is_some() {
        return;
    }
    let size = usize::try_from(old)
        .ok()
        .and_then(|i| OLD_WINDOW_SIZES.get(i));
    let new = size
        .and_then(|size| crate::options::WINDOW_SIZES.iter().position(|s| s == size))
        .and_then(|i| i32::try_from(i).ok())
        .unwrap_or(0);
    s.set("Graphic", "ScreenResolution", new);
    s.store_window_size(new);
}

const fn level(mode: u8, row: u8, key: &'static str, label: u16, list: List, default: i32) -> Spec {
    Spec {
        mode,
        row,
        section: "Graphic",
        key,
        label,
        tip: 0,
        kind: Kind::Choice(list),
        default,
        honour: Honour::NextStart,
    }
}

/// A checkbox row of `Graphic`.
pub const fn check(mode: u8, row: u8, key: &'static str, label: u16, default: i32) -> Spec {
    Spec {
        mode,
        row,
        section: "Graphic",
        key,
        label,
        tip: 0,
        kind: Kind::Check,
        default,
        honour: Honour::Now,
    }
}

/// A volume slider of `Sound` (0 is off).
pub const fn volume(mode: u8, row: u8, key: &'static str, label: u16) -> Spec {
    Spec {
        mode,
        row,
        section: "Sound",
        key,
        label,
        tip: 0,
        kind: Kind::Slider { min: 0, max: 100 },
        default: 100,
        honour: Honour::Now,
    }
}

/// The reflection levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reflection {
    Simple,
    Half,
    Full,
}

/// What the levels and checkboxes of `settings` ask of the renderer and the game: the one place
/// the mapping lives (`docs/spec/UI-01.md` UI-01-SETTINGS, the mapping table).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Graphics {
    /// The water's planar mirror: off (Simple, or the classic water), half or full size.
    pub mirror: Reflection,
    /// The samplers' anisotropy (1, 2, 4 or 8).
    pub anisotropy: u16,
    /// The world textures start at the second mip (Texture quality Low).
    pub texture_low: bool,
    /// The upscaled `textures_hd` are preferred (Texture quality High).
    pub hd_textures: bool,
    /// The subdivided `models_hd` are drawn (Model quality High and Extreme).
    pub hd_models: bool,
    /// The segments per source edge of the HD figures to draw: 3 (High), 4 (Extreme, only while
    /// the game folder has such figures: [`extreme_available`]; without them a stored Extreme is
    /// drawn as High, ASSETS-03-18).
    pub figure_segments: u32,
    /// The original's light (Lighting Simple).
    pub classic_light: bool,
    /// The Modern light: sun, moon and bounce (Lighting Moderate and High).
    pub modern_light: bool,
    /// The Modern falloff and reach of the spell and fire lights (owner 2026-12-06: every level
    /// from Moderate up; Low keeps the classic light map).
    pub modern_point_lights: bool,
    /// Lighting Extreme (ours, owner 2026-12-08), on top of the Modern light.
    pub extreme_light: bool,
    /// The shadow level as the renderer takes it.
    pub shadows: ShadowLevel,
    pub classic_water: bool,
    pub classic_sky: bool,
    /// Rain and snow: off when asked off or under the classic sky.
    pub weather: bool,
    /// The ground foliage's density (`AdornMode`, 0..=3; the install ships 3), RND-10.
    pub adorn: u32,
    pub cloth: bool,
    pub dynamic_buildings: bool,
    /// The leaves' backlight term (V-04, ours; off by default).
    pub foliage_backlight: bool,
    /// The detailed snow cover on the still objects (V-05, ours; off by default).
    pub object_snow: bool,
    /// The HDR row for the window (0 off, 1 auto).
    pub hdr: i32,
    /// The post-process anti-aliasing preset the present chain resolves the scene with (ours,
    /// V-10, RENDER-01-R28-visaa31-1).
    pub post_aa: sf_render::post_aa::Preset,
    /// The contrast-adaptive sharpening level added after the anti-aliasing (ours, V-10).
    pub sharpness: sf_render::post_aa::Sharpness,
    /// The screen-space ambient occlusion (lane visao31, `Graphic.Ao`): a contact darkening on the
    /// objects' ambient light, off by default.
    pub ao: bool,
    /// The cautious bloom (lane visao31, `Graphic.Bloom`): the light above white added back, off by
    /// default.
    pub bloom: bool,
    /// The generated normal-map look (ours, RENDER-01-90; owner 2026-12-06):
    /// `Graphic.NormalMaps` 0 off, 1 low (0.6), 2 medium (1.0), 3 high (1.5). Off when the file
    /// does not say.
    pub normal_maps: sf_render::devtweak::NormalMaps,
}

/// The figure sets of the game folder, one bit per segment count (bit 3, bit 4; 0: unknown), set
/// by the game at start from the setup's record and the files.
static INSTALLED_FIGURE_SEGMENTS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);

/// Tell the settings screen which segment counts the HD figures are installed at (empty:
/// unknown).
pub fn set_installed_figure_segments(segments: &[u32]) {
    let bits = segments
        .iter()
        .filter(|n| **n > 0 && **n < 32)
        .fold(0, |bits, n| bits | 1u32 << n);
    INSTALLED_FIGURE_SEGMENTS.store(bits, std::sync::atomic::Ordering::Relaxed);
}

/// The segment counts the HD figures are installed at, ascending.
pub fn installed_figure_segments() -> Vec<u32> {
    let bits = INSTALLED_FIGURE_SEGMENTS.load(std::sync::atomic::Ordering::Relaxed);
    (1..32).filter(|n| bits & (1u32 << n) != 0).collect()
}

/// The entry of Model quality that is Extreme.
const EXTREME: i32 = 3;

/// Whether the 4-segment figures are installed: without them (or when nothing is known of the
/// figures) the Extreme entry is greyed (owner 2026-12-07, ASSETS-03-18).
pub fn extreme_available() -> bool {
    installed_figure_segments().contains(&4)
}

/// Whether entry `n` of `list` can be picked on this machine (every list but Model quality's
/// Extreme, and the languages of [`crate::options_language::entry_enabled`]).
pub fn entry_enabled(list: List, n: usize) -> bool {
    match list {
        List::ModelLevel => i32::try_from(n) != Ok(EXTREME) || extreme_available(),
        other => crate::options_language::entry_enabled(other, n),
    }
}

/// Why Extreme is greyed (ours; translated by `own_text`): how to get the figures.
pub const NO_EXTREME: &str = "Needs the 4-segment figures: add the Extreme figure pack in \
     openforce-setup, or build the HD models there with \"High-detail figures\" ticked.";

/// The tooltip of a greyed entry.
pub fn disabled_reason(list: List, n: usize) -> Option<String> {
    if entry_enabled(list, n) {
        return None;
    }
    match list {
        List::ModelLevel => Some(crate::own_text::tr(NO_EXTREME)),
        other => crate::options_language::disabled_reason(other, n),
    }
}

/// What the row `key` shows for its stored `value`: a stored Extreme shows (and is drawn as) High
/// while it is greyed. The stored value stays until the player picks another.
pub fn shown_value(key: &str, value: i32) -> i32 {
    if key == MODEL.key && value >= EXTREME && !extreme_available() {
        EXTREME - 1
    } else {
        value
    }
}

/// Whether the figure detail Model quality asks for is none of the installed ones (O5-42): then
/// the figures only change by converting them again, and the screen says so. Never with HD models
/// off, nor when the folder does not say.
pub fn figure_conversion_pending(s: &Settings) -> bool {
    let g = Graphics::of(s);
    let installed = installed_figure_segments();
    g.hd_models && !installed.is_empty() && !installed.contains(&g.figure_segments)
}

/// The shadow levels, as the renderer's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowLevel {
    Simple,
    Normal,
    High,
}

impl Graphics {
    /// The mapping of `settings`.
    pub fn of(s: &Settings) -> Graphics {
        let classic_water = s.int("Graphic", "ClassicWater", 0) != 0;
        let classic_sky = s.int("Graphic", "ClassicSky", 0) != 0;
        let reflection = s.int("Graphic", REFLECTION.key, REFLECTION.default);
        let texture = s.int("Graphic", TEXTURE.key, TEXTURE.default);
        let model = s.int("Graphic", MODEL.key, MODEL.default);
        let lighting = s.int("Graphic", LIGHTING.key, LIGHTING.default);
        let shadows = s.int("Graphic", SHADOWS.key, SHADOWS.default);
        Graphics {
            // The classic water has no planar mirror: the reflection row is greyed and Simple.
            mirror: if classic_water {
                Reflection::Simple
            } else {
                match reflection {
                    i32::MIN..=0 => Reflection::Simple,
                    1 => Reflection::Half,
                    _ => Reflection::Full,
                }
            },
            anisotropy: crate::options_gfxperf::anisotropy_of(s.int(
                "Graphic",
                "Anisotropy",
                crate::options_gfxperf::ANISOTROPY_DEFAULT,
            )),
            texture_low: texture <= 0,
            hd_textures: texture >= 2,
            hd_models: model >= 2,
            figure_segments: if shown_value(MODEL.key, model) >= EXTREME {
                4
            } else {
                3
            },
            classic_light: lighting <= 0,
            modern_light: lighting >= 1,
            // Owner 2026-12-06: FX-01-4's environment light is part of the Modern light, so every
            // level from Moderate up gives the spell and fire lights their own falloff and reach.
            // Low (Simple) keeps the original's classic light map byte-identically.
            modern_point_lights: lighting >= 1,
            extreme_light: lighting >= 3,
            shadows: match shadows {
                i32::MIN..=0 => ShadowLevel::Simple,
                1 => ShadowLevel::Normal,
                _ => ShadowLevel::High,
            },
            classic_water,
            classic_sky,
            weather: s.int("Graphic", "WeatherEffects", 1) != 0 && !classic_sky,
            // RND-10: the engine row that was dropped as legacy is read again - "AdornMode"
            // (0 off, 1..3 the engine's strengths; the install ships 3). Its neighbour
            // "ObjectFadeDistance" is not used by ours (owner 2026-11-29, `docs/PARITY.md`).
            adorn: u32::try_from(s.int("Graphic", ADORN_KEY, ADORN_DEFAULT).clamp(0, 3))
                .unwrap_or(0),
            cloth: s.int("Graphic", "ClothPhysics", 0) != 0,
            dynamic_buildings: crate::options_collapse::enabled(s),
            foliage_backlight: s.int("Graphic", FOLIAGE_BACKLIGHT_KEY, 0) != 0,
            object_snow: s.int("Graphic", OBJECT_SNOW_KEY, 0) != 0,
            hdr: i32::from(s.int("Graphic", "Hdr", 1) != 0),
            post_aa: sf_render::post_aa::Preset::from_setting(s.int(
                "Graphic",
                POST_AA.key,
                POST_AA.default,
            )),
            sharpness: sf_render::post_aa::Sharpness::from_setting(s.int(
                "Graphic",
                SHARPNESS_ROW.key,
                SHARPNESS_ROW.default,
            )),
            // The post-chain rows (lane visao31): the ambient occlusion and the cautious bloom,
            // both off unless the player checks them.
            ao: s.int("Graphic", "Ao", 0) != 0,
            bloom: s.int("Graphic", "Bloom", 0) != 0,
            normal_maps: sf_render::devtweak::NormalMaps::from_int(s.int(
                "Graphic",
                "NormalMaps",
                0,
            )),
        }
    }
}

/// Whether row `key` of the Graphics tab is greyed by another row (the classic water greys the
/// reflections, the classic sky the weather).
pub fn greyed(settings: &Settings, key: &str) -> bool {
    // The classic water has no planar mirror; the classic sky draws its own clouds and no rain.
    let greyed_by = |switch: &str| settings.int("Graphic", switch, 0) != 0;
    if key == REFLECTION.key {
        greyed_by(CLASSIC_WATER)
    } else if key == WEATHER_KEY {
        greyed_by(CLASSIC_SKY)
    } else {
        false
    }
}

/// The settings keys of the weather checkbox and of the two classic-look checkboxes.
pub const WEATHER_KEY: &str = "WeatherEffects";
pub const CLASSIC_WATER: &str = "ClassicWater";
pub const CLASSIC_SKY: &str = "ClassicSky";
/// The engine option the renderer reads (RND-10): the ground foliage's density (the install
/// ships 3; the engine's fallback is 2).
pub const ADORN_KEY: &str = "AdornMode";
pub const ADORN_DEFAULT: i32 = 3;
/// The two weather-look rows' keys (V-04/V-05, ours): the leaves' backlight term and the detailed
/// snow cover on the still objects.
pub const FOLIAGE_BACKLIGHT_KEY: &str = "FoliageBacklight";
pub const OBJECT_SNOW_KEY: &str = "ObjectSnowDetail";

/// The keys of the old menu that no longer have a row, and what replaced them.
const LEGACY: [(&str, &str); 21] = [
    ("Graphic", "HdTextures"),
    ("Graphic", "TextureQuality"),
    ("Graphic", "HDModels"),
    ("Graphic", "ClassicLighting"),
    ("Graphic", "MirrorHalf"),
    ("Graphic", "ShadowType"),
    ("Graphic", "EnvironmentMapping"),
    ("Graphic", "EffectLightmap"),
    ("Graphic", "FlatShades"),
    ("Graphic", "ObjectFadeDistance"),
    ("Graphic", "AvoidExcessiveFrameBuffering"),
    ("Graphic", "Filtering"),
    // The two ground rows of round 70, removed in round 17 (GND-2, owner 2026-11-23): the
    // sharpening added more shimmer than detail, so a file that still holds them reads and drops
    // them like the keys above.
    ("Graphic", "GroundSharpness"),
    ("Graphic", "DetailFade"),
    // The wind-blown ambient particles (RENDER-04 V-07) were taken out of the menu (owner
    // 2026-12-09: "remove the blow grass setting, it doesn't look good"): a file that still holds
    // the key reads and drops it, and the effect stays off.
    ("Graphic", "AmbientParticles"),
    ("Sound", "Music"),
    ("Sound", "SFX"),
    ("Sound", "Speech"),
    ("Sound", "Channels"),
    ("Net", "ConnectionSpeed"),
    ("Net", "BehindFirewall"),
];

/// Carry an old settings file's keys to the new levels (ours): an old key only fills a level the
/// file does not already hold, and the old keys are dropped.
///
/// * Textures: HD textures off with a texture quality of very low or low gives Low, off otherwise
///   Medium, on (or not stored) High.
/// * Models: HD models off gives Middle, on High. Lighting: the classic lighting gives Simple.
/// * Reflections: the half-size mirror gives Half.
/// * Sound: the on/reduced/off switch folds into its slider (off 0, reduced half).
/// * The two round-70 ground rows have no row any more (round 17, GND-2): their keys are only
///   dropped, and every reader keeps the renderer's default.
/// * `ObjectFadeDistance` is dropped: ours does not use it (owner 2026-11-29, `docs/PARITY.md`).
/// * `AdornMode` is **read again** (RND-10): it is not legacy, a file that holds it keeps it.
pub fn migrate(s: &mut Settings) {
    migrate_resolution(s);
    let has = |s: &Settings, k: &str| s.get("Graphic", k).is_some();
    if !has(s, TEXTURE.key) && (has(s, "HdTextures") || has(s, "TextureQuality")) {
        let hd = s.get("Graphic", "HdTextures").unwrap_or(1) != 0;
        let quality = s.get("Graphic", "TextureQuality").unwrap_or(3);
        s.set(
            "Graphic",
            TEXTURE.key,
            if hd {
                2
            } else if quality <= 1 {
                0
            } else {
                1
            },
        );
    }
    if !has(s, MODEL.key) {
        if let Some(hd) = s.get("Graphic", "HDModels") {
            s.set("Graphic", MODEL.key, if hd != 0 { 2 } else { 1 });
        }
    }
    if !has(s, LIGHTING.key) {
        // The old "Classic lighting" switch: off was the **Modern** light of the day, which was
        // then also the level that gave the spell and fire lights their own falloff and reach.
        // That is today's High; mapping it to Moderate keeps the Modern sun but the classic
        // effect lights, and every lantern, torch and fire loses the environment light it cast
        // (owner 2026-12-06, lane lights31: "the lamp is drawn, the light it casts is missing").
        if let Some(classic) = s.get("Graphic", "ClassicLighting") {
            s.set("Graphic", LIGHTING.key, if classic != 0 { 0 } else { 2 });
        }
    }
    if !has(s, REFLECTION.key) {
        if let Some(half) = s.get("Graphic", "MirrorHalf") {
            s.set("Graphic", REFLECTION.key, if half != 0 { 1 } else { 2 });
        }
    }
    for (toggle, volume) in [
        ("Music", "VolumeMusic"),
        ("SFX", "VolumeSFX"),
        ("Speech", "VolumeSpeech"),
    ] {
        if let Some(t) = s.get("Sound", toggle) {
            let v = s.get("Sound", volume).unwrap_or(100);
            let folded = match t {
                0 => 0,
                1 => v / 2,
                _ => v,
            };
            s.set("Sound", volume, folded);
        }
    }
    for (section, key) in LEGACY {
        s.remove(section, key);
    }
}

/// The volume (0..=1) a `Sound` slider and the general volume give.
pub fn volume_of(s: &Settings, key: &str) -> f32 {
    let pct = |k: &str| s.int("Sound", k, 100).clamp(0, 100) as f32 / 100.0;
    pct(key) * pct("VolumeMaster")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Settings {
        Settings::from_text(text)
    }

    /// The tests that set the process-wide figure sets take turns.
    static FIGURES: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn the_defaults_are_todays_look() {
        let g = Graphics::of(&Settings::defaults());
        assert_eq!(g.mirror, Reflection::Full);
        assert_eq!(g.anisotropy, 4);
        assert!(g.hd_textures && !g.texture_low);
        assert!(g.hd_models);
        assert!(!g.classic_light && g.modern_light && g.modern_point_lights);
        assert!(!g.extreme_light, "Extreme is opt-in");
        assert_eq!(g.shadows, ShadowLevel::High);
        assert!(g.weather && !g.cloth && g.dynamic_buildings);
        // RND-10: the install's own value (config.lua), not the engine's fallback.
        assert_eq!(g.adorn, 3);
    }

    /// RND-10: the Video page's `AdornMode` (0..3) is read from the settings file and a file that
    /// holds it keeps it. `ObjectFadeDistance` is dropped like the other removed rows: ours does
    /// not use it (owner 2026-11-29, `docs/PARITY.md`).
    #[test]
    fn the_foliage_mode_is_read_and_the_fade_distance_is_dropped() {
        let mut s = read("Graphic.ObjectFadeDistance = 75\nGraphic.AdornMode = 1\n");
        migrate(&mut s);
        assert_eq!(s.get("Graphic", "ObjectFadeDistance"), None);
        assert_eq!(s.get("Graphic", ADORN_KEY), Some(1));
        assert_eq!(Graphics::of(&s).adorn, 1);
        // The mode's ends clamp; a nonsense value never leaves the range.
        s.set("Graphic", ADORN_KEY, 7);
        assert_eq!(Graphics::of(&s).adorn, 3);
        s.set("Graphic", ADORN_KEY, -1);
        assert_eq!(Graphics::of(&s).adorn, 0);
    }

    #[test]
    fn an_old_file_with_the_removed_ground_rows_drops_them() {
        // GND-2 (owner 2026-11-23): the two round-70 rows are gone. A file that still holds them
        // reads without error, keeps everything else, and the next save names only what is left.
        let s = read("Graphic.GroundSharpness = 2\nGraphic.DetailFade = 1\nGraphic.Hdr = 0\n");
        assert_eq!(s.get("Graphic", "GroundSharpness"), None);
        assert_eq!(s.get("Graphic", "DetailFade"), None);
        assert_eq!(s.get("Graphic", "Hdr"), Some(0), "the rest is kept");
        let saved = s.to_text();
        let keys: Vec<&str> = saved.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(
            keys,
            ["Graphic.Hdr = 0"],
            "the dropped keys are not written"
        );
        assert_eq!(read(&saved), s);
    }

    #[test]
    fn each_level_maps_to_its_switches() {
        let mut s = Settings::defaults();
        for (value, mirror) in [
            (0, Reflection::Simple),
            (1, Reflection::Half),
            (2, Reflection::Full),
        ] {
            s.set("Graphic", REFLECTION.key, value);
            assert_eq!(Graphics::of(&s).mirror, mirror);
        }
        for (value, low, hd) in [(0, true, false), (1, false, false), (2, false, true)] {
            s.set("Graphic", TEXTURE.key, value);
            let g = Graphics::of(&s);
            assert_eq!((g.texture_low, g.hd_textures), (low, hd));
        }
        for (value, hd) in [(0, false), (1, false), (2, true), (3, true)] {
            s.set("Graphic", MODEL.key, value);
            assert_eq!(Graphics::of(&s).hd_models, hd);
        }
        for (value, classic, modern, points, extreme) in [
            (0, true, false, false, false),
            (1, false, true, true, false),
            (2, false, true, true, false),
            (3, false, true, true, true),
        ] {
            s.set("Graphic", LIGHTING.key, value);
            let g = Graphics::of(&s);
            assert_eq!(
                (g.classic_light, g.modern_light, g.modern_point_lights),
                (classic, modern, points)
            );
            assert_eq!(g.extreme_light, extreme, "{value}");
        }
        for (value, level) in [
            (0, ShadowLevel::Simple),
            (1, ShadowLevel::Normal),
            (2, ShadowLevel::High),
        ] {
            s.set("Graphic", SHADOWS.key, value);
            assert_eq!(Graphics::of(&s).shadows, level);
        }
    }

    #[test]
    fn the_classic_water_greys_the_reflections_and_the_classic_sky_the_weather() {
        let mut s = Settings::defaults();
        s.set("Graphic", "ClassicWater", 1);
        s.set("Graphic", "ClassicSky", 1);
        let g = Graphics::of(&s);
        assert_eq!(g.mirror, Reflection::Simple);
        assert!(!g.weather);
        assert!(greyed(&s, "Reflections") && greyed(&s, "WeatherEffects"));
        assert!(!greyed(&Settings::defaults(), "Reflections"));
    }

    #[test]
    fn an_old_file_migrates_to_the_levels() {
        let old = "Graphic.HdTextures = 0\nGraphic.TextureQuality = 1\nGraphic.HDModels = 0\n\
                   Graphic.ClassicLighting = 1\nGraphic.MirrorHalf = 1\nGraphic.ShadowType = 3\n\
                   Graphic.EnvironmentMapping = 0\nNet.ConnectionSpeed = 2\n\
                   Sound.Music = 1\nSound.VolumeMusic = 80\nSound.SFX = 0\nSound.VolumeSFX = 70\n\
                   Sound.Speech = 2\nSound.VolumeSpeech = 60\nSound.Channels = 2\n";
        let s = read(old);
        let g = Graphics::of(&s);
        assert!(g.texture_low && !g.hd_textures);
        assert!(!g.hd_models);
        assert!(g.classic_light);
        assert_eq!(g.mirror, Reflection::Half);
        assert_eq!(s.get("Sound", "VolumeMusic"), Some(40));
        assert_eq!(s.get("Sound", "VolumeSFX"), Some(0));
        assert_eq!(s.get("Sound", "VolumeSpeech"), Some(60));
        for (section, key) in LEGACY {
            assert_eq!(s.get(section, key), None, "{section}.{key} is gone");
        }
        // Written back, the file holds only the new keys, and reading it again changes nothing.
        let again = read(&s.to_text());
        assert_eq!(again, s);
    }

    /// lights31 (owner 2026-12-06): a file whose old "Classic lighting" switch was **off** played
    /// the Modern light with the spell and fire lights' own falloff - FX-01-4's real point lights,
    /// the environment light of every lantern, torch and fire. The migration must land on High:
    /// Moderate keeps the classic effect lights and the lamps lose their light (the regression
    /// r70's migration made; the owner's "the lamp is drawn, the light it casts is missing").
    #[test]
    fn an_old_modern_light_file_migrates_to_high() {
        let s = read("Graphic.ClassicLighting = 0\n");
        let g = Graphics::of(&s);
        assert_eq!(
            s.get("Graphic", LIGHTING.key),
            Some(2),
            "the old Modern light is High"
        );
        assert!(!g.classic_light && g.modern_light && g.modern_point_lights);
        // The switch was Classic: Simple, the original's light.
        let s = read("Graphic.ClassicLighting = 1\n");
        assert!(Graphics::of(&s).classic_light);
    }

    #[test]
    fn a_new_level_is_not_overwritten_by_an_old_key() {
        let s = read("Graphic.TextureLevel = 1\nGraphic.HdTextures = 1\n");
        assert_eq!(s.get("Graphic", "TextureLevel"), Some(1));
    }

    #[test]
    fn an_old_default_file_keeps_todays_look() {
        // Old defaults: HD textures on, quality 3, models on.
        let s = read("Graphic.HdTextures = 1\nGraphic.TextureQuality = 3\nGraphic.HDModels = 1\n");
        let g = Graphics::of(&s);
        assert!(g.hd_textures && g.hd_models);
    }

    /// O5-42 and owner 2026-12-07: a fresh settings file asks for 3-segment figures, Extreme
    /// for 4 where they are installed. Without them (or knowing nothing) the entry is greyed, a
    /// stored Extreme shows and draws as High and the file keeps it. The note shows only while no
    /// installed set is the one asked for.
    #[test]
    fn extreme_is_greyed_without_the_four_segment_figures_and_falls_back_to_high() {
        let _one = FIGURES.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Settings::defaults();
        assert_eq!(Graphics::of(&s).figure_segments, 3, "the default is 3");
        s.set("Graphic", MODEL.key, 3);
        for installed in [&[][..], &[3][..]] {
            set_installed_figure_segments(installed);
            assert!(!entry_enabled(List::ModelLevel, 3), "{installed:?}");
            assert!(disabled_reason(List::ModelLevel, 3).is_some_and(|t| t.contains("setup")));
            assert!((0..3).all(|n| entry_enabled(List::ModelLevel, n)));
            assert_eq!(shown_value(MODEL.key, 3), 2);
            let g = Graphics::of(&s);
            assert_eq!((g.hd_models, g.figure_segments), (true, 3), "drawn as High");
            assert_eq!(
                s.get("Graphic", MODEL.key),
                Some(3),
                "the file keeps Extreme"
            );
            assert!(!figure_conversion_pending(&s), "{installed:?}");
        }
        // Both sets, or a conversion at 4 alone: Extreme is offered and drawn.
        for installed in [&[3, 4][..], &[4][..]] {
            set_installed_figure_segments(installed);
            assert_eq!(installed_figure_segments(), installed);
            assert!(entry_enabled(List::ModelLevel, 3));
            assert_eq!(disabled_reason(List::ModelLevel, 3), None);
            assert_eq!(shown_value(MODEL.key, 3), 3);
            assert_eq!(Graphics::of(&s).figure_segments, 4);
            assert!(!figure_conversion_pending(&s));
        }
        s.set("Graphic", MODEL.key, 2);
        assert!(
            figure_conversion_pending(&s),
            "High over 4-segment figures only"
        );
        s.set("Graphic", MODEL.key, 1);
        assert!(
            !figure_conversion_pending(&s),
            "no HD models, nothing to say"
        );
        set_installed_figure_segments(&[]);
    }

    /// Owner 2026-12-07: the list starts at Full HD. A saved index of the old list keeps its
    /// size where the new list has it, else becomes Full HD; a file of the new list is left alone.
    #[test]
    fn an_old_resolution_index_keeps_its_size_or_becomes_full_hd() {
        for (old, size) in [
            (0, (1920, 1080)),
            (1, (1920, 1080)),
            (2, (1920, 1080)),
            (3, (1920, 1080)),
            (4, (1920, 1080)),
            (5, (1920, 1080)),
            (6, (2560, 1440)),
            (99, (1920, 1080)),
            (-1, (1920, 1080)),
        ] {
            let s = read(&format!("Graphic.ScreenResolution = {old}\n"));
            assert_eq!(s.window_size(), size, "old index {old}");
            assert_eq!(
                s.get("Graphic", "WindowWidth"),
                i32::try_from(size.0).ok(),
                "old index {old}"
            );
            assert_eq!(read(&s.to_text()), s, "read again, nothing moves");
        }
        let new = read("Graphic.ScreenResolution = 1\nGraphic.ScreenResolutionList = 2\n");
        assert_eq!(new.window_size(), (1920, 1200));
        assert_eq!(Settings::defaults().window_size(), (1920, 1080));
        assert_eq!(read("").get("Graphic", "ScreenResolution"), None);
    }

    #[test]
    fn the_volume_is_the_slider_times_the_general_volume() {
        let mut s = Settings::defaults();
        s.set("Sound", "VolumeMusic", 50);
        s.set("Sound", "VolumeMaster", 50);
        assert!((volume_of(&s, "VolumeMusic") - 0.25).abs() < 1e-6);
        s.set("Sound", "VolumeMusic", 0);
        assert_eq!(volume_of(&s, "VolumeMusic"), 0.0);
    }
}

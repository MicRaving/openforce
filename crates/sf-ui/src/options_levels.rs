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
pub const LABEL_DESTRUCTION: u16 = 0xF0E6;
pub const LABEL_SKY_CLASSIC: u16 = 0xF0E7;
pub const LABEL_WATER_CLASSIC: u16 = 0xF0E8;
pub const LABEL_WEATHER: u16 = 0xF0E9;
pub const LABEL_HDR_CHECK: u16 = 0xF0EA;
pub const LABEL_ENV_VOLUME: u16 = 0xF0EB;
/// The note under the Graphics tab while the converted figures are not the ones Model quality asks
/// for (O5-42): the figure detail is baked in by the setup, not switched in the game.
pub const LABEL_FIGURE_NOTE: u16 = 0xF0EF;

/// The entries of the five level lists and of the facial animation list, as label ids.
pub const REFLECTION_ENTRIES: [u16; 3] = [0xF0F0, 0xF0F1, 0xF0F2];
pub const TEXTURE_ENTRIES: [u16; 3] = [0xF0F8, 0xF0F9, 0xF0FA];
pub const MODEL_ENTRIES: [u16; 4] = [0xF100, 0xF101, 0xF102, 0xF103];
pub const LIGHTING_ENTRIES: [u16; 3] = [0xF108, 0xF109, 0xF10A];
pub const SHADOW_ENTRIES: [u16; 3] = [0xF110, 0xF111, 0xF112];
pub const FACIAL_ENTRIES: [u16; 3] = [0xF118, 0xF119, 0xF11A];

/// The captions of every label above.
pub const LABELS: [(u16, &str); 32] = [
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
    (LABEL_DESTRUCTION, "Building destruction"),
    (LABEL_SKY_CLASSIC, "Classic sky"),
    (LABEL_WATER_CLASSIC, "Classic water"),
    (LABEL_WEATHER, "Weather effects"),
    (LABEL_HDR_CHECK, "HDR output"),
    (LABEL_ENV_VOLUME, "Environment volume"),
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
pub const TEXTURE: Spec = level(1, 3, "TextureLevel", LABEL_TEXTURES, List::TextureLevel, 2);
/// Model quality: Low and Middle (the shipped models), High (subdivided: figures at 3 segments
/// per edge) and Extreme (the same models, figures at 4 segments per edge, O5-42).
pub const MODEL: Spec = level(1, 4, "ModelLevel", LABEL_MODELS, List::ModelLevel, 2);
/// Lighting: Simple (the original's light), Moderate (the Modern sun, moon and bounce with the
/// classic spell and fire lights), High (Moderate plus the Modern spell and fire lights).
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
    /// The segments per source edge the HD figures should have been converted at: 3 (High), 4
    /// (Extreme). Baked in by the setup (O5-42), so the game only compares it with
    /// [`installed_figure_segments`].
    pub figure_segments: u32,
    /// The original's light (Lighting Simple).
    pub classic_light: bool,
    /// The Modern light: sun, moon and bounce (Lighting Moderate and High).
    pub modern_light: bool,
    /// The Modern falloff and reach of the spell and fire lights (Lighting High only).
    pub modern_point_lights: bool,
    /// The shadow level as the renderer takes it.
    pub shadows: ShadowLevel,
    pub classic_water: bool,
    pub classic_sky: bool,
    /// Rain and snow: off when asked off or under the classic sky.
    pub weather: bool,
    /// The ground foliage's density (`AdornMode`, 0..=3; the install ships 3), RND-10.
    pub adorn: u32,
    pub cloth: bool,
    pub destruction_pieces: bool,
    /// The HDR row for the window (0 off, 1 auto).
    pub hdr: i32,
}

/// The segments per source edge the converted figures of the game folder have (0: unknown, the
/// folder has no record), set by the game at start from the setup's manifest.
static INSTALLED_FIGURE_SEGMENTS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);

/// Tell the settings screen what the converted figures are (None: unknown).
pub fn set_installed_figure_segments(segments: Option<u32>) {
    INSTALLED_FIGURE_SEGMENTS.store(segments.unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
}

/// The segments the converted figures have, when the game folder says.
pub fn installed_figure_segments() -> Option<u32> {
    Some(INSTALLED_FIGURE_SEGMENTS.load(std::sync::atomic::Ordering::Relaxed)).filter(|n| *n > 0)
}

/// Whether the figure detail Model quality asks for differs from the one the setup converted
/// (O5-42): then the figures only change by converting them again, and the screen says so. Never
/// with HD models off, nor when the folder does not say.
pub fn figure_conversion_pending(s: &Settings) -> bool {
    let g = Graphics::of(s);
    g.hd_models && installed_figure_segments().is_some_and(|n| n != g.figure_segments)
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
            figure_segments: if model >= 3 { 4 } else { 3 },
            classic_light: lighting <= 0,
            modern_light: lighting >= 1,
            modern_point_lights: lighting >= 2,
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
            destruction_pieces: s.int("Graphic", "BuildingCollapse", 1) != 0,
            hdr: i32::from(s.int("Graphic", "Hdr", 1) != 0),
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

/// The keys of the old menu that no longer have a row, and what replaced them.
const LEGACY: [(&str, &str); 20] = [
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
        if let Some(classic) = s.get("Graphic", "ClassicLighting") {
            s.set("Graphic", LIGHTING.key, if classic != 0 { 0 } else { 1 });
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

    #[test]
    fn the_defaults_are_todays_look() {
        let g = Graphics::of(&Settings::defaults());
        assert_eq!(g.mirror, Reflection::Full);
        assert_eq!(g.anisotropy, 4);
        assert!(g.hd_textures && !g.texture_low);
        assert!(g.hd_models);
        assert!(!g.classic_light && g.modern_light && !g.modern_point_lights);
        assert_eq!(g.shadows, ShadowLevel::High);
        assert!(g.weather && !g.cloth && g.destruction_pieces);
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
        for (value, classic, modern, points) in [
            (0, true, false, false),
            (1, false, true, false),
            (2, false, true, true),
        ] {
            s.set("Graphic", LIGHTING.key, value);
            let g = Graphics::of(&s);
            assert_eq!(
                (g.classic_light, g.modern_light, g.modern_point_lights),
                (classic, modern, points)
            );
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

    /// O5-42: a fresh settings file asks for 3-segment figures, Extreme for 4; the screen's note
    /// shows only while the folder's converted figures differ from the one asked for.
    #[test]
    fn the_figure_detail_follows_model_quality_and_notes_a_mismatch() {
        let mut s = Settings::defaults();
        assert_eq!(Graphics::of(&s).figure_segments, 3, "the default is 3");
        s.set("Graphic", MODEL.key, 3);
        assert_eq!(
            Graphics::of(&s).figure_segments,
            4,
            "Extreme is the 4-segment set"
        );
        // The process-wide record: set, read, and put back.
        set_installed_figure_segments(None);
        assert!(
            !figure_conversion_pending(&s),
            "an unknown folder says nothing"
        );
        set_installed_figure_segments(Some(3));
        assert!(
            figure_conversion_pending(&s),
            "Extreme over 3-segment figures"
        );
        s.set("Graphic", MODEL.key, 2);
        assert!(
            !figure_conversion_pending(&s),
            "High over 3-segment figures"
        );
        set_installed_figure_segments(Some(4));
        assert!(figure_conversion_pending(&s), "High over 4-segment figures");
        s.set("Graphic", MODEL.key, 1);
        assert!(
            !figure_conversion_pending(&s),
            "no HD models, no figures to convert"
        );
        set_installed_figure_segments(None);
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

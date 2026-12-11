// SPDX-License-Identifier: GPL-3.0-or-later
//! The graphics levels the settings menu steers at run time (ours, r70 settings-r70,
//! `docs/spec/UI-01.md` UI-01-SETTINGS): each is a process-wide switch the renderer reads.
//!
//! * **Shadows**: [`Shadows::High`] is the shipped look (the sun's 4096 map, the still casters'
//!   map following the sun smoothly, swaying crowns live). [`Shadows::Normal`] is the same
//!   resolution with the environment drawn once and kept (the sun steps coarsely, crowns stay in
//!   the kept map) and only figures live.
//!   [`Shadows::Simple`] draws no cast shadow and gives map objects the engine's soft point-shadow
//!   blob (`terrain::point_shadow_blobs`).
//! * **Reflections**: the water's planar mirror can be switched off ([`set_mirror_off`]); the
//!   half-size mirror is `fluid::gpu::set_mirror_half`.
//! * **Textures**: [`set_texture_low`] drops the top mip of every world texture (the sampler's
//!   `lod_min_clamp`), read when the samplers are made.
//! * **Lighting**: [`set_light_override`] picks the Modern light over `OPENFORCE_LIGHTING`.
//! * **Weather**: [`set_object_snow_detail`] gives the still objects the detailed snow cover
//!   (V-05), [`set_foliage_backlight`] the leaves' transmission term (V-04). Both ours and off
//!   by default, so an SF1 scene draws as it did.
//! * **Ambient occlusion** (lane visao31): [`set_ao`] adds a small-radius screen-space AO on the
//!   objects' ambient term, off by default.
//! * **Bloom** (lane visao31): [`set_bloom`] adds the light above white back as a soft glow, off by
//!   default.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// How the sun's shadow is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shadows {
    /// No cast shadow; point-shadow blobs under map objects.
    Simple,
    /// The sun's map at half the side.
    Normal,
    /// The shipped look.
    High,
}

/// How many ambient particles drift in the wind (ours, RENDER-04 V-07): [`Off`] (the default,
/// nothing drawn), [`Low`] ([`crate::ambient::LOW_SLOTS`] billboards) or [`High`]
/// ([`crate::ambient::HIGH_SLOTS`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ambient {
    /// Nothing drawn.
    #[default]
    Off,
    /// [`crate::ambient::LOW_SLOTS`] live billboards.
    Low,
    /// [`crate::ambient::HIGH_SLOTS`] live billboards.
    High,
}

static SHADOWS: AtomicU8 = AtomicU8::new(2);
static MIRROR_OFF: AtomicBool = AtomicBool::new(false);
static TEXTURE_LOW: AtomicBool = AtomicBool::new(false);
/// 0 none (the environment decides), 1 Classic, 2 Modern.
static LIGHT: AtomicU8 = AtomicU8::new(0);
static POINT_LIGHTS_OFF: AtomicBool = AtomicBool::new(false);
/// 0 off, 1 low, 2 high (the ambient particles' setting: [`Ambient`]).
static AMBIENT: AtomicU8 = AtomicU8::new(0);

/// Choose the ambient particles' level.
pub fn set_ambient(level: Ambient) {
    AMBIENT.store(level as u8, std::sync::atomic::Ordering::Relaxed);
}

/// The ambient particles' level (default [`Ambient::Off`]: the setting is off until the owner
/// picks a default).
pub fn ambient() -> Ambient {
    match AMBIENT.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Ambient::Low,
        2 => Ambient::High,
        _ => Ambient::Off,
    }
}
/// The leaves' backlight/transmission term (V-04, ours; off by default).
static FOLIAGE_BACKLIGHT: AtomicBool = AtomicBool::new(false);
/// The detailed snow cover on still objects (V-05, ours; off by default).
static OBJECT_SNOW_DETAIL: AtomicBool = AtomicBool::new(false);
static AO: AtomicBool = AtomicBool::new(false);
static BLOOM: AtomicBool = AtomicBool::new(false);

/// Switch the screen-space ambient occlusion on or off (`Graphic.Ao`, ours, lane visao31).
/// Off by default: the shipped look and every golden capture are the picture without it.
///
/// The renderer reads it when it is built: AO adds a depth prepass and a half-resolution pass,
/// and the objects' fragment shaders read the result for their **ambient** term only (the sun's
/// direct light, the emissive texels and the effects' light are never darkened).
pub fn set_ao(on: bool) {
    AO.store(on, Ordering::Relaxed);
}

/// Whether the screen-space ambient occlusion draws (`Graphic.Ao`, default off).
pub fn ao() -> bool {
    AO.load(Ordering::Relaxed)
}

/// Switch the cautious bloom on or off (`Graphic.Bloom`, ours, lane visao31). Off by default: the
/// shipped look and every golden capture are the picture without it.
///
/// The window reads it when it opens: on, the scene draws into a linear float target, the bloom
/// adds only the light above white and the present pass puts the picture on the surface. Off, the
/// scene draws straight into the sRGB swap chain exactly as before.
pub fn set_bloom(on: bool) {
    BLOOM.store(on, Ordering::Relaxed);
}

/// Whether the cautious bloom draws (`Graphic.Bloom`, default off).
pub fn bloom() -> bool {
    BLOOM.load(Ordering::Relaxed)
}

/// Choose the shadow level.
pub fn set_shadows(level: Shadows) {
    SHADOWS.store(level as u8, Ordering::Relaxed);
}

/// The shadow level (default [`Shadows::High`]).
pub fn shadows() -> Shadows {
    match SHADOWS.load(Ordering::Relaxed) {
        0 => Shadows::Simple,
        1 => Shadows::Normal,

        _ => Shadows::High,
    }
}

/// Lighting Extreme (ours, owner 2026-12-08, `crate::xlight`): the world light grid, shadows of
/// fires and torches, and the sun's and moon's near cascade (the shadow parts only while the
/// Shadows level is High). Off by default; it acts only with the Modern light and its point
/// lights.
static EXTREME_LIGHTS: AtomicBool = AtomicBool::new(false);

/// Choose Lighting Extreme.
pub fn set_extreme_lights(on: bool) {
    EXTREME_LIGHTS.store(on, Ordering::Relaxed);
}

/// See [`set_extreme_lights`].
pub fn extreme_lights() -> bool {
    EXTREME_LIGHTS.load(Ordering::Relaxed)
}

/// The shadow level the kept map of the still casters was last drawn for.
static SHADOW_SEEN: AtomicU8 = AtomicU8::new(2);

/// Whether the shadow level changed since the last call (the kept map must be redrawn: the
/// casters move between it and the frame's own map with the level).
pub fn shadow_level_changed() -> bool {
    SHADOW_SEEN.swap(SHADOWS.load(Ordering::Relaxed), Ordering::Relaxed)
        != SHADOWS.load(Ordering::Relaxed)
}

/// Switch the water's planar mirror off (the environment reflection only).
pub fn set_mirror_off(off: bool) {
    MIRROR_OFF.store(off, Ordering::Relaxed);
}

/// Whether the planar mirror is switched off.
pub fn mirror_off() -> bool {
    MIRROR_OFF.load(Ordering::Relaxed)
}

/// Drop the top mip of the world textures (read when the samplers are made).
pub fn set_texture_low(low: bool) {
    TEXTURE_LOW.store(low, Ordering::Relaxed);
}

/// The sampler's lowest mip level: 1 for the low texture level, else 0.
pub fn texture_min_lod() -> f32 {
    if TEXTURE_LOW.load(Ordering::Relaxed) {
        1.0
    } else {
        0.0
    }
}

/// The gradient scale of each ground-sharpness level: 2^(-extra bias), the extra bias being
/// 0 (default: today's look), -0.5 (sharper) and -1 (sharpest) on top of the ground's own bias.
const SHARPNESS_SCALES: [f32; 3] = [1.0, std::f32::consts::FRAC_1_SQRT_2, 0.5];
/// The overlay fade distances' multiplier of each level: 1 (default: the engine's 33.6..40.6
/// units from the focus), 1.5 and 2 (the detail reaches farther).
const FADE_SCALES: [f32; 3] = [1.0, 1.5, 2.0];

static GROUND_SHARPNESS: AtomicU8 = AtomicU8::new(0);
static DETAIL_FADE: AtomicU8 = AtomicU8::new(0);

/// Choose the ground texture sharpness level (0 default, 1 sharper, 2 sharpest): an extra mip
/// bias of 0, -0.5 or -1 on the ground's samples (RENDER-07 item 11; ours).
pub fn set_ground_sharpness(level: u8) {
    GROUND_SHARPNESS.store(level.min(2), Ordering::Relaxed);
}

/// The factor the ground's sampling gradients are scaled by for the chosen level (1 at 0).
pub fn ground_sharpness_scale() -> f32 {
    SHARPNESS_SCALES
        .get(usize::from(GROUND_SHARPNESS.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or(1.0)
}

/// Choose the terrain detail fade level (0 default, 1 far, 2 farthest).
pub fn set_detail_fade(level: u8) {
    DETAIL_FADE.store(level.min(2), Ordering::Relaxed);
}

/// The factor the detail overlay's fade distances are multiplied by (1 at level 0).
pub fn detail_fade_scale() -> f32 {
    FADE_SCALES
        .get(usize::from(DETAIL_FADE.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or(1.0)
}

/// Pick the Modern light (`Some(true)`), the Classic one (`Some(false)`) or let
/// `OPENFORCE_LIGHTING` decide (`None`).
pub fn set_light_override(modern: Option<bool>) {
    LIGHT.store(
        match modern {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        Ordering::Relaxed,
    );
}

/// Whether the Modern light also gives the spell and fire lights its own falloff and reach (the
/// settings' High lighting level); off is the sun alone (Moderate).
pub fn set_modern_point_lights(on: bool) {
    POINT_LIGHTS_OFF.store(!on, Ordering::Relaxed);
}

/// See [`set_modern_point_lights`].
pub fn modern_point_lights() -> bool {
    !POINT_LIGHTS_OFF.load(Ordering::Relaxed)
}

/// Give the foliage cut-outs their backlight/transmission term (V-04, ours, owner-approved
/// 2026-12-06; `docs/spec/RENDER-01.md` RENDER-01-R28-visshade-1): a leaf lets the sun through
/// when it stands between the camera and the sun.
pub fn set_foliage_backlight(on: bool) {
    FOLIAGE_BACKLIGHT.store(on, Ordering::Relaxed);
}

/// See [`set_foliage_backlight`].
pub fn foliage_backlight() -> bool {
    FOLIAGE_BACKLIGHT.load(Ordering::Relaxed)
}

/// Give the still objects the detailed snow cover (V-05, ours, owner-approved 2026-12-06;
/// `docs/spec/RENDER-09-WEATHER.md` RENDER-09-R28-visshade-2): an irregular edge on the
/// world-up mask and the surface's own detail showing through the snow. Off draws the plain
/// cover of RENDER-09-02 unchanged.
pub fn set_object_snow_detail(on: bool) {
    OBJECT_SNOW_DETAIL.store(on, Ordering::Relaxed);
}

/// See [`set_object_snow_detail`].
pub fn object_snow_detail() -> bool {
    OBJECT_SNOW_DETAIL.load(Ordering::Relaxed)
}

/// The override [`set_light_override`] made.
pub fn light_override() -> Option<bool> {
    match LIGHT.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// The post-process anti-aliasing preset the present chain resolves the scene with (ours, V-10,
/// `docs/spec/RENDER-01.md` RENDER-01-R28-visaa31-1): read once per frame, so the setting acts as
/// soon as the dialog is accepted. Off is the original's look and every golden capture.
static POST_AA: AtomicU8 = AtomicU8::new(0);

/// Choose the post-AA preset (`Graphic.PostAA`).
pub fn set_post_aa(preset: crate::post_aa::Preset) {
    POST_AA.store(
        u8::try_from(preset.setting()).unwrap_or(0),
        Ordering::Relaxed,
    );
}

/// The post-AA preset in force (default [`crate::post_aa::Preset::Off`]).
pub fn post_aa() -> crate::post_aa::Preset {
    crate::post_aa::Preset::from_setting(i32::from(POST_AA.load(Ordering::Relaxed)))
}

/// The contrast-adaptive sharpening level the present chain adds after the anti-aliasing (ours,
/// V-10 with the owner's 2026-12-06 addition): read once per frame like [`post_aa`]. Off is the
/// original's look.
static SHARPNESS: AtomicU8 = AtomicU8::new(0);

/// Choose the sharpening level (`Graphic.Sharpness`).
pub fn set_sharpness(level: crate::post_aa::Sharpness) {
    SHARPNESS.store(
        u8::try_from(level.setting()).unwrap_or(0),
        Ordering::Relaxed,
    );
}

/// The sharpening level in force (default [`crate::post_aa::Sharpness::Off`]).
pub fn sharpness() -> crate::post_aa::Sharpness {
    crate::post_aa::Sharpness::from_setting(i32::from(SHARPNESS.load(Ordering::Relaxed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test owns the process-wide switches (the lib's tests share them): the defaults are the
    /// shipped look, a shadow level change is seen once, and the switches are put back.
    #[test]
    fn the_switches_default_to_the_shipped_look_and_report_a_level_change_once() {
        // The switches are process-wide and the device tests of `post_aa` set the two
        // post-process ones: the crate's lock keeps the owners of the switches apart.
        let _switches = crate::capture::switches_lock();
        assert_eq!(shadows(), Shadows::High);
        assert!(!mirror_off());
        assert_eq!(texture_min_lod(), 0.0);
        assert_eq!(light_override(), None);
        assert!(modern_point_lights());
        assert!(!extreme_lights(), "Extreme is opt-in");
        assert!(!foliage_backlight(), "the V-04 term is off by default");
        assert!(!object_snow_detail(), "the V-05 look is off by default");
        assert_eq!(ground_sharpness_scale(), 1.0);
        assert_eq!(detail_fade_scale(), 1.0);
        assert_eq!(
            post_aa(),
            crate::post_aa::Preset::Off,
            "V-10: off by default"
        );
        set_post_aa(crate::post_aa::Preset::Fxaa);
        assert_eq!(post_aa(), crate::post_aa::Preset::Fxaa);
        set_post_aa(crate::post_aa::Preset::Off);
        assert!(!post_aa().is_on());
        assert_eq!(
            sharpness(),
            crate::post_aa::Sharpness::Off,
            "V-10: sharpen off by default"
        );
        set_sharpness(crate::post_aa::Sharpness::High);
        assert_eq!(sharpness(), crate::post_aa::Sharpness::High);
        set_sharpness(crate::post_aa::Sharpness::Off);
        assert!(!ao());
        assert!(!bloom());
        set_ao(true);
        assert!(ao());
        set_ao(false);
        set_bloom(true);
        assert!(bloom());
        set_bloom(false);
        set_ground_sharpness(2);
        set_detail_fade(9);
        assert_eq!(ground_sharpness_scale(), 0.5);
        assert_eq!(detail_fade_scale(), 2.0);
        set_ground_sharpness(1);
        assert!((ground_sharpness_scale() - 2f32.powf(-0.5)).abs() < 1e-6);
        set_ground_sharpness(0);
        set_detail_fade(0);
        assert!(!shadow_level_changed());
        set_shadows(Shadows::Normal);
        assert!(shadow_level_changed());
        assert!(!shadow_level_changed(), "seen once");
        set_shadows(Shadows::High);
        assert!(shadow_level_changed());
        set_texture_low(true);
        assert_eq!(texture_min_lod(), 1.0);
        set_texture_low(false);
        set_modern_point_lights(false);
        assert!(!modern_point_lights());
        set_modern_point_lights(true);
        set_foliage_backlight(true);
        assert!(foliage_backlight());
        set_foliage_backlight(false);
        set_object_snow_detail(true);
        assert!(object_snow_detail());
        set_object_snow_detail(false);
    }
}

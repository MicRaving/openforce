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

static SHADOWS: AtomicU8 = AtomicU8::new(2);
static MIRROR_OFF: AtomicBool = AtomicBool::new(false);
static TEXTURE_LOW: AtomicBool = AtomicBool::new(false);
/// 0 none (the environment decides), 1 Classic, 2 Modern.
static LIGHT: AtomicU8 = AtomicU8::new(0);
static POINT_LIGHTS_OFF: AtomicBool = AtomicBool::new(false);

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

/// The override [`set_light_override`] made.
pub fn light_override() -> Option<bool> {
    match LIGHT.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test owns the process-wide switches (the lib's tests share them): the defaults are the
    /// shipped look, a shadow level change is seen once, and the switches are put back.
    #[test]
    fn the_switches_default_to_the_shipped_look_and_report_a_level_change_once() {
        assert_eq!(shadows(), Shadows::High);
        assert!(!mirror_off());
        assert_eq!(texture_min_lod(), 0.0);
        assert_eq!(light_override(), None);
        assert!(modern_point_lights());
        assert_eq!(ground_sharpness_scale(), 1.0);
        assert_eq!(detail_fade_scale(), 1.0);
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
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The **lighting lab's** rows (ours, `RENDER-01-R37-xlab36-1`, owner 2026-12-09): process-wide
//! render overrides the dev menu's lab section writes (`apps/openforce`, `--devtweak` / F11) so
//! the Extreme light's numbers can be judged live. A row at its default leaves the frame exactly
//! as it was; the sim never reads any of them, and none is saved into the settings.

use std::sync::atomic::{AtomicU32, Ordering};

/// The lab's rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum Lab {
    /// Scales the sky, the sky's moon and the clouds' light.
    Sky,
    /// The occlusion's exponent on the visibility (`xscreen::AO_POWER`): 0 = no occlusion.
    AoStrength,
    /// The occlusion's radius, world units.
    AoRadius,
    /// The bounce's gain on the gathered light.
    Bounce,
    /// The eye adaptation follows the picture (1) or the exposure stands at [`Lab::Exposure`].
    EyeAdapt,
    /// The fixed exposure while the adaptation is off.
    Exposure,
    /// The adaptation's lower exposure bound.
    ExposureMin,
    /// The adaptation's upper exposure bound.
    ExposureMax,
    /// Uchimura's tone curve (1) or the linear picture (0).
    ToneCurve,
    /// The grade's saturation (1 = none).
    Saturation,
    /// The grade's contrast about mid grey (1 = none).
    Contrast,
    /// The bloom's intensity.
    BloomStrength,
    /// The bloom's threshold (luminance).
    BloomThreshold,
    /// A multiplier on the luminance of fires and torches.
    FireLight,
    /// Added to a fire's light height, world units.
    FireHeight,
    /// A multiplier on the luminance of the other lights (lanterns, glows).
    LanternLight,
    /// A multiplier on the derived effect light's gain (`glow::GAIN`).
    GlowGain,
    /// A multiplier on the derived effect light's clamp (`glow::CAP`).
    GlowClamp,
    /// A multiplier on every light's reach in the Extreme grid.
    LightReach,
    /// A multiplier on the sun's and moon's penumbra width.
    ShadowSoft,
    /// A multiplier on the lights' beams in the air.
    BeamGain,
    /// A multiplier on the sun's and moon's shafts in fog.
    ShaftGain,
    /// A multiplier on the fog's density (its distances shrink by it).
    FogDensity,
}

/// One lab row's range and default.
#[derive(Clone, Copy, Debug)]
pub struct LabRow {
    pub key: Lab,
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub def: f32,
    /// A switch (0 / 1) rather than a number.
    pub toggle: bool,
}

const fn row(key: Lab, label: &'static str, min: f32, max: f32, step: f32, def: f32) -> LabRow {
    LabRow {
        key,
        label,
        min,
        max,
        step,
        def,
        toggle: false,
    }
}

const fn switch(key: Lab, label: &'static str, def: f32) -> LabRow {
    LabRow {
        key,
        label,
        min: 0.0,
        max: 1.0,
        step: 1.0,
        def,
        toggle: true,
    }
}

/// How many lab rows there are.
pub const LAB_COUNT: usize = 23;

/// The lab rows in [`Lab`] order. The defaults are the renderer's own constants, so a row at its
/// default is the frame as shipped.
pub const LAB_ROWS: [LabRow; LAB_COUNT] = [
    row(Lab::Sky, "Sky intensity", 0.0, 4.0, 0.1, 1.0),
    row(
        Lab::AoStrength,
        "GTAO strength",
        0.0,
        4.0,
        0.1,
        crate::xscreen::AO_POWER,
    ),
    row(
        Lab::AoRadius,
        "GTAO radius",
        0.2,
        8.0,
        0.2,
        crate::xscreen::AO_RADIUS,
    ),
    row(
        Lab::Bounce,
        "Bounce strength",
        0.0,
        8.0,
        0.25,
        crate::xscreen::BOUNCE_GAIN,
    ),
    switch(Lab::EyeAdapt, "Eye adaptation", 1.0),
    row(
        Lab::Exposure,
        "Exposure (adaptation off)",
        0.25,
        4.0,
        0.05,
        1.0,
    ),
    row(
        Lab::ExposureMin,
        "Adaptation min exposure",
        0.25,
        4.0,
        0.02,
        crate::xscreen::EXPOSURE.0,
    ),
    row(
        Lab::ExposureMax,
        "Adaptation max exposure",
        0.25,
        4.0,
        0.02,
        crate::xscreen::EXPOSURE.1,
    ),
    switch(Lab::ToneCurve, "Tone curve", 1.0),
    row(Lab::Saturation, "Saturation", 0.0, 2.0, 0.05, 1.0),
    row(Lab::Contrast, "Contrast", 0.5, 2.0, 0.05, 1.0),
    row(
        Lab::BloomStrength,
        "Bloom strength",
        0.0,
        1.0,
        0.02,
        crate::bloom::INTENSITY,
    ),
    row(
        Lab::BloomThreshold,
        "Bloom threshold",
        0.0,
        4.0,
        0.1,
        crate::bloom::THRESHOLD,
    ),
    row(Lab::FireLight, "Fire-light luminance", 0.0, 4.0, 0.1, 1.0),
    row(
        Lab::FireHeight,
        "Fire-light height (+units)",
        -1.0,
        4.0,
        0.25,
        0.0,
    ),
    row(Lab::LanternLight, "Lantern luminance", 0.0, 4.0, 0.1, 1.0),
    row(Lab::GlowGain, "Effect-light gain", 0.0, 4.0, 0.1, 1.0),
    row(Lab::GlowClamp, "Effect-light clamp", 0.0, 4.0, 0.1, 1.0),
    row(Lab::LightReach, "Light-grid reach", 0.25, 3.0, 0.05, 1.0),
    row(Lab::ShadowSoft, "Shadow softness", 0.0, 4.0, 0.1, 1.0),
    row(Lab::BeamGain, "Volumetric beam gain", 0.0, 8.0, 0.25, 1.0),
    row(Lab::ShaftGain, "Volumetric shaft gain", 0.0, 8.0, 0.25, 1.0),
    row(Lab::FogDensity, "Fog density", 0.25, 4.0, 0.05, 1.0),
];

/// One parameter of a **registry**: the plain shape any renderer part (the next lighting stage
/// among them) hands the lighting lab's panel, which lists it with no edit of its own. `get` and
/// `set` read and write the part's own process-wide override; `def` is what the part runs at when
/// nothing moved it. The panel clamps to `min..=max` and steps by `step`.
#[derive(Clone, Copy)]
pub struct Param {
    pub name: &'static str,
    pub def: f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    /// A switch (0 / 1) rather than a number.
    pub toggle: bool,
    pub get: fn() -> f32,
    pub set: fn(f32),
}

/// The registries the panel lists after its own rows, in order: a part adds its `&[Param]` here
/// (one line). At most [`MAX_PARAMS`] rows in all are shown.
pub const REGISTRIES: &[&[Param]] = &[&crate::xtune::PARAMS];

/// The most registry rows the panel lists.
pub const MAX_PARAMS: usize = 32;

/// Every registry parameter, in registry order (at most [`MAX_PARAMS`]).
pub fn params() -> Vec<Param> {
    REGISTRIES
        .iter()
        .flat_map(|r| r.iter().copied())
        .take(MAX_PARAMS)
        .collect()
}

/// A value is kept as its bits XOR the default's, so a zeroed table is the defaults.
static LAB: [AtomicU32; LAB_COUNT] = [const { AtomicU32::new(0) }; LAB_COUNT];

/// A lab value (its default until a row moved it).
pub fn lab(key: Lab) -> f32 {
    let i = key as usize;
    match (LAB.get(i), LAB_ROWS.get(i)) {
        (Some(a), Some(r)) => f32::from_bits(a.load(Ordering::Relaxed) ^ r.def.to_bits()),
        _ => 0.0,
    }
}

/// Set a lab value, clamped to its row's range (a non-finite value is ignored).
pub fn set_lab(key: Lab, value: f32) {
    let i = key as usize;
    if let (Some(a), Some(r)) = (LAB.get(i), LAB_ROWS.get(i)) {
        if value.is_finite() {
            let v = value.clamp(r.min, r.max);
            a.store(v.to_bits() ^ r.def.to_bits(), Ordering::Relaxed);
        }
    }
}

/// Put one lab row back to its default.
pub fn reset_lab(key: Lab) {
    if let Some(a) = LAB.get(key as usize) {
        a.store(0, Ordering::Relaxed);
    }
}

/// Put every lab row back to its default.
pub fn reset_lab_all() {
    for a in &LAB {
        a.store(0, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_in_key_order_and_defaults_sit_in_range() {
        for (i, r) in LAB_ROWS.iter().enumerate() {
            assert_eq!(r.key as usize, i, "{}", r.label);
            assert!(r.min <= r.def && r.def <= r.max, "{}", r.label);
        }
    }

    /// The sky row scales the sky's and the clouds' light on top of the sun and moon rows, and a
    /// row set past its range is held in it; reset puts it back.
    #[test]
    fn the_sky_row_scales_the_skys_light_and_values_clamp() {
        let _gpu = crate::capture::gpu_lock();
        let mut light = crate::lighting::SceneLight::neutral();
        light.sky_sun = [1.0; 3];
        light.cloud_sun = [1.0; 3];
        set_lab(Lab::Sky, 2.0);
        crate::devtweak::tweak_light(&mut light);
        assert!((light.sky_sun[0] - 2.0).abs() < 1e-4, "{:?}", light.sky_sun);
        assert!((light.cloud_sun[0] - 2.0).abs() < 1e-4);
        set_lab(Lab::Sky, 99.0);
        assert_eq!(lab(Lab::Sky), 4.0);
        reset_lab(Lab::Sky);
        assert_eq!(lab(Lab::Sky), 1.0);
        reset_lab_all();
    }
}

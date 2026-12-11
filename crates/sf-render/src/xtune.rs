// SPDX-License-Identifier: GPL-3.0-or-later
//! **Lighting Extreme's tuning registry** (ours, lane xgi38, owner 2026-12-09;
//! `docs/spec/RENDER-01.md` RENDER-01-R38-xgi38-1..8). Every number the global-illumination and
//! HDR chain of Lighting Extreme reads lives here as one plain row: a name, a label, a default,
//! a range, a step, get and set. A live panel (lane xlab36's) lists [`knobs`] and edits them with
//! [`set`]; a scenario sets them with `xtune <name> <value>`. Presentation only: the sim never
//! reads any of them, nothing below Lighting Extreme reads any of them, and none is saved.
//!
//! Every default is ours (the original has no such level); each row's `help` says what it
//! moves. The two "sub-options" the brief asks for (drop the dear part) are rows too:
//! [`K::Hdr`] (the whole scene-referred chain; off = phase 4's look) and [`K::Gi`] (the
//! temporal screen-space bounce and the lit-ground bounce of every light).

// The const tables are indexed by `K`, whose every value is a row (checked by
// `every_row_is_in_order_named_once_and_its_default_in_range` and, for the consts, at compile time).
#![allow(clippy::indexing_slicing)]

use std::sync::atomic::{AtomicU32, Ordering};

/// One row of the registry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knob {
    /// The row's key in [`K`].
    pub key: K,
    /// The stable name a scenario or a panel uses (`xgi.*`).
    pub name: &'static str,
    /// A short label for a panel.
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    /// The default (ours).
    pub def: f32,
    /// A switch (0 / 1) rather than a number.
    pub toggle: bool,
    /// What the row moves, one line.
    pub help: &'static str,
}

/// The rows, in panel order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum K {
    /// The scene-referred HDR chain (lights above white, night grade, filmic curve, wide bloom).
    Hdr,
    /// Global illumination: the temporal screen-space bounce and every light's lit-ground bounce.
    Gi,
    /// The local lights' intensity in the scene-referred picture.
    LightGain,
    /// The same on walls, roofs and figures (they already have the Modern light's headroom).
    WallGain,
    /// How far the warm lights (fires, lanterns) lean to a flame's deep orange.
    LightWarmth,
    /// The most the local lights may add on the ground, per channel (phase 4: 1).
    GroundCap,
    /// The night's sky light (ambient, moon, map sky) against the tables'.
    NightAmbient,
    /// How far the night's sky light leans to the moon's blue.
    MoonTint,
    /// The sun's directed light against the tables' (by day).
    SunLight,
    /// The moon's directed light against the tables' (at night).
    MoonLight,
    /// The exposure's key (log-average luminance it leaves alone) by day.
    KeyDay,
    /// The same at night: low, so the night stays night.
    KeyNight,
    /// How far the exposure follows the picture (0 fixed, 1 every scene the same grey).
    Adapt,
    /// The exposure's lower bound.
    ExposureMin,
    /// The exposure's upper bound.
    ExposureMax,
    /// The curve's contrast about mid grey (the toe's depth).
    Contrast,
    /// The share of a highlight that keeps its hue (0 per channel, 1 luminance only).
    HueKeep,
    /// The grade's saturation.
    Saturation,
    /// The night's scotopic shift: how far dim moonlit tones lose their colour to the moon's blue.
    NightDesat,
    /// The wide bloom's share of the picture (energy conserving).
    BloomStrength,
    /// The luminance (after the exposure) from which the bloom takes light.
    BloomThreshold,
    /// How much the wider mips of the bloom count against the tight ones.
    BloomRadius,
    /// Each light's bounce off the lit ground below it.
    GroundBounce,
    /// The screen-space bounce's gain.
    SsgiGain,
    /// The screen-space bounce's reach, world units.
    SsgiRadius,
    /// The share of the last frames the screen-space bounce keeps (temporal accumulation).
    SsgiHistory,
    /// Every light's glow in the night air (lanterns and fires; strong effects have their own).
    AirGlow,
    /// The lit windows' glow at night.
    WindowGlow,
    /// The share of a town's windows that are lit.
    WindowShare,
    /// The lanterns cast shadows too (the fire shadow budget is shared).
    LanternShadows,
    /// Screen-space contact shadows from the sun or moon.
    Contact,
    /// The specular highlight of the local lights on surfaces.
    Specular,
    /// The smallest reach a spell effect's moving light gets (RENDER-02-19a).
    SpellLightReach,
    /// The brightness multiplier of a spell effect's moving light (RENDER-02-19a).
    SpellLightGain,
}

const fn knob(
    key: K,
    name: &'static str,
    label: &'static str,
    range: (f32, f32, f32),
    def: f32,
    help: &'static str,
) -> Knob {
    Knob {
        key,
        name,
        label,
        min: range.0,
        max: range.1,
        step: range.2,
        def,
        toggle: false,
        help,
    }
}

const fn switch(key: K, name: &'static str, label: &'static str, help: &'static str) -> Knob {
    Knob {
        key,
        name,
        label,
        min: 0.0,
        max: 1.0,
        step: 1.0,
        def: 1.0,
        toggle: true,
        help,
    }
}

/// The registry's rows, in [`K`] order.
pub const KNOBS: [Knob; 34] = [
    switch(
        K::Hdr,
        "xgi.hdr",
        "HDR chain",
        "scene-referred lights, night grade, filmic curve and wide bloom (off: phase 4's look)",
    ),
    switch(
        K::Gi,
        "xgi.gi",
        "Global illumination",
        "temporal screen-space bounce and every light's lit-ground bounce",
    ),
    knob(
        K::LightGain,
        "xgi.light_gain",
        "Light intensity",
        (0.5, 6.0, 0.1),
        2.0,
        "the lanterns', fires' and effects' light on the ground in the scene-referred picture",
    ),
    knob(
        K::WallGain,
        "xgi.wall_gain",
        "Light on walls",
        (0.3, 4.0, 0.05),
        0.9,
        "the same on walls, roofs and figures (they have the Modern light's headroom already)",
    ),
    knob(
        K::LightWarmth,
        "xgi.light_warmth",
        "Flame warmth",
        (0.0, 1.0, 0.05),
        0.85,
        "how far the warm lights (fires, lanterns) lean to a flame's deep orange",
    ),
    knob(
        K::GroundCap,
        "xgi.ground_cap",
        "Ground light ceiling",
        (1.0, 16.0, 0.5),
        3.0,
        "the most the local lights add on the ground, per channel",
    ),
    knob(
        K::NightAmbient,
        "xgi.night_ambient",
        "Night sky light",
        (0.1, 2.0, 0.05),
        0.80,
        "the night's ambient and map sky against the tables' (owner 2026-12-11)",
    ),
    knob(
        K::MoonTint,
        "xgi.moon_tint",
        "Moon tint",
        (0.0, 1.0, 0.05),
        0.65,
        "how far the night's sky light leans to the moon's blue",
    ),
    knob(
        K::SunLight,
        "xgi.sun_light",
        "Sunlight",
        (0.1, 2.0, 0.05),
        1.20,
        "the sun's directed light against the tables' (owner 2026-12-11)",
    ),
    knob(
        K::MoonLight,
        "xgi.moon_light",
        "Moonlight",
        (0.1, 2.0, 0.05),
        1.00,
        "the moon's directed light against the tables' (owner 2026-12-11)",
    ),
    knob(
        K::KeyDay,
        "xgi.key_day",
        "Exposure key, day",
        (0.02, 0.5, 0.01),
        0.15,
        "the log-average luminance the eye leaves alone by day",
    ),
    knob(
        K::KeyNight,
        "xgi.key_night",
        "Exposure key, night",
        (0.005, 0.3, 0.005),
        0.04,
        "the same at night (low keeps the night dark)",
    ),
    knob(
        K::Adapt,
        "xgi.adapt",
        "Eye adaptation",
        (0.0, 1.0, 0.05),
        0.4,
        "how far the exposure follows the picture",
    ),
    knob(
        K::ExposureMin,
        "xgi.exposure_min",
        "Exposure min",
        (0.1, 2.0, 0.05),
        0.55,
        "the exposure's lower bound",
    ),
    knob(
        K::ExposureMax,
        "xgi.exposure_max",
        "Exposure max",
        (0.5, 4.0, 0.05),
        1.3,
        "the exposure's upper bound",
    ),
    knob(
        K::Contrast,
        "xgi.contrast",
        "Contrast",
        (0.7, 1.6, 0.02),
        1.12,
        "the curve's contrast about mid grey (the depth of the blacks)",
    ),
    knob(
        K::HueKeep,
        "xgi.hue_keep",
        "Highlight hue",
        (0.0, 1.0, 0.05),
        0.9,
        "the share of a highlight that keeps its hue instead of burning to yellow and white",
    ),
    knob(
        K::Saturation,
        "xgi.saturation",
        "Saturation",
        (0.5, 1.6, 0.02),
        1.0,
        "the grade's saturation",
    ),
    knob(
        K::NightDesat,
        "xgi.night_desat",
        "Night colour loss",
        (0.0, 1.0, 0.05),
        0.7,
        "how far dim moonlit tones lose their colour to the moon's blue (the lit pools keep theirs)",
    ),
    knob(
        K::BloomStrength,
        "xgi.bloom",
        "Bloom",
        (0.0, 0.4, 0.01),
        0.10,
        "the wide bloom's share of the picture (energy conserving)",
    ),
    knob(
        K::BloomThreshold,
        "xgi.bloom_threshold",
        "Bloom threshold",
        (0.0, 3.0, 0.05),
        0.75,
        "the luminance from which the bloom takes light",
    ),
    knob(
        K::BloomRadius,
        "xgi.bloom_radius",
        "Bloom width",
        (0.3, 1.0, 0.05),
        0.8,
        "how much the wide mips count against the tight ones",
    ),
    knob(
        K::GroundBounce,
        "xgi.ground_bounce",
        "Lit-ground bounce",
        (0.0, 2.0, 0.05),
        0.9,
        "each light's light off the ground below it onto walls, figures and undersides",
    ),
    knob(
        K::SsgiGain,
        "xgi.ssgi_gain",
        "Screen bounce",
        (0.0, 6.0, 0.1),
        3.0,
        "the screen-space bounce's gain",
    ),
    knob(
        K::SsgiRadius,
        "xgi.ssgi_radius",
        "Screen bounce reach",
        (1.0, 12.0, 0.5),
        7.0,
        "the screen-space bounce's reach, world units",
    ),
    knob(
        K::SsgiHistory,
        "xgi.ssgi_history",
        "Bounce history",
        (0.0, 0.97, 0.01),
        0.88,
        "the share of the last frames the bounce keeps",
    ),
    knob(
        K::AirGlow,
        "xgi.air_glow",
        "Glow in the air",
        (0.0, 1.0, 0.02),
        0.30,
        "lanterns' and fires' glow in the night air",
    ),
    knob(
        K::WindowGlow,
        "xgi.window_glow",
        "Lit windows",
        (0.0, 6.0, 0.1),
        2.5,
        "the windows' glow at night",
    ),
    knob(
        K::WindowShare,
        "xgi.window_share",
        "Windows lit",
        (0.0, 1.0, 0.05),
        0.7,
        "the share of a town's windows that are lit",
    ),
    // On by default (owner 2026-12-09): at Extreme lanterns cast as fires do, overriding
    // RENDER-01-R34-xlight34-3's "lanterns cast none"; the dearest part (RENDER-01-R38-xgi38-8).
    switch(
        K::LanternShadows,
        "xgi.lantern_shadows",
        "Lantern shadows",
        "lanterns cast shadows as fires do (the shadow budget is shared)",
    ),
    switch(
        K::Contact,
        "xgi.contact",
        "Contact shadows",
        "a short screen-space march towards the sun or moon",
    ),
    knob(
        K::Specular,
        "xgi.specular",
        "Light highlights",
        (0.0, 2.0, 0.05),
        0.35,
        "the local lights' specular highlight on surfaces",
    ),
    knob(
        K::SpellLightReach,
        "xgi.spell_light_reach",
        "Spell light reach",
        (0.0, 15.0, 0.5),
        3.0,
        "the smallest reach a spell effect's moving light gets (0: the data's)",
    ),
    knob(
        K::SpellLightGain,
        "xgi.spell_light_gain",
        "Spell light gain",
        (0.0, 4.0, 0.1),
        1.5,
        "the brightness of a spell effect's moving light (held at full strength)",
    ),
];

const N: usize = KNOBS.len();

/// One row as the lighting lab's panel lists it (`crate::devtweak::Param`, lane xlab36).
macro_rules! param {
    ($k:ident) => {
        crate::devtweak::Param {
            name: KNOBS[K::$k as usize].name,
            def: KNOBS[K::$k as usize].def,
            min: KNOBS[K::$k as usize].min,
            max: KNOBS[K::$k as usize].max,
            step: KNOBS[K::$k as usize].step,
            toggle: KNOBS[K::$k as usize].toggle,
            get: || get(K::$k),
            set: |v| {
                set_key(K::$k, v);
            },
        }
    };
}

/// The registry as the lighting lab's panel takes it (`crate::devtweak::REGISTRIES`), in
/// [`KNOBS`] order.
pub const PARAMS: [crate::devtweak::Param; N] = [
    param!(Hdr),
    param!(Gi),
    param!(LightGain),
    param!(WallGain),
    param!(LightWarmth),
    param!(GroundCap),
    param!(NightAmbient),
    param!(MoonTint),
    param!(SunLight),
    param!(MoonLight),
    param!(KeyDay),
    param!(KeyNight),
    param!(Adapt),
    param!(ExposureMin),
    param!(ExposureMax),
    param!(Contrast),
    param!(HueKeep),
    param!(Saturation),
    param!(NightDesat),
    param!(BloomStrength),
    param!(BloomThreshold),
    param!(BloomRadius),
    param!(GroundBounce),
    param!(SsgiGain),
    param!(SsgiRadius),
    param!(SsgiHistory),
    param!(AirGlow),
    param!(WindowGlow),
    param!(WindowShare),
    param!(LanternShadows),
    param!(Contact),
    param!(Specular),
    param!(SpellLightReach),
    param!(SpellLightGain),
];

static VALUES: [AtomicU32; N] = {
    let mut values = [const { AtomicU32::new(0) }; N];
    let mut i = 0;
    while i < N {
        values[i] = AtomicU32::new(KNOBS[i].def.to_bits());
        i += 1;
    }
    values
};

/// The condition under which a row changes the picture (lane xpanel44's audit; proven by
/// `gpu::tests::the_lab_rows_change_the_extreme_picture`). Every row needs **Lighting Extreme**
/// (nothing below it reads the registry); the text names what else.
pub fn condition(key: K) -> &'static str {
    match key {
        K::Hdr | K::Gi => "Lighting Extreme",
        K::LightGain | K::GroundCap => {
            "Lighting Extreme, HDR chain on, local lights lighting the terrain's ground"
        }
        K::Specular => "Lighting Extreme, HDR chain on, local lights on lit surfaces",
        K::WallGain | K::LightWarmth => "Lighting Extreme, HDR chain on, local lights in view",
        K::SunLight => "Lighting Extreme, HDR chain on, by day",
        K::NightAmbient | K::MoonTint | K::MoonLight | K::NightDesat => {
            "Lighting Extreme, HDR chain on, at night"
        }
        K::KeyNight => "Lighting Extreme, HDR chain on, at night, exposure not at its bounds",
        K::KeyDay => "Lighting Extreme, HDR chain on, by day, exposure not at its bounds",
        K::Adapt | K::ExposureMin | K::ExposureMax => {
            "Lighting Extreme, HDR chain on, eye adaptation on (the bound the exposure sits at)"
        }
        K::Contrast | K::Saturation | K::HueKeep => "Lighting Extreme, HDR chain on",
        K::BloomStrength | K::BloomThreshold | K::BloomRadius => {
            "Lighting Extreme, HDR chain on, the Bloom setting on (the wide bloom)"
        }
        K::GroundBounce => {
            "Lighting Extreme, global illumination on, terrain under a light, walls and figures near it"
        }
        K::SsgiGain | K::SsgiRadius => "Lighting Extreme, global illumination on",
        K::SsgiHistory => {
            "Lighting Extreme, global illumination on, a live clock (a pinned scenario clock takes the converged picture)"
        }
        K::AirGlow => "Lighting Extreme, HDR chain on, at night, lights with no beam of their own",
        K::WindowGlow | K::WindowShare => "Lighting Extreme, HDR chain on, at night, lit windows",
        K::LanternShadows => "Lighting Extreme, lanterns in view, Shadows High",
        K::Contact => {
            "Lighting Extreme, the sun or moon shining, where the shadow map leaves a gap at an object's foot"
        }
        K::SpellLightReach | K::SpellLightGain => {
            "Lighting Extreme, a spell effect's moving light in view"
        }
    }
}

/// Every row, in panel order.
pub fn knobs() -> &'static [Knob] {
    &KNOBS
}

/// A row's current value.
pub fn get(key: K) -> f32 {
    VALUES
        .get(key as usize)
        .map_or(0.0, |v| f32::from_bits(v.load(Ordering::Relaxed)))
}

/// A switch row is on.
pub fn on(key: K) -> bool {
    get(key) >= 0.5
}

/// The row a name names.
pub fn find(name: &str) -> Option<&'static Knob> {
    let name = name.trim();
    let short = name.strip_prefix("xgi.").unwrap_or(name);
    KNOBS
        .iter()
        .find(|k| k.name == name || k.name.strip_prefix("xgi.") == Some(short))
}

/// A named row's current value.
pub fn value(name: &str) -> Option<f32> {
    find(name).map(|k| get(k.key))
}

/// Set a named row, held within its range (a switch to 0 or 1). Returns the value it took.
pub fn set(name: &str, value: f32) -> Option<f32> {
    let knob = find(name)?;
    Some(set_key(knob.key, value))
}

/// Set a row, held within its range. Returns the value it took.
pub fn set_key(key: K, value: f32) -> f32 {
    let Some(knob) = KNOBS.get(key as usize) else {
        return 0.0;
    };
    let v = if !value.is_finite() {
        knob.def
    } else if knob.toggle {
        if value >= 0.5 {
            1.0
        } else {
            0.0
        }
    } else {
        value.clamp(knob.min, knob.max)
    };
    if let Some(slot) = VALUES.get(key as usize) {
        slot.store(v.to_bits(), Ordering::Relaxed);
    }
    v
}

/// Put a named row back to its default.
pub fn reset(name: &str) -> Option<f32> {
    let knob = find(name)?;
    Some(set_key(knob.key, knob.def))
}

/// Put every row back to its default.
pub fn reset_all() {
    for knob in &KNOBS {
        set_key(knob.key, knob.def);
    }
}

/// Every row's `name = value` (the panel's "print values").
pub fn dump() -> String {
    KNOBS
        .iter()
        .map(|k| format!("{} = {}", k.name, get(k.key)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// This frame's share of the night (not a row: the renderer writes it from the atmosphere's
/// angle each Extreme frame, [`set_night`]; the eye's key reads it).
static NIGHT: AtomicU32 = AtomicU32::new(0);

/// See [`NIGHT`].
pub fn set_night(share: f32) {
    NIGHT.store(share.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

/// See [`NIGHT`].
pub fn night() -> f32 {
    f32::from_bits(NIGHT.load(Ordering::Relaxed))
}

/// The night's share at an atmosphere angle (degrees): 0 by day, 1 at night, the same ramps as
/// `lighting::night_gain` (dusk 180..190, dawn 350..360).
pub fn night_share(angle: f32) -> f32 {
    1.0 - crate::lighting::night_gain_at(angle, 0.0)
}

/// The night grade of the sky light (ours): `colour` (linear, the tables' times the frame's own
/// scales) scaled by [`K::NightAmbient`] and leaned towards the moon's blue by [`K::MoonTint`],
/// in the share `night` of the night. Luminance-preserving lean: the blue rises, red falls.
pub fn night_grade(colour: [f32; 3], night: f32) -> [f32; 3] {
    night_grade_by(colour, night, get(K::NightAmbient))
}

/// The directed light's grade (ours, owner 2026-12-11): the sun's row by day, the moon's at
/// night (blended over dusk and dawn), the moon leaning to its blue like the sky light.
pub fn directed_grade(colour: [f32; 3], night: f32) -> [f32; 3] {
    let night = night.clamp(0.0, 1.0);
    let sun = get(K::SunLight);
    let gain = sun + (get(K::MoonLight) - sun) * night;
    let lean = night_grade_by(colour, night, 1.0);
    lean.map(|c| c * gain)
}

fn night_grade_by(colour: [f32; 3], night: f32, row: f32) -> [f32; 3] {
    let night = night.clamp(0.0, 1.0);
    if night <= 0.0 {
        return colour;
    }
    let scale = 1.0 + (row - 1.0) * night;
    let lean = get(K::MoonTint) * night;
    let luma = crate::math::luminance(colour);
    // The moon's blue-teal (ours), of luminance 1 (the same hue as the grade's night shift).
    const MOON: [f32; 3] = [0.53, 1.04, 1.97];
    let mut out = [0.0; 3];
    for (o, (c, m)) in out.iter_mut().zip(colour.iter().zip(MOON)) {
        *o = (c + (luma * m - c) * lean).max(0.0) * scale;
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    /// The rows are in `K` order, named uniquely, their defaults inside their ranges.
    #[test]
    fn every_row_is_in_order_named_once_and_its_default_in_range() {
        let mut names = std::collections::BTreeSet::new();
        for (i, k) in KNOBS.iter().enumerate() {
            assert_eq!(k.key as usize, i, "{}", k.name);
            assert!(names.insert(k.name), "{} twice", k.name);
            assert!(k.name.starts_with("xgi."), "{}", k.name);
            assert!(k.min <= k.def && k.def <= k.max, "{}", k.name);
            assert!(k.step > 0.0, "{}", k.name);
            assert!(!k.label.is_empty() && !k.help.is_empty(), "{}", k.name);
        }
    }

    /// Get, set (held in range), reset, by full and short name.
    #[test]
    fn set_holds_the_range_and_reset_returns_the_default() {
        // One test owns the process-wide rows it changes (other tests read defaults only).
        let k = find("xgi.ssgi_radius").unwrap();
        assert_eq!(set("ssgi_radius", 100.0), Some(k.max));
        assert_eq!(value("xgi.ssgi_radius"), Some(k.max));
        assert_eq!(set("xgi.ssgi_radius", -3.0), Some(k.min));
        assert_eq!(reset("ssgi_radius"), Some(k.def));
        assert_eq!(set("xgi.contact", 0.3), Some(0.0));
        assert_eq!(set("xgi.contact", 0.7), Some(1.0));
        assert_eq!(set("xgi.contact", f32::NAN), Some(1.0));
        assert_eq!(set("nothing", 1.0), None);
        reset_all();
        for knob in knobs() {
            assert_eq!(get(knob.key), knob.def, "{}", knob.name);
        }
        assert!(dump().contains("xgi.hdr = 1"));
    }

    /// The night grade leaves the day alone, darkens the night by the row and turns it bluer.
    #[test]
    fn the_night_grade_leaves_the_day_and_darkens_and_cools_the_night() {
        let c = [0.30, 0.30, 0.40];
        assert_eq!(night_grade(c, 0.0), c);
        let n = night_grade(c, 1.0);
        let scale = KNOBS[K::NightAmbient as usize].def;
        assert!(crate::math::luminance(n) < crate::math::luminance(c) * scale * 1.05);
        assert!(n[2] / n[0] > c[2] / c[0]);
        assert_eq!(night_share(270.0), 1.0);
        assert_eq!(night_share(90.0), 0.0);
        assert!((night_share(185.0) - 0.5).abs() < 1e-6);
    }
}

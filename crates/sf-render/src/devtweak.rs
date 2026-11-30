// SPDX-License-Identifier: GPL-3.0-or-later
//! Developer-menu visual overrides (ours; `docs/DEVMENU.md`). Presentation only: the sim never
//! reads these. Each is a process-wide value the renderer applies every frame; the neutral value
//! (`None` / 1.0) leaves the frame exactly as it was.

use crate::lighting::SceneLight;
use std::sync::atomic::{AtomicU32, Ordering};

static SUN: AtomicU32 = AtomicU32::new(0x3F80_0000);
/// The default moon scale (owner 2026-11-27; was 1.50 from O5-31): the night's key light - the
/// moon's directed light and map sun, the moon in the sky and on the clouds, the stars - at 1.30
/// times the tables' own. The dev menu's "Moon intensity" row starts here.
pub const DEFAULT_MOON: f32 = 1.30;
static MOON: AtomicU32 = AtomicU32::new(DEFAULT_MOON.to_bits());
/// The default ambient-light scale (owner 2026-11-27; was 1.00 from O5-31): the tables' own ambient
/// and map-sky colours. The dev menu's "Ambient light" row starts here and "reset" returns to it.
pub const DEFAULT_AMBIENT: f32 = 0.80;
/// The default ambient-light scale at night (owner 2026-11-27; was 1.00): the night's ambient and
/// map sky at 0.80 times the tables' own. While the dev menu's "Ambient light" row stands at its
/// default ([`DEFAULT_AMBIENT`]) the day and the night both read 0.80; a row moved off its
/// default sets both.
pub const DEFAULT_NIGHT_AMBIENT: f32 = 0.80;
/// The default shadow-strength scale (owner 2026-11-27): 1.0 keeps the light's own strength
/// (`light::shadow_strength` and the ground shadow); the dev menu's "Shadow strength" row starts
/// here, 2.0 doubles it (clamped to a full shadow).
pub const DEFAULT_SHADOW: f32 = 1.0;
/// The default wind strength of a played game (owner O5-31): the dev menu's "Wind strength" row
/// starts here and the live game pins the wind to it at the start (`openforce::shell::options`).
/// A row at -1 hands the wind back to the weather machine.
pub const DEFAULT_WIND_STRENGTH: f32 = 3.0;
static AMBIENT: AtomicU32 = AtomicU32::new(DEFAULT_AMBIENT.to_bits());
static NIGHT_AMBIENT: AtomicU32 = AtomicU32::new(DEFAULT_NIGHT_AMBIENT.to_bits());
static SHADOW: AtomicU32 = AtomicU32::new(DEFAULT_SHADOW.to_bits());
static BC7_FLOOR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether curated BC7 textures are alpha-tested against `BC7_ALPHA_FLOOR` (the default) or
/// against 0 like the shipped blocks. Off only for the before/after captures of the stray-pixel
/// fix (ASSETS-02); read when a scene's materials upload.
pub fn bc7_alpha_floor() -> bool {
    BC7_FLOOR.load(Ordering::Relaxed)
}

/// Switch the BC7 alpha floor (a capture tool's A/B; the game leaves it on).
pub fn set_bc7_alpha_floor(on: bool) {
    BC7_FLOOR.store(on, Ordering::Relaxed);
}

/// NaN bits: no override.
const UNSET: u32 = 0x7FC0_0000;
static RAIN: AtomicU32 = AtomicU32::new(UNSET);
static SNOW: AtomicU32 = AtomicU32::new(UNSET);

fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}

/// The light scales: sun, moon and ambient, each `>= 0`, 1.0 = the tables' own. `ambient` at
/// its default ([`DEFAULT_AMBIENT`]) keeps the night's own default ([`DEFAULT_NIGHT_AMBIENT`]);
/// any other value is the ambient by day and by night.
pub fn set_light_scales(sun: f32, moon: f32, ambient: f32) {
    let clean = |v: f32| {
        if v.is_finite() {
            v.clamp(0.0, 8.0)
        } else {
            1.0
        }
    };
    let ambient = clean(ambient);
    let night = night_ambient_for(ambient);
    for (slot, v) in [
        (&SUN, clean(sun)),
        (&MOON, clean(moon)),
        (&AMBIENT, ambient),
        (&NIGHT_AMBIENT, night),
    ] {
        slot.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// The night's ambient scale for the day's `ambient` (the menu row's value).
fn night_ambient_for(ambient: f32) -> f32 {
    if ambient == DEFAULT_AMBIENT {
        DEFAULT_NIGHT_AMBIENT
    } else {
        ambient
    }
}

/// The current `(sun, moon, ambient)` scales (`ambient` the day's).
pub fn light_scales() -> (f32, f32, f32) {
    (load(&SUN), load(&MOON), load(&AMBIENT))
}

/// The shadow-strength scale (owner 2026-11-27): 1.0 keeps the light's own shadow strength, 0.0
/// no shadow; the renderer clamps the product at a full shadow. A dev-menu row sets it.
pub fn set_shadow_scale(scale: f32) {
    let scale = if scale.is_finite() {
        scale.clamp(0.0, 2.0)
    } else {
        DEFAULT_SHADOW
    };
    SHADOW.store(scale.to_bits(), Ordering::Relaxed);
}

/// [`set_shadow_scale`]'s current value.
pub fn shadow_scale() -> f32 {
    load(&SHADOW)
}

/// The ambient scale a frame uses: the night's at night, the day's by day.
pub fn ambient_scale(night: bool) -> f32 {
    load(if night { &NIGHT_AMBIENT } else { &AMBIENT })
}

/// Force the rain and snow density over the camera's view (`0..=1`); `None` lets the weather
/// machine's own value stand.
pub fn set_precipitation(rain: Option<f32>, snow: Option<f32>) {
    let bits = |v: Option<f32>| {
        v.filter(|v| v.is_finite())
            .map_or(UNSET, |v| v.clamp(0.0, 1.0).to_bits())
    };
    RAIN.store(bits(rain), Ordering::Relaxed);
    SNOW.store(bits(snow), Ordering::Relaxed);
}

/// The forced `(rain, snow)` densities, each `None` when not forced.
pub fn precipitation() -> (Option<f32>, Option<f32>) {
    let read = |a: &AtomicU32| Some(load(a)).filter(|v| v.is_finite());
    (read(&RAIN), read(&SNOW))
}

/// How deep in the night a frame's light stands, `0..=1`: 0 by day and at the dusk/dawn keys
/// (atmosphere angle 180 / 360), 1 from 190 to 350, the night dimmer's linear ramps between
/// (`lighting::night_gain_at`). A light without a clock reads its night flag.
fn night_share(light: &SceneLight) -> f32 {
    match light.angle {
        Some(angle) => 1.0 - crate::lighting::night_gain_at(angle, 0.0),
        None => f32::from(u8::from(light.night)),
    }
}

/// The key-light and ambient scales the last frame's light took (a scenario probe's
/// `render.light_scales`; 1.0 before any frame).
static LAST_KEY: AtomicU32 = AtomicU32::new(0x3F80_0000);
static LAST_AMBIENT: AtomicU32 = AtomicU32::new(0x3F80_0000);

/// `(key, ambient)` scales the last frame applied ([`tweak_light`]).
pub fn last_applied_scales() -> (f32, f32) {
    (load(&LAST_KEY), load(&LAST_AMBIENT))
}

/// Apply the light scales to a frame's light.
pub fn tweak_light(light: &mut SceneLight) {
    let (sun, moon, _) = light_scales();
    // The night's scales come in over the dusk ramp and go over the dawn's (the night dimmer's
    // own 10-degree ramps, `lighting::night_gain_at`), so the night defaults do not pop
    // at sunset: `share` 0 by day and at the dusk key, 1 in the deep night.
    let share = night_share(light);
    let mix = |day: f32, night: f32| day + (night - day) * share;
    let ambient = mix(ambient_scale(false), ambient_scale(true));
    let key = mix(sun, moon);
    LAST_KEY.store(key.to_bits(), Ordering::Relaxed);
    LAST_AMBIENT.store(ambient.to_bits(), Ordering::Relaxed);
    if sun == 1.0 && moon == 1.0 && ambient == 1.0 {
        return;
    }
    let scale = |c: &mut [f32; 3], k: f32| c.iter_mut().for_each(|v| *v *= k);
    scale(&mut light.directed, key);
    scale(&mut light.map_sun, key);
    scale(&mut light.ambient, ambient);
    scale(&mut light.map_sky, ambient);
    scale(&mut light.sky_sun, sun);
    scale(&mut light.sky_moon, moon);
    scale(&mut light.cloud_sun, sun);
    scale(&mut light.cloud_moon, moon);
    light.sun_colour[3] = (light.sun_colour[3] * sun).min(1.0);
    light.star = (light.star * moon).min(1.0);
}

/// The dev menu's weather kind (RENDER-03-18: the top priority, over a script's force and the
/// climate machine): the kind's index in `WeatherKind::ALL`, or [`UNSET`].
static WEATHER: AtomicU32 = AtomicU32::new(UNSET);

/// Pin the weather kind from the dev menu; `None` hands the weather back to the script's force
/// and the machine.
pub fn set_weather(kind: Option<crate::weather::WeatherKind>) {
    let code = kind
        .and_then(|k| {
            crate::weather::WeatherKind::ALL
                .iter()
                .position(|a| *a == k)
        })
        .map_or(UNSET, |p| p as u32);
    WEATHER.store(code, Ordering::Relaxed);
}

/// The dev menu's pinned weather kind, if any.
pub fn weather() -> Option<crate::weather::WeatherKind> {
    let code = WEATHER.load(Ordering::Relaxed);
    crate::weather::WeatherKind::ALL.get(code as usize).copied()
}

#[cfg(test)]
mod default_tests {
    /// The owner's defaults (2026-11-27): the moon 1.30, the ambient 0.80 by day and by night,
    /// the shadow scale 1.0, the wind strength 3 (was 1.50 / 1.00 / 1.0 / the weather's own).
    #[test]
    fn the_defaults_are_moon_one_point_three_ambient_zero_eight_wind_three() {
        assert_eq!(super::DEFAULT_MOON, 1.30);
        assert_eq!(super::DEFAULT_AMBIENT, 0.80);
        assert_eq!(super::DEFAULT_NIGHT_AMBIENT, 0.80);
        assert_eq!(super::DEFAULT_SHADOW, 1.0);
        assert_eq!(super::DEFAULT_WIND_STRENGTH, 3.0);
        assert_eq!(
            super::MOON.load(std::sync::atomic::Ordering::Relaxed),
            1.30f32.to_bits()
        );
        assert_eq!(
            super::NIGHT_AMBIENT.load(std::sync::atomic::Ordering::Relaxed),
            0.80f32.to_bits()
        );
        // The menu's row at its default keeps the night's own; moved, it sets both.
        assert_eq!(super::night_ambient_for(super::DEFAULT_AMBIENT), 0.8);
        assert_eq!(super::night_ambient_for(1.3), 1.3);
        assert_eq!(super::night_ambient_for(2.5), 2.5);
    }

    /// The night defaults ride the night dimmer's ramp: nothing of them at the dusk key, half
    /// way at 185 degrees, all of them in the deep night, nothing again at the dawn key.
    #[test]
    fn the_night_share_follows_the_dusk_and_dawn_ramps() {
        let mut light = crate::lighting::SceneLight::neutral();
        for (angle, want) in [
            (90.0, 0.0),
            (180.0, 0.0),
            (185.0, 0.5),
            (270.0, 1.0),
            (360.0, 0.0),
        ] {
            light.angle = Some(angle);
            assert!(
                (super::night_share(&light) - want).abs() < 1e-5,
                "{angle}: {}",
                super::night_share(&light)
            );
        }
        light.angle = None;
        light.night = true;
        assert_eq!(super::night_share(&light), 1.0);
    }

    #[test]
    fn the_ambient_light_starts_at_the_owners_default() {
        assert_eq!(super::DEFAULT_AMBIENT, 0.80);
        // A fresh process holds the default until the dev menu moves it (a test that moved
        // the scales would race, so only the constant and the bits are compared).
        assert_eq!(
            super::AMBIENT.load(std::sync::atomic::Ordering::Relaxed),
            0.80f32.to_bits()
        );
    }
}

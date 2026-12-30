// SPDX-License-Identifier: GPL-3.0-or-later
//! The world's light (RENDER-01-05..07): the time of day as a sun angle, the weather table's
//! colours at that angle, and the terrain light map.
//!
//! The engine lights the landscape and the objects separately:
//!
//! * The **landscape** carries a per-cell light map of two planes: the sun plane (the cell's
//!   facing to the sun, shaped by the weather's contrast curve, and darkened where the terrain
//!   upwind of it rises above the sun's line) and the sky plane (how much of the sky the cell
//!   sees past the horizon in the four grid directions). The two are mixed with the weather's sun
//!   and sky colours, the sun/sky ratio and the brightness when the light map is uploaded.
//! * **Objects and figures** get an ambient colour plus one directed colour along the sun.
//!
//! The numbers come from the shipped `script/ConWeatherInit.lua` and `script/Weather0.lua`
//! (weather 0, "Clear", the one `AtmoInit` leaves active) and are kept here as a table.

use crate::math::{lerp, Vec3};

/// Which light the frames draw (`docs/spec/RENDER-02-LIGHTING.md`): `Classic`, the calibrated
/// light of RENDER-01-05..07, or `Modern`, this lane's review prototype — the sun and the moon
/// measurably brighter, a physical dynamic-light pass and one cheap bounce term. The renderer
/// talks to neither mixing: one process draws one mode, read once from
/// `OPENFORCE_LIGHTING` (`new`/`modern` picks Modern; any other value, or none, draws Classic,
/// so every existing capture and test sees the calibrated light).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightingMode {
    Classic,
    Modern,
    /// The original's own light (lane classic-r39, C10, `docs/spec/RENDER-08-CLASSIC.md`): the
    /// Classic tables with only the engine's rules - the objects' `MODULATE2X` stage, no cast
    /// shadow on objects, no night dimmer, no cloud shade, no metal highlight. Chosen by the
    /// options' `Graphic.ClassicLighting` ([`crate::classic`]), whatever `OPENFORCE_LIGHTING` says.
    Original,
}

/// The mode of the light: [`LightingMode::Original`] while the Classic graphics switch asks for
/// the original light, else the one read once from `OPENFORCE_LIGHTING`.
pub fn lighting_mode() -> LightingMode {
    if crate::classic::classic().light {
        return LightingMode::Original;
    }
    // The settings' lighting level (`quality::set_light_override`) stands over the environment.
    match crate::quality::light_override() {
        Some(true) => LightingMode::Modern,
        Some(false) => LightingMode::Classic,
        None => mode_value().2,
    }
}

fn mode_value() -> (bool, bool, LightingMode) {
    static MODE: std::sync::OnceLock<(bool, bool, LightingMode)> = std::sync::OnceLock::new();
    *MODE.get_or_init(read_mode)
}

fn read_mode() -> (bool, bool, LightingMode) {
    let value = std::env::var("OPENFORCE_LIGHTING")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let modern = value == "new" || value == "modern";
    // The hemisphere bounce is part of the Modern light; `OPENFORCE_BOUNCE=0` turns it off (the
    // cost rig's A/B: the light pass's share of a frame with and without the one extra term).
    let bounce = modern && std::env::var("OPENFORCE_BOUNCE").ok().as_deref() != Some("0");
    (
        bounce,
        modern,
        if modern {
            LightingMode::Modern
        } else {
            LightingMode::Classic
        },
    )
}

/// Whether the frames draw the Modern light's bounce term (`OPENFORCE_BOUNCE`).
pub fn bounce_enabled() -> bool {
    // The bounce is part of the Modern light; `OPENFORCE_BOUNCE=0` turns it off.
    static BOUNCE_ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let allowed =
        *BOUNCE_ENV.get_or_init(|| std::env::var("OPENFORCE_BOUNCE").ok().as_deref() != Some("0"));
    allowed && lighting_mode() == LightingMode::Modern
}

/// The Modern light of a cloud-shadowed day: how much stronger the sun's directed light and the
/// landscape's sun colour are than the calibrated build's (**ours, draft**, RENDER-02; the
/// owner's finding is that the shipped light reads dim when the sun is up). Applied to the
/// evening keys too (170 and 180, the dusk): the fire and lantern views are the lights' own.
///
/// Round 35 (`RENDER-02-09`): raised 1.35 -> 1.6 on the owner's finding that the sun must be the
/// **main** light with clear, defined ground shadows; the higher gain lifts the lit ground well
/// clear of the shade, so a cast shadow reads as a shadow instead of a faint mottling.
///
/// Round 36 (`RENDER-02-10`): raised 1.6 -> 2.4 — the owner's "the Modern light is still too
/// dark": the sun's own contribution is the lever, and the gain rides the *directed* and
/// landscape *sun* colours only (the ambient/sky plane is untouched, so the shade stays deep).
///
/// Round 37: 2.4 -> 2.0, owner-set.
pub const MODERN_SUN_GAIN: f32 = 2.0;
/// The Modern night's own headroom for the **moon**: how much stronger the moon's directed light
/// and landscape sun colour are than the calibrated tables (**ours, round 36**, `RENDER-02-10`).
/// The tables' night keys are the moonlight; the round-35 record boosted only the day (the
/// `sun_boost` was gated on `!night`), so the moon cast almost no directional light and the night
/// read as flat fill. The boost is scaled in with the night gain (1 at the dusk/dawn ramp keys,
/// the full gain deep in the night), so the ramp keeps the calibrated light and the deep night
/// gets a real moon. The ambient and the sky plane stay the tables' own — the moon lights the
/// *lit* faces, the shade stays dark. Round 37: 2.6 -> 2.0, owner-set.
pub const MODERN_MOON_GAIN: f32 = 2.0;
/// The Modern night: how much of the tables' light the moonlit ground keeps (**ours, draft**):
/// the classic night (`NIGHT_GAIN` 0.35) leaves the monument's valley a black plate; 0.5 gives
/// the meadow its shape back while keeping every colour ratio of the tables' moonlight keys.
///
/// Round 35 (`RENDER-02-09`): lowered 0.55 -> 0.5 — the owner's "most light sources are too
/// lush"; the moon keeps its colour ratios but stops washing the night into a soft dusk.
pub const MODERN_NIGHT_GAIN: f32 = 0.5;
/// How strongly the Modern light's one bounce term lights a downward face with the ground's
/// colour (the figure's underside at noon, the crag overhang under a full sun): a hemisphere
/// fill whose colour is the light map's own sun/sky mix times a ground albedo, drawn with the
/// measure in [`SceneLight::bounce_light`].
///
/// Round 35 (`RENDER-02-09`): lowered 0.45 -> 0.3 — with the stronger sun the old fill flattened
/// the shade side of everything and read as a second, soft light.
pub const MODERN_BOUNCE: f32 = 0.3;
/// The ground's mean albedo the bounce assumes (measured on the Greyfell meadow captures: a
/// grass texel at noon returns about a third of the light that falls on it).
pub const GROUND_ALBEDO: f32 = 0.35;
/// The Modern light's tone exponent (Classic uses the engine's [`GAMMA`]-like 2.2: its light
/// factors are colours in the engine's gamma space; Modern's sun sum is linear-ish, and 1.35
/// keeps the shade/mid-tone relationships while the overbright headroom does the brightening).
pub const MODERN_EXPONENT: f32 = 1.35;
/// How far past the neutral doubling the Modern sun may drive an object light before it caps
/// (the Classic path caps at 1 — the engine's saturate — and carries the calibrated [`gain`]).
///
/// Round 35 (`RENDER-02-09`): raised 1.8 -> 2.0 so the sunlit faces of figures and objects sit
/// clearly above the shade under the stronger sun.
///
/// Round 36 (`RENDER-02-10`): raised 2.0 -> 2.7 with [`MODERN_SUN_GAIN`] — the object light's own
/// headroom; the lit faces climb while the ambient-only shade is unchanged.
pub const MODERN_OBJECT_CAP: f32 = 2.7;
/// How far the Modern sun may drive the landscape's doubling stage before it caps (the Classic
/// stage saturates at 1, the calibrated MODULATE2X).
///
/// Round 35 (`RENDER-02-09`): raised 1.35 -> 1.5 — the owner's finding that the revision that
/// "cast clear shadows on brighter ground" was lost; the brighter cap restores the sunlit
/// ground's headroom while the doubling still cannot blow the texture to white.
///
/// Round 36 (`RENDER-02-10`): raised 1.5 -> 1.9 with [`MODERN_SUN_GAIN`] — the sunlit ground's
/// cap. The `pow` tone turns the cap into the ground's own brightness (`pow(1.9, 1.35)` = 2.4x
/// the texture against the round-35 `pow(1.5, 1.35)` = 1.73x); the sky plane (the shade) is
/// untouched, so a cast shadow's ground stays where it was.
///
/// Round 38 (`light-r38`, C2): 1.9 -> 2.0, the engine's own stage range ([`MAP_STAGE_RANGE`]):
/// the doubling multiplies ground and light and saturates only the result, so the stage never
/// capped below 2 in the original either.
pub const MODERN_MAP_CAP: f32 = 2.0;
/// The landscape's doubling stage (RENDER-02-11, C2): the terrain shader doubles *ground times
/// light* (`mul_x2 r0.xyz, r0, t0` at exe 0x7F45A8; the multi-pass path's `MODULATE2X`
/// blend) and saturates only the drawn pixel, so a light-map texel of 1 shows the ground at
/// twice its texture, per channel clipped at white. RENDER-01-06's "saturates at 1" read the
/// stage as clamping the light before the texture; the shader bytecode says otherwise.
pub const MAP_STAGE_RANGE: f32 = 2.0;
/// The shadow a cast shadow takes off the sun in the Modern light (the Classic path keeps the
/// calibrated [`SHADOW_STRENGTH`]): a deeper shade so a ground shadow is a defined shape, not a
/// tint (`RENDER-02-09`, the owner's round-35 "sunlight barely casts shadows"; owner 2026-11-27:
/// a bit deeper again).
pub const MODERN_SHADOW_STRENGTH: f32 = 0.96;
/// How far the Modern light extends a spell's or fire's light over the reach its effect data
/// carries (`RENDER-01-18`'s reach; the long-term home for this is the effect data's reach, not
/// a shader scale).
///
/// Round 35 (`RENDER-02-09`): lowered 1.45 -> 1.15 on the owner's "most light sources are too
/// lush" — the pools reached past the thing that lit them and flooded the ground.
pub const MODERN_LIGHT_REACH: f32 = 1.15;
/// How much brighter the Modern light burns a spell's or fire's point light than the effect
/// data's own brightness (`RENDER-01-18`).
///
/// Round 35 (`RENDER-02-09`): lowered 2.2 -> 1.3 — the owner's "spell light on impact and after
/// is far too strong"; the data's own colour and reach now carry the pool with only a mild
/// modern lift.
pub const MODERN_LIGHT_BRIGHT: f32 = 1.3;
/// The night emission of the dynamic sources (**ours, round 33**: at night the global light is
/// gone and the shipped lamps, gate torches and monument fires carry the view). Applied to the
/// light list's colours in the frame uniform, so every consumer (the shader's light pass) sees
/// it.
///
/// Round 35 (`RENDER-02-09`): lowered 1.9 -> 1.2 — 1.9 saturated every pool and made the night's
/// fires the brightest thing on screen (the owner's "too lush").
pub const NIGHT_EMISSION: f32 = 1.2;

/// [`NIGHT_EMISSION`] in effect (`OPENFORCE_NIGHT_EMISSION` overrides it: the measured pair's
/// rig runs the same build at 1.0 and at the knob). Read once.
pub fn night_emission() -> f32 {
    static VALUE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *VALUE.get_or_init(|| {
        std::env::var("OPENFORCE_NIGHT_EMISSION")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(sf_config::f32(sf_config::light::NIGHT_EMISSION))
    })
}

/// The day as the atmosphere sees it: 0 = sunrise, 0.5 = sunset, 1 = the next sunrise.
///
/// `day` is the fraction of the day since midnight (`sf_game::daytime::day_fraction / 65_536`).
/// The atmosphere's day lasts [`DAY_HOURS`] hours centred on noon and maps onto `[0, 0.5)`; the
/// night maps onto `[0.5, 1)`. The result is then half eased (a cosine ramp) and half linear
/// ([`LINEARITY`]) (0x00878FF0; the day length byte 16 and linearity 0.5 are the constructor's
/// 0x008775B0 and `Atmosphere:SetLinearity(0.5)`).
pub fn atmosphere_fraction(day: f32) -> f32 {
    let day = if day.is_finite() {
        day.rem_euclid(1.0)
    } else {
        0.0
    };
    let hours = day * 24.0;
    let rise = 12.0 - DAY_HOURS / 2.0;
    let set = 12.0 + DAY_HOURS / 2.0;
    let linear = if hours < rise {
        hours * 0.25 / rise + 0.75
    } else if hours > set {
        (hours - set) * 0.25 / (24.0 - set) + 0.5
    } else {
        (hours - rise) / (DAY_HOURS * 2.0)
    };
    let ramp = (linear * std::f32::consts::TAU).cos() * 0.25;
    let eased = if linear >= 0.5 {
        ramp + 0.75
    } else {
        0.25 - ramp
    };
    (1.0 - LINEARITY) * eased + LINEARITY * linear
}

/// Hours of the atmosphere's day (0x008775B0, byte +0x1C).
pub const DAY_HOURS: f32 = 16.0;
/// The share of the linear ramp in the sun's motion (`Atmosphere:SetLinearity(0.5)`).
pub const LINEARITY: f32 = 0.5;

/// The sun's (or the moon's) elevation in radians for an atmosphere fraction: day and night each
/// sweep the light from one horizon (`0`) over the top (`pi/2`) to the other (`pi`) (0x008787D0
/// -> 0x008913F0, which scale by 3.141).
pub fn sun_elevation(fraction: f32) -> f32 {
    let f = fraction.rem_euclid(1.0);
    let half = if f > 0.5 { f - 0.5 } else { f };
    half * 2.0 * ENGINE_PI
}

/// The engine's own, truncated pi in the sun's angle (0x008787D0, 0x008913F0 multiply by 3.141).
#[allow(clippy::approx_constant)]
const ENGINE_PI: f32 = 3.141;

/// One weather key: the values `AtmoSet` applies at an atmosphere angle (degrees).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeatherKey {
    pub angle: f32,
    /// `brightness` -> `Lightmap:Brightness`.
    pub brightness: f32,
    /// `bump` -> `Lightmap:BumpContrast`.
    pub bump: [f32; 2],
    /// `blur` -> `Lightmap:ShadowBlur`, the shadow edge in cells.
    pub blur: f32,
    /// `ratio` -> `Lightmap:SunSkyRatio`.
    pub ratio: f32,
    /// `mapsun`, `mapsky`: the landscape's sun and sky colours.
    pub map_sun: [f32; 3],
    pub map_sky: [f32; 3],
    /// `ambient`, `directed`: the objects' light colours.
    pub ambient: [f32; 3],
    pub directed: [f32; 3],
    /// `fogcolor`.
    pub fog: [f32; 3],
}

const fn key(
    angle: f32,
    brightness: f32,
    bump: [f32; 2],
    blur: f32,
    ratio: f32,
    colours: [[f32; 3]; 5],
) -> WeatherKey {
    WeatherKey {
        angle,
        brightness,
        bump,
        blur,
        ratio,
        map_sun: colours[0],
        map_sky: colours[1],
        ambient: colours[2],
        directed: colours[3],
        fog: colours[4],
    }
}

/// Weather 0 ("Clear", `script/Weather0.lua`), one key per angle (keys listing two angles are
/// repeated), colours as the script's bytes.
pub const WEATHER_CLEAR: [WeatherKey; 10] = [
    key(
        0.0,
        2.0,
        [-0.001, 1.0],
        5.0,
        -0.05,
        [
            [150.0, 150.0, 225.0],
            [90.0, 90.0, 90.0],
            [130.0, 130.0, 130.0],
            [20.0, 20.0, 0.0],
            [150.0, 150.0, 150.0],
        ],
    ),
    key(
        10.0,
        1.5,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [255.0, 255.0, 180.0],
            [90.0, 90.0, 90.0],
            [120.0, 120.0, 120.0],
            [255.0, 255.0, 180.0],
            [150.0, 150.0, 150.0],
        ],
    ),
    key(
        45.0,
        1.5,
        [-0.3, 0.4],
        2.0,
        -1.0,
        [
            [255.0, 255.0, 220.0],
            [130.0, 130.0, 190.0],
            [130.0, 130.0, 190.0],
            [255.0, 255.0, 150.0],
            [210.0, 220.0, 255.0],
        ],
    ),
    key(
        90.0,
        1.5,
        [-0.05, 0.1],
        1.0,
        -1.0,
        [
            [255.0, 255.0, 255.0],
            [150.0, 150.0, 250.0],
            [150.0, 150.0, 190.0],
            [255.0, 255.0, 190.0],
            [210.0, 220.0, 255.0],
        ],
    ),
    key(
        145.0,
        1.5,
        [-0.3, 0.4],
        2.0,
        -1.0,
        [
            [255.0, 255.0, 220.0],
            [130.0, 130.0, 190.0],
            [130.0, 130.0, 190.0],
            [255.0, 255.0, 150.0],
            [210.0, 220.0, 255.0],
        ],
    ),
    key(
        170.0,
        1.5,
        [-2.0, 0.5],
        5.0,
        -1.0,
        [
            [255.0, 150.0, 100.0],
            [90.0, 90.0, 150.0],
            [120.0, 120.0, 200.0],
            [255.0, 100.0, 0.0],
            [150.0, 81.0, 40.0],
        ],
    ),
    key(
        180.0,
        2.0,
        [0.0, 1.0],
        5.0,
        -0.2,
        [
            [250.0, 100.0, 100.0],
            [80.0, 80.0, 80.0],
            [130.0, 130.0, 130.0],
            [60.0, 10.0, 10.0],
            [80.0, 20.0, 0.0],
        ],
    ),
    key(
        190.0,
        2.0,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [95.0, 95.0, 255.0],
            [60.0, 60.0, 100.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [15.0, 47.0, 72.0],
        ],
    ),
    key(
        270.0,
        2.0,
        [-0.01, 0.2],
        1.0,
        -0.9,
        [
            [100.0, 100.0, 255.0],
            [10.0, 10.0, 200.0],
            [120.0, 120.0, 255.0],
            [120.0, 120.0, 255.0],
            [15.0, 47.0, 72.0],
        ],
    ),
    key(
        350.0,
        2.0,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [95.0, 95.0, 255.0],
            [60.0, 60.0, 100.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [15.0, 47.0, 72.0],
        ],
    ),
];

/// One weather key's sky and fog (`script/Weather0.lua`, the same angles as [`WEATHER_CLEAR`]):
/// what `AtmoSet` hands to `Sky:SetColor`, `Render:SetFogDensity` and `Sky:SetFog`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyKey {
    pub angle: f32,
    /// `skysun`, `skymoon`: the dome's brightest point (towards the sun) and its darkest,
    /// diametrically opposite (the script's comment), bytes.
    pub sky_sun: [f32; 3],
    pub sky_moon: [f32; 3],
    /// `fog`: the fog curve `(a, b, c, d, e)` (RENDER-01-10).
    pub fog_curve: [f32; 5],
    /// `skyfog`: the horizon fog's height and density.
    pub sky_fog: [f32; 2],
    /// `sun`: the sun's colour (bytes) and its alpha.
    pub sun: [f32; 4],
    /// `star`: the stars' alpha (`AtmoDefaults` leaves 255 when a key does not say).
    pub star: f32,
    /// `layersun`, `layermoon`: the cloud layer's colour towards the sun and away from it (the
    /// script: "Farbe der Wolkendecke vor der Sonne / vor dem Mond", `Sky:SetColor(kDrwSkyLayer,
    /// Specular / Diffuse)`), bytes.
    pub layer_sun: [f32; 3],
    pub layer_moon: [f32; 3],
    /// `oceanfog`: the sea's own fog reach, world units (`Ocean:SetFog`'s pair with the
    /// weather's `oceanfog` value; the land's curve fogs at its own end — the sea keeps its
    /// own). The clear tables' 3000, the cloudy 600 and the storm's 300 close the sea in long
    /// before the land does.
    pub oceanfog: f32,
}

#[allow(clippy::too_many_arguments)]
const fn sky_key(
    angle: f32,
    sky_sun: [f32; 3],
    sky_moon: [f32; 3],
    fog_curve: [f32; 5],
    sky_fog: [f32; 2],
    sun: [f32; 4],
    star: f32,
    layer_sun: [f32; 3],
    layer_moon: [f32; 3],
) -> SkyKey {
    // The clear weather's own `oceanfog` (`script/Weather0.lua`: 3000 in every key).
    sky_key_fog(
        angle, sky_sun, sky_moon, fog_curve, sky_fog, sun, star, layer_sun, layer_moon, 3000.0,
    )
}

#[allow(clippy::too_many_arguments)]
const fn sky_key_fog(
    angle: f32,
    sky_sun: [f32; 3],
    sky_moon: [f32; 3],
    fog_curve: [f32; 5],
    sky_fog: [f32; 2],
    sun: [f32; 4],
    star: f32,
    layer_sun: [f32; 3],
    layer_moon: [f32; 3],
    oceanfog: f32,
) -> SkyKey {
    SkyKey {
        angle,
        sky_sun,
        sky_moon,
        fog_curve,
        sky_fog,
        sun,
        star,
        layer_sun,
        layer_moon,
        oceanfog,
    }
}

/// Weather 0's sky and fog per key (`script/Weather0.lua`).
pub const SKY_CLEAR: [SkyKey; 10] = [
    sky_key(
        0.0,
        [160.0, 180.0, 255.0],
        [0.0, 0.0, 0.0],
        [30.0, 100.0, 0.6, 350.0, 0.1],
        [4000.0, 1.0],
        [254.0, 216.0, 160.0, 80.0],
        255.0,
        [237.0, 197.0, 145.0],
        [64.0, 64.0, 64.0],
    ),
    sky_key(
        10.0,
        [160.0, 180.0, 255.0],
        [40.0, 46.0, 80.0],
        [30.0, 100.0, 0.6, 350.0, 0.1],
        [4000.0, 1.0],
        [254.0, 216.0, 160.0, 80.0],
        0.0,
        [237.0, 197.0, 145.0],
        [150.0, 150.0, 150.0],
    ),
    sky_key(
        45.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [30.0, 100.0, 0.8, 350.0, 0.3],
        [3000.0, 1.2],
        [255.0, 255.0, 255.0, 255.0],
        0.0,
        [255.0, 255.0, 255.0],
        [185.0, 185.0, 185.0],
    ),
    sky_key(
        90.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [30.0, 200.0, 0.8, 350.0, 0.1],
        [3000.0, 1.2],
        [255.0, 255.0, 255.0, 255.0],
        0.0,
        [255.0, 255.0, 255.0],
        [220.0, 220.0, 220.0],
    ),
    sky_key(
        145.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [30.0, 100.0, 0.8, 350.0, 0.3],
        [3000.0, 1.2],
        [255.0, 255.0, 255.0, 255.0],
        0.0,
        [255.0, 255.0, 255.0],
        [185.0, 185.0, 185.0],
    ),
    sky_key(
        170.0,
        [60.0, 100.0, 150.0],
        [50.0, 60.0, 80.0],
        [30.0, 100.0, 0.8, 350.0, 0.3],
        [4000.0, 1.0],
        [255.0, 180.0, 80.0, 150.0],
        50.0,
        [220.0, 80.0, 60.0],
        [200.0, 200.0, 200.0],
    ),
    sky_key(
        180.0,
        [60.0, 80.0, 120.0],
        [0.0, 0.0, 0.0],
        [30.0, 100.0, 0.8, 350.0, 0.1],
        [3000.0, 1.0],
        [255.0, 0.0, 0.0, 50.0],
        255.0,
        [230.0, 50.0, 0.0],
        [20.0, 20.0, 40.0],
    ),
    sky_key(
        190.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 100.0, 0.6, 350.0, 0.1],
        [3000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [30.0, 40.0, 50.0],
        [70.0, 70.0, 70.0],
    ),
    sky_key(
        270.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 100.0, 0.6, 350.0, 0.1],
        [3000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [30.0, 40.0, 50.0],
        [20.0, 20.0, 40.0],
    ),
    sky_key(
        350.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 100.0, 0.6, 350.0, 0.1],
        [3000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [30.0, 40.0, 50.0],
        [70.0, 70.0, 70.0],
    ),
];

/// Weather 1 ("Cloudy", `script/Weather1.lua`): the shipped overcast — the sky stays
/// blue-grey (`skysun (150, 200, 255)`), the land's fog closes at 200 (`fog (30, 80, 0.6,
/// 200, 0.1)`) and the sea's own reach at 600 (`oceanfog`). The light's keys the day mixes
/// exactly as weather 0's; the orchestrator's Overcast and Rain draw these.
pub const WEATHER_CLOUDY: [WeatherKey; 10] = [
    key(
        0.0,
        2.0,
        [-0.001, 1.0],
        5.0,
        -0.05,
        [
            [150.0, 150.0, 225.0],
            [90.0, 90.0, 90.0],
            [130.0, 130.0, 130.0],
            [20.0, 20.0, 0.0],
            [120.0, 120.0, 120.0],
        ],
    ),
    key(
        10.0,
        1.5,
        [-2.0, 0.5],
        5.0,
        -0.5,
        [
            [255.0, 255.0, 180.0],
            [90.0, 90.0, 90.0],
            [130.0, 130.0, 130.0],
            [255.0, 255.0, 180.0],
            [120.0, 120.0, 120.0],
        ],
    ),
    key(
        45.0,
        1.5,
        [-0.3, 0.4],
        2.0,
        -0.8,
        [
            [255.0, 255.0, 220.0],
            [130.0, 130.0, 190.0],
            [130.0, 130.0, 190.0],
            [200.0, 200.0, 150.0],
            [210.0, 220.0, 255.0],
        ],
    ),
    key(
        90.0,
        1.5,
        [-0.01, 0.2],
        1.0,
        -0.8,
        [
            [255.0, 255.0, 255.0],
            [130.0, 130.0, 190.0],
            [140.0, 140.0, 160.0],
            [200.0, 200.0, 190.0],
            [210.0, 220.0, 255.0],
        ],
    ),
    key(
        145.0,
        1.5,
        [-0.3, 0.4],
        2.0,
        -0.8,
        [
            [255.0, 255.0, 220.0],
            [130.0, 130.0, 190.0],
            [130.0, 130.0, 190.0],
            [200.0, 200.0, 150.0],
            [210.0, 220.0, 255.0],
        ],
    ),
    key(
        170.0,
        1.5,
        [-2.0, 0.5],
        5.0,
        -0.7,
        [
            [255.0, 150.0, 100.0],
            [80.0, 70.0, 120.0],
            [120.0, 120.0, 200.0],
            [255.0, 100.0, 0.0],
            [150.0, 81.0, 40.0],
        ],
    ),
    key(
        180.0,
        2.0,
        [0.0, 1.0],
        5.0,
        -0.2,
        [
            [250.0, 100.0, 100.0],
            [80.0, 80.0, 80.0],
            [130.0, 130.0, 130.0],
            [60.0, 10.0, 10.0],
            [50.0, 30.0, 0.0],
        ],
    ),
    key(
        190.0,
        2.0,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [95.0, 95.0, 255.0],
            [60.0, 60.0, 100.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [15.0, 47.0, 72.0],
        ],
    ),
    key(
        270.0,
        2.0,
        [-0.01, 0.2],
        1.0,
        -0.9,
        [
            [100.0, 100.0, 255.0],
            [10.0, 10.0, 200.0],
            [120.0, 120.0, 120.0],
            [80.0, 80.0, 80.0],
            [20.0, 20.0, 50.0],
        ],
    ),
    key(
        350.0,
        2.0,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [95.0, 95.0, 255.0],
            [60.0, 60.0, 100.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [15.0, 47.0, 72.0],
        ],
    ),
];

/// Weather 1's sky and fog (`script/Weather1.lua`), `oceanfog` 600 in every key.
pub const SKY_CLOUDY: [SkyKey; 10] = [
    sky_key_fog(
        0.0,
        [160.0, 180.0, 255.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.0],
        [254.0, 216.0, 160.0, 60.0],
        255.0,
        [237.0, 197.0, 145.0],
        [64.0, 64.0, 64.0],
        600.0,
    ),
    sky_key_fog(
        10.0,
        [160.0, 180.0, 255.0],
        [40.0, 46.0, 80.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.0],
        [254.0, 216.0, 160.0, 60.0],
        0.0,
        [237.0, 197.0, 145.0],
        [150.0, 150.0, 150.0],
        600.0,
    ),
    sky_key_fog(
        45.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.2],
        [255.0, 255.0, 255.0, 50.0],
        0.0,
        [255.0, 255.0, 255.0],
        [185.0, 185.0, 185.0],
        600.0,
    ),
    sky_key_fog(
        90.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.2],
        [255.0, 255.0, 255.0, 50.0],
        0.0,
        [255.0, 255.0, 255.0],
        [220.0, 220.0, 220.0],
        600.0,
    ),
    sky_key_fog(
        145.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.2],
        [255.0, 255.0, 255.0, 50.0],
        0.0,
        [255.0, 255.0, 255.0],
        [185.0, 185.0, 185.0],
        600.0,
    ),
    sky_key_fog(
        170.0,
        [60.0, 100.0, 150.0],
        [50.0, 60.0, 80.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [4000.0, 1.0],
        [255.0, 180.0, 80.0, 100.0],
        50.0,
        [220.0, 80.0, 60.0],
        [200.0, 200.0, 200.0],
        600.0,
    ),
    sky_key_fog(
        180.0,
        [60.0, 100.0, 120.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.0],
        [255.0, 0.0, 0.0, 40.0],
        255.0,
        [150.0, 30.0, 0.0],
        [150.0, 150.0, 150.0],
        600.0,
    ),
    sky_key_fog(
        190.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [0.0, 0.0, 0.0],
        [90.0, 90.0, 90.0],
        600.0,
    ),
    sky_key_fog(
        270.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [0.0, 0.0, 20.0],
        [100.0, 100.0, 100.0],
        600.0,
    ),
    sky_key_fog(
        350.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [0.0, 0.0, 0.0],
        [90.0, 90.0, 90.0],
        600.0,
    ),
];

/// Weather 2 ("Storm", `script/Weather2.lua`): the shipped storm — a grey dome
/// (`skysun (230, 230, 230)` at noon), grey landscape (`mapsky (130, 130, 130)`), the land's
/// fog at the cloudy curve and the sea's reach at 300 (`oceanfog`). The orchestrator's Storm
/// draws these.
pub const WEATHER_STORM: [WeatherKey; 10] = [
    key(
        0.0,
        2.0,
        [-0.001, 1.0],
        5.0,
        -0.05,
        [
            [150.0, 150.0, 225.0],
            [90.0, 90.0, 90.0],
            [100.0, 100.0, 100.0],
            [20.0, 20.0, 0.0],
            [100.0, 100.0, 100.0],
        ],
    ),
    key(
        10.0,
        1.5,
        [-2.0, 0.5],
        5.0,
        -0.1,
        [
            [255.0, 255.0, 180.0],
            [90.0, 90.0, 90.0],
            [100.0, 100.0, 100.0],
            [90.0, 90.0, 80.0],
            [60.0, 80.0, 60.0],
        ],
    ),
    key(
        45.0,
        1.5,
        [-0.3, 0.4],
        2.0,
        -0.5,
        [
            [230.0, 230.0, 230.0],
            [130.0, 130.0, 130.0],
            [130.0, 130.0, 130.0],
            [130.0, 130.0, 130.0],
            [80.0, 80.0, 100.0],
        ],
    ),
    key(
        90.0,
        1.5,
        [-0.01, 0.2],
        1.0,
        -0.5,
        [
            [255.0, 255.0, 255.0],
            [130.0, 130.0, 130.0],
            [140.0, 140.0, 140.0],
            [140.0, 140.0, 140.0],
            [80.0, 80.0, 100.0],
        ],
    ),
    key(
        145.0,
        1.5,
        [-0.3, 0.4],
        2.0,
        -0.5,
        [
            [230.0, 230.0, 230.0],
            [130.0, 130.0, 130.0],
            [130.0, 130.0, 130.0],
            [130.0, 130.0, 130.0],
            [80.0, 80.0, 100.0],
        ],
    ),
    key(
        170.0,
        1.5,
        [-2.0, 0.5],
        5.0,
        -0.3,
        [
            [200.0, 150.0, 100.0],
            [90.0, 90.0, 90.0],
            [120.0, 120.0, 200.0],
            [255.0, 100.0, 0.0],
            [100.0, 80.0, 100.0],
        ],
    ),
    key(
        180.0,
        2.0,
        [0.0, 1.0],
        5.0,
        -0.2,
        [
            [250.0, 100.0, 100.0],
            [80.0, 80.0, 80.0],
            [130.0, 130.0, 130.0],
            [60.0, 10.0, 10.0],
            [80.0, 60.0, 60.0],
        ],
    ),
    key(
        190.0,
        2.0,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [95.0, 95.0, 255.0],
            [60.0, 60.0, 100.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [0.0, 0.0, 0.0],
        ],
    ),
    key(
        270.0,
        2.0,
        [-0.01, 0.2],
        1.0,
        -0.9,
        [
            [100.0, 100.0, 255.0],
            [10.0, 10.0, 200.0],
            [60.0, 60.0, 60.0],
            [40.0, 40.0, 40.0],
            [0.0, 0.0, 0.0],
        ],
    ),
    key(
        350.0,
        2.0,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [95.0, 95.0, 255.0],
            [60.0, 60.0, 100.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [0.0, 0.0, 0.0],
        ],
    ),
];

/// Weather 2's sky and fog (`script/Weather2.lua`), `oceanfog` 300 in every key.
pub const SKY_STORM: [SkyKey; 10] = [
    sky_key_fog(
        0.0,
        [100.0, 100.0, 50.0],
        [50.0, 50.0, 50.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [2000.0, 1.3],
        [254.0, 216.0, 160.0, 30.0],
        20.0,
        [237.0, 197.0, 145.0],
        [64.0, 64.0, 64.0],
        300.0,
    ),
    sky_key_fog(
        10.0,
        [150.0, 150.0, 150.0],
        [40.0, 46.0, 80.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [4000.0, 1.3],
        [120.0, 120.0, 120.0, 30.0],
        0.0,
        [237.0, 197.0, 145.0],
        [150.0, 150.0, 150.0],
        300.0,
    ),
    sky_key_fog(
        45.0,
        [200.0, 200.0, 200.0],
        [50.0, 50.0, 50.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.2],
        [255.0, 255.0, 255.0, 30.0],
        0.0,
        [255.0, 255.0, 255.0],
        [185.0, 185.0, 185.0],
        300.0,
    ),
    sky_key_fog(
        90.0,
        [230.0, 230.0, 230.0],
        [31.0, 70.0, 179.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.2],
        [255.0, 255.0, 255.0, 30.0],
        0.0,
        [255.0, 255.0, 255.0],
        [220.0, 220.0, 220.0],
        300.0,
    ),
    sky_key_fog(
        145.0,
        [200.0, 200.0, 200.0],
        [50.0, 50.0, 50.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.2],
        [255.0, 255.0, 255.0, 30.0],
        0.0,
        [255.0, 255.0, 255.0],
        [185.0, 185.0, 185.0],
        300.0,
    ),
    sky_key_fog(
        170.0,
        [80.0, 80.0, 80.0],
        [50.0, 60.0, 80.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [4000.0, 1.0],
        [160.0, 100.0, 100.0, 30.0],
        0.0,
        [220.0, 80.0, 60.0],
        [200.0, 200.0, 200.0],
        300.0,
    ),
    sky_key_fog(
        180.0,
        [60.0, 60.0, 60.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.3],
        [150.0, 0.0, 0.0, 20.0],
        50.0,
        [150.0, 30.0, 0.0],
        [150.0, 150.0, 150.0],
        300.0,
    ),
    sky_key_fog(
        190.0,
        [40.0, 40.0, 40.0],
        [80.0, 80.0, 80.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        100.0,
        [0.0, 0.0, 0.0],
        [90.0, 90.0, 90.0],
        300.0,
    ),
    sky_key_fog(
        270.0,
        [40.0, 40.0, 40.0],
        [100.0, 100.0, 100.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        50.0,
        [0.0, 0.0, 20.0],
        [100.0, 100.0, 100.0],
        300.0,
    ),
    sky_key_fog(
        350.0,
        [40.0, 40.0, 40.0],
        [80.0, 80.0, 80.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [3000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        100.0,
        [0.0, 0.0, 0.0],
        [90.0, 90.0, 90.0],
        300.0,
    ),
];

/// Weather 3 ("Lavafog", `script/Weather3.lua`): the lava maps' own weather — an orange fog
/// (`fogcolor (201, 90, 0)`), the land's reach at 250 (`fog (30, 80, 0.5, 250, 0.25)`), the
/// sea unchanged (3000). The orchestrator's Fog on a Hot climate draws these.
pub const WEATHER_LAVAFOG: [WeatherKey; 10] = [
    key(
        0.0,
        2.0,
        [-0.001, 1.0],
        5.0,
        -0.05,
        [
            [150.0, 150.0, 225.0],
            [90.0, 90.0, 90.0],
            [130.0, 130.0, 130.0],
            [20.0, 20.0, 0.0],
            [100.0, 30.0, 0.0],
        ],
    ),
    key(
        10.0,
        1.5,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [255.0, 255.0, 180.0],
            [90.0, 90.0, 90.0],
            [120.0, 120.0, 120.0],
            [255.0, 255.0, 180.0],
            [201.0, 90.0, 0.0],
        ],
    ),
    key(
        45.0,
        1.5,
        [-0.3, 0.4],
        2.0,
        -1.0,
        [
            [255.0, 255.0, 220.0],
            [130.0, 130.0, 190.0],
            [130.0, 130.0, 190.0],
            [255.0, 255.0, 150.0],
            [201.0, 90.0, 0.0],
        ],
    ),
    key(
        90.0,
        1.5,
        [-0.05, 0.1],
        1.0,
        -1.0,
        [
            [255.0, 255.0, 255.0],
            [150.0, 150.0, 250.0],
            [150.0, 150.0, 190.0],
            [255.0, 255.0, 190.0],
            [201.0, 90.0, 0.0],
        ],
    ),
    key(
        145.0,
        1.5,
        [-0.3, 0.4],
        2.0,
        -1.0,
        [
            [255.0, 255.0, 220.0],
            [130.0, 130.0, 190.0],
            [130.0, 130.0, 190.0],
            [255.0, 255.0, 150.0],
            [201.0, 90.0, 0.0],
        ],
    ),
    key(
        170.0,
        1.5,
        [-2.0, 0.5],
        5.0,
        -1.0,
        [
            [255.0, 150.0, 100.0],
            [90.0, 90.0, 150.0],
            [120.0, 120.0, 200.0],
            [255.0, 100.0, 0.0],
            [201.0, 90.0, 0.0],
        ],
    ),
    key(
        180.0,
        2.0,
        [0.0, 1.0],
        5.0,
        -0.2,
        [
            [250.0, 100.0, 100.0],
            [80.0, 80.0, 80.0],
            [130.0, 130.0, 130.0],
            [60.0, 10.0, 10.0],
            [140.0, 50.0, 0.0],
        ],
    ),
    key(
        190.0,
        2.0,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [85.0, 85.0, 250.0],
            [60.0, 60.0, 60.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [100.0, 30.0, 0.0],
        ],
    ),
    key(
        270.0,
        2.0,
        [-0.01, 0.2],
        1.0,
        -0.9,
        [
            [100.0, 100.0, 255.0],
            [10.0, 10.0, 200.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [100.0, 30.0, 0.0],
        ],
    ),
    key(
        350.0,
        2.0,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [85.0, 85.0, 250.0],
            [60.0, 60.0, 60.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [100.0, 30.0, 0.0],
        ],
    ),
];

/// Weather 3's sky and fog (`script/Weather3.lua`), `oceanfog` 3000 (the sea keeps its own).
pub const SKY_LAVAFOG: [SkyKey; 10] = [
    sky_key_fog(
        0.0,
        [160.0, 180.0, 255.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [4000.0, 1.0],
        [254.0, 216.0, 160.0, 80.0],
        255.0,
        [237.0, 197.0, 145.0],
        [64.0, 64.0, 64.0],
        3000.0,
    ),
    sky_key_fog(
        10.0,
        [160.0, 180.0, 255.0],
        [40.0, 46.0, 80.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [4000.0, 1.0],
        [254.0, 216.0, 160.0, 80.0],
        0.0,
        [237.0, 197.0, 145.0],
        [150.0, 150.0, 150.0],
        3000.0,
    ),
    sky_key_fog(
        45.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [20.0, 80.0, 0.5, 250.0, 0.25],
        [4000.0, 1.0],
        [255.0, 255.0, 255.0, 255.0],
        0.0,
        [255.0, 255.0, 255.0],
        [185.0, 185.0, 185.0],
        3000.0,
    ),
    sky_key_fog(
        90.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [10.0, 80.0, 0.5, 250.0, 0.25],
        [4000.0, 1.0],
        [255.0, 255.0, 255.0, 255.0],
        0.0,
        [255.0, 255.0, 255.0],
        [220.0, 220.0, 220.0],
        3000.0,
    ),
    sky_key_fog(
        145.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [20.0, 80.0, 0.5, 250.0, 0.25],
        [4000.0, 1.0],
        [255.0, 255.0, 255.0, 255.0],
        0.0,
        [255.0, 255.0, 255.0],
        [185.0, 185.0, 185.0],
        3000.0,
    ),
    sky_key_fog(
        170.0,
        [60.0, 100.0, 150.0],
        [50.0, 60.0, 80.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [4000.0, 1.0],
        [255.0, 180.0, 80.0, 150.0],
        50.0,
        [220.0, 80.0, 60.0],
        [200.0, 200.0, 200.0],
        3000.0,
    ),
    sky_key_fog(
        180.0,
        [60.0, 80.0, 120.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [4000.0, 1.0],
        [255.0, 0.0, 0.0, 50.0],
        255.0,
        [230.0, 50.0, 0.0],
        [20.0, 20.0, 40.0],
        3000.0,
    ),
    sky_key_fog(
        190.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [4000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [30.0, 40.0, 50.0],
        [70.0, 70.0, 70.0],
        3000.0,
    ),
    sky_key_fog(
        270.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.6, 200.0, 0.1],
        [4000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [30.0, 40.0, 50.0],
        [20.0, 20.0, 40.0],
        3000.0,
    ),
    sky_key_fog(
        350.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [4000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [30.0, 40.0, 50.0],
        [70.0, 70.0, 70.0],
        3000.0,
    ),
];

/// Weather 5 ("Desertfog", `script/Weather5.lua`): the desert maps' own weather — a sand fog
/// (`fogcolor (125, 100, 43)`), the land's reach at 250, the horizon haze far out
/// (`skyfog (12000, 1.0)`), the sea unchanged (3000). The orchestrator's Fog on an Arid
/// climate draws these.
pub const WEATHER_DESERTFOG: [WeatherKey; 10] = [
    key(
        0.0,
        2.0,
        [-0.001, 1.0],
        5.0,
        -0.05,
        [
            [150.0, 150.0, 225.0],
            [90.0, 90.0, 90.0],
            [130.0, 130.0, 130.0],
            [20.0, 20.0, 0.0],
            [70.0, 50.0, 20.0],
        ],
    ),
    key(
        10.0,
        1.5,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [255.0, 255.0, 180.0],
            [90.0, 90.0, 90.0],
            [120.0, 120.0, 120.0],
            [255.0, 255.0, 180.0],
            [125.0, 100.0, 43.0],
        ],
    ),
    key(
        45.0,
        1.5,
        [-0.3, 0.4],
        2.0,
        -1.0,
        [
            [255.0, 255.0, 220.0],
            [130.0, 130.0, 190.0],
            [130.0, 130.0, 190.0],
            [255.0, 255.0, 150.0],
            [125.0, 100.0, 43.0],
        ],
    ),
    key(
        90.0,
        1.5,
        [-0.05, 0.1],
        1.0,
        -1.0,
        [
            [255.0, 255.0, 255.0],
            [150.0, 150.0, 250.0],
            [150.0, 150.0, 190.0],
            [255.0, 255.0, 190.0],
            [125.0, 100.0, 43.0],
        ],
    ),
    key(
        145.0,
        1.5,
        [-0.3, 0.4],
        2.0,
        -1.0,
        [
            [255.0, 255.0, 220.0],
            [130.0, 130.0, 190.0],
            [130.0, 130.0, 190.0],
            [255.0, 255.0, 150.0],
            [125.0, 100.0, 43.0],
        ],
    ),
    key(
        170.0,
        1.5,
        [-2.0, 0.5],
        5.0,
        -1.0,
        [
            [255.0, 150.0, 100.0],
            [90.0, 90.0, 150.0],
            [120.0, 120.0, 200.0],
            [255.0, 100.0, 0.0],
            [125.0, 100.0, 43.0],
        ],
    ),
    key(
        180.0,
        2.0,
        [0.0, 1.0],
        5.0,
        -0.2,
        [
            [250.0, 100.0, 100.0],
            [80.0, 80.0, 80.0],
            [130.0, 130.0, 130.0],
            [60.0, 10.0, 10.0],
            [70.0, 50.0, 20.0],
        ],
    ),
    key(
        190.0,
        2.0,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [95.0, 95.0, 255.0],
            [60.0, 60.0, 100.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [70.0, 50.0, 20.0],
        ],
    ),
    key(
        270.0,
        2.0,
        [-0.01, 0.2],
        1.0,
        -0.9,
        [
            [100.0, 100.0, 255.0],
            [10.0, 10.0, 200.0],
            [120.0, 120.0, 170.0],
            [80.0, 80.0, 120.0],
            [70.0, 50.0, 20.0],
        ],
    ),
    key(
        350.0,
        2.0,
        [-2.0, 0.5],
        5.0,
        -0.8,
        [
            [95.0, 95.0, 255.0],
            [60.0, 60.0, 100.0],
            [80.0, 80.0, 130.0],
            [100.0, 120.0, 255.0],
            [70.0, 50.0, 20.0],
        ],
    ),
];

/// Weather 5's sky and fog (`script/Weather5.lua`), `oceanfog` 3000 (the sea keeps its own).
pub const SKY_DESERTFOG: [SkyKey; 10] = [
    sky_key_fog(
        0.0,
        [160.0, 180.0, 255.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [12000.0, 1.0],
        [254.0, 216.0, 160.0, 80.0],
        255.0,
        [237.0, 197.0, 145.0],
        [64.0, 64.0, 64.0],
        3000.0,
    ),
    sky_key_fog(
        10.0,
        [160.0, 180.0, 255.0],
        [40.0, 46.0, 80.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [12000.0, 1.0],
        [254.0, 216.0, 160.0, 80.0],
        0.0,
        [237.0, 197.0, 145.0],
        [150.0, 150.0, 150.0],
        3000.0,
    ),
    sky_key_fog(
        45.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [20.0, 80.0, 0.5, 250.0, 0.25],
        [12000.0, 1.0],
        [255.0, 255.0, 255.0, 255.0],
        0.0,
        [255.0, 255.0, 255.0],
        [185.0, 185.0, 185.0],
        3000.0,
    ),
    sky_key_fog(
        90.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [10.0, 80.0, 0.5, 250.0, 0.25],
        [12000.0, 1.0],
        [255.0, 255.0, 255.0, 255.0],
        0.0,
        [255.0, 255.0, 255.0],
        [220.0, 220.0, 220.0],
        3000.0,
    ),
    sky_key_fog(
        145.0,
        [150.0, 200.0, 255.0],
        [31.0, 70.0, 179.0],
        [20.0, 80.0, 0.5, 250.0, 0.25],
        [12000.0, 1.0],
        [255.0, 255.0, 255.0, 255.0],
        0.0,
        [255.0, 255.0, 255.0],
        [185.0, 185.0, 185.0],
        3000.0,
    ),
    sky_key_fog(
        170.0,
        [60.0, 100.0, 150.0],
        [50.0, 60.0, 80.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [12000.0, 1.0],
        [255.0, 180.0, 80.0, 150.0],
        50.0,
        [220.0, 80.0, 60.0],
        [200.0, 200.0, 200.0],
        3000.0,
    ),
    sky_key_fog(
        180.0,
        [60.0, 80.0, 120.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [12000.0, 1.0],
        [255.0, 0.0, 0.0, 50.0],
        255.0,
        [230.0, 50.0, 0.0],
        [20.0, 20.0, 40.0],
        3000.0,
    ),
    sky_key_fog(
        190.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [12000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [30.0, 40.0, 50.0],
        [70.0, 70.0, 70.0],
        3000.0,
    ),
    sky_key_fog(
        270.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [12000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [30.0, 40.0, 50.0],
        [20.0, 20.0, 40.0],
        3000.0,
    ),
    sky_key_fog(
        350.0,
        [0.0, 0.0, 30.0],
        [0.0, 0.0, 0.0],
        [30.0, 80.0, 0.5, 250.0, 0.25],
        [12000.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        255.0,
        [30.0, 40.0, 50.0],
        [70.0, 70.0, 70.0],
        3000.0,
    ),
];

/// The sky and fog at an angle (degrees), the two surrounding keys mixed linearly as
/// [`weather_at`] does.
pub fn sky_at(keys: &[SkyKey], angle: f32) -> Option<SkyKey> {
    let first = *keys.first()?;
    let angle = angle.rem_euclid(360.0);
    let mut lo = *keys.last()?;
    let mut hi = first;
    for pair in keys.windows(2) {
        if let [a, b] = pair {
            if a.angle <= angle && angle <= b.angle {
                lo = *a;
                hi = *b;
                break;
            }
        }
    }
    let span = (hi.angle - lo.angle).rem_euclid(360.0);
    let t = if span > 0.0 {
        ((angle - lo.angle).rem_euclid(360.0) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mix = |a: &[f32], b: &[f32], out: &mut [f32]| {
        for ((o, a), b) in out.iter_mut().zip(a).zip(b) {
            *o = lerp(*a, *b, t);
        }
    };
    let mut k = lo;
    k.angle = angle;
    mix(&lo.sky_sun, &hi.sky_sun, &mut k.sky_sun);
    mix(&lo.sky_moon, &hi.sky_moon, &mut k.sky_moon);
    mix(&lo.fog_curve, &hi.fog_curve, &mut k.fog_curve);
    mix(&lo.sky_fog, &hi.sky_fog, &mut k.sky_fog);
    mix(&lo.sun, &hi.sun, &mut k.sun);
    k.star = lerp(lo.star, hi.star, t);
    k.oceanfog = lerp(lo.oceanfog, hi.oceanfog, t);
    mix(&lo.layer_sun, &hi.layer_sun, &mut k.layer_sun);
    mix(&lo.layer_moon, &hi.layer_moon, &mut k.layer_moon);
    Some(k)
}

/// The fog's visibility (1 = clear, 0 = only fog) at a distance, from the five `fog` values
/// `(a, b, c, d, e)` shifted by `shift` (0x007B93E0 stores them, 0x009458A0 turns them into two
/// lines for the vertex shader: through `(a, 1)` and `(b, c)`, and through `(b, c)` and `(d, e)`;
/// ours takes the first before `b` and the second after it, clamped to `0..=1`: the curve
/// through the three points. How the shader picks between the lines is not read). `shift` is
/// the camera's distance to
/// what it looks at times `FogCorrection` (0x008791B0 -> `SetFogShift` 0x007B9460), so the fog
/// begins `a` beyond the focus, not `a` from the eye.
pub fn fog_visibility(curve: [f32; 5], shift: f32, distance: f32) -> f32 {
    let [a, b, c, d, e] = curve;
    let (a, b, d) = (a + shift, b + shift, d + shift);
    let line = |x0: f32, y0: f32, x1: f32, y1: f32| {
        if (x1 - x0).abs() < 1e-6 {
            y1
        } else {
            y0 + (y1 - y0) * (distance - x0) / (x1 - x0)
        }
    };
    let v = if distance < b {
        line(a, 1.0, b, c)
    } else {
        line(b, c, d, e)
    };
    v.clamp(0.0, 1.0)
}

/// Where [`fog_visibility`] reaches 0: everything beyond is fog alone, so nothing there is drawn
/// (the far plane and the distance cut follow it, RENDER-01-10).
pub fn fog_end(curve: [f32; 5], shift: f32) -> f32 {
    let [a, b, c, d, e] = curve;
    let end = if c > e {
        // The second line falls through `e` at `d` and on to 0.
        d + e.max(0.0) * (d - b) / (c - e)
    } else if e <= 0.0 {
        d
    } else {
        // The curve never falls below `e`: nothing is ever fog alone.
        FOG_NEVER_ENDS
    };
    end.clamp(a.max(1.0), FOG_NEVER_ENDS) + shift
}

/// The distance [`fog_end`] reports for a curve that never turns to fog alone (ours: the
/// standard camera's far plane, CAM-01-08, is 30000; this cut keeps the view bounded).
pub const FOG_NEVER_ENDS: f32 = 3000.0;

/// How far a weather closes the far view in, `0.0..=1.0`: 0 at the clear weather's `oceanfog`
/// (3000, `script/Weather0.lua`), 1 at the cloudy one's (600, `script/Weather1.lua`) and nearer.
///
/// The engine keeps that value and never draws with it (RENDER-01-99); ours is the weight that
/// hands the modern sea and sky over to the engine's own fog laws, so a clear day keeps its long
/// view and a dull one has no pale land standing against clear water.
pub fn weather_closing(oceanfog: f32) -> f32 {
    ((CLEAR_OCEANFOG - oceanfog) / (CLEAR_OCEANFOG - CLOUDY_OCEANFOG)).clamp(0.0, 1.0)
}

/// `oceanfog` of the clear weather (`script/Weather0.lua`).
const CLEAR_OCEANFOG: f32 = 3000.0;
/// `oceanfog` of the cloudy weather (`script/Weather1.lua`).
const CLOUDY_OCEANFOG: f32 = 600.0;

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

/// The weather at an angle (degrees): the two surrounding keys mixed linearly (ours: the engine's
/// blend between saved angles, 0x00877C60, is not decoded), wrapping past 360.
pub fn weather_at(keys: &[WeatherKey], angle: f32) -> Option<WeatherKey> {
    let first = *keys.first()?;
    let angle = angle.rem_euclid(360.0);
    let mut lo = *keys.last()?;
    let mut hi = first;
    for pair in keys.windows(2) {
        if let [a, b] = pair {
            if a.angle <= angle && angle <= b.angle {
                lo = *a;
                hi = *b;
                break;
            }
        }
    }
    let span = (hi.angle - lo.angle).rem_euclid(360.0);
    let t = if span > 0.0 {
        ((angle - lo.angle).rem_euclid(360.0) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some(WeatherKey {
        angle,
        brightness: lerp(lo.brightness, hi.brightness, t),
        bump: [
            lerp(lo.bump[0], hi.bump[0], t),
            lerp(lo.bump[1], hi.bump[1], t),
        ],
        blur: lerp(lo.blur, hi.blur, t),
        ratio: lerp(lo.ratio, hi.ratio, t),
        map_sun: lerp3(lo.map_sun, hi.map_sun, t),
        map_sky: lerp3(lo.map_sky, hi.map_sky, t),
        ambient: lerp3(lo.ambient, hi.ambient, t),
        directed: lerp3(lo.directed, hi.directed, t),
        fog: lerp3(lo.fog, hi.fog, t),
    })
}

/// `Illumination:Brightness(1.2)` (`AtmoInit`): scales the objects' ambient and directed colours
/// as they are set (0x0087B550, 0x0087B810).
pub const ILLUMINATION_BRIGHTNESS: f32 = 1.2;

/// The factor the saturated object light (`min(ambient + directed * facing, 1)`) is multiplied by
/// before it modulates the texture (RENDER-01-07). Fitted: the original's stairs and plaza at the
/// Greyfell RTS start read about 1.3x the undoubled light; a full doubling (2.0) overshoots to
/// white.
pub const OBJECT_GAIN: f32 = 1.3;

/// The original light's object stage (C10): the object pass (0x009461C0) sets texture stage 0 to
/// `MODULATE2X` of the vertex light and the texture whenever the material is textured, and the
/// lit vertex shaders (0x00BEF5E0, 0x00BEF6D8, 0x00BEF8D8) hand it
/// `saturate(ambient + directed * max(n.L, 0)) * diffuse + emissive`: a fully lit texel shows
/// twice its texture, each channel clipped at white.
pub const ORIGINAL_OBJECT_STAGE: f32 = 2.0;

/// The landscape's light for one cell as the original combines it (0x00890860): the sun and sky
/// planes (`0..=1`) with the weather's colours, the sun/sky ratio and the brightness, clamped.
pub fn lightmap_combine(
    map_sun: [f32; 3],
    map_sky: [f32; 3],
    ratio: f32,
    brightness: f32,
    sun: f32,
    sky: f32,
) -> [f32; 3] {
    std::array::from_fn(|i| {
        let s = map_sun.get(i).copied().unwrap_or(0.0);
        let k = map_sky.get(i).copied().unwrap_or(0.0);
        let mixed = if ratio >= 0.0 {
            s * sun * ratio + k * sky * (2.0 - ratio)
        } else {
            s * sun * -ratio + k * sky * (1.0 + sun * ratio)
        };
        (mixed * brightness).clamp(0.0, 1.0)
    })
}

/// A ground pixel in the original (RENDER-01-74): the lit terrain pass puts out the
/// light alone - the light map less its shadow share, plus the effect lights, times the fog of
/// war (`ps_1_4` at 0x00BED640) - and blends it `DESTCOLOR, SRCCOLOR` (its record, built in 0x00940710) over the
/// ground the overlay passes drew. All of it is on the raw bytes: `saturate(2 * ground * light)`
/// per channel. `albedo` and the result are in the texture's own encoding.
pub fn original_ground_pixel(albedo: [f32; 3], light: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| {
        let a = albedo.get(i).copied().unwrap_or(0.0);
        let l = light.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        (2.0 * a * l).clamp(0.0, 1.0)
    })
}

/// The factor flat, open, unshadowed ground multiplies its encoded texture by at an atmosphere
/// angle (degrees) under the clear weather: the sun plane of a level cell (the contrast curve
/// at a facing of the sun's sine), the whole sky, the mode's gains, cap and tone. For the
/// Original light this is the engine's `2 * light`; for the Modern light it is the value that
/// does the same on screen, `min(2 * light, cap) ^ (exponent / 2.2)`.
pub fn flat_ground_factor(angle: f32, mode: LightingMode) -> [f32; 3] {
    flat_ground_stages(angle, &FlatGround::of(angle, mode))
}

/// The terms [`flat_ground_factor`] is made of, each on its own so that one can be swapped
/// between two modes (the stage-by-stage account of RENDER-01-75).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlatGround {
    /// The gain on all light colours (the night dimmer).
    pub night: f32,
    /// The gain on the landscape's sun colour alone.
    pub sun: f32,
    pub cap: f32,
    pub exponent: f32,
}

impl FlatGround {
    pub fn of(angle: f32, mode: LightingMode) -> Self {
        let night = match mode {
            LightingMode::Modern => {
                night_gain_at(angle, sf_config::f32(sf_config::light::NIGHT_GAIN))
            }
            LightingMode::Classic => night_gain(angle),
            LightingMode::Original => 1.0,
        };
        let modern = mode == LightingMode::Modern;
        let sun = if !modern {
            1.0
        } else if angle.rem_euclid(360.0) >= 180.0 {
            let full = 1.0 - sf_config::f32(sf_config::light::NIGHT_GAIN);
            let deep = ((1.0 - night) / full).clamp(0.0, 1.0);
            1.0 + (sf_config::f32(sf_config::light::MOON_GAIN) - 1.0) * deep
        } else {
            sf_config::f32(sf_config::light::SUN_GAIN)
        };
        Self {
            night,
            sun,
            cap: if modern {
                sf_config::f32(sf_config::light::MAP_CAP)
            } else {
                MAP_STAGE_RANGE
            },
            exponent: if modern {
                sf_config::f32(sf_config::light::EXPONENT)
            } else {
                ENGINE_TONE
            },
        }
    }
}

/// The exponent that makes a light factor, applied to the decoded texture, read like the
/// engine's multiply on its raw bytes.
const ENGINE_TONE: f32 = 2.2;

/// [`flat_ground_factor`] with the terms given.
pub fn flat_ground_stages(angle: f32, terms: &FlatGround) -> [f32; 3] {
    let weather = weather_at(&WEATHER_CLEAR, angle).unwrap_or(WEATHER_CLEAR[3]);
    let (sin, _) = sun_elevation(angle.rem_euclid(360.0) / 360.0).sin_cos();
    let sun_plane = contrast(sin.clamp(0.0, 1.0), sin, weather.bump).clamp(0.0, 1.0);
    let light = lightmap_combine(
        weather.map_sun.map(|v| v * terms.night * terms.sun / 255.0),
        weather.map_sky.map(|v| v * terms.night / 255.0),
        weather.ratio,
        (weather.brightness * 0.5).clamp(0.0, 1.0),
        sun_plane,
        1.0,
    );
    light.map(|l| (2.0 * l).min(terms.cap).powf(terms.exponent / ENGINE_TONE))
}

/// The linear factor one frame's landscape light multiplies flat, open, unshadowed, clear-sky
/// ground by (the terrain shader's `factor` before the display gamma): the frame's own sun and
/// sky columns (`map_sun`, `map_sky`, `ratio`, `brightness`), the light map's sun plane for a
/// level cell under `params` (`contrast` at the sun's sine) and its sky plane at the whole
/// sky (1), doubled, capped and raised to the mode's exponent (`frame.ambient.w`). The fog
/// veil's own mist follows this level (FOG-01-VEIL-4).
#[allow(clippy::too_many_arguments)]
pub fn flat_ground_linear(
    map_sun: [f32; 3],
    map_sky: [f32; 3],
    ratio: f32,
    brightness: f32,
    cap: f32,
    exponent: f32,
    params: &LightmapParams,
) -> [f32; 3] {
    let sin = params.sin.clamp(0.0, 1.0);
    let sun_plane = contrast(sin, params.sin, params.bump).clamp(0.0, 1.0);
    let lit = lightmap_combine(map_sun, map_sky, ratio, brightness, sun_plane, 1.0);
    lit.map(|l| (2.0 * l).min(cap).powf(exponent))
}

/// The clear day's [`flat_ground_linear`] at the golden hour scenario runs draw at (10:00,
/// `docs/TESTING.md`, `apps/openforce`'s `GOLDEN_HOUR`) under the window's light scales
/// ([`crate::devtweak::tweak_light`]): the day the veil's mist look was calibrated under, so
/// the mist is unchanged there and follows the frame's ground light away from it
/// (FOG-01-VEIL-4).
pub fn veil_day_linear() -> [f32; 3] {
    veil_day_linear_mode(lighting_mode())
}

fn veil_day_linear_mode(mode: LightingMode) -> [f32; 3] {
    let (mut light, params) = SceneLight::at_day_fraction_mode(10.0 / 24.0, mode);
    crate::devtweak::tweak_light_reference(&mut light);
    let exponent = if mode == LightingMode::Modern {
        sf_config::f32(sf_config::light::EXPONENT)
    } else {
        ENGINE_TONE
    };
    let cap = light.exposure()[0];
    flat_ground_linear(
        light.map_sun,
        light.map_sky,
        light.ratio,
        light.brightness,
        cap,
        exponent,
        &params,
    )
}

/// The correction of the Modern ground (ours, RENDER-01-76; the tuning key
/// `light.ground_tone`, the roll-off by default).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroundTone {
    /// No correction.
    #[default]
    Off,
    /// Bright ground rolls off below white instead of clipping.
    RollOff,
    /// The roll-off, and flat sunlit ground no brighter than the original's at that hour.
    Match,
}

impl GroundTone {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "off" => Some(Self::Off),
            "rolloff" => Some(Self::RollOff),
            "match" => Some(Self::Match),
            _ => None,
        }
    }

    /// The frame's word for the shader (`sky_layer.w`): 0 none, negative the roll-off alone,
    /// positive the roll-off after this scale of the encoded ground.
    pub fn frame_word(self, angle: f32) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::RollOff => -1.0,
            Self::Match => ground_match_scale(angle),
        }
    }
}

/// How much [`GroundTone::Match`] scales the encoded Modern ground: the original's luminance on
/// flat open ground over the Modern light's, never above 1 (the Modern night, darker than the
/// original's, stays as it is).
pub fn ground_match_scale(angle: f32) -> f32 {
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let original = luma(flat_ground_factor(angle, LightingMode::Original));
    let modern = luma(flat_ground_factor(angle, LightingMode::Modern));
    if modern > 0.0 {
        (original / modern).clamp(0.05, 1.0)
    } else {
        1.0
    }
}

/// Where the roll-off begins, in encoded ground values (ours): below it nothing changes.
pub const GROUND_ROLLOFF_KNEE: f32 = 0.7;

/// The roll-off of one encoded channel: the identity up to the knee, then an exponential
/// shoulder with the same slope there that approaches 1 and never passes it.
pub fn ground_rolloff(v: f32) -> f32 {
    let knee = GROUND_ROLLOFF_KNEE;
    if v <= knee {
        v
    } else {
        knee + (1.0 - knee) * (1.0 - (-(v - knee) / (1.0 - knee)).exp())
    }
}

static GROUND_TONE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

/// Pick the ground tone over the tuning key (the scenario's `groundtone` step); `None` gives it
/// back to the key.
pub fn set_ground_tone(tone: Option<GroundTone>) {
    let v = match tone {
        None => u8::MAX,
        Some(GroundTone::Off) => 0,
        Some(GroundTone::RollOff) => 1,
        Some(GroundTone::Match) => 2,
    };
    GROUND_TONE.store(v, std::sync::atomic::Ordering::Relaxed);
}

/// The ground tone in force: the last [`set_ground_tone`], else `light.ground_tone`.
pub fn ground_tone() -> GroundTone {
    let v = match GROUND_TONE.load(std::sync::atomic::Ordering::Relaxed) {
        u8::MAX => sf_config::int(sf_config::light::GROUND_TONE),
        v => i64::from(v),
    };
    match v {
        1 => GroundTone::RollOff,
        2 => GroundTone::Match,
        _ => GroundTone::Off,
    }
}

/// The light a scene is drawn with. Colours are linear factors on the texture in the original's
/// (gamma-encoded) colour space; the shader converts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneLight {
    /// Towards the sun, renderer space (y up), unit length.
    pub sun_dir: [f32; 3],
    /// Objects: ambient and directed colour (already scaled by the illumination brightness).
    pub ambient: [f32; 3],
    pub directed: [f32; 3],
    /// Landscape: sun and sky colours (`0..=1`), the sun/sky ratio and the light map brightness
    /// (the script's value halved and clamped to `0..=1`, 0x0088FAB0).
    pub map_sun: [f32; 3],
    pub map_sky: [f32; 3],
    pub ratio: f32,
    pub brightness: f32,
    /// Whether objects cast shadows (the shadow map; RENDER-01-07).
    pub shadows: bool,
    /// The atmosphere's angle in degrees (0 sunrise, 180 sunset), `None` without a world clock.
    pub angle: Option<f32>,
    /// Whether the light is the night's (the moon stands where `sun_dir` points).
    pub night: bool,
    /// `fogcolor` (`0..=1`) and the fog curve `(a, b, c, d, e)` (RENDER-01-10); `None` draws no
    /// fog.
    pub fog_colour: [f32; 3],
    pub fog_curve: Option<[f32; 5]>,
    /// The sky dome: `skysun` towards the sun, `skymoon` opposite (`0..=1`), the horizon fog
    /// (`skyfog` height and density), the sun's colour and alpha and the stars' alpha (`0..=1`).
    pub sky_sun: [f32; 3],
    pub sky_moon: [f32; 3],
    pub sky_fog: [f32; 2],
    pub sun_colour: [f32; 4],
    pub star: f32,
    /// The cloud layer's colour towards the sun and away from it (`layersun`, `layermoon`,
    /// `0..=1`).
    pub cloud_sun: [f32; 3],
    pub cloud_moon: [f32; 3],
    /// The weather's `oceanfog`: the sea's own fog reach, world units (RENDER-03-14, the
    /// shipped `WeatherN` rows; the clear tables' 3000, cloudy 600, storm 300).
    pub oceanfog: f32,
    /// Whether this light belongs to the Modern lane ([`LightingMode::Modern`]); the renderer's
    /// headroom (`SceneLight::exposure`) is given by it, and the Classic captures never change.
    pub modern: bool,
}

impl SceneLight {
    /// The light a scene without a world clock gets: a fixed key light, no shadows.
    pub fn neutral() -> Self {
        let d = Vec3::new(0.35, 0.9, 0.2).normalize_or(Vec3::Y);
        Self {
            sun_dir: d.to_array(),
            ambient: [0.4; 3],
            directed: [0.6; 3],
            map_sun: [1.0; 3],
            map_sky: [0.5; 3],
            ratio: -1.0,
            brightness: 0.5,
            shadows: false,
            angle: None,
            night: false,
            fog_colour: [0.05, 0.06, 0.09],
            fog_curve: None,
            sky_sun: [0.05, 0.06, 0.09],
            sky_moon: [0.05, 0.06, 0.09],
            sky_fog: [3000.0, 0.0],
            sun_colour: [0.0; 4],
            star: 0.0,
            cloud_sun: [0.0; 3],
            cloud_moon: [0.0; 3],
            oceanfog: 3000.0,
            modern: false,
        }
    }

    /// The light of weather 0 at a day fraction (`0..1` from midnight), with the light map
    /// parameters it was computed with.
    pub fn at_day_fraction(day: f32) -> (Self, LightmapParams) {
        Self::at_tables(&WEATHER_CLEAR, &SKY_CLEAR, day)
    }

    /// [`Self::at_day_fraction`] in an explicit mode (the tests; the process draws one).
    pub fn at_day_fraction_mode(day: f32, mode: LightingMode) -> (Self, LightmapParams) {
        Self::at_tables_mode(&WEATHER_CLEAR, &SKY_CLEAR, day, mode)
    }

    /// The light of one weather's key tables at a day fraction (`0..1` from midnight), with
    /// the light map parameters it was computed with (RENDER-03-14: the shipped `WeatherN`
    /// tables — the clear tables here, the cloudy/storm/lava/desert ones for the kinds that
    /// have them).
    pub fn at_tables(weather: &[WeatherKey], sky: &[SkyKey], day: f32) -> (Self, LightmapParams) {
        Self::at_tables_mode(weather, sky, day, lighting_mode())
    }

    /// [`Self::at_tables`] in an explicit mode (the tests; the process draws one).
    pub fn at_tables_mode(
        weather: &[WeatherKey],
        sky: &[SkyKey],
        day: f32,
        mode: LightingMode,
    ) -> (Self, LightmapParams) {
        let modern = mode == LightingMode::Modern;
        let weather_table = weather;
        let fraction = atmosphere_fraction(day);
        let night = is_night(day);
        let weather = weather_at(weather, fraction * 360.0)
            .unwrap_or(*weather.first().unwrap_or(&WEATHER_CLEAR[3]));
        let sky = sky_at(sky, fraction * 360.0).unwrap_or(*sky.first().unwrap_or(&SKY_CLEAR[3]));
        let elevation = sun_elevation(fraction);
        let (sin, cos) = elevation.sin_cos();
        // Game axes: the light comes from +x at sunrise and climbs in the x/z plane; the renderer
        // swaps y and z.
        let sun_dir = [cos, sin, 0.0];
        let byte = |c: [f32; 3]| c.map(|v| v / 255.0);
        let hour_angle = fraction * 360.0;
        // The night dimmer is ours (NIGHT_GAIN); the original light draws the night keys as the
        // tables give them (the setters 0x0087B550 / 0x0087B810 / 0x0087A7D0 store the bytes).
        let gain = match mode {
            LightingMode::Modern => {
                night_gain_at(hour_angle, sf_config::f32(sf_config::light::NIGHT_GAIN))
            }
            LightingMode::Classic => night_gain(hour_angle),
            LightingMode::Original => 1.0,
        };
        // The Modern day: the sun's own light is stronger than the calibrated doubling window
        // gives the object and landscape sun terms (MODERN_SUN_GAIN); the ambient stays, so the
        // shape of the day (which key mixes in at which hour) is the tables' own. At night the
        // same headroom is the **moon's** (MODERN_MOON_GAIN), faded in with the night gain so the
        // dusk and dawn ramp keys keep the calibrated light (RENDER-02-10).
        let sun_boost = if modern {
            if night {
                let deep = ((1.0 - gain) / (1.0 - sf_config::f32(sf_config::light::NIGHT_GAIN)))
                    .clamp(0.0, 1.0);
                1.0 + (sf_config::f32(sf_config::light::MOON_GAIN) - 1.0) * deep
            } else {
                sf_config::f32(sf_config::light::SUN_GAIN)
            }
        } else {
            1.0
        };
        let boost = |c: [f32; 3]| c.map(|v| v * sun_boost);
        let scaled = |c: [f32; 3]| c.map(|v| v / 255.0 * ILLUMINATION_BRIGHTNESS * gain);
        let light = Self {
            modern,
            sun_dir,
            ambient: scaled(weather.ambient),
            directed: boost(scaled(weather.directed)),
            map_sun: byte(boost(weather.map_sun.map(|v| v * gain))),
            map_sky: byte(weather.map_sky.map(|v| v * gain)),
            ratio: weather.ratio,
            brightness: (weather.brightness * 0.5).clamp(0.0, 1.0),
            shadows: true,
            angle: Some(hour_angle),
            night,
            fog_colour: byte(weather.fog),
            fog_curve: Some(sky.fog_curve),
            oceanfog: sky.oceanfog,
            sky_sun: byte(sky.sky_sun),
            sky_moon: byte(sky.sky_moon),
            sky_fog: sky.sky_fog,
            sun_colour: sky.sun.map(|v| v / 255.0),
            star: sky.star / 255.0,
            cloud_sun: byte(sky.layer_sun),
            cloud_moon: byte(sky.layer_moon),
        };
        (light, lightmap_params_of(weather_table, fraction))
    }

    /// The Modern light's one bounce term (`RENDER-02`, `shaders::COMMON_WGSL`'s `bounce`): the
    /// light a downward face receives from the lit ground, as a hemisphere fill with the ground's
    /// own colour. Its colour is the light map's sun/sky mix at this hour (the Classic build's
    /// tuned colours scaled by the mode's gains), times the ground's measured albedo, passed as
    /// a linear colour; its strength is [`MODERN_BOUNCE`] (0 without the Modern light).
    /// The Modern light's headroom (``shaders::COMMON_WGSL``'s `exposure`): x the landscape
    /// doubling stage's cap ([`MAP_STAGE_RANGE`] in the Classic path, RENDER-02-11), y the object
    /// light's cap (1 in the Classic path, where the engine's saturate holds).
    pub fn exposure(&self) -> [f32; 4] {
        if self.modern {
            [
                sf_config::f32(sf_config::light::MAP_CAP),
                sf_config::f32(sf_config::light::OBJECT_CAP),
                MODERN_LIGHT_REACH,
                MODERN_LIGHT_BRIGHT,
            ]
        } else {
            [MAP_STAGE_RANGE, 1.0, 1.0, 1.0]
        }
    }

    pub fn bounce_light(&self) -> [f32; 4] {
        if !bounce_enabled() || !self.angle.is_some() {
            return [0.0; 4];
        }
        let mix = |a: [f32; 3], b: [f32; 3]| {
            let w = 0.6;
            [
                a[0] * w + b[0] * (1.0 - w),
                a[1] * w + b[1] * (1.0 - w),
                a[2] * w + b[2] * (1.0 - w),
            ]
        };
        let colour = mix(self.map_sun, self.map_sky)
            .map(|v| v * sf_config::f32(sf_config::light::GROUND_ALBEDO));
        [
            colour[0],
            colour[1],
            colour[2],
            sf_config::f32(sf_config::light::BOUNCE),
        ]
    }
}

/// The light map's sun parameters for an atmosphere fraction (`0..1`, 0.5 = sunset): the sun's
/// elevation and the weather's contrast curve (what [`SceneLight::at_day_fraction`] uses).
pub fn lightmap_params(fraction: f32) -> LightmapParams {
    lightmap_params_of(&WEATHER_CLEAR, fraction)
}

/// [`lightmap_params`] over one weather's own key table (RENDER-03-14: each shipped
/// `WeatherN` carries the contrast curve the light map is swept with).
pub fn lightmap_params_of(weather: &[WeatherKey], fraction: f32) -> LightmapParams {
    let weather = weather_at(weather, fraction.rem_euclid(1.0) * 360.0)
        .unwrap_or(*weather.first().unwrap_or(&WEATHER_CLEAR[3]));
    let (sin, cos) = sun_elevation(fraction).sin_cos();
    LightmapParams {
        sin,
        cos,
        bump: weather.bump,
        blur: weather.blur,
    }
}

/// Two lights lerped by `t` (the orchestrator's kind blend, RENDER-03-14): every colour row
/// and the fog curve mix; the flags ride the target's. The result of two tables' own lights,
/// so a blend between two shipped weathers reads both tables' keys.
#[must_use]
pub fn lerp_light(a: &SceneLight, b: &SceneLight, t: f32) -> SceneLight {
    let mut out = *b;
    let mix3 = |x: [f32; 3], y: [f32; 3]| {
        let mut o = [0.0f32; 3];
        for (o, (u, v)) in o.iter_mut().zip(x.iter().zip(y.iter())) {
            *o = lerp(*u, *v, t);
        }
        o
    };
    let mix4 = |x: [f32; 4], y: [f32; 4]| {
        let mut o = [0.0f32; 4];
        for (o, (u, v)) in o.iter_mut().zip(x.iter().zip(y.iter())) {
            *o = lerp(*u, *v, t);
        }
        o
    };
    out.ambient = mix3(a.ambient, b.ambient);
    out.directed = mix3(a.directed, b.directed);
    out.map_sun = mix3(a.map_sun, b.map_sun);
    out.map_sky = mix3(a.map_sky, b.map_sky);
    out.ratio = lerp(a.ratio, b.ratio, t);
    out.brightness = lerp(a.brightness, b.brightness, t);
    out.fog_colour = mix3(a.fog_colour, b.fog_colour);
    out.fog_curve = match (a.fog_curve, b.fog_curve) {
        (Some(x), Some(y)) => {
            let mut o = [0.0f32; 5];
            for (o, (u, v)) in o.iter_mut().zip(x.iter().zip(y.iter())) {
                *o = lerp(*u, *v, t);
            }
            Some(o)
        }
        _ => b.fog_curve,
    };
    out.oceanfog = lerp(a.oceanfog, b.oceanfog, t);
    out.sky_sun = mix3(a.sky_sun, b.sky_sun);
    out.sky_moon = mix3(a.sky_moon, b.sky_moon);
    out.sky_fog = [
        lerp(a.sky_fog[0], b.sky_fog[0], t),
        lerp(a.sky_fog[1], b.sky_fog[1], t),
    ];
    out.sun_colour = mix4(a.sun_colour, b.sun_colour);
    out.star = lerp(a.star, b.star, t);
    out.cloud_sun = mix3(a.cloud_sun, b.cloud_sun);
    out.cloud_moon = mix3(a.cloud_moon, b.cloud_moon);
    out
}

/// Two light map parameter sets lerped by `t` (the blend's own sweep input).
#[must_use]
pub fn lerp_params(a: &LightmapParams, b: &LightmapParams, t: f32) -> LightmapParams {
    LightmapParams {
        sin: lerp(a.sin, b.sin, t),
        cos: lerp(a.cos, b.cos, t),
        bump: [lerp(a.bump[0], b.bump[0], t), lerp(a.bump[1], b.bump[1], t)],
        blur: lerp(a.blur, b.blur, t),
    }
}

/// How much of its light the weather keeps at an atmosphere angle (degrees): all of it by day and
/// through the sunset key (180), [`NIGHT_GAIN`] from the first night key (190) to the last (350),
/// and a linear ramp between (back to all of it at the sunrise key, 360). **Ours, draft**
/// (M-A L4 vis-l7).
///
/// Weather 0's night keys are the engine's (RENDER-01-05): at midnight `mapsun` (100, 100, 255),
/// `mapsky` (10, 10, 200), `ambient` and `directed` (120, 120, 255); at 190 and 350 (95, 95, 255),
/// (60, 60, 100), (80, 80, 130), (100, 120, 255). Applied as read they paint the night's ground
/// and objects about as bright as an overcast day (the light map's sum is 0.4..0.65 before its
/// doubling), and the previous lane's luminance-preserving desaturation kept that brightness
/// while turning the blue grey, which the owner's eighth playtest rejected as "night is too
/// bright". The engine's own night dimmer (if any) is not found in the setters (0x0087B550 /
/// 0x0087B810 / 0x0087A7D0 store the bytes as given). Ours scales all four of the night's light
/// colours by `NIGHT_GAIN`: the chroma of the tables is kept unchanged (the blue stays blue), the
/// level drops to a moonlit night. Dusk and dawn (170, 180, 0, 10) are untouched.
pub fn night_gain(angle: f32) -> f32 {
    let a = angle.rem_euclid(360.0);
    let night = if a <= 180.0 {
        0.0
    } else if a < 190.0 {
        (a - 180.0) / 10.0
    } else if a <= 350.0 {
        1.0
    } else {
        (360.0 - a) / 10.0
    };
    1.0 - night * (1.0 - NIGHT_GAIN)
}

/// The share of their light weather 0's night colours keep (ours, draft; see [`night_gain`]):
/// at 0.35 the midnight ground's light is about a third of a percent of the texture's blue and
/// a few percent of its red, i.e. a deep moonlit blue-grey rather than the tables' daylight level.
pub const NIGHT_GAIN: f32 = 0.35;

/// [`night_gain`] at a different night gain (the Modern lane keeps more of the tables' light,
/// [`MODERN_NIGHT_GAIN`], while the ramp over dusk and dawn follows the same shape).
pub fn night_gain_at(angle: f32, gain: f32) -> f32 {
    let a = angle.rem_euclid(360.0);
    let night = if a <= 180.0 {
        0.0
    } else if a < 190.0 {
        (a - 180.0) / 10.0
    } else if a <= 350.0 {
        1.0
    } else {
        (360.0 - a) / 10.0
    };
    1.0 - night * (1.0 - gain)
}

/// Whether the atmosphere reads the night at this day fraction (`0..1` from midnight): the same
/// rule [`SceneLight::at_day_fraction_mode`] flags `SceneLight::night` with (the atmosphere's day
/// spans [`DAY_HOURS`] hours centred on noon, so the night runs from sunset into sunrise). The
/// night-emission consumers gate on it so the day keeps its calibrated look.
pub fn is_night(day: f32) -> bool {
    atmosphere_fraction(day) >= 0.5
}

/// What the light map's sun plane depends on (0x008913F0, `BumpContrast`, `ShadowBlur`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightmapParams {
    /// The sun's elevation as sine and cosine; the light comes from +x when `cos > 0`.
    pub sin: f32,
    pub cos: f32,
    pub bump: [f32; 2],
    /// The shadow edge, in cells.
    pub blur: f32,
}

/// The landscape light map: per cell, the sun plane and the sky plane (`0..=255`), `side x side`,
/// row-major by `y`. Cell `(x, y)` holds the light of the quad `[x, x+1] x [y, y+1]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lightmap {
    pub side: usize,
    pub sun: Vec<u8>,
    pub sky: Vec<u8>,
}

/// Raw height units per cell of horizontal distance (cell 1.4 world units, height 0.01).
const RAW_PER_CELL: f32 = 140.0;

/// The weather's contrast curve over the sun facing `d` (`0..=1`) (0x0088FE90, RENDER-01-06).
/// With a negative first bump value the facing runs through a cubic whose two inner control values
/// come from the bump pair around the sun's sine. With any other (the pair `{0, 1}`, which the
/// shipped weathers carry in the key of sunset) level ground takes a level between the sun's sine
/// and full, a slope that faces the sun more rises from it to full along a sine, and one that
/// faces it less falls to nothing along `1 - cos`, faster while the sun stands high
/// (0x0088FE90 at +0x61D to +0x700).
fn contrast(d: f32, sin: f32, bump: [f32; 2]) -> f32 {
    if bump[0] >= 0.0 {
        let level = (1.0 - bump[0]) * sin + bump[0];
        if d >= sin {
            let above = 1.0 - sin;
            if above <= 0.0 {
                return level;
            }
            return level + (1.0 - level) * ((d - sin) / above * std::f32::consts::FRAC_PI_2).sin();
        }
        let mut d = d;
        if sin > 0.5 {
            d = ((d - sin) * ((2.0 * sin - 1.0) * 3.0 + 1.0) + sin).clamp(0.0, 1.0);
        }
        return level * (1.0 - (d / sin * std::f32::consts::FRAC_PI_2).cos());
    }
    let mut lo = bump[0] + sin;
    let mut hi = bump[1] + sin;
    let mut low_pull = 0.0;
    let mut high_pull = 1.0;
    if lo < 0.0 {
        low_pull = -lo;
        lo = 0.0;
    }
    if hi > 1.0 {
        high_pull = 2.0 - hi;
        hi = 1.0;
    }
    let u = 1.0 - d;
    if d < lo {
        low_pull * u * 3.0 * d * d + high_pull * d * d * d
    } else if d <= hi {
        high_pull * u * 3.0 * d * d + low_pull * u * 3.0 * u * d + d * d * d
    } else {
        d * d * d + low_pull * u * u * u + high_pull * u * u * 3.0 * d + u * 3.0 * d * d
    }
}

impl Lightmap {
    /// Compute both planes from the raw height field (`side x side`, row-major by `y`).
    pub fn compute(heights: &[u16], side: usize, params: &LightmapParams) -> Lightmap {
        let sun = Self::sun_plane(heights, side, params);
        let sky = sky_plane(heights, side);
        Lightmap { side, sun, sky }
    }

    /// The sun plane alone: what changes as the sun moves (the sky plane depends on the terrain
    /// only). The engine re-sweeps it a few rows per frame as the day passes (`UpdateInc`,
    /// `SetLinesPerFrame`); ours recomputes it whole off the render thread, in row bands on the
    /// machine's cores so that a sweep can follow the sun closely (see `SWEEP_STEP_DEGREES`).
    pub fn sun_plane(heights: &[u16], side: usize, params: &LightmapParams) -> Vec<u8> {
        let mut sun = vec![0u8; side * side];
        if side < 2 {
            return sun;
        }
        let bands = sun_bands(side);
        let rows = side.div_ceil(bands);
        if bands <= 1 {
            for (y, row) in sun.chunks_mut(side).enumerate() {
                sun_row(heights, side, y, params, row);
            }
            return sun;
        }
        std::thread::scope(|scope| {
            for (band, rows_of_band) in sun.chunks_mut(rows * side).enumerate() {
                let first = band * rows;
                scope.spawn(move || {
                    for (i, row) in rows_of_band.chunks_mut(side).enumerate() {
                        sun_row(heights, side, first + i, params, row);
                    }
                });
            }
        });
        sun
    }
}

/// How many row bands a sun sweep is split into: one per core, at most one per eight rows (a
/// background thread per band; the sweep is memory-bound long before that).
fn sun_bands(side: usize) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    cores.min(side.div_ceil(8)).max(1)
}

fn height_at(heights: &[u16], side: usize, x: usize, y: usize) -> f32 {
    let (x, y) = (x.min(side.saturating_sub(1)), y.min(side.saturating_sub(1)));
    f32::from(heights.get(y * side + x).copied().unwrap_or(0))
}

/// The cell's facing to the light: the mean of its two triangles' normals against
/// `L = (cos, 0, sin)`. As read, the second triangle's normal pairs `cos` with its slope along y
/// (0x0088FE90); kept as read.
fn facing(heights: &[u16], side: usize, x: usize, y: usize, sin: f32, cos: f32) -> f32 {
    let h = |dx: usize, dy: usize| height_at(heights, side, x + dx, y + dy) * 0.01;
    let (h00, h10, h01, h11) = (h(0, 0), h(1, 0), h(0, 1), h(1, 1));
    let normal = |a: f32, b: f32| {
        let len = (a * a + b * b + 1.96 * 1.96).sqrt();
        (a / len, b / len, 1.96 / len)
    };
    // First triangle: x and y slopes at the cell's corner.
    let (nx1, _ny1, nz1) = normal(-(h10 - h00) * 1.4, -(h01 - h00) * 1.4);
    // Second triangle: as read, its "x" part is the y slope on the far column.
    let (nx2, _ny2, nz2) = normal(-(h11 - h10) * 1.4, -(h11 - h01) * 1.4);
    ((cos * nx1 + sin * nz1 + cos * nx2 + sin * nz2) * 0.5).clamp(0.0, 1.0)
}

/// One row of the sun plane: the light sweeps from the sun's side, keeping the line a ray from
/// the highest cell so far would cast; a cell below it is shadowed, softly over `blur` cells of
/// that line's fall. `out` is the row (`side` cells, row-major by `y`).
fn sun_row(heights: &[u16], side: usize, y: usize, p: &LightmapParams, out: &mut [u8]) {
    let fall = if p.cos == 0.0 {
        32_000.0
    } else {
        (p.sin * RAW_PER_CELL / p.cos).abs()
    };
    let towards_minus = p.cos >= 0.0;
    let cells = side.saturating_sub(1);
    let mut line = 0.0f32;
    for i in 0..cells {
        let x = if towards_minus { cells - 1 - i } else { i };
        // The cell's height on the sun's side.
        let h = if towards_minus {
            height_at(heights, side, x + 1, y)
        } else {
            height_at(heights, side, x, y)
        };
        let mut shade = 0.0;
        if fall > 0.0 {
            line -= fall;
            shade = (line - h) / (p.blur.max(f32::MIN_POSITIVE) * fall);
            if shade > 1.0 {
                if let Some(slot) = out.get_mut(x) {
                    *slot = 0;
                }
                continue;
            }
            if shade < 0.0 {
                shade = 0.0;
                line = h;
            }
        }
        let d = facing(heights, side, x, y, p.sin, p.cos);
        let value = ((1.0 - shade) * contrast(d, p.sin, p.bump) * 255.0).clamp(0.0, 255.0);
        if let Some(slot) = out.get_mut(x) {
            *slot = value as u8;
        }
    }
}

/// The sky plane: for each of the four grid directions the horizon a cell sees (the steepest
/// rise to any cell behind it, raw height per cell), as `255 / (1 + (rise / 140)^3)`, averaged
/// over the four (0x0088FB50; the exponent and 255 are the constants 0xB96700 and 0xB9F2C0).
fn sky_plane(heights: &[u16], side: usize) -> Vec<u8> {
    let mut sum = vec![0.0f32; side * side];
    let mut line: Vec<(f32, f32)> = Vec::with_capacity(side);
    let mut hull: Vec<(f32, f32)> = Vec::with_capacity(side);
    for direction in 0..4 {
        for lane in 0..side {
            line.clear();
            for step in 0..side {
                let (x, y) = match direction {
                    0 => (step, lane),
                    1 => (side - 1 - step, lane),
                    2 => (lane, step),
                    _ => (lane, side - 1 - step),
                };
                line.push((step as f32, height_at(heights, side, x, y)));
            }
            hull.clear();
            for (step, &(pos, h)) in line.iter().enumerate() {
                let rise = horizon_rise(&mut hull, pos, h);
                let value = 255.0 / (1.0 + (rise / RAW_PER_CELL).powi(3));
                let (x, y) = match direction {
                    0 => (step, lane),
                    1 => (side - 1 - step, lane),
                    2 => (lane, step),
                    _ => (lane, side - 1 - step),
                };
                if let Some(s) = sum.get_mut(y * side + x) {
                    *s += value;
                }
            }
        }
    }
    sum.into_iter()
        .map(|s| (s / 4.0).clamp(0.0, 255.0) as u8)
        .collect()
}

/// The steepest rise from `(pos, h)` to the points behind it, keeping `hull` the upper hull of
/// the points seen so far (points not above the new one can never be anyone's horizon again).
fn horizon_rise(hull: &mut Vec<(f32, f32)>, pos: f32, h: f32) -> f32 {
    while hull.last().is_some_and(|&(_, top)| top <= h) {
        hull.pop();
    }
    // The tangent from the new point: walk down while the slope still grows.
    let mut best = 0.0f32;
    let mut keep = hull.len();
    for i in (0..hull.len()).rev() {
        let Some(&(p, top)) = hull.get(i) else {
            break;
        };
        let slope = (top - h) / (pos - p).max(f32::MIN_POSITIVE);
        if slope < best {
            break;
        }
        best = slope;
        keep = i + 1;
    }
    hull.truncate(keep);
    hull.push((pos, h));
    best
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// RENDER-01-99: a clear day keeps the modern long view, the cloudy and the stormy weather
    /// close it in whole, and the ramp between two weathers passes through the middle.
    #[test]
    fn a_dull_weather_closes_the_far_view_in_and_a_clear_one_does_not() {
        assert!(SKY_CLEAR.iter().all(|k| weather_closing(k.oceanfog) == 0.0));
        assert!(SKY_CLOUDY
            .iter()
            .all(|k| weather_closing(k.oceanfog) == 1.0));
        assert!(SKY_STORM.iter().all(|k| weather_closing(k.oceanfog) == 1.0));
        assert!((weather_closing(1800.0) - 0.5).abs() < 1.0e-6);
    }

    /// RENDER-01-74: the original's ground pixel is `saturate(2 * ground * light)`
    /// on the raw bytes, each channel clipping on its own.
    #[test]
    fn the_original_ground_pixel_doubles_the_raw_bytes_and_clips_each_channel() {
        let out = original_ground_pixel([0.1, 0.4, 0.9], [0.25, 1.0, 0.75]);
        for (got, want) in out.iter().zip([0.05, 0.8, 1.0]) {
            assert!((got - want).abs() < 1.0e-6, "{out:?}");
        }
        // A light past a light map texel's 1 is a texel's 1.
        assert_eq!(original_ground_pixel([0.3; 3], [4.0; 3]), [0.6; 3]);
    }

    /// 0x00890860 with a non-negative and with a negative ratio.
    #[test]
    fn the_light_map_combine_follows_both_ratio_branches() {
        let a = lightmap_combine([1.0, 0.5, 0.0], [0.2; 3], 0.5, 0.5, 0.8, 1.0);
        assert!((a[0] - (0.8 * 0.5 + 0.2 * 1.5) * 0.5).abs() < 1.0e-6);
        let b = lightmap_combine([1.0, 0.5, 0.0], [0.2; 3], -0.5, 1.0, 0.8, 1.0);
        assert!((b[0] - (0.8 * 0.5 + 0.2 * (1.0 - 0.4))).abs() < 1.0e-6);
        assert_eq!(
            lightmap_combine([4.0; 3], [4.0; 3], 0.5, 1.0, 1.0, 1.0),
            [1.0; 3]
        );
    }

    /// The opt-in correction: nothing below the knee, never past white, rising; the match
    /// never brightens; and the table of RENDER-01-75 (`--nocapture` prints it).
    #[test]
    fn the_ground_tone_rolls_off_and_never_brightens() {
        let mut last = 0.0;
        for i in 0..=300 {
            let v = i as f32 / 100.0;
            let out = ground_rolloff(v);
            assert!(out >= last && out <= 1.0 && out <= v + 1.0e-6, "{v} {out}");
            if v <= GROUND_ROLLOFF_KNEE {
                assert_eq!(out, v);
            }
            last = out;
        }
        assert_eq!(GroundTone::Off.frame_word(90.0), 0.0);
        assert!(GroundTone::RollOff.frame_word(90.0) < 0.0);
        for (name, hour) in [
            ("dawn", 5.0),
            ("morning", 9.2),
            ("11h", 11.0),
            ("noon", 12.0),
            ("dusk", 19.0),
            ("night", 23.0),
        ] {
            let angle = atmosphere_fraction(hour / 24.0) * 360.0;
            let k = ground_match_scale(angle);
            assert!(k > 0.0 && k <= 1.0);
            let original = flat_ground_factor(angle, LightingMode::Original);
            let modern = FlatGround::of(angle, LightingMode::Modern);
            let base = FlatGround::of(angle, LightingMode::Original);
            let night = FlatGround {
                night: modern.night,
                ..base
            };
            let sun = FlatGround {
                sun: modern.sun,
                ..night
            };
            println!(
                "{name} h{hour} angle {angle:.1}: original {original:.3?} +night {:.3?} +sun {:.3?} +cap/tone {:.3?} calibrated {:.3?} match {k:.3}",
                flat_ground_stages(angle, &night),
                flat_ground_stages(angle, &sun),
                flat_ground_stages(angle, &modern),
                flat_ground_factor(angle, LightingMode::Classic),
            );
            // The object stage on a face turned to the light and on one half turned.
            for facing in [1.0f32, 0.5] {
                let of = |mode| {
                    let (l, _) = SceneLight::at_day_fraction_mode(hour / 24.0, mode);
                    let (cap, gain, exponent) = match mode {
                        LightingMode::Modern => (
                            sf_config::f32(sf_config::light::OBJECT_CAP),
                            1.0,
                            sf_config::f32(sf_config::light::EXPONENT),
                        ),
                        LightingMode::Original => (1.0, ORIGINAL_OBJECT_STAGE, 2.2),
                        LightingMode::Classic => (1.0, OBJECT_GAIN, 2.2),
                    };
                    let on = (l.sun_dir[1]).max(0.0) * facing;
                    let c: [f32; 3] = std::array::from_fn(|i| {
                        ((l.ambient[i] + l.directed[i] * on).min(cap) * gain).powf(exponent / 2.2)
                    });
                    c
                };
                println!(
                    "  object facing x{facing}: original {:.3?} modern {:.3?}",
                    of(LightingMode::Original),
                    of(LightingMode::Modern)
                );
            }
        }
    }

    /// FOG-01-VEIL-4: the veil's own mist takes the ground's flat light. The clear day at the
    /// pinned golden hour (10:00) is the look's reference; the night is a fraction of it, the
    /// drop through sunset is continuous (no step at the night flag), and the mist never gets
    /// more light than the noon ground.
    #[test]
    fn the_mist_light_follows_the_ground_light() {
        let factor = |mode: LightingMode, hour: f32| {
            let (mut l, params) = SceneLight::at_day_fraction_mode(hour / 24.0, mode);
            l.ambient = l.ambient.map(|v| v * crate::devtweak::DEFAULT_AMBIENT);
            l.map_sky = l.map_sky.map(|v| v * crate::devtweak::DEFAULT_AMBIENT);
            let exponent = if mode == LightingMode::Modern {
                MODERN_EXPONENT
            } else {
                2.2
            };
            flat_ground_linear(
                l.map_sun,
                l.map_sky,
                l.ratio,
                l.brightness,
                l.exposure()[0],
                exponent,
                &params,
            )
        };
        let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let golden = factor(LightingMode::Classic, 10.0);
        let reference = veil_day_linear_mode(LightingMode::Classic);
        for c in 0..3 {
            assert!(
                (reference[c] - golden[c]).abs() < 1e-4,
                "channel {c}: reference {} against the frame's golden day {}",
                reference[c],
                golden[c]
            );
        }
        for mode in [LightingMode::Classic, LightingMode::Modern] {
            let noon = luma(factor(mode, 12.0));
            // The night is a small fraction of the noon light (the exact moon key may rise a
            // little from 21 to 22: it is the scene light itself that is followed).
            for hour in [19.0, 20.0, 21.0, 22.0] {
                let share = luma(factor(mode, hour)) / noon;
                assert!(share < 0.5, "{mode:?} {hour} is {share} of noon");
            }
            // Modern keeps half the night light (`MODERN_NIGHT_GAIN`) and boosts the moon.
            let night = luma(factor(mode, 22.0)) / noon;
            assert!(night < 0.3, "{mode:?} night is {night} of noon");
            let dawn = luma(factor(mode, 5.0)) / noon;
            assert!(dawn < 0.7, "{mode:?} pre-dawn is {dawn} of noon");
            // Continuous through sunset and dusk: a one-minute step moves the light by a small
            // fraction, never a jump (the `night` flag alone would step at the boundary).
            let mut last = factor(mode, 17.0);
            for i in 1..=360 {
                let hour = 17.0 + i as f32 / 60.0;
                let now = factor(mode, hour);
                for c in 0..3 {
                    let a = last[c].max(1e-4);
                    let b = now[c].max(1e-4);
                    let ratio = (a / b).max(b / a);
                    assert!(ratio < 1.2, "{mode:?} h{hour} c{c}: {a} -> {b}");
                }
                last = now;
            }
        }
    }

    /// The constants this module keeps for the tests and the doc are the light keys' defaults
    /// (round 47): a change to one must be made in both places or this fails.
    #[test]
    fn the_light_keys_default_to_the_lanes_values() {
        let defaults = sf_config::Config::defaults();
        let at = |key: sf_config::Key| defaults.f32(key);
        assert_eq!(at(sf_config::light::SUN_GAIN), MODERN_SUN_GAIN);
        assert_eq!(at(sf_config::light::MOON_GAIN), MODERN_MOON_GAIN);
        assert_eq!(at(sf_config::light::NIGHT_GAIN), MODERN_NIGHT_GAIN);
        assert_eq!(at(sf_config::light::BOUNCE), MODERN_BOUNCE);
        assert_eq!(at(sf_config::light::GROUND_ALBEDO), GROUND_ALBEDO);
        assert_eq!(at(sf_config::light::EXPONENT), MODERN_EXPONENT);
        assert_eq!(at(sf_config::light::OBJECT_CAP), MODERN_OBJECT_CAP);
        assert_eq!(at(sf_config::light::MAP_CAP), MODERN_MAP_CAP);
        assert_eq!(
            at(sf_config::light::SHADOW_STRENGTH),
            MODERN_SHADOW_STRENGTH
        );
        assert_eq!(at(sf_config::light::NIGHT_EMISSION), NIGHT_EMISSION);
    }

    #[test]
    fn seven_o_clock_is_early_morning() {
        // Tick 0 is 07:00: the day began at 04:00, 3 of its 16 hours ago.
        let f = atmosphere_fraction(7.0 / 24.0);
        assert!((f - 0.0679).abs() < 0.001, "{f}");
        assert!((atmosphere_fraction(0.5) - 0.25).abs() < 1e-5, "noon");
        assert!((atmosphere_fraction(4.0 / 24.0)).abs() < 1e-5, "sunrise");
        assert!(
            (atmosphere_fraction(20.0 / 24.0) - 0.5).abs() < 1e-5,
            "sunset"
        );
        let e = sun_elevation(f).to_degrees();
        assert!((e - 24.4).abs() < 0.2, "{e}");
    }

    #[test]
    fn the_fog_curve_runs_through_its_three_points() {
        let noon = [30.0, 200.0, 0.8, 350.0, 0.1];
        assert_eq!(fog_visibility(noon, 0.0, 10.0), 1.0);
        assert!((fog_visibility(noon, 0.0, 115.0) - 0.9).abs() < 1e-5);
        assert!((fog_visibility(noon, 0.0, 200.0) - 0.8).abs() < 1e-5);
        assert!((fog_visibility(noon, 0.0, 350.0) - 0.1).abs() < 1e-5);
        assert_eq!(fog_visibility(noon, 0.0, 500.0), 0.0);
        // The shift moves the whole curve out by the camera's distance.
        assert!((fog_visibility(noon, 45.0, 245.0) - 0.8).abs() < 1e-5);
        let end = fog_end(noon, 0.0);
        assert!((end - 371.43).abs() < 0.1, "{end}");
        assert!(fog_visibility(noon, 0.0, end) < 1e-4);
        assert!((fog_end([30.0, 100.0, 0.6, 350.0, 0.1], 45.0) - 445.0).abs() < 0.1);
        // A curve that never thins to nothing has no end but the cap.
        assert_eq!(fog_end([30.0, 100.0, 0.5, 350.0, 0.5], 0.0), FOG_NEVER_ENDS);
    }

    #[test]
    fn the_sky_follows_the_day() {
        let (noon, _) = SceneLight::at_day_fraction(0.5);
        assert!(!noon.night);
        let curve = noon.fog_curve.unwrap();
        assert!((curve[1] - 200.0).abs() < 1e-3 && (curve[4] - 0.1).abs() < 1e-5);
        assert!(noon.star < 1e-6 && noon.sun_colour[3] > 0.99);
        let (night, _) = SceneLight::at_day_fraction(0.0);
        assert!(night.night);
        assert!(night.star > 0.99 && night.sun_colour[3] < 1e-6);
        assert!(night.sky_sun[2] < noon.sky_sun[2]);
        let k = sky_at(&SKY_CLEAR, 67.5).unwrap();
        assert!((k.fog_curve[1] - 150.0).abs() < 1e-4, "{k:?}");
        assert!(SceneLight::neutral().fog_curve.is_none());
    }

    #[test]
    fn the_sun_plane_alone_matches_the_whole_map() {
        let side = 24;
        let heights: Vec<u16> = (0..side * side).map(|i| ((i * 37) % 900) as u16).collect();
        let (_, params) = SceneLight::at_day_fraction(0.4);
        let whole = Lightmap::compute(&heights, side, &params);
        assert_eq!(Lightmap::sun_plane(&heights, side, &params), whole.sun);
    }

    /// A sweep of the test's own 256x256 terrain, with the light a day fraction brings.
    fn sweep_pair() -> (Vec<u8>, Vec<u8>, u128) {
        let side = 256;
        let heights: Vec<u16> = (0..side * side)
            .map(|i| {
                let (x, y) = (i % side, i / side);
                (((x * 13 + y * 29) % 1200) + ((x / 16) * 400) % 900) as u16
            })
            .collect();
        let fraction = atmosphere_fraction(7.0 / 24.0);
        let a = lightmap_params(fraction);
        let started = std::time::Instant::now();
        let plane = Lightmap::sun_plane(&heights, side, &a);
        let elapsed = started.elapsed();
        // The sun moves 22.5 degrees per game hour; the sweep's own step is checked against the
        // plane a step further on.
        let step_degrees = crate::gpu::SWEEP_STEP_DEGREES;
        let b = lightmap_params(fraction + step_degrees / 360.0);
        let next = Lightmap::sun_plane(&heights, side, &b);
        (plane, next, elapsed.as_millis())
    }

    /// The lane's continuity criterion for the baked sun shading: the sun's step
    /// (`SWEEP_STEP_DEGREES`) moves no cell by more than a few levels, so the terrain's shading
    /// follows the sun smoothly instead of jumping once a sweep.
    #[test]
    fn a_sweeps_step_moves_few_levels() {
        let (plane, next, _) = sweep_pair();
        assert_eq!(plane.len(), 256 * 256);
        let worst = plane
            .iter()
            .zip(&next)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        let step_degrees = crate::gpu::SWEEP_STEP_DEGREES;
        println!("largest level change over {step_degrees} degrees: {worst}");
        assert!(
            worst <= 16,
            "a {step_degrees} degree step moved a cell by {worst} levels"
        );
    }

    /// The speed half of the criterion: a full 256x256 sweep stays cheap enough to run several
    /// times a second (0.9 ms measured on an idle machine).
    ///
    /// Opt-in and measured on its own: a wall-clock bound here was 2,425 ms on a loaded lane
    /// machine although nothing in the sweep had changed, so the *time* is a measurement, not a
    /// gate. Run it on a quiet machine: `cargo test -p sf-render --lib -- --ignored
    /// a_sweep_is_fast`.
    #[test]
    #[ignore = "speed: wall-clock time of a sun sweep, only meaningful on a quiet machine"]
    fn a_sweep_is_fast() {
        let (_, _, elapsed_ms) = sweep_pair();
        println!("sun plane 256x256: {elapsed_ms} ms");
        assert!(elapsed_ms < 500, "a sweep took {elapsed_ms} ms");
    }

    /// Retires the invented luminance-preserving night desaturation (`night_chroma`, whose test
    /// asserted the night stayed as bright as day): the owner's eighth playtest rejected the
    /// result as too bright. The night now keeps weather 0's own chroma and drops its level.
    #[test]
    fn the_night_is_dimmer_than_day_and_keeps_the_tables_colour() {
        // `at_day_fraction` reads the process-wide lighting override: keep its setters apart.
        let _switches = crate::capture::switches_lock();
        assert_eq!(night_gain(90.0), 1.0);
        assert_eq!(night_gain(180.0), 1.0);
        assert!((night_gain(270.0) - NIGHT_GAIN).abs() < 1e-6);
        assert!((night_gain(185.0) - (1.0 + NIGHT_GAIN) / 2.0).abs() < 1e-6);
        assert_eq!(night_gain(0.0), 1.0);
        let (night, _) = SceneLight::at_day_fraction(0.0);
        // Weather 0 at midnight says (10, 10, 200): blue twenty times red, scaled by the gain.
        let [r, _, b] = night.map_sky;
        assert!(b > r * 10.0, "{:?}", night.map_sky);
        let (noon, _) = SceneLight::at_day_fraction(0.5);
        // The dimming is ours: the night's blue is far below the day's sky light.
        assert!(b < noon.map_sky[2] * 0.6, "{b} against {}", noon.map_sky[2]);
        // Objects too: the midnight ambient is a fraction of the table's 120/255 * 1.2.
        let a = night.ambient[0];
        assert!(a < 120.0 / 255.0 * 1.2 * 0.4, "{a}");
        let (dusk, _) = SceneLight::at_day_fraction(20.0 / 24.0);
        assert!(
            (dusk.map_sun[1] - 100.0 / 255.0).abs() < 1e-3,
            "{:?}",
            dusk.map_sun
        );
    }

    /// The arm of the contrast curve for a bump pair that does not start negative (0x0088FE90).
    /// The numbers are the engine's formula worked out by hand.
    #[test]
    fn the_plain_bump_pair_lifts_slopes_to_the_sun_and_darkens_the_others() {
        let bump = [0.0, 1.0];
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-4, "{a} against {b}");
        // Level ground keeps the sun's sine, a slope square to the sun is fully lit.
        near(contrast(0.6, 0.6, bump), 0.6);
        near(contrast(1.0, 0.6, bump), 1.0);
        // Halfway between the two: 0.6 + 0.4 * sin(45 degrees).
        near(contrast(0.8, 0.6, bump), 0.882_843);
        // Turned away under a low sun: 0.4 * (1 - cos(45 degrees)).
        near(contrast(0.2, 0.4, bump), 0.117_157);
        // Under a high sun the fall is steeper: 0.7 becomes 0.8 - 0.1 * 2.8 = 0.52, and
        // 0.8 * (1 - cos(58.5 degrees)) is left; further round nothing is.
        near(contrast(0.7, 0.8, bump), 0.382_002);
        near(contrast(0.4, 0.8, bump), 0.0);
        // The first value lifts the level.
        near(contrast(0.5, 0.5, [0.2, 1.0]), 0.6);
        // A sun straight above divides by nothing.
        near(contrast(1.0, 1.0, bump), 1.0);
    }

    #[test]
    fn weather_mixes_between_keys() {
        let w = weather_at(&WEATHER_CLEAR, 27.5).unwrap();
        assert!((w.ratio - -0.9).abs() < 1e-5);
        assert!((w.map_sky[2] - 140.0).abs() < 1e-4);
        let w = weather_at(&WEATHER_CLEAR, 355.0).unwrap();
        assert!(
            (w.brightness - 2.0).abs() < 1e-5,
            "wraps to the sunrise key"
        );
    }

    /// The Modern light (RENDER-02): a stronger sun by day and a fuller moon at night, at the
    /// same tables — the brightness gains are ours, the shape and colours stay the engine's.
    #[test]
    fn the_modern_light_is_brighter_at_the_same_tables() {
        let (noon, _) = SceneLight::at_day_fraction_mode(0.5, LightingMode::Classic);
        let (noon_m, _) = SceneLight::at_day_fraction_mode(0.5, LightingMode::Modern);
        assert!((noon_m.directed[0] - noon.directed[0] * MODERN_SUN_GAIN).abs() < 1e-5);
        assert!((noon_m.map_sun[0] - noon.map_sun[0] * MODERN_SUN_GAIN).abs() < 1e-5);
        // The ambient follows the tables unchanged, so the day keeps its shading shape.
        assert_eq!(noon_m.ambient, noon.ambient);
        let (night, _) = SceneLight::at_day_fraction_mode(0.0, LightingMode::Classic);
        let (night_m, _) = SceneLight::at_day_fraction_mode(0.0, LightingMode::Modern);
        assert!(
            (night_m.ambient[2] - night.ambient[2] * MODERN_NIGHT_GAIN / NIGHT_GAIN).abs() < 1e-5
        );
        assert!(night_m.map_sun[2] > night.map_sun[2] * 1.4, "a fuller moon");
        // Round 36: the moon's own directed light carries the same headroom, scaled in with the
        // night gain so the dusk/dawn ramp keys keep the calibrated light (RENDER-02-10).
        assert!(
            night_m.directed[2] > night.directed[2] * 2.0,
            "the moon lights the lit faces: {} against {}",
            night_m.directed[2],
            night.directed[2]
        );
        // Dusk and dawn (the ramp keys) keep the classic light; the sun gain is day only.
        let (dusk, _) = SceneLight::at_day_fraction_mode(20.0 / 24.0, LightingMode::Modern);
        let (dusk_c, _) = SceneLight::at_day_fraction_mode(20.0 / 24.0, LightingMode::Classic);
        assert_eq!(dusk.directed, dusk_c.directed);
        // The same ramp shape at a different night gain.
        assert!((night_gain_at(270.0, MODERN_NIGHT_GAIN) - MODERN_NIGHT_GAIN).abs() < 1e-6);
        assert!(
            (night_gain_at(185.0, MODERN_NIGHT_GAIN) - (1.0 + MODERN_NIGHT_GAIN) / 2.0).abs()
                < 1e-6
        );
        assert_eq!(night_gain_at(90.0, MODERN_NIGHT_GAIN), 1.0);
    }

    #[test]
    fn a_flat_map_is_lit_evenly_and_sees_the_whole_sky() {
        let side = 16;
        let heights = vec![1000u16; side * side];
        let (_, params) = SceneLight::at_day_fraction(0.5);
        let map = Lightmap::compute(&heights, side, &params);
        assert!(map.sky.iter().all(|&s| s == 255));
        let v = map.sun[8 * side + 8];
        assert!(v > 200, "noon on flat ground: {v}");
        assert!(map
            .sun
            .chunks(side)
            .all(|row| row[..side - 1].iter().all(|&s| s == v)));
    }

    #[test]
    fn a_wall_casts_a_shadow_away_from_the_sun() {
        let side = 32;
        let mut heights = vec![0u16; side * side];
        for y in 0..side {
            heights[y * side + 20] = 3000;
        }
        let (_, params) = SceneLight::at_day_fraction(7.0 / 24.0);
        assert!(params.cos > 0.0, "morning light from +x");
        let map = Lightmap::compute(&heights, side, &params);
        let row = &map.sun[10 * side..11 * side];
        assert_eq!(row[15], 0, "behind the wall (towards -x) is dark");
        assert!(row[25] > 100, "the sun side is lit: {}", row[25]);
        // The sky plane dips next to the wall.
        assert!(map.sky[10 * side + 18] < map.sky[10 * side + 5]);
    }

    #[test]
    fn the_horizon_hull_finds_the_steepest_rise() {
        let mut hull = Vec::new();
        assert_eq!(horizon_rise(&mut hull, 0.0, 100.0), 0.0);
        assert_eq!(horizon_rise(&mut hull, 1.0, 50.0), 50.0);
        let r = horizon_rise(&mut hull, 2.0, 0.0);
        assert!((r - 50.0).abs() < 1e-5, "{r}");
        let r = horizon_rise(&mut hull, 10.0, 0.0);
        assert!((r - 10.0).abs() < 1e-5, "{r}");
    }
}

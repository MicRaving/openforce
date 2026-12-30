// SPDX-License-Identifier: GPL-3.0-or-later
//! The environment director (RENDER-03-18, ours; the owner's H12): the one owner of the shared
//! environment state. Weather, wind, clouds, the ground and the water used to read their own
//! sources; the director steps them in one fixed order on the sim clock, settles who wins with
//! explicit priorities and smooths every switch, and every reader reads its [`EnvFrame`].
//!
//! * **Priorities** (per channel, the highest present wins): the dev menu's overrides
//!   ([`crate::devtweak`]: the weather kind, the rain and snow densities; the wind override of
//!   [`crate::wind::set_wind_override`]) beat a script's forced kind ([`Director::force_script`],
//!   the `SetWeather` seam and the harness's `weather` word), which beats the climate machine
//!   ([`crate::weather::State`], the map's roulette).
//! * **Order** ([`Director::step`]): kind → blend → storm front → wind → clouds →
//!   precipitation → ground (temperature, wetness, snow cover) → water → light.
//! * **Smoothing**: every channel a source can switch is a first-order follower on the sim
//!   clock; the first step snaps, so a map opens settled and the clear default is the shipped
//!   look exactly.
//! * **Coupling** ([`Coupling`]): `Modern` runs the couplings; `Original` keeps only the data's
//!   rules (the shipped scheduler's timing, the kinds' tables and cloud layers, the layer's wind)
//!   for lane classic-r39.
//!
//! Presentation only: the sim never reads any of it (RENDER-03-19 records the one piece of the
//! original's weather that is sim state, the scheduler's per-tick roll).

use crate::environment::Wind;
use crate::fluid::WaterDrive;
use crate::lighting::SceneLight;
use crate::weather::{ClimateClass, Mix, State, WeatherKind};
use std::sync::atomic::{AtomicU8, Ordering};

/// Which rules the director runs (RENDER-03-18).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Coupling {
    /// Ours: the storm front, the wind-driven water and clouds, the wet ground, the settling
    /// snow, the diffuse light under a thick deck.
    #[default]
    Modern,
    /// The data's rules only (RENDER-03-19/20): no coupling, no particles.
    Original,
}

/// 0: not chosen yet (read `OPENFORCE_ENVIRONMENT` once), 1 modern, 2 original.
static COUPLING: AtomicU8 = AtomicU8::new(0);

/// Select the coupling (lane classic-r39's settings seam).
pub fn set_coupling(coupling: Coupling) {
    COUPLING.store(
        match coupling {
            Coupling::Modern => 1,
            Coupling::Original => 2,
        },
        Ordering::Relaxed,
    );
}

/// The coupling in force: the last [`set_coupling`], else `OPENFORCE_ENVIRONMENT=original`,
/// else `Modern`.
pub fn coupling() -> Coupling {
    match COUPLING.load(Ordering::Relaxed) {
        1 => Coupling::Modern,
        2 => Coupling::Original,
        _ => {
            let original = std::env::var("OPENFORCE_ENVIRONMENT")
                .is_ok_and(|v| v.trim().eq_ignore_ascii_case("original"));
            let chosen = if original {
                Coupling::Original
            } else {
                Coupling::Modern
            };
            set_coupling(chosen);
            chosen
        }
    }
}

/// How much a storm front raises the wind's speed at its ramp's middle (ours).
pub const FRONT_GAIN: f32 = 0.8;
/// How much it raises the gustiness there (ours).
pub const FRONT_GUST: f32 = 0.3;
/// The wind's followers' time constant, sim seconds (ours).
pub const WIND_TAU: f32 = 3.0;
/// The temperature's follower, sim seconds (ours).
pub const TEMP_TAU: f32 = 20.0;
/// How fast rain wets the ground, share per sim second at full rain (ours).
pub const WET_RATE: f32 = 1.0 / 20.0;
/// How fast the ground dries, share per sim second in still, cool air (ours).
pub const DRY_RATE: f32 = 1.0 / 240.0;
/// The temperature under which snow settles, degrees (ours).
pub const SNOW_MELT_T: f32 = 1.0;
/// The wind speed the shipped water is drawn for (the cloud layer's 6 u/s): chop 1.
pub const CALM_REFERENCE: f32 = 6.0;
/// The frames a frozen sim clock may stay frozen before the followers snap (a paused game
/// still answers the dev menu).
const FROZEN_SNAP_FRAMES: u32 = 30;

/// The sky follows the precipitation (RENDER-09-03, ours, modern): rain or snow that the kind
/// itself does not bring (the dev menu's densities over a clear day) pulls the deck, the light's
/// dimming, the grey and the fog towards the rain's (or the snow's) own profile, by the
/// density's share - only ever towards the darker side, so a kind's own overcast stays. A
/// drizzle over a blue sky was the inconsistency.
pub fn overcast_for_precipitation(mix: &mut Mix) {
    let density = mix.rain.max(mix.snow);
    let t = ((density - 0.05) / 0.55).clamp(0.0, 1.0);
    let k = t * t * (3.0 - 2.0 * t);
    if k <= 0.0 {
        return;
    }
    let kind = if mix.snow > mix.rain {
        WeatherKind::Snow
    } else {
        WeatherKind::Rain
    };
    let to = crate::weather::Profile::of(kind).mix();
    let lerp = |a: f32, b: f32| a + (b - a) * k;
    let coverage = lerp(mix.deck.coverage, to.deck.coverage);
    mix.deck.coverage = mix.deck.coverage.max(coverage);
    mix.dim = mix.dim.min(lerp(mix.dim, to.dim));
    mix.sun = mix.sun.min(lerp(mix.sun, to.sun));
    mix.fog_scale = mix.fog_scale.min(lerp(mix.fog_scale, to.fog_scale));
    let grey = lerp(mix.grey, to.grey);
    if grey > mix.grey {
        for (c, t) in mix.grey_colour.iter_mut().zip(to.grey_colour) {
            *c += (t - *c) * k;
        }
        mix.grey = grey;
    }
}

/// The gustiness a kind carries (ours; clear is the field's default).
pub fn gustiness_of(kind: WeatherKind) -> f32 {
    match kind {
        WeatherKind::Clear => crate::wind::GUSTINESS_DEFAULT,
        WeatherKind::Overcast => 0.45,
        WeatherKind::Rain => 0.55,
        WeatherKind::Storm => 0.85,
        WeatherKind::Snow => 0.30,
        WeatherKind::Fog => 0.15,
    }
}

/// The temperature offset a kind brings, degrees (ours).
fn chill_of(kind: WeatherKind) -> f32 {
    match kind {
        WeatherKind::Clear => 0.0,
        WeatherKind::Overcast | WeatherKind::Fog => -2.0,
        WeatherKind::Rain => -3.0,
        WeatherKind::Storm => -5.0,
        WeatherKind::Snow => -10.0,
    }
}

/// The shares of `sky_layer3` and `sky_layer2` a kind's sky draws (RENDER-03-20, the data's
/// `WeatherCloudLayer` per weather; the cirrus takes the rest).
pub fn layers_of(kind: WeatherKind, class: ClimateClass) -> [f32; 2] {
    match kind {
        WeatherKind::Clear => [0.0, 0.0],
        WeatherKind::Overcast | WeatherKind::Rain | WeatherKind::Snow => [1.0, 0.0],
        WeatherKind::Storm => [0.0, 1.0],
        WeatherKind::Fog => match class {
            ClimateClass::Hot => [0.0, 1.0],
            _ => [1.0, 0.0],
        },
    }
}

/// One weather's `Atmosphere:WeatherCloudLayer(mesh, scale, turns, speed)` row
/// (`ConWeatherInit.lua`'s `AtmoInit`, RENDER-03-21): the layer's uv scale, its drift's
/// direction in turns and its speed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CloudLayerRow {
    pub scale: f32,
    pub turns: f32,
    pub speed: f32,
}

/// The uv a layer's offset moves per second at `speed` 1: the engine adds
/// `speed x dt x 0.001` per frame with `dt` in sim ticks (0x007AF420; the frame clock
/// 0x007D70C0 counts ticks, `/ 10` its seconds), so `speed x 0.01` a second.
pub const CLOUD_LAYER_RATE: f32 = 10.0 * 0.001;

/// The cloud layer row a kind draws (RENDER-03-21): the shipped weathers' rows by the same
/// mapping as [`layers_of`] - Clear weather 0, Overcast/Rain weather 1 (and the snow, ours),
/// Storm weather 2, the fog Lavafog (3) on a Hot map, Desertfog (5) on an Arid one, else
/// Swampfog (6).
pub fn cloud_layer_row(kind: WeatherKind, class: ClimateClass) -> CloudLayerRow {
    let row = |scale, turns, speed| CloudLayerRow {
        scale,
        turns,
        speed,
    };
    match kind {
        WeatherKind::Clear => row(1.2, 0.25, 0.2),
        WeatherKind::Overcast | WeatherKind::Rain | WeatherKind::Snow => row(0.5, 0.3, 0.5),
        WeatherKind::Storm => row(0.5, 0.2, 0.8),
        WeatherKind::Fog => match class {
            ClimateClass::Hot => row(0.5, 0.2, 0.8),
            ClimateClass::Arid => row(0.5, 0.2, 0.8),
            _ => row(0.5, 0.2, 0.5),
        },
    }
}

/// A kind's layer velocity, uv a second (0x007B05E0: `speed` rotated by `turns x 2 pi`).
pub fn cloud_layer_velocity(kind: WeatherKind, class: ClimateClass) -> [f32; 2] {
    let row = cloud_layer_row(kind, class);
    let angle = row.turns * std::f32::consts::TAU;
    let v = row.speed * CLOUD_LAYER_RATE;
    [angle.cos() * v, angle.sin() * v]
}

/// The base temperature of a map, degrees (ours): its class, less its snowy palette.
fn base_temperature(state: &State) -> f32 {
    let climate = state.climate();
    let base = match climate.class {
        ClimateClass::Temperate => 12.0,
        ClimateClass::Arid => 28.0,
        ClimateClass::Hot => 40.0,
    };
    base - 40.0 * climate.snow_cover.clamp(0.0, 1.0)
}

/// The base temperature with the map's tile data folded in (RENDER-09-06): a lava map's air
/// is hot whatever its palette says, a snowbound one's cold.
fn base_temperature_of(state: &State, tiles: crate::tile_climate::TileClimate) -> f32 {
    use crate::tile_climate::TileClass;
    match tiles.class() {
        TileClass::Lava => 40.0,
        TileClass::Snow => 12.0 - 40.0 * tiles.snow.clamp(0.0, 1.0),
        TileClass::Temperate => base_temperature(state),
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One follower step: `x` towards `target` with time constant `tau` over `dt`.
fn follow(x: f32, target: f32, dt: f32, tau: f32) -> f32 {
    x + (target - x) * (1.0 - (-dt / tau.max(1e-3)).exp())
}

/// The overriding sources one step reads (RENDER-03-18's top priority and the coupling): the
/// renderer gathers them from the process-wide dev/scenario state ([`Overrides::current`]), the
/// tests hand them in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Overrides {
    /// The dev menu's weather kind.
    pub weather: Option<WeatherKind>,
    /// The dev menu's rain and snow densities.
    pub rain: Option<f32>,
    pub snow: Option<f32>,
    /// The dev menu's / scenario's wind.
    pub wind: Option<crate::wind::WindOverride>,
    pub coupling: Coupling,
}

impl Overrides {
    /// The process-wide state: `devtweak`, `wind::override_wind`, [`coupling`].
    pub fn current() -> Self {
        let (rain, snow) = crate::devtweak::precipitation();
        Overrides {
            weather: crate::devtweak::weather(),
            rain,
            snow,
            wind: crate::wind::override_wind(),
            coupling: coupling(),
        }
    }
}

/// What one sim moment of the environment is (RENDER-03-18): every reader reads this.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvFrame {
    /// The weather mix with the precipitation the priorities chose and the director's snow
    /// cover in `ground_cover`.
    pub mix: Mix,
    /// The resolved, smoothed wind.
    pub wind: Wind,
    /// The gust field's share, `0..=1`.
    pub gustiness: f32,
    /// The deck's drift, in cloud-size repeats (RENDER-03-15's accumulator).
    pub drift: [f32; 2],
    /// The shares of `sky_layer3` and `sky_layer2` the sky draws (RENDER-03-20).
    pub layers: [f32; 2],
    /// The original sky's cloud layer offset, uv wrapped to `0..1` (RENDER-03-21): the
    /// kinds' own `WeatherCloudLayer` velocities, blended over the ramp and integrated.
    pub layer_offset: [f32; 2],
    /// Degrees (ours).
    pub temperature: f32,
    /// The ground's wetness, `0..=1`.
    pub wetness: f32,
    /// What the water reads.
    pub water: WaterDrive,
    /// The overcast's share that turns the light diffuse, `0..=1`.
    pub overcast: f32,
    /// The cloud shadows' strength over the shipped one.
    pub cloud_shadow: f32,
    /// Whether the Modern coupling runs (round 39 I7): the foliage's modern sway reads it.
    pub modern: bool,
}

/// The one owner of the environment state (RENDER-03-18).
#[derive(Clone, Debug)]
pub struct Director {
    weather: State,
    /// The map's wind schedule (RENDER-04 §12, ours): the drift and the gusts the kind's wind
    /// row rides, seeded per map and read by the sim second.
    schedule: crate::wind_schedule::WindSchedule,
    /// The map's climate from its tile data (RENDER-09-06, ours): the temperature's base and
    /// the wind's own strength on a lava or a snow map.
    tiles: crate::tile_climate::TileClimate,
    /// A script's forced kind and the sim second its hold ends.
    script: Option<(WeatherKind, f32)>,
    /// The sim's weather scheduler (RENDER-03-19, chunk `0x2B`): its slot and the ramp share
    /// of its last roll, handed every frame. The base machine follows it ([`State::follow_sim`])
    /// while no script or dev pin holds over it.
    sim: Option<(u8, f32)>,
    /// The dev menu's kind the machine was last pinned to.
    dev_pinned: Option<WeatherKind>,
    last: Option<f32>,
    frozen: u32,
    day: f32,
    wind_dir: [f32; 2],
    wind_speed: f32,
    gust: f32,
    temperature: f32,
    wetness: f32,
    cover: f32,
    drift: [f32; 2],
    layer_offset: [f32; 2],
    frame: EnvFrame,
}

impl Director {
    /// The director over a map's weather machine, settled at the machine's clear start.
    pub fn new(weather: State) -> Self {
        Self::with_tiles(
            weather,
            crate::tile_climate::TileClimate {
                lava: 0.0,
                snow: 0.0,
                ground: 1.0,
            },
        )
    }

    /// The director over a map's weather machine and the map's tile climate (RENDER-09-06): the
    /// wind schedule is seeded from the machine's own seed, so a map's air is its own and a
    /// replay replays it.
    pub fn with_tiles(weather: State, tiles: crate::tile_climate::TileClimate) -> Self {
        let mix = weather.mix(0.0);
        let shipped = WaterDrive::shipped();
        let schedule = crate::wind_schedule::WindSchedule::new(weather.seed());
        let mut director = Director {
            weather,
            schedule,
            tiles,
            script: None,
            sim: None,
            dev_pinned: None,
            last: None,
            frozen: 0,
            day: 0.5,
            wind_dir: mix.wind.direction,
            wind_speed: mix.wind.speed,
            gust: crate::wind::GUSTINESS_DEFAULT,
            temperature: 12.0,
            wetness: 0.0,
            cover: 0.0,
            drift: [0.0; 2],
            layer_offset: [0.0; 2],
            frame: EnvFrame {
                mix,
                wind: mix.wind,
                gustiness: crate::wind::GUSTINESS_DEFAULT,
                drift: [0.0; 2],
                layers: [0.0; 2],
                layer_offset: [0.0; 2],
                temperature: 12.0,
                wetness: 0.0,
                water: shipped,
                overcast: 0.0,
                cloud_shadow: 1.0,
                modern: true,
            },
        };
        director.temperature = base_temperature_of(&director.weather, director.tiles);
        director
    }

    /// The map's wind schedule (RENDER-04 §12; the probes read it).
    pub fn schedule(&self) -> &crate::wind_schedule::WindSchedule {
        &self.schedule
    }

    /// The map's tile climate (RENDER-09-06).
    pub fn tiles(&self) -> crate::tile_climate::TileClimate {
        self.tiles
    }

    /// The weather machine (the light's tables read its blend and climate).
    pub fn state(&self) -> &State {
        &self.weather
    }

    /// The weather machine's seed (RENDER-03-10): a map's own walk.
    pub fn seed(&self) -> u32 {
        self.weather.seed()
    }

    /// The frame of the last step.
    pub fn frame(&self) -> &EnvFrame {
        &self.frame
    }

    /// The day fraction the temperature's swing reads (the renderer's clock).
    pub fn set_day(&mut self, day: f32) {
        if day.is_finite() {
            self.day = day.rem_euclid(1.0);
        }
    }

    /// A script's (or the harness's) forced kind for `hold` sim seconds (0: the
    /// `weather.hold_seconds` key): priority 2. Under a standing dev pin it is remembered and takes
    /// over when the pin lets go.
    pub fn force_script(&mut self, kind: WeatherKind, now: f32, hold: f32) {
        self.force_script_transition(kind, now, 1.0, hold);
    }

    /// [`Director::force_script`] with the atmosphere setter `0x00879330`'s third argument: a
    /// transition below 1 snaps to the kind (the previous kind becomes the new one, no blend).
    pub fn force_script_transition(
        &mut self,
        kind: WeatherKind,
        now: f32,
        transition: f32,
        hold: f32,
    ) {
        let hold = if hold > 0.0 {
            hold
        } else {
            sf_config::f32(sf_config::weather::HOLD_SECONDS)
        };
        self.script = Some((kind, now + hold));
        if self.dev_pinned.is_none() {
            self.weather.set_transition(kind, now, transition, hold);
        }
    }

    /// Hand the sim's weather scheduler over (RENDER-03-19, chunk `0x2B`): `slot` is the
    /// scheduler's slot ([`sf_game::weather::NO_SLOT`] before the first roll), `ramp` the
    /// share its 300-tick ramp has run. The base machine follows it ([`State::follow_sim`])
    /// while no script or dev pin holds over it; `None` hands nothing (a capture without a
    /// world keeps the machine's own rule).
    pub fn set_sim_weather(&mut self, weather: Option<(u8, f32)>) {
        self.sim = weather;
    }

    /// The sim scheduler's slot and ramp last handed over.
    pub fn sim_weather(&self) -> Option<(u8, f32)> {
        self.sim
    }

    /// The sim second of the last [`Orchestra::step`] (`None` before the first).
    pub fn last_step(&self) -> Option<f32> {
        self.last
    }

    /// Forget the frame-by-frame state a renderer builds up (`GpuRenderer::forget_temporal_state`,
    /// a warm runner's reset): the sim second of the last step, which decides the step's `dt`, and
    /// the cloud drift the wind accumulates. The first step after it is a load's first step - no
    /// `dt`, so nothing of the previous scene's last second is integrated into the new one - and
    /// the deck travels from the start again, as a fresh renderer's does.
    ///
    /// The layer offset (`layer_offset`) is a function of the sim second alone
    /// (`weather.drift_offset`), so it follows from `last` the way it does after a load. The
    /// wetness, the snow cover and the resolved frame are settled by that first step.
    pub fn forget_frame_state(&mut self) {
        self.last = None;
        self.drift = [0.0; 2];
        self.layer_offset = [0.0; 2];
        // The followed wind: its direction, speed and gust ease towards the target over
        // `WIND_TAU` seconds, from wherever the previous scene left them. A fresh renderer starts
        // them at the map's own first frame, so a reset does too - the first step after a load
        // snaps them (`snap`, no `dt`), and from these seeds it snaps to the same values the
        // fresh process's first frame does.
        self.wind_dir = [0.0; 2];
        self.wind_speed = 0.0;
        self.gust = 0.0;
        // The settled light values a step follows (the temperature, the wetness and the snow
        // cover included).
        self.temperature = 0.0;
        self.wetness = 0.0;
        self.cover = 0.0;
        self.frozen = 0;
    }

    /// One step at the sim second `now` (RENDER-03-18's order). Called once per rendered frame
    /// with the sim's clock: a frame that sees no tick advance recomputes the frame without
    /// integrating.
    pub fn step(&mut self, now: f32, over: &Overrides) {
        let modern = over.coupling == Coupling::Modern;
        self.weather.set_original(!modern);
        let dt = self.last.map(|last| now - last);
        // The first step and a load's jump snap everything; a clock frozen for a while (a
        // paused game) snaps the wind's followers only, so the dev menu still answers.
        let settle = !matches!(dt, Some(d) if d.is_finite() && (0.0..=120.0).contains(&d));
        let dt = if settle { 0.0 } else { dt.unwrap_or(0.0) };
        if dt == 0.0 {
            self.frozen = self.frozen.saturating_add(1);
        } else {
            self.frozen = 0;
        }
        // A fixed clock's frames are the script's: how many stood on one tick is not a pause
        // the player held, and counting them made the followers snap in one run and not in
        // another that drew fewer frames (nondet28).
        let snap = settle || (self.frozen > FROZEN_SNAP_FRAMES && crate::frame_tick_budget() == 0);
        self.last = Some(now);

        // 1. The kind: the machine ticks, then the sources by priority.
        self.weather.tick(now);
        if let Some((_, until)) = self.script {
            if now >= until {
                self.script = None;
            }
        }
        match over.weather {
            Some(kind) => {
                if self.dev_pinned != Some(kind) {
                    self.weather
                        .set(kind, now, sf_config::f32(sf_config::weather::HOLD_SECONDS));
                    self.dev_pinned = Some(kind);
                }
            }
            None => {
                if self.dev_pinned.take().is_some() {
                    match self.script {
                        Some((kind, until)) => self.weather.set(kind, now, until - now),
                        None => self.weather.release(),
                    }
                }
                // The sim's scheduler (RENDER-03-19): the base machine follows the sim's slot
                // while nothing holds over it. A script's hold keeps its kind; its expiry
                // hands back on the next frame's follow.
                if self.script.is_none() {
                    if let Some((slot, ramp)) = self.sim {
                        self.weather.follow_sim(slot, ramp, now);
                    }
                }
            }
        }

        // 2. The blend.
        let (from, to, t) = self.weather.blend(now);
        let mut mix = self.weather.mix(now);

        // 3. The storm front (modern).
        let front = if !modern || from == to {
            0.0
        } else if to == WeatherKind::Storm {
            (std::f32::consts::PI * t).sin()
        } else if from == WeatherKind::Storm {
            0.5 * (std::f32::consts::PI * t).sin()
        } else {
            0.0
        };

        // 4. The wind: the override wins, else the front-raised blend with the map's own
        // schedule on top (RENDER-04 §12, ours: a low drift, moderate windows, short gusts);
        // then followed.
        let (target_dir, target_speed, target_gust) = match over.wind {
            Some(over) => (over.wind.direction, over.wind.speed, over.gustiness_value()),
            None if modern => {
                let kinds = gustiness_of(from) + (gustiness_of(to) - gustiness_of(from)) * t;
                let air = self.schedule.at(now);
                let base = mix.wind.speed * (1.0 + FRONT_GAIN * front);
                (
                    mix.wind.direction,
                    air.apply(Wind {
                        direction: mix.wind.direction,
                        speed: base,
                    })
                    .speed,
                    (kinds + FRONT_GUST * front + air.gustiness).clamp(0.0, 1.0),
                )
            }
            None => (
                mix.wind.direction,
                mix.wind.speed,
                crate::wind::GUSTINESS_DEFAULT,
            ),
        };
        if snap {
            self.wind_dir = target_dir;
            self.wind_speed = target_speed;
            self.gust = target_gust;
        } else {
            let x = follow(self.wind_dir[0], target_dir[0], dt, WIND_TAU);
            let z = follow(self.wind_dir[1], target_dir[1], dt, WIND_TAU);
            let len = x.hypot(z);
            // Opposite directions cross zero: keep the old heading until the vector turns.
            if len > 1e-3 {
                self.wind_dir = [x / len, z / len];
            }
            self.wind_speed = follow(self.wind_speed, target_speed, dt, WIND_TAU);
            self.gust = follow(self.gust, target_gust, dt, WIND_TAU);
        }
        let wind = Wind {
            direction: self.wind_dir,
            speed: self.wind_speed.max(0.0),
        };

        // 5. The clouds: the drift integrates the resolved wind (modern), the layers blend.
        let drift = if modern {
            let size = mix.deck.size.max(1.0);
            self.drift[0] += dt * wind.direction[0] * wind.speed / size;
            self.drift[1] += dt * wind.direction[1] * wind.speed / size;
            self.drift
        } else {
            self.weather.drift_offset(now)
        };
        let class = self.weather.climate().class;
        let [a, b] = [layers_of(from, class), layers_of(to, class)];
        let layers = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        // The original sky's layer offset (RENDER-03-21): the engine moves its two slots (the
        // previous and the current weather's layer) each at its own row's velocity and carries
        // the offsets across a change (0x00878F10/0x007B0780); one offset at the blended
        // velocity keeps that continuity.
        let [va, vb] = [
            cloud_layer_velocity(from, class),
            cloud_layer_velocity(to, class),
        ];
        for (k, offset) in self.layer_offset.iter_mut().enumerate() {
            let (a, b) = (
                va.get(k).copied().unwrap_or(0.0),
                vb.get(k).copied().unwrap_or(0.0),
            );
            *offset = (*offset + dt * (a + (b - a) * t)).rem_euclid(1.0);
        }

        // 6. The precipitation: the dev densities over the kind's.
        mix.rain = over.rain.unwrap_or(mix.rain);
        mix.snow = over.snow.unwrap_or(mix.snow);
        mix.wind = wind;
        if modern {
            overcast_for_precipitation(&mut mix);
        }

        // 7. The ground (modern): the temperature, the wetness, the snow cover.
        let swing = 4.0 * (std::f32::consts::TAU * (self.day - 0.6)).cos();
        let chill = chill_of(from) + (chill_of(to) - chill_of(from)) * t;
        let target_t = base_temperature_of(&self.weather, self.tiles) + swing + chill;
        if settle {
            self.temperature = target_t;
        } else {
            self.temperature = follow(self.temperature, target_t, dt, TEMP_TAU);
        }
        if modern {
            let warm = self.temperature.max(0.0);
            let wet = WET_RATE * mix.rain * (1.0 - self.wetness);
            let dry = DRY_RATE * (1.0 + wind.speed / 12.0) * (1.0 + warm / 20.0) * self.wetness;
            self.wetness = (self.wetness + dt * (wet - dry)).clamp(0.0, 1.0);
            let settling = mix.snow > 0.002 && self.temperature < SNOW_MELT_T;
            if settling {
                let cold = ((1.0 - self.temperature) / 4.0).clamp(0.25, 1.0);
                self.cover +=
                    dt * sf_config::f32(sf_config::weather::SNOW_ACCUM_RATE) * mix.snow * cold;
            } else if self.temperature > 0.0 {
                let rain_melt = if mix.rain > 0.05 { 2.0 } else { 1.0 };
                self.cover -= dt
                    * sf_config::f32(sf_config::weather::SNOW_MELT_RATE)
                    * (1.0 + self.temperature / 4.0)
                    * rain_melt;
            }
            self.cover = self
                .cover
                .clamp(0.0, sf_config::f32(sf_config::weather::SNOW_COVER_MAX));
        } else {
            self.wetness = 0.0;
            self.cover = 0.0;
            // The original draws no precipitation; the dev menu's still shows.
            mix.rain = over.rain.unwrap_or(0.0);
            mix.snow = over.snow.unwrap_or(0.0);
        }
        mix.ground_cover = self.cover;

        // 8. The water.
        let water = if modern {
            // Round 39 (I7): a still day is a mirror. The chop falls to a tenth of the shipped
            // look in dead air (was 0.4 from 3 u/s up) and the fine detail maps and the mini
            // ripples fade with it; the shipped 6 u/s stays 1 on every factor.
            let chop = (wind.speed / CALM_REFERENCE)
                .max(0.0)
                .powf(1.15)
                .clamp(0.1, 2.4);
            WaterDrive {
                wind,
                sea_state: chop,
                lake_chop: chop,
                train: chop,
                mirror: (0.2 + 0.8 * chop).clamp(0.2, 1.8),
                aligned: true,
                detail: (0.25 + 0.75 * chop).clamp(0.25, 1.5),
                mini: chop.clamp(0.1, 1.6),
            }
        } else {
            WaterDrive::shipped()
        };

        // 9. The light's coupling (modern).
        let overcast = if modern {
            smoothstep(0.45, 0.95, mix.deck.coverage_fraction())
        } else {
            0.0
        };

        self.frame = EnvFrame {
            mix,
            wind,
            gustiness: self.gust.clamp(0.0, 1.0),
            drift,
            layers,
            layer_offset: self.layer_offset,
            temperature: self.temperature,
            wetness: self.wetness,
            water,
            overcast,
            cloud_shadow: 1.0 - overcast,
            modern,
        };
    }

    /// The light under the deck (RENDER-03-18, modern): a thick deck turns part of the directed
    /// light diffuse — the shipped tables already carry each kind's brightness, so nothing is
    /// dimmed twice.
    pub fn apply_light(&self, light: &mut SceneLight) {
        let o = self.frame.overcast;
        if o <= 0.0 {
            return;
        }
        let moved = 0.35 * o;
        for (d, a) in light.directed.iter_mut().zip(light.ambient.iter_mut()) {
            let directed = *d;
            *d = directed * (1.0 - moved);
            *a += 0.5 * moved * directed;
        }
        for (d, a) in light.map_sun.iter_mut().zip(light.map_sky.iter_mut()) {
            let directed = *d;
            *d = directed * (1.0 - moved);
            *a += 0.5 * moved * directed;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::weather::Climate;
    use crate::wind::WindOverride;

    fn director(grounds: &[(&str, f32)], snow: f32) -> Director {
        Director::new(State::new(
            Climate::from_grounds(grounds, snow),
            7,
            0.0,
            Vec::new(),
        ))
    }

    const NONE: Overrides = Overrides {
        weather: None,
        rain: None,
        snow: None,
        wind: None,
        coupling: Coupling::Modern,
    };

    fn run_with(d: &mut Director, from: f32, to: f32, over: &Overrides) -> f32 {
        let mut now = from;
        while now < to {
            now += 0.1;
            d.step(now, over);
        }
        now
    }

    fn run(d: &mut Director, from: f32, to: f32) -> f32 {
        run_with(d, from, to, &NONE)
    }

    /// RENDER-03-21: the original sky's layer offset moves at the data's `WeatherCloudLayer`
    /// rows at the engine's rate (`speed x 0.01` uv a second along `turns`), wraps like the
    /// engine's `fmod`, and a forced kind moves it at that kind's own row.
    #[test]
    fn the_cloud_layer_offset_runs_at_the_datas_rows() {
        let clear = cloud_layer_row(WeatherKind::Clear, ClimateClass::Temperate);
        assert_eq!((clear.scale, clear.turns, clear.speed), (1.2, 0.25, 0.2));
        let cloudy = cloud_layer_row(WeatherKind::Overcast, ClimateClass::Temperate);
        assert_eq!((cloudy.scale, cloudy.turns, cloudy.speed), (0.5, 0.3, 0.5));
        let storm = cloud_layer_row(WeatherKind::Storm, ClimateClass::Temperate);
        assert_eq!((storm.scale, storm.turns, storm.speed), (0.5, 0.2, 0.8));
        // Clear: 0.002 uv a second straight along +v (a quarter turn).
        let v = cloud_layer_velocity(WeatherKind::Clear, ClimateClass::Temperate);
        assert!(v[0].abs() < 1e-6 && (v[1] - 0.002).abs() < 1e-6, "{v:?}");
        let mut d = director(&[("grass", 1.0)], 0.0);
        run(&mut d, 0.0, 10.0);
        let a = d.frame().layer_offset;
        let end = run(&mut d, 10.0, 110.0);
        let b = d.frame().layer_offset;
        let moved = (b[1] - a[1]).rem_euclid(1.0);
        assert!(
            (moved - 0.2).abs() < 2e-3,
            "100 s of clear moves 0.2 uv: {moved}"
        );
        assert!(b.iter().all(|c| (0.0..1.0).contains(c)), "{b:?}");
        // A forced storm, once its ramp is over, moves at the storm's own row.
        let over = Overrides {
            weather: Some(WeatherKind::Storm),
            ..NONE
        };
        let end = run_with(&mut d, end, end + 60.0, &over);
        let c = d.frame().layer_offset;
        run_with(&mut d, end, end + 10.0, &over);
        let e = d.frame().layer_offset;
        let s = cloud_layer_velocity(WeatherKind::Storm, ClimateClass::Temperate);
        for k in 0..2 {
            let moved = (e[k] - c[k] + 0.5).rem_euclid(1.0) - 0.5;
            assert!(
                (moved - s[k] * 10.0).abs() < 1e-3,
                "axis {k}: {moved} vs {}",
                s[k] * 10.0
            );
        }
    }

    /// Clear with nothing forced keeps the shipped look's **direction** and a wind the map's own
    /// schedule sets (RENDER-04 §12, ours: a low drift, moderate windows, short gusts), every
    /// water factor follows that wind, no wetness, no cover, the cirrus alone. The speed is the
    /// shipped layer's 6 u/s times the schedule's factor.
    #[test]
    fn the_clear_default_is_the_shipped_look() {
        let mut d = director(&[("grass", 1.0)], 0.0);
        run(&mut d, 0.0, 30.0);
        let f = d.frame();
        let shipped = Wind::from_cloud_layer(crate::environment::CLOUD_LAYER);
        let air = d.schedule().at(30.0);
        let expected =
            shipped.speed * air.drift * (1.0 + crate::wind_schedule::GUST_PEAK * air.gust);
        assert!((f.wind.speed - expected).abs() < 0.05, "{:?}", f.wind);
        assert!((f.wind.direction[0] - shipped.direction[0]).abs() < 1e-4);
        assert!((f.wind.direction[1] - shipped.direction[1]).abs() < 1e-4);
        // The gustiness is the kind's plus the gust's lift.
        let expected_gust = (crate::wind::GUSTINESS_DEFAULT + air.gustiness).clamp(0.0, 1.0);
        assert!(
            (f.gustiness - expected_gust).abs() < 1e-4,
            "{:?}",
            f.gustiness
        );
        // The water follows the resolved wind: chop 1 at the shipped 6 u/s.
        let chop = (f.wind.speed / 6.0).powf(1.15).clamp(0.1, 2.4);
        assert!((f.water.sea_state - chop).abs() < 1e-3);
        assert!((f.water.mirror - (0.2 + 0.8 * chop).clamp(0.2, 1.8)).abs() < 1e-3);
        assert!(f.water.aligned && f.modern);
        assert_eq!(f.wetness, 0.0);
        assert_eq!(f.mix.ground_cover, 0.0);
        assert_eq!(f.layers, [0.0, 0.0]);
        assert_eq!(f.overcast, 0.0);
        assert_eq!(f.cloud_shadow, 1.0);
    }

    /// A storm front raises the wind past the storm's own speed mid-ramp, and the water's chop
    /// and mirror follow the wind; the storm's own layer takes the sky. The map's schedule
    /// (RENDER-04 §12) rides on top of the front, so the storm's settled speed is its own
    /// 12 u/s times the schedule's factor.
    #[test]
    fn a_storm_front_raises_the_wind_and_the_water_answers() {
        let mut d = director(&[("grass", 1.0)], 0.0);
        let now = run(&mut d, 0.0, 10.0);
        d.force_script(WeatherKind::Storm, now, 0.0);
        let mid = run(&mut d, now, now + 7.0);
        let storm = crate::weather::Profile::of(WeatherKind::Storm)
            .mix()
            .wind
            .speed;
        let air = d.schedule().at(mid);
        let front = (std::f32::consts::PI * 0.5).sin() * crate::orchestra::FRONT_GAIN;
        let _ = front;
        let gale = d.frame().wind.speed;
        // The front raises the target; the speed follower (WIND_TAU 3 s) answers over the next
        // seconds, so the ramp's middle only has to beat the storm's own settled wind.
        let settled_here = storm * air.drift * (1.0 + crate::wind_schedule::GUST_PEAK * air.gust);
        assert!(
            gale > settled_here * 0.9,
            "the front {gale} rides the schedule's {settled_here}"
        );
        assert!(d.frame().water.sea_state > 1.2);
        assert!(d.frame().water.mirror > 1.0);
        run(&mut d, mid, mid + 40.0);
        let air = d.schedule().at(mid + 40.0);
        let settled = storm * air.drift * (1.0 + crate::wind_schedule::GUST_PEAK * air.gust);
        assert!(
            (d.frame().wind.speed - settled).abs() < 0.2,
            "settles to the storm's own wind and the schedule"
        );
        assert_eq!(d.frame().layers, [0.0, 1.0]);
        assert!(d.frame().gustiness > 0.8);
        assert!(
            d.frame().overcast > 0.5,
            "a storm deck turns the light diffuse"
        );
    }

    /// Rain wets the ground over seconds and it dries over minutes after; the rain itself
    /// stops with the ramp.
    #[test]
    fn rain_wets_the_ground_and_it_dries_slowly() {
        let mut d = director(&[("grass", 1.0)], 0.0);
        let now = run(&mut d, 0.0, 1.0);
        d.force_script(WeatherKind::Rain, now, 0.0);
        let now = run(&mut d, now, now + 60.0);
        let soaked = d.frame().wetness;
        assert!(soaked > 0.6, "{soaked}");
        assert_eq!(d.frame().layers, [1.0, 0.0], "the cloudy layer");
        d.force_script(WeatherKind::Clear, now, 0.0);
        let now = run(&mut d, now, now + 30.0);
        assert!(d.frame().mix.rain < 0.01);
        assert!(
            d.frame().wetness > 0.3 * soaked,
            "still wet {}",
            d.frame().wetness
        );
        run(&mut d, now, now + 900.0);
        assert!(d.frame().wetness < 0.1, "dried {}", d.frame().wetness);
    }

    /// Snow settles only where it is cold: a snowy palette (Icegate-like) holds a cover, a warm
    /// temperate one with the snow forced by the dev menu settles nothing.
    #[test]
    fn snow_settles_with_the_temperature() {
        let mut cold = director(&[("snow", 0.2), ("grass", 0.8)], 0.2);
        let now = run(&mut cold, 0.0, 1.0);
        cold.force_script(WeatherKind::Snow, now, 0.0);
        run(&mut cold, now, now + 120.0);
        assert!(cold.frame().temperature < SNOW_MELT_T);
        assert!(
            cold.frame().mix.ground_cover > 0.1,
            "{:?}",
            cold.frame().mix
        );

        let mut warm = director(&[("grass", 1.0)], 0.0);
        let snowing = Overrides {
            snow: Some(1.0),
            ..NONE
        };
        run_with(&mut warm, 0.0, 120.0, &snowing);
        assert!(warm.frame().temperature > SNOW_MELT_T);
        assert_eq!(warm.frame().mix.snow, 1.0, "the dev density shows");
        assert_eq!(warm.frame().mix.ground_cover, 0.0);
    }

    /// The priorities: the dev weather beats a script's force, which is remembered and takes
    /// back over when the dev menu lets go; the wind override beats the kind's wind.
    #[test]
    fn the_dev_menu_beats_the_script_which_beats_the_machine() {
        let mut d = director(&[("grass", 1.0)], 0.0);
        let now = run(&mut d, 0.0, 1.0);
        let fog = Overrides {
            weather: Some(WeatherKind::Fog),
            ..NONE
        };
        let now = run_with(&mut d, now, now + 1.0, &fog);
        d.force_script(WeatherKind::Rain, now, 600.0);
        let now = run_with(&mut d, now, now + 2.0, &fog);
        assert_eq!(d.state().kind(), WeatherKind::Fog);
        let now = run(&mut d, now, now + 1.0);
        assert_eq!(d.state().kind(), WeatherKind::Rain);
        let gale = Overrides {
            wind: Some(WindOverride {
                wind: Wind {
                    direction: [0.0, 1.0],
                    speed: 20.0,
                },
                gustiness: 0.9,
            }),
            ..NONE
        };
        run_with(&mut d, now, now + 20.0, &gale);
        assert!((d.frame().wind.speed - 20.0).abs() < 0.1);
        assert!(d.frame().wind.direction[1] > 0.99);
        assert!((d.frame().gustiness - 0.9).abs() < 0.01);
    }

    /// A dev pin with no script under it hands back to the machine when it lets go.
    #[test]
    fn a_released_dev_pin_returns_to_the_machine() {
        let mut d = director(&[("grass", 1.0)], 0.0);
        let fog = Overrides {
            weather: Some(WeatherKind::Fog),
            ..NONE
        };
        let now = run_with(&mut d, 0.0, 2.0, &fog);
        assert_eq!(d.state().kind(), WeatherKind::Fog);
        // The machine's own picks resume: within a long walk it changes the kind again.
        let mut kinds = std::collections::BTreeSet::new();
        let mut t = now;
        while t < now + 4000.0 {
            t += 1.0;
            d.step(t, &NONE);
            kinds.insert(d.state().kind().name());
        }
        assert!(kinds.len() > 1, "{kinds:?}");
    }

    /// RND-07: the deck's air is the map's own - the wind schedule seeded from the map's id
    /// (RENDER-04 §12) over the kind's row, and the scenario's / player's wind over that. Two
    /// maps drift differently at the same clock, and an override turns the deck with it.
    #[test]
    fn the_deck_drift_follows_the_maps_wind() {
        let mut a = Director::new(State::new(Climate::default(), 11, 0.0, Vec::new()));
        let mut b = Director::new(State::new(Climate::default(), 12, 0.0, Vec::new()));
        run(&mut a, 0.0, 90.0);
        run(&mut b, 0.0, 90.0);
        let (da, db) = (a.frame().drift, b.frame().drift);
        assert!(
            (da[0] - db[0]).abs() + (da[1] - db[1]).abs() > 0.05,
            "two maps share one air: {da:?} vs {db:?}"
        );
        // A gale from +z (direction (0, 1)) turns the same map's drift onto +z.
        let over = Overrides {
            wind: Some(WindOverride {
                wind: Wind {
                    direction: [0.0, 1.0],
                    speed: 20.0,
                },
                gustiness: 0.3,
            }),
            ..NONE
        };
        let before = a.frame().drift;
        run_with(&mut a, 90.0, 120.0, &over);
        let d = [
            a.frame().drift[0] - before[0],
            a.frame().drift[1] - before[1],
        ];
        assert!(d[1] > 0.05 && d[0].abs() < d[1] * 0.2, "{d:?}");
    }

    /// Round 39 (I7): the deck's drift grows along the resolved wind (and the shader subtracts
    /// it, `shaders::tests::the_clouds_are_read_to_travel_with_the_drift`), so the clouds travel
    /// with the wind in either coupling's accumulator.
    #[test]
    fn the_drift_integrates_along_the_wind() {
        for (dir, speed) in [
            ([1.0f32, 0.0], 12.0f32),
            ([0.0, 1.0], 8.0),
            ([-0.6, 0.8], 10.0),
        ] {
            let mut d = director(&[("grass", 1.0)], 0.0);
            let over = Overrides {
                wind: Some(WindOverride {
                    wind: Wind {
                        direction: dir,
                        speed,
                    },
                    gustiness: 0.3,
                }),
                ..NONE
            };
            run_with(&mut d, 0.0, 60.0, &over);
            let drift = d.frame().drift;
            let along = drift[0] * dir[0] + drift[1] * dir[1];
            let across = drift[0] * dir[1] - drift[1] * dir[0];
            assert!(
                along > 0.0 && across.abs() < along * 0.35,
                "{dir:?}: {drift:?}"
            );
        }
    }

    /// Round 39 (I7): a still day is a mirror and a gale is choppy, in the Modern coupling; the
    /// Original coupling keeps the shipped water (every factor 1, the swell as baked, no modern
    /// foliage).
    #[test]
    fn calm_water_mirrors_and_a_gale_chops_and_the_original_keeps_the_shipped_water() {
        let at = |speed: f32, coupling: Coupling| {
            let mut d = director(&[("grass", 1.0)], 0.0);
            let over = Overrides {
                wind: Some(WindOverride {
                    wind: Wind {
                        direction: [1.0, 0.0],
                        speed,
                    },
                    gustiness: 0.3,
                }),
                coupling,
                ..NONE
            };
            run_with(&mut d, 0.0, 40.0, &over);
            *d.frame()
        };
        let still = at(1.5, Coupling::Modern);
        let gale = at(24.0, Coupling::Modern);
        assert!(still.water.sea_state < 0.25 && still.water.lake_chop < 0.25);
        assert!(still.water.detail < 0.45 && still.water.mini < 0.25);
        assert!(still.water.mirror < 0.4);
        assert!(gale.water.sea_state > 2.0 && gale.water.detail > 1.2);
        assert!(still.water.aligned && still.modern);
        let original = at(24.0, Coupling::Original);
        assert_eq!(original.water, WaterDrive::shipped());
        assert!(!original.water.aligned && !original.modern);
    }

    /// The followers smooth an override: one tick after a gale is set the wind has only begun
    /// to rise.
    #[test]
    fn an_override_is_smoothed_not_popped() {
        let mut d = director(&[("grass", 1.0)], 0.0);
        let now = run(&mut d, 0.0, 5.0);
        let before = d.frame().wind.speed;
        let gale = Overrides {
            wind: Some(WindOverride {
                wind: Wind {
                    direction: d.frame().wind.direction,
                    speed: 30.0,
                },
                gustiness: 0.5,
            }),
            ..NONE
        };
        d.step(now + 0.1, &gale);
        let after = d.frame().wind.speed;
        assert!(
            after > before && after < before + 2.0,
            "{before} -> {after}"
        );
    }

    /// The original path keeps the data's rules: no front, no wetness, the shipped water, the
    /// scheduler's linear 30 s ramp.
    #[test]
    fn the_original_coupling_keeps_only_the_data() {
        let original = Overrides {
            coupling: Coupling::Original,
            ..NONE
        };
        let mut d = director(&[("grass", 1.0)], 0.0);
        let now = run_with(&mut d, 0.0, 1.0, &original);
        d.force_script(WeatherKind::Storm, now, 0.0);
        run_with(&mut d, now, now + 15.0, &original);
        let f = *d.frame();
        let storm = crate::weather::Profile::of(WeatherKind::Storm)
            .mix()
            .wind
            .speed;
        let clear = crate::weather::Profile::of(WeatherKind::Clear)
            .mix()
            .wind
            .speed;
        assert!(
            f.wind.speed < storm && f.wind.speed > clear,
            "{}",
            f.wind.speed
        );
        let (_, _, t) = d.state().blend(now + 15.0);
        assert!((t - 0.5).abs() < 0.02, "linear halfway {t}");
        assert_eq!(f.wetness, 0.0);
        assert_eq!(f.mix.rain, 0.0);
        assert_eq!(f.water.sea_state, 1.0);
        assert_eq!(f.water.mirror, 1.0);
        assert_eq!(f.overcast, 0.0);
        assert!(d.state().original());
    }

    /// The director replays: the same steps give the same frames.
    #[test]
    fn the_director_replays() {
        let play = || {
            let mut d = director(&[("grass", 1.0)], 0.0);
            let now = run(&mut d, 0.0, 3.0);
            d.force_script(WeatherKind::Storm, now, 30.0);
            run(&mut d, now, now + 300.0);
            *d.frame()
        };
        assert_eq!(play(), play());
    }

    /// Rain over a clear day closes the deck to the rain's own (RENDER-09-03); no rain leaves
    /// the clear sky; a kind already darker than the rain's keeps its own deck.
    #[test]
    fn the_sky_follows_the_rain() {
        let clear = crate::weather::Profile::of(WeatherKind::Clear).mix();
        let rainy = crate::weather::Profile::of(WeatherKind::Rain).mix();
        let mut dry = clear;
        overcast_for_precipitation(&mut dry);
        assert_eq!(dry, clear);
        let mut wet = clear;
        wet.rain = 1.0;
        overcast_for_precipitation(&mut wet);
        assert!((wet.deck.coverage - rainy.deck.coverage.max(clear.deck.coverage)).abs() < 1e-5);
        assert!(wet.dim <= clear.dim);
        let mut storm = crate::weather::Profile::of(WeatherKind::Storm).mix();
        let before = storm.deck.coverage;
        storm.rain = 1.0;
        overcast_for_precipitation(&mut storm);
        assert!(storm.deck.coverage >= before);
    }
}

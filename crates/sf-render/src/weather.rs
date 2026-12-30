// SPDX-License-Identifier: GPL-3.0-or-later
//! The weather orchestrator (RENDER-03): the kinds' sky, light, wind, clouds and particles
//! under one state, owned by the map's climate, scriptable by a hold, seeded per map.
//!
//! The shipped data has one weather: weather 0 ("Clear") with its cloud layer
//! `WeatherCloudLayer("sky_layer_cirrus.msh", 1.2, 0.25, 0.2)`, the keys
//! [`crate::lighting::WEATHER_CLEAR`] / [`crate::lighting::SKY_CLEAR`] and no shipped script
//! that switches it (RENDER-01-05). Everything else here is **ours** (`docs/spec/
//! RENDER-03-WEATHER.md` states what is the data's and what is not):
//!
//! * the five remaining kinds are profiles over the clear tables, a kind change blends two
//!   profiles over `weather.transition_seconds`;
//! * the map's [`Climate`] (read from the ground palette) says what it may ever do: a desert
//!   and a lava map never rain or snow, snow only where the palette carries snow cover;
//! * the own machine ([`State::tick`]) walks those kinds on the sim clock, seeded by the map,
//!   and any forced kind ([`State::set`], a script's `SetWeather`) holds for its duration and
//!   expires back to the machine;
//! * snow settles while it falls: a thin cover grows on the ground and melts off
//!   ([`State::tick`] again, `weather.snow_accum_rate`).
//!
//! All weather timing runs on the **sim clock** (the tick's 10 Hz seconds), so a replay runs
//! the machine again identically; the water/cloud clock stays theirs. The same state at the
//! same clock reads identically.
//!
//! The drops and flakes themselves live in [`crate::precip`] (RENDER-09, the world-space
//! particle pass) and the surfaces' answer in [`crate::wetness`] (the maps); this module is
//! the state they read: the kind in force, its blend, the profiles and the climate.

use crate::environment::{CloudDeck, Wind, CLOUD_FEATURE};
use crate::lighting::SceneLight;
use sf_config::{self as cfg, weather};

/// A weather tuning value: the installed one, else its registry default (`docs/CONFIG-REFERENCE.md`,
/// section `weather`).
fn tune(key: cfg::Key) -> f32 {
    cfg::f32(key)
}

/// The kinds the orchestrator knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeatherKind {
    /// The shipped weather 0 (`script/Weather0.lua`, "Clear"): no override.
    Clear,
    /// A closed grey deck, no rain (ours).
    Overcast,
    /// The deck heavy, rain over the camera's view, the water darkened (ours).
    Rain,
    /// The storm: a near-black deck, a gale, the full rain (ours).
    Storm,
    /// Snow over the camera's view, the shores it whitens (ours).
    Snow,
    /// Fog: the view collapses to the fog colour within a stone's throw (ours).
    Fog,
}

impl WeatherKind {
    /// The kind named by a scenario's `weather` word.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "clear" => WeatherKind::Clear,
            "overcast" => WeatherKind::Overcast,
            "rain" => WeatherKind::Rain,
            "storm" => WeatherKind::Storm,
            "snow" => WeatherKind::Snow,
            "fog" => WeatherKind::Fog,
            _ => return None,
        })
    }

    /// The kind's name, as the harness's `weather` word takes it.
    pub fn name(self) -> &'static str {
        match self {
            WeatherKind::Clear => "clear",
            WeatherKind::Overcast => "overcast",
            WeatherKind::Rain => "rain",
            WeatherKind::Storm => "storm",
            WeatherKind::Snow => "snow",
            WeatherKind::Fog => "fog",
        }
    }

    /// All kinds, in the review walk's order.
    pub const ALL: [WeatherKind; 6] = [
        WeatherKind::Clear,
        WeatherKind::Overcast,
        WeatherKind::Rain,
        WeatherKind::Storm,
        WeatherKind::Snow,
        WeatherKind::Fog,
    ];
}

/// The map's own climate (ours, RENDER-03-09): read from the ground palette the map paints
/// itself with (`GroundRows`' texture names, weighted by their share over the map's textured
/// cells). No engine row names a map's weather, so the classes and their thresholds are ours:
/// a desert or a lava map never sees precipitation, snow only where the palette carries snow
/// cover.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Climate {
    /// The dry-vs-wet class the palette carries.
    pub class: ClimateClass,
    /// The palette's snowy share over the map's textured cells, `0..1` (the snow gate).
    pub snow_cover: f32,
}

/// The class the palette says (ours).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClimateClass {
    /// The ordinary case: rain and storms may fall.
    #[default]
    Temperate,
    /// Deserts and dry steppe: no precipitation of any kind.
    Arid,
    /// Volcanic lands: no precipitation, the fog may thicken.
    Hot,
}

/// The keyword sets of the palette classifier (ours; substring matches over the lowercased
/// ground names).
const DESERT_WORDS: [&str; 7] = [
    "desert", "sand", "dune", "waste", "steppe", "sav", "badland",
];
const HOT_WORDS: [&str; 7] = ["lava", "magma", "ash", "volcan", "ember", "coal", "fire"];
const SNOW_WORDS: [&str; 5] = ["snow", "ice", "frost", "wint", "glacier"];

impl Climate {
    /// The share of the textured cells a palette element must reach to set a class (ours).
    pub const ARID_SHARE: f32 = 0.25;
    /// Volcanic grounds are rarer but they name their maps outright.
    pub const HOT_SHARE: f32 = 0.05;
    /// What "notable snow cover" means for snowing (ours): Icegate Marsh's palette carries
    /// 0.147 snow-and-glacier and snows; Greyfell's plain grass carries none and does not.
    pub const SNOW_SHARE: f32 = 0.12;

    /// The climate the map's ground palette carries: `grounds` maps a lowercased ground name
    /// to its weighted share over the map's textured cells; `snow_cover` is the snowy share
    /// outright. A class at its threshold wins over the plainer ones; lava beats sand (a
    /// scorched desert snows nothing).
    pub fn from_grounds(grounds: &[(&str, f32)], snow_cover: f32) -> Self {
        let share = |words: &[&str]| -> f32 {
            grounds
                .iter()
                .filter_map(|(name, share)| {
                    let hit = words.iter().any(|w| name.contains(w));
                    hit.then_some(*share)
                })
                .sum()
        };
        let hot = share(&HOT_WORDS);
        let desert = share(&DESERT_WORDS);
        let class = if hot >= Self::HOT_SHARE {
            ClimateClass::Hot
        } else if desert >= Self::ARID_SHARE {
            ClimateClass::Arid
        } else {
            ClimateClass::Temperate
        };
        Climate { class, snow_cover }
    }

    /// Whether a ground name counts as snow cover to the palette (ours; [`SNOW_WORDS`]).
    pub fn snowy_name(name: &str) -> bool {
        SNOW_WORDS.iter().any(|w| name.contains(w))
    }

    /// Whether rain and storms may fall here.
    pub fn rains(self) -> bool {
        self.class == ClimateClass::Temperate
    }

    /// Whether snow may fall here.
    pub fn snows(self) -> bool {
        self.class == ClimateClass::Temperate && self.snow_cover >= Self::SNOW_SHARE
    }

    /// The kind a request settles to on this climate: a precipitation kind turns to an
    /// overcast on a dry desert or a lava field; snow turns to rain where it may rain, and to
    /// overcast where it may not.
    pub fn clamp(self, kind: WeatherKind) -> WeatherKind {
        match kind {
            WeatherKind::Rain | WeatherKind::Storm => {
                if self.rains() {
                    kind
                } else {
                    WeatherKind::Overcast
                }
            }
            WeatherKind::Snow => {
                if self.snows() {
                    WeatherKind::Snow
                } else if self.rains() {
                    WeatherKind::Rain
                } else {
                    WeatherKind::Overcast
                }
            }
            _ => kind,
        }
    }

    /// The climate with the map's **tile data** folded in (RENDER-09-06, ours): a map whose
    /// cells are mostly lava never rains or snows, one whose cells are mostly snow only snows.
    /// The palette's own verdict still stands where the tiles are ambiguous (a map whose cells
    /// are ordinary ground keeps the palette's class and its snow gate).
    pub fn with_tiles(self, tiles: crate::tile_climate::TileClimate) -> Climate {
        use crate::tile_climate::TileClass;
        match tiles.class() {
            TileClass::Lava => Climate {
                class: ClimateClass::Hot,
                snow_cover: 0.0,
            },
            TileClass::Snow => Climate {
                class: ClimateClass::Temperate,
                // The cells say the map is snowbound; the gate opens whatever the palette names.
                snow_cover: self.snow_cover.max(Self::SNOW_SHARE),
            },
            TileClass::Temperate => self,
        }
    }
}

// The weather's timing and its snow's rates are `sf_config::weather` keys (round 47): the
// defaults are exactly the numbers this module shipped with, and a `tuning.conf` may change them
// (`docs/CONFIG-REFERENCE.md`). The doc comments that explained each number became the key's
// meaning; the ones the reference cannot carry (why 0.45 reads right, why a quarter rate) stay
// here as the note in `snow_cover_max` below.

/// The cover's cap read through the config (the registry default is 0.45, raised after the review:
/// 0.30 read as a dusting on Icegate's snow-palette grounds; 0.45 reads as the settled cover the
/// owner asked for and still leaves the cliffs' stone through the up-facing gate).
fn snow_cover_max() -> f32 {
    tune(weather::SNOW_COVER_MAX)
}

/// One kind's look, as multipliers and colours over the clear tables (ours). A blend between
/// kinds lerps every row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    /// The share of the clear tables' light the weather leaves (objects and landscape alike).
    dim: f32,
    /// The fog and sky taken towards one grey: the share and the colour.
    grey: f32,
    grey_colour: [f32; 3],
    /// How much the fog's reach shrinks: `a` and `d` scale by this, `b` halfway (RENDER-01-10's
    /// shifted curve: the camera's focus keeps its meaning over any kind).
    fog_scale: f32,
    /// The share of the sun disc's alpha that survives the deck.
    sun: f32,
    /// The cloud deck: coverage (per cent), cloud size (world units), drift direction (turns)
    /// and speed (world units a second).
    deck: [f32; 4],
    /// The one wind (RENDER-01-27): direction (turns) and speed (world units a second). The
    /// clear row is the cloud layer's; the rest moves with the kind.
    wind: [f32; 2],
    /// The rain over the camera's view, `0..=1` (a share of the pass's slots).
    rain: f32,
    /// The snow over the camera's view, `0..=1`.
    snow: f32,
    /// What the water answers: the body's darkening and the share the snow's shallows whiten
    /// by. The rain's ripple on the surface rides the rain row the shaders read.
    water: [f32; 2],
}

impl Profile {
    /// The profile of a kind. The rows split in two: the **light residuals** (`dim`, `grey`,
    /// `fog_scale`, `sun`) sit on top of the kind's own key tables — neutral (1/0/1/1) when
    /// the shipped `WeatherN` table already carries the look (RENDER-03-14), ours where no
    /// table exists (snow, the temperate fog) — and the **motion rows** (deck, wind, rain,
    /// snow, water) are the pass's inputs, with the deck's drift and wind rows from
    /// `ConWeatherInit`'s `WeatherCloudLayer` triples where the data speaks.
    pub fn of(kind: WeatherKind) -> Self {
        match kind {
            // Weather 0 itself: the data's layer and keys, nothing added.
            WeatherKind::Clear => Profile {
                dim: 1.0,
                grey: 0.0,
                grey_colour: [0.6; 3],
                fog_scale: 1.0,
                sun: 1.0,
                deck: [8.0, CLOUD_FEATURE, 0.25, 6.0],
                wind: [0.25, 6.0],
                rain: 0.0,
                snow: 0.0,
                water: [0.0; 2],
            },
            // Weather 1 "Cloudy": the shipped keys carry the whole light; the deck drifts the
            // data's triple (`sky_layer3.msh, 0.5, 0.3, 0.5` — 0.3 turns at 4 + 10 x 0.5 =
            // 9 units a second), the coverage and size ours over the deck volume.
            WeatherKind::Overcast => Profile {
                dim: 1.0,
                grey: 0.0,
                grey_colour: [0.6; 3],
                fog_scale: 1.0,
                sun: 1.0,
                deck: [55.0, 150.0, 0.3, 9.0],
                wind: [0.3, 9.0],
                rain: 0.0,
                snow: 0.0,
                water: [0.1, 0.0],
            },
            // The rain rides the cloudy tables' light (the shipped set has no rain table;
            // RENDER-03-14's split), the drops and the water's answer ours.
            WeatherKind::Rain => Profile {
                dim: 1.0,
                grey: 0.0,
                grey_colour: [0.6; 3],
                fog_scale: 1.0,
                sun: 1.0,
                deck: [75.0, 130.0, 0.3, 9.0],
                wind: [0.3, 9.0],
                rain: 0.75,
                snow: 0.0,
                water: [0.3, 0.0],
            },
            // Weather 2 "Storm": the shipped keys; the deck the data's triple
            // (`sky_layer2.msh, 0.5, 0.2, 0.8` — 0.2 turns at 12 units a second), the full
            // rain ours.
            WeatherKind::Storm => Profile {
                dim: 1.0,
                grey: 0.0,
                grey_colour: [0.6; 3],
                fog_scale: 1.0,
                sun: 1.0,
                deck: [88.0, 120.0, 0.2, 12.0],
                wind: [0.2, 12.0],
                rain: 1.0,
                snow: 0.0,
                water: [0.45, 0.0],
            },
            // Ours (no shipped snow table): a pale white-grey world over the clear tables,
            // gentle snow, the shores it whitens.
            WeatherKind::Snow => Profile {
                dim: 0.8,
                grey: 0.65,
                grey_colour: [0.78, 0.79, 0.82],
                fog_scale: 0.85,
                sun: 0.0,
                deck: [70.0, 125.0, 0.15, 5.0],
                wind: [0.15, 5.0],
                rain: 0.0,
                snow: 0.85,
                water: [0.0, 0.8],
            },
            // The fog: on a Hot or Arid map the shipped Lavafog / Desertfog tables carry the
            // light (neutral residuals here); on a temperate one the wall is ours over the
            // clear tables — the view collapsing to the fog colour inside a stone's throw.
            WeatherKind::Fog => Profile {
                dim: 0.75,
                grey: 0.85,
                grey_colour: [0.72, 0.74, 0.78],
                fog_scale: 0.22,
                sun: 0.0,
                deck: [60.0, 140.0, 0.2, 3.0],
                wind: [0.15, 3.0],
                rain: 0.0,
                snow: 0.0,
                water: [0.0, 0.2],
            },
        }
    }

    /// The blend of two profiles (`t` 0 = `a`, 1 = `b`).
    fn blend(a: Self, b: Self, t: f32) -> Self {
        let lerp = |x: f32, y: f32| x + (y - x) * t;
        let mix3 = |x: [f32; 3], y: [f32; 3]| {
            let mut out = [0.0f32; 3];
            for (o, (u, v)) in out.iter_mut().zip(x.iter().zip(y.iter())) {
                *o = lerp(*u, *v);
            }
            out
        };
        let mix4 = |x: [f32; 4], y: [f32; 4]| {
            let mut out = [0.0f32; 4];
            for (o, (u, v)) in out.iter_mut().zip(x.iter().zip(y.iter())) {
                *o = lerp(*u, *v);
            }
            out
        };
        Profile {
            dim: lerp(a.dim, b.dim),
            grey: lerp(a.grey, b.grey),
            grey_colour: mix3(a.grey_colour, b.grey_colour),
            fog_scale: lerp(a.fog_scale, b.fog_scale),
            sun: lerp(a.sun, b.sun),
            deck: mix4(a.deck, b.deck),
            wind: [lerp(a.wind[0], b.wind[0]), lerp(a.wind[1], b.wind[1])],
            rain: lerp(a.rain, b.rain),
            snow: lerp(a.snow, b.snow),
            water: [lerp(a.water[0], b.water[0]), lerp(a.water[1], b.water[1])],
        }
    }

    /// The mix this profile frames one draws (also the orchestrator's fallback for a frame
    /// without a world clock: the clear kind, wherever its change stands).
    pub fn mix(self) -> Mix {
        Mix {
            dim: self.dim.clamp(0.0, 1.0),
            grey: self.grey.clamp(0.0, 1.0),
            grey_colour: self.grey_colour.map(|c| c.clamp(0.0, 1.0)),
            fog_scale: self.fog_scale.clamp(0.05, 1.0),
            sun: self.sun.clamp(0.0, 1.0),
            deck: CloudDeck {
                coverage: self.deck[0],
                size: self.deck[1],
                direction: self.deck[2],
                speed: self.deck[3],
            },
            wind: Wind {
                direction: {
                    let angle = self.deck[2] * std::f32::consts::TAU;
                    [angle.cos(), angle.sin()]
                },
                speed: self.deck[3].max(0.0),
            },
            rain: self.rain.clamp(0.0, 1.0),
            snow: self.snow.clamp(0.0, 1.0),
            water_dark: self.water[0].clamp(0.0, 1.0),
            water_shore: self.water[1].clamp(0.0, 1.0),
            ground_cover: 0.0,
        }
    }
}

/// The projection of a profile into the mix: the rows, validated and clamped, one frame draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mix {
    /// The share of the clear tables' light this frame keeps.
    pub dim: f32,
    /// The fog and sky's move towards grey (share, colour).
    pub grey: f32,
    pub grey_colour: [f32; 3],
    /// The fog curve's scale (`a`, `b`, `d`).
    pub fog_scale: f32,
    /// The share of the sun disc's alpha that survives the deck.
    pub sun: f32,
    /// The cloud deck and the one wind this frame drives.
    pub deck: CloudDeck,
    pub wind: Wind,
    /// The rain and snow over the camera's view, `0..=1` each.
    pub rain: f32,
    pub snow: f32,
    /// The water's answer: the body's darkening and the snow's shallows.
    pub water_dark: f32,
    pub water_shore: f32,
    /// The thin snow cover the ground holds (the terrain shader's whitening), `0..1`.
    pub ground_cover: f32,
}

impl Mix {
    fn target(self) -> Profile {
        Profile {
            dim: self.dim,
            grey: self.grey,
            grey_colour: self.grey_colour,
            fog_scale: self.fog_scale,
            sun: self.sun,
            deck: [
                self.deck.coverage,
                self.deck.size,
                self.deck.direction,
                self.deck.speed,
            ],
            wind: [self.deck.direction, self.deck.speed],
            rain: self.rain,
            snow: self.snow,
            water: [self.water_dark, self.water_shore],
        }
    }

    /// The mix with the precipitation withheld (the video setting's "weather effects" off):
    /// no drops, no flakes, no rain's water work — the sky, the light and the deck stay.
    pub fn drought(self) -> Mix {
        Mix {
            rain: 0.0,
            snow: 0.0,
            water_dark: 0.0,
            water_shore: 0.0,
            ..self
        }
    }
}

/// The weather's state: the kind in force, the machine that runs it and what one holds.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    kind: WeatherKind,
    from: WeatherKind,
    /// The sim second the change began at (the ramp's start).
    at: f32,
    climate: Climate,
    /// The map's own weather roulette (RENDER-03-14, the shipped `0x2C` byte list's weights;
    /// empty: the machine's own weights). The slot names the shipped `WeatherN` table the
    /// engine's atmosphere would apply.
    roulette: Vec<u8>,
    /// The machine's seed (per map) and its step count.
    seed: u32,
    change: u32,
    /// The sim second the machine's next pick lands at.
    next_change_at: f32,
    /// The sim second the forced kind stops holding (`0`: nothing is forced).
    override_until: f32,
    /// The last sim second seen, so ticks know their own length.
    last: f32,
    /// The thin snow cover on the ground, `0..=weather.snow_cover_max`.
    cover: f32,
    /// The deck's drift phase, in cloud-size repeats **accumulated** over the sim (RENDER-03-15,
    /// ours): the deck's offset is the integral of its wind, never `speed x absolute time` — a
    /// blend that lerps the speed would jump the offset by the speed's whole change times the
    /// clock's run (the round-32 review's ">100 m/s clouds").
    ///
    /// It is a **vector**, integrated as `direction * speed` each tick (RENDER-02-09, the
    /// owner's round-35 "at the end of a light cycle the clouds move incredibly fast and then
    /// slow to the correct speed when the new cycle starts"): a scalar phase times a *changing*
    /// direction would rotate the whole offset when the weather's kind (and so its direction)
    /// changed, swinging the clouds across the sky in a frame; integrating the vector keeps the
    /// clouds continuous through every kind change. Grows without wrapping: the shader's noise
    /// reads the offset whole.
    drift: [f32; 2],
    /// The original's scheduler timing (RENDER-03-19): holds of `900 + 1200 x residue / 100`
    /// ticks, a 30 s linear ramp, the Cloudy slot plays Overcast. `false`: ours (RENDER-03-10).
    original: bool,
    /// The sim's scheduler feeds this state (RENDER-03-19, chunk `0x2B`): the render machine's
    /// own picks stop, the kind and its blend follow [`State::follow_sim`].
    sim: bool,
    /// The sim slot last followed ([`NO_SLOT`] before one) and whether a snowbound map's
    /// Cloudy roll of it snows (RENDER-03-R34-reg34-1, ours): drawn once per slot.
    sim_slot: u8,
    sim_snow: bool,
}

/// The share of a Cloudy roll that snows on a snowbound map, in 100 (ours: the particle share
/// the temperate split gives rain and snow together, RENDER-03-14).
const CLOUDY_SNOW_SHARE: u32 = 45;
/// The sim scheduler's slot before its first roll (`sf_game::weather::NO_SLOT`).
const NO_SLOT: u8 = 0xFF;

// The original's ramp is `weather.original_transition_seconds` (RENDER-03-19, 0x008791B0: steps
// since the roll over 300 ticks; 30 s by default).

impl State {
    /// Clear at `now` (sim seconds), the machine seeded for `seed`'s map and rolling the
    /// map's own weather roulette when it carries one (RENDER-03-14; empty values: the
    /// machine's own weights).
    pub fn new(climate: Climate, seed: u32, now: f32, roulette: Vec<u8>) -> Self {
        State {
            kind: WeatherKind::Clear,
            from: WeatherKind::Clear,
            at: now - tune(weather::TRANSITION_SECONDS),
            climate,
            roulette,
            seed: seed ^ 0x2A31_9C6B,
            change: 0,
            next_change_at: now + Self::duration(WeatherKind::Clear, seed),
            override_until: 0.0,
            last: now,
            cover: 0.0,
            drift: [0.0; 2],
            original: false,
            sim: false,
            sim_slot: NO_SLOT,
            sim_snow: false,
        }
    }

    /// Play the original's scheduler timing (RENDER-03-19) or ours. Takes effect from the next
    /// pick; a blend already running keeps its ramp.
    pub fn set_original(&mut self, on: bool) {
        self.original = on;
    }

    /// Follow the sim's weather scheduler (RENDER-03-19, chunk `0x2B`; the app hands the
    /// scheduler's slot and ramp share every frame): the slot names the shipped `WeatherN`
    /// table the engine's atmosphere applies — 0 Clear, 1 Cloudy -> Overcast, 2 Storm,
    /// 3..7 the fog family -> Fog — and a changed slot starts a blend that sits where the
    /// sim's 300-tick ramp says. The render machine's own picks stop while a scheduler feeds
    /// this; the drift and the snow cover keep integrating ([`State::tick`]). A slot before
    /// the first roll ([`NO_SLOT`], 0xFF) leaves the standing kind.
    pub fn follow_sim(&mut self, slot: u8, ramp: f32, now: f32) {
        self.sim = true;
        let kind = match slot {
            0 => WeatherKind::Clear,
            1 => WeatherKind::Overcast,
            2 => WeatherKind::Storm,
            3..=7 => WeatherKind::Fog,
            _ => return,
        };
        let mut kind = self.climate.clamp(kind);
        if slot != self.sim_slot {
            self.sim_slot = slot;
            self.change = self.change.wrapping_add(1);
            self.sim_snow = slot == 1 && self.split_draw() < CLOUDY_SNOW_SHARE;
        }
        if kind == WeatherKind::Overcast && slot == 1 && self.sim_snow && self.snowbound() {
            kind = WeatherKind::Snow;
        }
        let kind = self.on_snow(kind);
        if kind != self.kind {
            self.from = self.kind;
            self.kind = kind;
            // The sim's blend began `ramp` of the original's 300-tick ramp ago; the render's
            // clock lands there, so its blend reads exactly the sim's.
            self.at = now - ramp.clamp(0.0, 1.0) * tune(weather::ORIGINAL_TRANSITION_SECONDS);
        }
    }

    /// Whether our precipitation looks fall as snow here: the climate snows and the Modern
    /// coupling is on (the original's keeps the data's kinds and draws no particle).
    fn snowbound(&self) -> bool {
        !self.original && self.climate.snows()
    }

    /// A natural pick on a snowbound map falls as snow, never as rain
    /// (RENDER-03-R34-reg34-1, ours). A forced kind ([`State::set`]) stays what was asked.
    fn on_snow(&self, kind: WeatherKind) -> WeatherKind {
        match kind {
            WeatherKind::Rain | WeatherKind::Storm if self.snowbound() => WeatherKind::Snow,
            _ => kind,
        }
    }

    /// A draw `0..100` for the sim's current roll, from the seed and the change count: it moves
    /// no other stream (the wind schedule reads the seed).
    fn split_draw(&self) -> u32 {
        let mut x = self.seed ^ self.change.wrapping_mul(0x9E37_79B9);
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x % 100
    }

    /// Whether the original's scheduler timing is in force.
    pub fn original(&self) -> bool {
        self.original
    }

    /// The ramp's eased share at `clock`: ours eases a smoothstep over `weather.transition_seconds`,
    /// the original's runs linear over `weather.original_transition_seconds` (RENDER-03-19,
    /// 0x008791B0: steps since the roll over 300 ticks).
    fn ramp(&self, clock: f32) -> f32 {
        if self.original {
            ((clock - self.at) / tune(weather::ORIGINAL_TRANSITION_SECONDS)).clamp(0.0, 1.0)
        } else {
            let t = ((clock - self.at) / tune(weather::TRANSITION_SECONDS)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }
    }

    /// The hold the machine gives `kind` from one draw: ours (RENDER-03-10's table) or the
    /// original's `300 + 600 + 1200 x residue / 100` ticks (RENDER-03-19; the residue stands
    /// in as the draw's rest modulo 100).
    fn hold_for(&self, kind: WeatherKind, draw: u32) -> f32 {
        if self.original {
            (900.0 + 1200.0 * (draw % 100) as f32 / 100.0) * 0.1
        } else {
            Self::duration(kind, draw)
        }
    }

    /// The map's climate (the renderer asks for the tables the kind draws with).
    pub fn climate(&self) -> Climate {
        self.climate
    }

    /// The machine's seed (the wind schedule's own seed, RENDER-04 §12).
    pub fn seed(&self) -> u32 {
        self.seed
    }

    /// The machine's step: xorshift32, deterministic per seed.
    fn step(&mut self) -> u32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed
    }

    /// How long (sim seconds) the machine gives a kind (ours, RENDER-03-10's table; the
    /// round-33 review doubled the holds: the weather should sit long enough to live in).
    fn duration(kind: WeatherKind, seed: u32) -> f32 {
        let (lo, hi) = match kind {
            WeatherKind::Clear => (480.0, 900.0),
            WeatherKind::Overcast => (240.0, 420.0),
            WeatherKind::Rain => (240.0, 480.0),
            WeatherKind::Storm => (120.0, 240.0),
            WeatherKind::Snow => (360.0, 600.0),
            WeatherKind::Fog => (150.0, 300.0),
        };
        let t = ((seed >> 3) % 1024) as f32 / 1024.0;
        lo + (hi - lo) * t
    }

    /// The kinds the climate allows.
    fn allowed(&self) -> Vec<WeatherKind> {
        WeatherKind::ALL
            .into_iter()
            .filter(|kind| match kind {
                WeatherKind::Rain | WeatherKind::Storm => self.climate.rains(),
                WeatherKind::Snow => self.climate.snows(),
                _ => true,
            })
            .collect()
    }

    /// The machine's next pick (never the kind in force), consuming the seed. With the map's
    /// own roulette (RENDER-03-14, the shipped `0x2C`): the shipped roll
    /// (`rand(0..99)`, the weights subtracted in order — `sf_map::ByteList::pick`'s loop)
    /// names a slot, the slot names the shipped `WeatherN` table (0 Clear, 1 Cloudy, 2 Storm,
    /// 3..7 the fog family), and the Cloudy slot splits into our particle kinds where the
    /// climate allows (the split's shares ours: Snow 15 where the palette snows, Rain 30
    /// where it rains, else Overcast). Without a roulette: the machine's own weights.
    fn pick(&mut self) -> WeatherKind {
        self.change += 1;
        if !self.roulette.is_empty() {
            let roll = (self.step() % 100) as u8;
            let mut remaining = roll;
            let mut slot = 0usize;
            for (index, &weight) in self.roulette.iter().enumerate() {
                if remaining <= weight {
                    slot = index;
                    break;
                }
                remaining = remaining.saturating_sub(weight);
            }
            let picked = match slot {
                0 => WeatherKind::Clear,
                1 if self.original => WeatherKind::Overcast,
                1 => self.cloudy_split(),
                2 => WeatherKind::Storm,
                _ => WeatherKind::Fog,
            };
            return self.climate.clamp(picked);
        }
        let mut pick = self.step();
        let draw = self.step();
        pick = pick.to_le().wrapping_add(draw.rotate_left(7));
        let weights: [(&WeatherKind, u32); 6] = [
            (&WeatherKind::Clear, 30),
            (&WeatherKind::Overcast, 22),
            (&WeatherKind::Rain, 18),
            (&WeatherKind::Storm, 10),
            (&WeatherKind::Snow, 20),
            (&WeatherKind::Fog, 10),
        ];
        let allowed = self.allowed();
        if allowed.is_empty() {
            return WeatherKind::Clear;
        }
        let total: u32 = weights
            .iter()
            .filter(|(kind, _)| self.allowed().contains(*kind) && **kind != self.kind)
            .map(|(_, w)| *w)
            .sum();
        if total == 0 {
            // The climate allows one kind only: the machine falls out to it.
            return allowed.first().copied().unwrap_or(WeatherKind::Clear);
        }
        let mut coin = pick % total;
        for (kind, weight) in weights {
            if !allowed.contains(kind) || *kind == self.kind {
                continue;
            }
            if coin < weight {
                return *kind;
            }
            coin -= weight;
        }
        allowed.first().copied().unwrap_or(WeatherKind::Clear)
    }

    /// The shipped Cloudy slot's split into our particle kinds (RENDER-03-14, the split's
    /// shares ours): where the palette snows the window can snow, where it rains it can rain.
    fn cloudy_split(&mut self) -> WeatherKind {
        let draw = self.step() % 100;
        if self.climate.snows() {
            // RENDER-03-R34-reg34-1: a snowbound map's whole particle share is snow.
            if draw < CLOUDY_SNOW_SHARE {
                WeatherKind::Snow
            } else {
                WeatherKind::Overcast
            }
        } else if self.climate.rains() && draw < 45 {
            WeatherKind::Rain
        } else {
            WeatherKind::Overcast
        }
    }

    /// The machine's ticks since the last call, at `now` (sim seconds): the snow cover
    /// accumulates while snow falls and melts when it stops (a load's big jump counts no
    /// time), and — when nothing is forced — the machine picks its next kind at its own
    /// moment, among the climate's kinds only.
    pub fn tick(&mut self, now: f32) {
        let dt = now - self.last;
        self.last = now;
        if !dt.is_finite() || dt <= 0.0 || dt > 120.0 {
            return;
        }
        // The deck's drift advances by the *current* blend's wind, integrated (RENDER-03-15):
        // the offset never recomputes from absolute time, so a kind change cannot jump it. The
        // integration is per-axis (RENDER-02-09): a scalar phase times a changing direction
        // would swing the whole offset when the kind's direction changed.
        let mix = self.mix(now);
        let angle = mix.deck.direction * std::f32::consts::TAU;
        let step = dt * mix.deck.speed / mix.deck.size.max(1.0);
        self.drift[0] += step * angle.cos();
        self.drift[1] += step * angle.sin();
        if self.kind == WeatherKind::Snow {
            self.cover =
                (self.cover + dt * tune(weather::SNOW_ACCUM_RATE)).clamp(0.0, snow_cover_max());
        } else {
            self.cover =
                (self.cover - dt * tune(weather::SNOW_MELT_RATE)).clamp(0.0, snow_cover_max());
        }
        if self.override_until != 0.0 {
            if now >= self.override_until {
                self.override_until = 0.0;
                if self.sim {
                    // A forced kind's hold ran out: the sim's slot takes back on the next
                    // frame's [`State::follow_sim`].
                    return;
                }
                let draw = self.step();
                self.next_change_at = self.last + self.hold_for(self.kind, draw);
            } else {
                return;
            }
        }
        if self.sim {
            // The sim's scheduler names the kind ([`State::follow_sim`]); the machine's own
            // picks stand down.
            return;
        }
        if now >= self.next_change_at {
            let picked = self.pick();
            let next = self.on_snow(self.climate.clamp(picked));
            let draw = self.step();
            let hold = self.hold_for(next, draw);
            if next == self.kind {
                // The original's roll may name the weather in force: nothing changes, the next
                // roll waits its own hold (RENDER-03-19).
                self.next_change_at = now + hold;
                return;
            }
            let drift = self.drift;
            *self = State {
                kind: next,
                from: self.kind,
                at: now,
                climate: self.climate,
                roulette: std::mem::take(&mut self.roulette),
                seed: self.seed,
                change: self.change,
                next_change_at: now + hold,
                override_until: 0.0,
                last: self.last,
                cover: self.cover,
                drift,
                original: self.original,
                sim: self.sim,
                sim_slot: self.sim_slot,
                sim_snow: self.sim_snow,
            };
        }
    }

    /// Force `kind` for `hold` sim seconds (a script's `SetWeather`, the harness's
    /// `weather`): the blend starts on the sim clock, the hold expires the machine back. A
    /// kind the climate forbids settles to what that climate allows. `hold` 0 holds for
    /// `weather.hold_seconds` (the harness's capture walks).
    pub fn set(&mut self, kind: WeatherKind, clock: f32, hold: f32) {
        self.set_transition(kind, clock, 1.0, hold);
    }

    /// [`State::set`] with the engine's third argument of the atmosphere setter `0x00879330`
    /// (`CDrwAtmosphere:WeatherActivate`'s transition): below 1 the switch is instant - the body
    /// stores the new kind at `+0x30`, applies the records (`0x00878F10`) and then copies
    /// `+0x30` to `+0x34`, so the previous kind is the new one and no blend runs. 1 or more
    /// keeps the old kind as the blend's start (`+0x34` = old, `+0x30` = new).
    pub fn set_transition(&mut self, kind: WeatherKind, clock: f32, transition: f32, hold: f32) {
        let wanted = self.climate.clamp(kind);
        let hold = if hold <= 0.0 {
            tune(weather::HOLD_SECONDS)
        } else {
            hold
        };
        let instant = transition < 1.0;
        if instant {
            let drift = self.drift;
            *self = State {
                kind: wanted,
                from: wanted,
                at: clock,
                climate: self.climate,
                roulette: std::mem::take(&mut self.roulette),
                seed: self.seed,
                change: self.change,
                next_change_at: self.next_change_at,
                override_until: self.last + hold,
                last: self.last,
                cover: self.cover,
                drift,
                original: self.original,
                sim: self.sim,
                sim_slot: self.sim_slot,
                sim_snow: self.sim_snow,
            };
        } else if wanted != self.kind {
            // An unended hold the same kind extends; a new kind starts its blend.
            let drift = self.drift;
            *self = State {
                kind: wanted,
                from: self.kind,
                at: clock,
                climate: self.climate,
                roulette: std::mem::take(&mut self.roulette),
                seed: self.seed,
                change: self.change,
                next_change_at: self.next_change_at,
                override_until: self.last + hold,
                last: self.last,
                cover: self.cover,
                drift,
                original: self.original,
                sim: self.sim,
                sim_slot: self.sim_slot,
                sim_snow: self.sim_snow,
            };
        } else {
            self.override_until = self.last + hold;
        }
    }

    /// End a forced kind's hold now (the dev menu let go and no script holds): the machine
    /// takes back at the next tick, its next pick a fresh hold away.
    pub fn release(&mut self) {
        if self.override_until != 0.0 {
            self.override_until = self.last.max(f32::MIN_POSITIVE);
        }
    }

    /// The mix at the sim second `clock` (also the ramp's clock, so captures and replays
    /// agree).
    pub fn mix(&self, clock: f32) -> Mix {
        let target = Profile::of(self.kind).mix();
        if self.kind == self.from {
            // A settled kind keeps the cover too (it used to read 0 once the ramp ended).
            return Mix {
                ground_cover: self.cover.clamp(0.0, snow_cover_max()),
                ..target
            };
        }
        // `0..=1` over the ramp, eased: a kind change starts slowly, is fastest halfway and
        // sits down (the original's runs linear, RENDER-03-19).
        let t = self.ramp(clock);
        let mut mix = Profile::blend(Profile::of(self.from), target.target(), t).mix();
        mix.ground_cover = self.cover.clamp(0.0, snow_cover_max());
        mix
    }

    /// The two kinds the frame's light blends between and the eased share (RENDER-03-14):
    /// each side's own key tables (the shipped ones where they exist), lerped by the ramp.
    /// The ramp's `t` is the same eased smoothstep the mix rides.
    pub fn blend(&self, clock: f32) -> (WeatherKind, WeatherKind, f32) {
        if self.kind == self.from {
            return (self.kind, self.kind, 1.0);
        }
        (self.from, self.kind, self.ramp(clock))
    }

    /// The kind in force once any transition has settled.
    pub fn settled(self) -> WeatherKind {
        self.kind
    }

    /// The kind in force (by reference; the settled one unless a blend is running).
    pub fn kind(&self) -> WeatherKind {
        self.kind
    }

    /// The deck's drift offset in repeats: the accumulated vector (RENDER-02-09). Continuous
    /// across kind changes by construction — the offset is the integral of `direction * speed`,
    /// so a changed direction bends the path from here on instead of rotating the whole offset.
    /// The `clock` argument is kept for the caller's contract; the offset no longer depends on
    /// it.
    pub fn drift_offset(&self, _clock: f32) -> [f32; 2] {
        self.drift
    }
}

/// The key tables a kind draws its light with (RENDER-03-14): the shipped `WeatherN` tables
/// where they exist — the clear tables for Clear, the cloudy ones for Overcast and Rain (the
/// shipped set has no rain table; the rain rides the cloudy light), the storm's for Storm,
/// the Lavafog on a Hot map's fog and the Desertfog on an Arid one — and `None` where the
/// kind is ours over the clear tables (the snow, the temperate fog).
pub fn tables_of(
    kind: WeatherKind,
    climate: Climate,
) -> Option<(
    &'static [crate::lighting::WeatherKey],
    &'static [crate::lighting::SkyKey],
)> {
    use crate::lighting::{
        SKY_CLEAR, SKY_CLOUDY, SKY_DESERTFOG, SKY_LAVAFOG, SKY_STORM, WEATHER_CLEAR,
        WEATHER_CLOUDY, WEATHER_DESERTFOG, WEATHER_LAVAFOG, WEATHER_STORM,
    };
    match kind {
        WeatherKind::Clear => Some((&WEATHER_CLEAR, &SKY_CLEAR)),
        WeatherKind::Overcast | WeatherKind::Rain => Some((&WEATHER_CLOUDY, &SKY_CLOUDY)),
        WeatherKind::Storm => Some((&WEATHER_STORM, &SKY_STORM)),
        WeatherKind::Fog => match climate.class {
            ClimateClass::Hot => Some((&WEATHER_LAVAFOG, &SKY_LAVAFOG)),
            ClimateClass::Arid => Some((&WEATHER_DESERTFOG, &SKY_DESERTFOG)),
            _ => None,
        },
        WeatherKind::Snow => None,
    }
}

/// The light one kind draws at a day fraction: its own key tables where the shipped data has
/// them, else the clear tables with the kind's own residual profile applied (RENDER-03-14).
pub fn light_of(
    kind: WeatherKind,
    climate: Climate,
    day: f32,
) -> (SceneLight, crate::lighting::LightmapParams) {
    match tables_of(kind, climate) {
        Some((weather, sky)) => SceneLight::at_tables(weather, sky, day),
        None => {
            let (light, params) = SceneLight::at_tables(
                &crate::lighting::WEATHER_CLEAR,
                &crate::lighting::SKY_CLEAR,
                day,
            );
            (tinted(light, &Profile::of(kind).mix()), params)
        }
    }
}

/// The light (and fog, and sky) of the clear tables taken towards a mix: the frame's
/// `SceneLight` after the weather. `light` is the clear tables' own result
/// ([`SceneLight::at_day_fraction`]); this is the only place a weather kind touches the light,
/// so applying it twice cannot compound.
pub fn tint_light(light: &mut SceneLight, mix: &Mix) {
    let mul = |c: [f32; 3], s: f32| c.map(|v| v * s);
    // The objects' and the landscape's light dim together; the tables' ratio and brightness
    // (the combining's own knobs) stay the data's.
    light.ambient = mul(light.ambient, mix.dim);
    light.directed = mul(light.directed, mix.dim);
    light.map_sun = mul(light.map_sun, mix.dim);
    light.map_sky = mul(light.map_sky, mix.dim);
    let grey = |c: [f32; 3]| {
        let g = mix.grey_colour.map(|v| v * mix.dim);
        let m = |a: f32, b: f32| a + (b - a) * mix.grey;
        [m(c[0], g[0]), m(c[1], g[1]), m(c[2], g[2])]
    };
    light.sky_sun = grey(light.sky_sun);
    light.sky_moon = grey(light.sky_moon);
    light.cloud_sun = grey(light.cloud_sun);
    light.cloud_moon = grey(light.cloud_moon);
    light.fog_colour = grey(light.fog_colour);
    light.sun_colour[3] *= mix.sun;
    if let Some([a, b, c, d, e]) = light.fog_curve {
        light.fog_curve = Some([
            a * mix.fog_scale,
            b * (0.5 + 0.5 * mix.fog_scale),
            c,
            d * mix.fog_scale,
            e,
        ]);
    }
}

/// [`tint_light`] for a light the clear tables just produced: the tinted copy.
pub fn tinted(mut light: SceneLight, mix: &Mix) -> SceneLight {
    tint_light(&mut light, mix);
    light
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_reads_from_the_name() {
        for kind in WeatherKind::ALL {
            assert_eq!(WeatherKind::from_name(kind.name()), Some(kind), "{kind:?}");
        }
        assert_eq!(WeatherKind::from_name("hailstone"), None);
    }

    #[test]
    fn the_default_is_the_data_weather() {
        // The clear mix compares against `environment::wind()`, which reads the scenario
        // override (RENDER-04); the shared TEST_LOCK keeps the wind tests out from under it.
        let _guard = crate::wind::TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = State::new(Climate::default(), 7, 0.0, Vec::new());
        let mix = state.mix(17.0);
        // Clear: the clear tables untouched, the deck the data's layer.
        assert_eq!(mix.dim, 1.0);
        assert_eq!(mix.grey, 0.0);
        assert_eq!(mix.rain, 0.0);
        assert_eq!(mix.snow, 0.0);
        assert_eq!(mix.deck, CloudDeck::default_deck());
        assert_eq!(mix.wind, crate::environment::wind());
    }

    /// Same state, same clock: the same mix (the determinism contract).
    #[test]
    fn a_mixed_weather_replays_identically() {
        let mut a = State::new(Climate::default(), 31, 0.0, Vec::new());
        let mut b = State::new(Climate::default(), 31, 0.0, Vec::new());
        for kind in WeatherKind::ALL {
            a.set(kind, 10.0, 0.0);
            b.set(kind, 10.0, 0.0);
            for t in [11.0, 14.0, 20.0, 45.0] {
                a.tick(t);
                b.tick(t);
                assert_eq!(a.mix(t), b.mix(t), "{kind:?} at {t}");
            }
        }
    }

    #[test]
    fn a_transition_blends_smoothly_and_ends() {
        let mut state = State::new(Climate::default(), 3, 0.0, Vec::new());
        state.tick(10.0);
        state.set(WeatherKind::Rain, 10.0, 3600.0);
        // At the change's start the frame is still the old kind's.
        let first = state.mix(10.0);
        assert_eq!(first.rain, 0.0);
        assert_eq!(first.grey, Profile::of(WeatherKind::Clear).mix().grey);
        // Halfway between the two profiles.
        let mid = state.mix(14.0);
        assert!(
            mid.rain > 0.0 && mid.rain < Profile::of(WeatherKind::Rain).mix().rain,
            "{mid:?}"
        );
        // The deck's drift follows the blend, no jumps.
        let earlier = state.mix(12.5);
        assert!(
            earlier.deck.speed < mid.deck.speed,
            "the deck picks up speed"
        );
        // Settled: the target's own profile.
        let end = state.mix(10.0 + tune(weather::TRANSITION_SECONDS) + 1.0);
        assert_eq!(end, Profile::of(WeatherKind::Rain).mix());
        assert_eq!(state.kind(), WeatherKind::Rain);
    }

    /// 0x00879330: the third argument is the transition; below 1 the setter stores the new kind,
    /// applies the records and then copies it over the previous one, so no blend runs.
    #[test]
    fn a_transition_below_one_switches_instantly() {
        let mut state = State::new(Climate::default(), 3, 0.0, Vec::new());
        state.tick(10.0);
        state.set(WeatherKind::Rain, 10.0, 3600.0);
        // A blend toward Rain is running...
        let mid = state.mix(10.5);
        assert!(mid.rain < Profile::of(WeatherKind::Rain).mix().rain);
        // ...and an instant switch to Storm snaps the current and the previous kind.
        state.set_transition(WeatherKind::Storm, 10.6, 0.0, 3600.0);
        assert_eq!(state.kind(), WeatherKind::Storm);
        assert_eq!(state.mix(10.6), Profile::of(WeatherKind::Storm).mix());
        // 1 or more keeps the old kind as the blend's start (the fourth argument's set-up).
        let mut blending = State::new(Climate::default(), 3, 0.0, Vec::new());
        blending.tick(10.0);
        blending.set_transition(WeatherKind::Rain, 10.0, 2.0, 3600.0);
        assert_eq!(
            blending.mix(10.0).grey,
            Profile::of(WeatherKind::Clear).mix().grey
        );
    }

    #[test]
    fn a_second_change_starts_from_the_kind_in_force() {
        let mut state = State::new(Climate::default(), 5, 0.0, Vec::new());
        state.tick(10.0);
        state.set(WeatherKind::Storm, 10.0, 3600.0);
        state.tick(12.0);
        state.set(WeatherKind::Clear, 12.0, 3600.0);
        // Mid-blend back to clear: the rain thins from the storm's full share.
        let mix = state.mix(16.0);
        assert!(mix.rain > 0.0 && mix.rain < 1.0, "{mix:?}");
        // The ramp's own blend exposes the two sides (the light's tables ride it).
        let (from, to, t) = state.blend(16.0);
        assert_eq!(from, WeatherKind::Storm);
        assert_eq!(to, WeatherKind::Clear);
        assert!(t > 0.1 && t < 0.9, "{t}");
    }

    #[test]
    fn every_kind_is_within_the_bounds_that_clamp_requires() {
        for kind in WeatherKind::ALL {
            let p = Profile::of(kind);
            assert!((0.3..=1.0).contains(&p.dim), "{kind:?} dim {}", p.dim);
            assert!(
                (0.05..=1000.0).contains(&p.deck[0]),
                "{kind:?} coverage {}",
                p.deck[0]
            );
            assert!(p.deck[1] >= 100.0, "{kind:?} size {}", p.deck[1]);
            assert!(
                (0.0..=1.0).contains(&p.deck[2]),
                "{kind:?} turn {}",
                p.deck[2]
            );
            assert!(p.deck[3] > 0.0, "{kind:?} speed {}", p.deck[3]);
            assert!((0.0..=1.0).contains(&p.rain), "{kind:?} rain {}", p.rain);
            assert!((0.0..=1.0).contains(&p.snow), "{kind:?} snow {}", p.snow);
            let mix = p.mix();
            for water in [mix.water_dark, mix.water_shore] {
                assert!((0.0..=1.0).contains(&water), "{kind:?} water");
            }
        }
    }

    #[test]
    fn the_kind_differences_show_where_the_reviews_look() {
        let p = |k: WeatherKind| Profile::of(k).mix();
        let clear = p(WeatherKind::Clear);
        // Fog collapses the view hardest.
        let foggy = p(WeatherKind::Fog);
        assert!(foggy.fog_scale < clear.fog_scale * 0.4);
        // The shipped kinds' light residuals are neutral (their own key tables carry the
        // look, RENDER-03-14); the snow's and the fog's are ours.
        for kind in [
            WeatherKind::Clear,
            WeatherKind::Overcast,
            WeatherKind::Rain,
            WeatherKind::Storm,
        ] {
            assert_eq!(p(kind).dim, 1.0, "{kind:?} rides its own tables");
            assert_eq!(p(kind).grey, 0.0, "{kind:?} rides its own tables");
        }
        assert!(p(WeatherKind::Snow).dim < 1.0);
        // The storm carries the full rain and the deck blows at the data's drift.
        assert_eq!(p(WeatherKind::Storm).rain, 1.0);
        assert!(p(WeatherKind::Storm).deck.speed > p(WeatherKind::Clear).deck.speed);
        // Snow and fog never darken the water; the rain and the storm do.
        assert_eq!(p(WeatherKind::Snow).water_dark, 0.0);
        assert_eq!(p(WeatherKind::Fog).water_dark, 0.0);
        assert!(p(WeatherKind::Rain).water_dark > 0.0);
        assert!(p(WeatherKind::Storm).water_dark > 0.0);
        // Only snow whitens the shores.
        for kind in WeatherKind::ALL {
            let share = p(kind).water_shore;
            if kind == WeatherKind::Snow {
                assert!(share > 0.0, "{kind:?}");
            } else {
                assert!(share < 0.35, "{kind:?} {share}");
            }
        }
    }

    #[test]
    fn tinting_the_light_fades_the_fog_with_the_sky() {
        // The snow is one of the two kinds whose light is ours over the clear tables (the
        // residual rows); the shipped kinds ride their own tables and tint nothing.
        let (mut light, _) = SceneLight::at_day_fraction(0.4); // late morning
        let clear = SceneLight::at_day_fraction(0.4).0;
        let mix = Profile::of(WeatherKind::Snow).mix();
        tint_light(&mut light, &mix);
        assert!(light.ambient[0] < clear.ambient[0], "{light:?}");
        assert!(light.fog_curve.unwrap()[0] < clear.fog_curve.unwrap()[0]);
        assert!(
            light.fog_curve.unwrap()[2] == clear.fog_curve.unwrap()[2],
            "the curve's middle point stays"
        );
        // A clear mix leaves the light as it came.
        let mut untouched = clear;
        tint_light(&mut untouched, &Profile::of(WeatherKind::Clear).mix());
        assert_eq!(untouched, clear);
        // The shipped kinds' tables differ from the clear ones where the data says so: the
        // cloudy light's ambient stays greyer and its fog closes at 200, not 350.
        let (cloudy, _) = light_of(WeatherKind::Overcast, Climate::default(), 0.4);
        assert!(cloudy.fog_curve.unwrap()[3] < clear.fog_curve.unwrap()[3]);
        assert!(cloudy.oceanfog < clear.oceanfog, "the sea fogs in first");
        // The storm's noon dome is grey where the clear one is blue: the channels equal, the
        // blue lower than the clear table's full blue.
        let (storm, _) = light_of(WeatherKind::Storm, Climate::default(), 0.5);
        let (clear_noon, _) = SceneLight::at_day_fraction(0.5);
        assert!(storm.sky_sun[2] < clear_noon.sky_sun[2], "{storm:?}");
        assert!(
            (storm.sky_sun[0] - storm.sky_sun[2]).abs() < 1e-4,
            "{storm:?}"
        );
    }

    // ----- the climate ------------------------------------------------------------------------

    /// The round-32 review's ">100 m/s clouds": the deck's offset is the wind's *integral* —
    /// a kind change lerps the speed, and the old `speed x absolute-clock` product jumped by
    /// the speed's whole change times the clock's run. The accumulated phase moves only at
    /// the current blend's own speed, across a change as at any other moment.
    #[test]
    fn the_deck_drifts_continuously_across_a_kind_change() {
        let mut state = State::new(Climate::default(), 21, 0.0, Vec::new());
        let mut now = 0.0;
        // A long clear stretch: the drift builds up.
        for _ in 0..30 {
            now += 6.0;
            state.tick(now);
        }
        // Force the storm in: its deck drifts at 12 u/s where the clear's did 6.
        state.set(WeatherKind::Storm, now, 3600.0);
        let before = state.drift_offset(now);
        now += 0.1;
        state.tick(now);
        let after = state.drift_offset(now);
        let moved = ((after[0] - before[0]).powi(2) + (after[1] - before[1]).powi(2)).sqrt();
        // ≤ the blend's own speed (≤ 12 u/s) over the deck size (≥ 120): 0.1 repeats a
        // second, so 0.1 s moves ≤ 0.01 repeats plus the direction's rotation.
        assert!(moved < 0.02, "the deck moved {moved} repeats in 0.1 s");
        // And the drift kept its history: it did not restart.
        assert!(
            state.mix(now).deck.speed > 6.0,
            "the blend is on the storm's side"
        );
    }

    #[test]
    fn the_classifier_reads_the_palette() {
        // A plain grass map: temperate, and it only snows where the palette snows.
        let greyfell = Climate::from_grounds(&[("grass", 0.7), ("earth", 0.2), ("rock", 0.1)], 0.0);
        assert!(greyfell.rains());
        assert!(!greyfell.snows());
        // A snowbound map.
        let snowy = Climate::from_grounds(&[("grass", 0.5), ("snow", 0.5)], 0.5);
        assert!(snowy.rains() && snowy.snows());
        // A desert: sand at 25 % never rains or snows, whatever its leftover plains.
        let desert = Climate::from_grounds(&[("sand dune", 0.5), ("grass", 0.5)], 0.0);
        assert!(!desert.rains());
        // A little sand is not a desert.
        let fringed = Climate::from_grounds(&[("sand", 0.1), ("grass", 0.9)], 0.0);
        assert!(fringed.rains());
        // Lava wins over sand.
        let scorched = Climate::from_grounds(&[("lava flow", 0.1), ("sand", 0.9)], 0.0);
        assert!(scorched.class == ClimateClass::Hot);
    }

    #[test]
    fn an_override_clamps_to_the_climate() {
        let hot = Climate::from_grounds(&[("lava", 1.0)], 0.0);
        assert_eq!(hot.clamp(WeatherKind::Storm), WeatherKind::Overcast);
        assert_eq!(hot.clamp(WeatherKind::Snow), WeatherKind::Overcast);
        assert_eq!(hot.clamp(WeatherKind::Fog), WeatherKind::Fog);
        let arid = Climate::from_grounds(&[("desert", 1.0)], 0.0);
        assert_eq!(arid.clamp(WeatherKind::Rain), WeatherKind::Overcast);
        // A temperate map without snowy grounds: a snow ask falls back to rain.
        let plain = Climate::from_grounds(&[("grass", 1.0)], 0.0);
        assert_eq!(plain.clamp(WeatherKind::Snow), WeatherKind::Rain);
        let snowy = Climate::from_grounds(&[("snow field", 1.0)], 1.0);
        assert_eq!(snowy.clamp(WeatherKind::Snow), WeatherKind::Snow);
    }

    /// RENDER-09-06: the map's tile data folds into the climate - much lava never rains or
    /// snows, much snow only snows, and ordinary cells keep the palette's verdict.
    #[test]
    fn the_tile_data_folds_into_the_climate() {
        use crate::tile_climate::TileClimate;
        let plain = Climate::from_grounds(&[("grass", 1.0)], 0.0);
        let lava = TileClimate {
            lava: 0.18,
            snow: 0.0,
            ground: 0.6,
        };
        let hot = plain.with_tiles(lava);
        assert_eq!(hot.clamp(WeatherKind::Rain), WeatherKind::Overcast);
        assert_eq!(hot.clamp(WeatherKind::Storm), WeatherKind::Overcast);
        assert_eq!(hot.clamp(WeatherKind::Snow), WeatherKind::Overcast);
        // The palette said temperate and carried no snow; the cells say the map is snowbound.
        let snowy = TileClimate {
            lava: 0.0,
            snow: 0.15,
            ground: 0.6,
        };
        let cold = plain.with_tiles(snowy);
        assert_eq!(cold.clamp(WeatherKind::Snow), WeatherKind::Snow);
        assert!(cold.rains());
        // Ordinary cells: the palette stands.
        let ordinary = TileClimate {
            lava: 0.02,
            snow: 0.0,
            ground: 0.6,
        };
        assert_eq!(plain.with_tiles(ordinary), plain);
    }

    // ----- the machine ------------------------------------------------------------------------

    /// The machine is a pure function of the seed and the ticks: the same steps land the same
    /// kinds (the determinism contract's own slice).

    #[test]
    fn the_sim_scheduler_names_the_kind_and_the_machine_stands_down() {
        let mut state = State::new(Climate::default(), 11, 0.0, Vec::new());
        // The game's timing: the sim's ramp is the original's 300-tick linear ramp.
        state.set_original(true);
        // No roll yet (NO_SLOT, 0xFF): the standing kind stays.
        state.follow_sim(u8::MAX, 0.0, 1.0);
        assert_eq!(state.kind(), WeatherKind::Clear);
        // Slot 2 rolls a storm, blending where the sim's ramp says.
        state.follow_sim(2, 0.5, 100.0);
        assert_eq!(state.kind(), WeatherKind::Storm);
        assert_eq!(
            state.blend(100.0),
            (WeatherKind::Clear, WeatherKind::Storm, 0.5)
        );
        // Mid-blend the sim's own ramp drives it: the follow landed the blend half-way at
        // the follow's own second, and 15 s later the ramp is done.
        assert_eq!(state.blend(115.0).2, 1.0);
        // The machine's own picks stand down while the scheduler feeds: ticks change nothing.
        let kinds: Vec<WeatherKind> = (0..8)
            .map(|i| {
                state.tick(200.0 + 30.0 * i as f32);
                state.kind()
            })
            .collect();
        assert!(kinds.iter().all(|k| *k == WeatherKind::Storm), "{kinds:?}");
        // Slot 1 (the shipped Cloudy table) plays Overcast.
        state.follow_sim(1, 0.0, 500.0);
        assert_eq!(state.kind(), WeatherKind::Overcast);
        // A forced kind rides over the sim, and its expiry hands back on the next follow.
        state.set(WeatherKind::Rain, 600.0, 5.0);
        assert_eq!(state.kind(), WeatherKind::Rain);
        state.tick(700.0);
        state.follow_sim(1, 1.0, 700.1);
        assert_eq!(state.kind(), WeatherKind::Overcast);
    }

    /// RENDER-03-R34-reg34-1: on a snowbound map the sim's scheduler snows, never rains; the
    /// original coupling keeps the data's storm, a forced kind stays forced.
    #[test]
    fn a_snowbound_map_snows_under_the_sims_scheduler() {
        let snowy = Climate::from_grounds(&[("snow", 0.3), ("grass", 0.7)], 0.3);
        let mut cloudy_snowed = false;
        for seed in 0..32 {
            let mut state = State::new(snowy, seed, 0.0, Vec::new());
            state.follow_sim(2, 0.0, 100.0);
            assert_eq!(state.kind(), WeatherKind::Snow, "the storm slot snows");
            assert!(state.mix(200.0).snow > 0.0 && state.mix(200.0).rain == 0.0);
            state.follow_sim(0, 0.0, 300.0);
            state.follow_sim(1, 0.0, 400.0);
            let cloudy = state.kind();
            assert!(matches!(cloudy, WeatherKind::Overcast | WeatherKind::Snow));
            cloudy_snowed |= cloudy == WeatherKind::Snow;
            // The same slot next frame keeps its pick.
            state.follow_sim(1, 0.5, 410.0);
            assert_eq!(state.kind(), cloudy);
        }
        assert!(cloudy_snowed, "some Cloudy rolls snow");
        let mut original = State::new(snowy, 1, 0.0, Vec::new());
        original.set_original(true);
        original.follow_sim(2, 0.0, 100.0);
        assert_eq!(original.kind(), WeatherKind::Storm);
        let mut forced = State::new(snowy, 1, 0.0, Vec::new());
        forced.set(WeatherKind::Rain, 10.0, 60.0);
        assert_eq!(forced.kind(), WeatherKind::Rain);
        // A temperate map's slots are unchanged.
        let mut temperate = State::new(Climate::default(), 1, 0.0, Vec::new());
        temperate.follow_sim(2, 0.0, 100.0);
        assert_eq!(temperate.kind(), WeatherKind::Storm);
        temperate.follow_sim(1, 0.0, 400.0);
        assert_eq!(temperate.kind(), WeatherKind::Overcast);
    }

    #[test]
    fn the_machine_replays_by_seed() {
        let run = |seed: u32| {
            let mut state = State::new(Climate::default(), seed, 0.0, Vec::new());
            let mut now = 0.0;
            let mut kinds = Vec::new();
            for _ in 0..60 {
                now += 30.0;
                state.tick(now);
                kinds.push(state.kind());
            }
            kinds
        };
        let a = run(4242);
        let b = run(4242);
        assert_eq!(a, b);
        // A different map seeds its own walk.
        let c = run(4243);
        assert_ne!(a, c, "a different seed walks elsewhere");
        // A walk leaves the default behind: the machine did move.
        assert!(
            a.iter().any(|kind| *kind != WeatherKind::Clear),
            "the machine walked: {a:?}"
        );
    }

    #[test]
    fn the_machine_respects_the_climate() {
        // On a lava map the walk touches no precipitation kind, ever.
        let mut state = State::new(
            Climate::from_grounds(&[("lava", 1.0)], 0.0),
            9,
            0.0,
            Vec::new(),
        );
        let mut now = 0.0;
        for _ in 0..40 {
            now += 30.0;
            state.tick(now);
            let kind = state.kind();
            assert!(
                !matches!(
                    kind,
                    WeatherKind::Rain | WeatherKind::Storm | WeatherKind::Snow
                ),
                "{kind:?} fell on lava"
            );
        }
        // On a dry desert the walk is rainless too, snowless without snowy grounds.
        let mut state = State::new(
            Climate::from_grounds(&[("dune", 1.0)], 0.0),
            17,
            0.0,
            Vec::new(),
        );
        let mut now = 0.0;
        for _ in 0..40 {
            now += 30.0;
            state.tick(now);
            assert!(state.kind() != WeatherKind::Snow);
        }
    }

    #[test]
    fn a_forced_kind_expires_back_to_the_machine() {
        let mut state = State::new(Climate::default(), 123, 0.0, Vec::new());
        let mut now = 0.0;
        state.tick(now);
        now = 100.0;
        state.tick(now);
        state.set(WeatherKind::Storm, 100.0, 60.0);
        // The hold keeps the storm well past its ramp.
        for step in 0..5u32 {
            now = 100.0 + step as f32 * 10.0;
            state.tick(now);
            assert_eq!(state.kind(), WeatherKind::Storm, "the hold broke at {now}");
        }
        // The hold ends: the machine takes back.
        now = 100.0 + 60.0;
        state.tick(now);
        assert_eq!(state.override_until, 0.0, "the hold expired");
    }

    #[test]
    fn the_snow_cover_accumulates_while_it_snows_and_melts_off() {
        let mut state = State::new(
            Climate::from_grounds(&[("snow", 1.0)], 1.0),
            3,
            0.0,
            Vec::new(),
        );
        state.tick(10.0);
        state.set(WeatherKind::Snow, 10.0, 3600.0);
        let mut now = 10.0;
        for _ in 0..12 {
            now += 5.0;
            state.tick(now);
        }
        assert!(state.cover > 0.02, "the cover grew {}", state.cover);
        assert!(state.cover <= snow_cover_max(), "{}", state.cover);
        let grown = state.cover;
        // The stop: cover thaws slowly.
        state.set(WeatherKind::Clear, now, 3600.0);
        let mut later = now;
        for step in 0..12 {
            later += 5.0;
            state.tick(later);
            let _ = step;
        }
        assert!(state.cover < grown, "the cover melts {}", state.cover);
    }

    // ----- the particle pass's pieces ---------------------------------------------------------

    #[test]
    fn a_drought_hides_the_precipitation_but_keeps_the_sky() {
        let wet = Profile::of(WeatherKind::Rain).mix();
        let dry = wet.drought();
        assert_eq!(dry.rain, 0.0);
        assert_eq!(dry.snow, 0.0);
        assert_eq!(dry.water_dark, 0.0);
        // The sky's own dimming need not stay off.
        assert_eq!(dry.dim, wet.dim);
        assert_eq!(dry.deck, wet.deck);
        // The ground cover is the world's state, not precipitation.
        let mut state = State::new(
            Climate::from_grounds(&[("snow", 1.0)], 1.0),
            11,
            0.0,
            Vec::new(),
        );
        state.tick(5.0);
        state.set(WeatherKind::Snow, 5.0, 3600.0);
        let mut now = 10.0;
        for _ in 0..14 {
            now += 5.0;
            state.tick(now);
        }
        let snowy = state.mix(now);
        assert!(snowy.ground_cover > 0.0);
        assert!(snowy.drought().ground_cover > 0.0);
    }
}

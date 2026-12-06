// SPDX-License-Identifier: GPL-3.0-or-later
//! Music: the map's own pair, the music zones of chunk `1011`, and the engine's own moments
//! (battle, combat, death, menu, credits, a cutscene's track) - `SF2-AUDIO-MUSIC`.
//!
//! **The world record** (chunk `1000`) names two tracks per map (`SF2-AUDIO-MUSIC-WORLD`):
//! `music[0]` is the map's plain track (`sf2_plain_in_*` on 16 distinct files over the 181 shipped
//! entries) and `music[1]` its second slot (`sf2_location_*` on 26 distinct files); the two differ
//! on 177 of the 181. The plugin's day gate (`src: 0x007832A0 [decomp]`) plays a world track only
//! between 04:00 and 21:00 - `hour <= 4.0 || 21.0 <= hour` stops the loop with a 3000 ms fade - so
//! a map without a zone is silent at night. Which of the two slots the gate plays is open (the
//! report's question 2: the fields at `+0x28`/`+0x44` it reads are filled from `music[]`, the
//! order is unread); this module plays `music[0]`, the plain track, and keeps `music[1]`
//! reachable through [`Music::location`].
//!
//! **A music zone** (chunk `1011`, `sf2_map::MusicZones`) holds two layers of four track slots
//! (`src: 0x0083A560 [decomp]` reads the layout). The plugin's update (`src: 0x00784080 [decomp]`)
//! keeps the **nearest** zone that contains the listener (the test and the distance are an
//! atmosphere zone's, `SF2-AUDIO-ATMO-ZONE`), picks a layer with `_rand() % 100 * 0.01` against
//! `times[2]` (`src: 0x00839E90 [decomp]`), and the `def` or the `alt` pair by the window
//! `times[0] .. times[1]` (`src: 0x00839E70 [decomp]`, `0x00839E80 [decomp]`). The four slots of a
//! layer are, in stream order, **def.opening, def.loop, alt.opening, alt.loop** - the roles the
//! plugin's own debug line names (`src: 0x00784080`), and the order the measured records confirm:
//! under the other reading the whole-day window of the p302 zones would play an empty pair for the
//! whole day (`SF2-AUDIO-MUSIC-ZONE`). The plugin starts with the opening and continues with the
//! loop; a record with an empty opening starts the loop directly.
//!
//! **The cross-fade** of a started track is the category's entry of
//! `base/sound/crossfadedurationtable.xml` (`SF2-AUDIO-XFADE`); a stop is the manager's own
//! 3000 ms fade-out (`+0x58(3000)`).
//!
//! **The engine's own moments**: battle and combat from two teams' count and strength
//! (`src: 0x00783430 [decomp]`), the death melody (`src: 0x00783A60 [decomp]`), the menu and
//! credits themes (hard-coded paths), a cutscene's track while the scene runs (the music system
//! holds the world's request, `MusicWaitForCutScene`, `SF2-CUT-MUSIC`), and the duck under a
//! spoken line (`src: 0x00494E40 [decomp]`).
//!
//! The module is pure over data: [`Music::select`] takes the listener, the day fraction and a
//! random draw; [`Director`] is the state machine the window drives, one decision per tick.

use sf2_map::{Map, MusicZone, MusicZones, WorldRecord};

use crate::ambience::{inside_span, ZoneShape};
use crate::bus::{CrossFadeDurations, SoundCategory};

/// Chunk `1000`: the world record's own track pair (`SF2-MAP-WORLD`).
pub const WORLD_CHUNK: u16 = 1000;

/// Chunk `1011`: the music zones (`SF2-MAP-MUSIC`).
pub const ZONES_CHUNK: u16 = 1011;

/// The slots one layer of a zone record carries: `def.opening`, `def.loop`, `alt.opening`,
/// `alt.loop`, in stream order (`src: 0x0083A560 [decomp]`; measured, `SF2-AUDIO-MUSIC-ZONE`).
pub const LAYER_SLOTS: usize = 4;

/// The hour at and below which the world's own track stops (`src: 0x007832A0 [decomp]`:
/// `hour <= 4.0 || 21.0 <= hour` is the stop branch).
pub const NIGHT_UNTIL_HOUR: f32 = 4.0;

/// The hour from which the world's own track stops (`src: 0x007832A0 [decomp]`, see
/// [`NIGHT_UNTIL_HOUR`]).
pub const NIGHT_FROM_HOUR: f32 = 21.0;

/// The fade the music manager stops a track with (`src: 0x00783430 [decomp]`, `+0x58(3000)`;
/// `src: 0x007832A0 [decomp]` the same literal).
pub const STOP_FADE_MS: u32 = 3000;

/// The fade a started track takes when the install's table does not name its category
/// (`base/sound/crossfadedurationtable.xml`, `default="2000"`).
pub const DEFAULT_FADE_MS: u32 = 2000;

/// The battle/combat cooldown: the manager stores `now + 15.0` when it starts a fight track
/// (`src: 0x00783430 [decomp]`) and returns to peace only after it has passed.
pub const FIGHT_COOLDOWN_SECONDS: f64 = 15.0;

/// The gate both fight rules need: the two teams' counts together above 5
/// (`src: 0x00783430 [decomp]`: `5 < count_a + count_b`).
pub const FIGHT_MIN_COUNTS: i32 = 5;

/// `count_a * count_b` at and above which the fight is a battle (`src: 0x00783430 [decomp]`:
/// the literal `0x47` = 71).
pub const BATTLE_COUNT_PRODUCT: i32 = 71;

/// The enemy count above which a fight that is no battle is still combat
/// (`src: 0x00783430 [decomp]`: `2 < count_b`).
pub const COMBAT_MIN_ENEMY_COUNT: i32 = 2;

/// The two battle tracks of a base install (`src: 0x00783430 [decomp]`, the two literals).
pub const BATTLE_TRACKS: [&str; 2] = [
    "base/sound/00_music/sf2_battle_eternal.mp3",
    "base/sound/00_music/sf2_battle_evermore.mp3",
];

/// The two combat tracks of a base install (`src: 0x00783430 [decomp]`).
pub const COMBAT_TRACKS: [&str; 2] = [
    "base/sound/00_music/sf2_combat_unending.mp3",
    "base/sound/00_music/sf2_combat_forever.mp3",
];

/// The add-on's battle track, the third pick of the multi-track branch
/// (`src: 0x00783430 [decomp]`; the file is measured in Gold's `addon1` layer).
pub const ADDON_BATTLE_TRACK: &str = "addon1/sound/00_music/ds_09_battle_the_evil.mp3";

/// The add-on's two combat tracks, the third and fourth picks
/// (`src: 0x00783430 [decomp]`; measured in Gold's `addon1` layer).
pub const ADDON_COMBAT_TRACKS: [&str; 2] = [
    "addon1/sound/00_music/ds_08_combat_the_dark.mp3",
    "addon1/sound/00_music/ds_10_combat_the_dark_var.mp3",
];

/// The death melody (`src: 0x00783A60 [decomp]`, literal), played unless the dying object's kind
/// word `+0x70` is [`DEATH_SILENT_KIND`].
pub const DEATH_TRACK: &str = "base/sound/00_music/sf2_death_melody.mp3";

/// The kind word at the dying object's `+0x70` that silences the death melody
/// (`src: 0x00783A60 [decomp]`).
pub const DEATH_SILENT_KIND: i32 = 2;

/// The main menu's theme of a base install (hard-coded path; the string is in the executable's
/// table, `SF2-AUDIO-MUSIC-EVENTS`).
pub const MENU_TRACK: &str = "base/sound/00_music/sf2_menu_shadowsong.mp3";

/// The credits theme of a base install (hard-coded path, `SF2-AUDIO-MUSIC-EVENTS`).
pub const CREDITS_TRACK: &str = "base/sound/00_music/sf2_credits.mp3";

/// The add-on's menu theme (measured in Gold's `addon1` layer; that the add-on's menu plays it is
/// a reading, `SF2-AUDIO-MUSIC-EVENTS`).
pub const ADDON_MENU_TRACK: &str = "addon1/sound/00_music/elvensong_menu.mp3";

/// The add-on's credits theme (measured in Gold's `addon1` layer, see [`ADDON_MENU_TRACK`]).
pub const ADDON_CREDITS_TRACK: &str = "addon1/sound/00_music/ds_11_lullaby_of_death_credits.mp3";

/// The gain the music bus is left at while a spoken line plays. The engine's duck is an override
/// with priority 10 (`src: 0x00494E40 [decomp]`); the gain that override applies is not read, so
/// this is a stated stand-in (`SF2-AUDIO-MUSIC-DUCK`).
pub const DUCK_GAIN: f32 = 0.35;

/// Which of a zone's two track layers plays (`src: 0x00839E90 [decomp]`: the base
/// `+0xe8 + 0x70 * layer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// The record's first layer (stream slots 0..4).
    First,
    /// The record's second layer (stream slots 4..8).
    Second,
}

impl Layer {
    /// The stream-slot offset of the layer.
    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Self::First => 0,
            Self::Second => 1,
        }
    }
}

/// Which of a layer's two pairs plays: the `def` slots inside the zone's window, the `alt` slots
/// outside it (`src: 0x00784080 [decomp]`, `src: 0x00839E70`/`0x00839E80`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pair {
    /// `def.opening` / `def.loop`.
    Def,
    /// `alt.opening` / `alt.loop`.
    Alt,
}

impl Pair {
    /// The pair's slot offset inside a layer.
    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Self::Def => 0,
            Self::Alt => 1,
        }
    }
}

/// The layer the plugin's probability picks: `_rand() % 100 * 0.01` against `times[2]`, the
/// second layer when the draw lies below the probability
/// (`src: 0x00839E90 [decomp]`, `0x00784080`).
#[must_use]
pub fn layer_of(probability: f32, draw: u32) -> Layer {
    let ticket = (draw % 100) as f32 * 0.01;
    if probability > ticket {
        Layer::Second
    } else {
        Layer::First
    }
}

/// The pair a zone's window picks at `hour`: `def` while the hour is inside
/// `times[0] .. times[1]`, `alt` outside it, both edges included (`src: 0x00784080 [decomp]`;
/// the edges are the same inclusive compare an atmosphere zone's span uses).
#[must_use]
pub fn pair_of(times: [f32; 3], hour: f32) -> Pair {
    let window = [
        times.first().copied().unwrap_or(0.0),
        times.get(1).copied().unwrap_or(1.0),
    ];
    if inside_span(window, hour) {
        Pair::Def
    } else {
        Pair::Alt
    }
}

/// Whether the world's own track plays at `hour`: the plugin stops it at and below
/// [`NIGHT_UNTIL_HOUR`] and from [`NIGHT_FROM_HOUR`] on (`src: 0x007832A0 [decomp]`).
#[must_use]
pub fn world_plays(hour: f32) -> bool {
    hour > NIGHT_UNTIL_HOUR && hour < NIGHT_FROM_HOUR
}

/// The `(opening, loop)` a record's eight slots give for one layer and one pair. An empty string
/// is an empty slot; the plugin starts the loop directly when the opening is empty
/// (`src: 0x00784080 [decomp]`).
#[must_use]
pub fn slots(tracks: &[String], layer: Layer, pair: Pair) -> (String, String) {
    let base = layer.index() * LAYER_SLOTS + pair.index() * 2;
    let read = |offset: usize| tracks.get(base + offset).cloned().unwrap_or_default();
    (read(0), read(1))
}

/// One zone's place in the selection: the same ground-plane geometry an atmosphere zone uses
/// (`src: 0x00784080 [decomp]`, `SF2-AUDIO-ATMO-ZONE`).
#[must_use]
pub fn zone_shape(zone: &MusicZone) -> ZoneShape {
    ZoneShape {
        mode: zone.mode(),
        position: zone.positioned().position(),
        yaw: zone.positioned().rotation().get(1).copied().unwrap_or(0.0),
        bounds: zone.bounds(),
        radius: zone.placement().first().copied().unwrap_or(0.0),
    }
}

/// What the music plays: one zone's chosen pair, or the map's own track.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    /// The zone that won; `None` is the world record's own track.
    pub zone: Option<usize>,
    /// The nearest zone that contained the listener, whichever pair it gives
    /// (`src: 0x00784080 [decomp]`: the plugin restarts its channel when this changes).
    pub nearest: Option<usize>,
    /// The layer [`layer_of`] picked (`First` when no zone won).
    pub layer: Layer,
    /// The pair [`pair_of`] picked (`Def` when no zone won).
    pub pair: Pair,
    /// The opening jingle, empty when the record leaves it empty.
    pub opening: String,
    /// The looping track, empty when the record leaves it empty.
    pub looping: String,
    /// Where the record stands (the listener when no zone won).
    pub position: [f32; 3],
}

impl Selection {
    /// The track that starts: the opening when the record has one, else the loop.
    #[must_use]
    pub fn lead(&self) -> &str {
        if self.opening.is_empty() {
            &self.looping
        } else {
            &self.opening
        }
    }

    /// The loop that continues after the opening, when the record carries both: the plugin starts
    /// the opening and then the loop (`src: 0x00784080 [decomp]`). `None` for a record whose lead
    /// is its loop, or one with no loop at all.
    #[must_use]
    pub fn follow(&self) -> Option<&str> {
        (!self.opening.is_empty() && !self.looping.is_empty()).then_some(self.looping.as_str())
    }

    /// Whether the record leaves both slots empty (the zone plays nothing).
    #[must_use]
    pub fn is_silent(&self) -> bool {
        self.opening.is_empty() && self.looping.is_empty()
    }

    /// The category a started track is filed under: a zone's opening jingle is `Opening`, a
    /// running track (and the map's own) `Location` (`SF2-AUDIO-MUSIC-EVENTS`).
    #[must_use]
    pub fn category(&self) -> SoundCategory {
        if self.opening.is_empty() {
            SoundCategory::Location
        } else {
            SoundCategory::Opening
        }
    }
}

/// The music side of one map: its zones and the world record's own two tracks.
#[derive(Debug, Clone, PartialEq)]
pub struct Music {
    zones: Vec<MusicZone>,
    world: [String; 2],
}

impl Music {
    /// Read chunk `1011` and the music pair of chunk `1000`.
    ///
    /// # Errors
    ///
    /// A zone payload that does not parse ([`MusicError::Zones`]) or a map without a world record
    /// ([`MusicError::NoWorld`]). A map with no `1011` chunk has no zones.
    pub fn read(map: &Map) -> Result<Self, MusicError> {
        let world_chunk = map.chunk(WORLD_CHUNK).ok_or(MusicError::NoWorld)?;
        let world = WorldRecord::parse(world_chunk.raw())
            .map_err(|error| MusicError::World(error.to_string()))?;
        let [plain, location] = world.music();
        let zones = match map.chunk(ZONES_CHUNK) {
            Some(chunk) => MusicZones::parse(chunk.raw())
                .map_err(|error| MusicError::Zones(error.to_string()))?
                .zones()
                .to_vec(),
            None => Vec::new(),
        };
        Ok(Self {
            zones,
            world: [plain.to_string(), location.to_string()],
        })
    }

    /// The zones, in record order.
    #[must_use]
    pub fn zones(&self) -> &[MusicZone] {
        &self.zones
    }

    /// The world record's two tracks: `[plain, location]` (`SF2-AUDIO-MUSIC-WORLD`).
    #[must_use]
    pub fn world(&self) -> [&str; 2] {
        [&self.world[0], &self.world[1]]
    }

    /// The map's plain track, `music[0]` - the one the day gate plays.
    #[must_use]
    pub fn plain(&self) -> &str {
        &self.world[0]
    }

    /// The map's second slot, `music[1]` (the `sf2_location_*` track on most maps). Which engine
    /// field plays it, and when, is open (`SF2-AUDIO-MUSIC-WORLD`).
    #[must_use]
    pub fn location(&self) -> &str {
        &self.world[1]
    }

    /// The world's own track at `hour`: the plain track inside the day window, nothing at night
    /// (`src: 0x007832A0 [decomp]`).
    #[must_use]
    pub fn world_track(&self, hour: f32) -> Option<&str> {
        (world_plays(hour) && !self.world[0].is_empty()).then_some(self.world[0].as_str())
    }

    /// Every zone that contains the listener, with its distance to the record position, in record
    /// order (`src: 0x00784080 [decomp]`).
    #[must_use]
    pub fn hits(&self, listener: [f32; 3]) -> Vec<(usize, f32)> {
        self.zones
            .iter()
            .enumerate()
            .filter_map(|(index, zone)| {
                let shape = zone_shape(zone);
                shape
                    .contains(listener)
                    .then(|| (index, shape.distance(listener)))
            })
            .collect()
    }

    /// The nearest zone that contains the listener (`src: 0x00784080 [decomp]`: the minimum
    /// distance wins, not the first hit).
    #[must_use]
    pub fn nearest(&self, listener: [f32; 3]) -> Option<usize> {
        self.hits(listener)
            .into_iter()
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(index, _)| index)
    }

    /// What plays at `listener` for the day fraction `day_fraction`, with the app's own random
    /// draw choosing the layer (`SF2-AUDIO-MUSIC-ZONE`, `-WORLD`).
    ///
    /// Deterministic: the same data, listener, fraction and draw give the same selection.
    #[must_use]
    pub fn select(&self, listener: [f32; 3], day_fraction: f32, draw: u32) -> Selection {
        let hour = day_fraction * 24.0;
        let nearest = self.nearest(listener);
        let Some(index) = nearest else {
            return Selection {
                zone: None,
                nearest: None,
                layer: Layer::First,
                pair: Pair::Def,
                opening: String::new(),
                looping: self.world_track(hour).unwrap_or_default().to_string(),
                position: listener,
            };
        };
        let Some(zone) = self.zones.get(index) else {
            return Selection {
                zone: None,
                nearest: None,
                layer: Layer::First,
                pair: Pair::Def,
                opening: String::new(),
                looping: self.world_track(hour).unwrap_or_default().to_string(),
                position: listener,
            };
        };
        let times = zone.times();
        let layer = layer_of(times.get(2).copied().unwrap_or(0.0), draw);
        let pair = pair_of(times, hour);
        let (opening, looping) = slots(zone.tracks(), layer, pair);
        Selection {
            zone: Some(index),
            nearest,
            layer,
            pair,
            opening,
            looping,
            position: zone.positioned().position(),
        }
    }
}

/// Everything that can go wrong while reading a map's music.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MusicError {
    /// The map carries no chunk `1000`.
    NoWorld,
    /// Chunk `1000` does not parse.
    World(String),
    /// Chunk `1011` does not parse.
    Zones(String),
}

impl std::fmt::Display for MusicError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoWorld => write!(f, "no world record (chunk {WORLD_CHUNK})"),
            Self::World(error) => write!(f, "chunk {WORLD_CHUNK}: {error}"),
            Self::Zones(error) => write!(f, "chunk {ZONES_CHUNK}: {error}"),
        }
    }
}

impl std::error::Error for MusicError {}

/// One team's record as the fight rule reads it: the count at `+4` and the strength at `+0xc`
/// (`src: 0x00783430 [decomp]`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Team {
    /// The team record's `+4`.
    pub count: i32,
    /// The team record's `+0xc`.
    pub strength: f32,
}

/// What the fight rule makes of the two team records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fighting {
    /// Neither side is fighting hard enough for a track (or one side has no strength).
    None,
    /// A big fight: `count_a * count_b >= 71`, or the first side is the weaker of the two.
    Battle,
    /// A small fight: neither battle, but the second side has more than
    /// [`COMBAT_MIN_ENEMY_COUNT`] figures.
    Combat,
}

/// The engine's fight decision (`src: 0x00783430 [decomp]`):
///
/// * neither side's strength may be zero and the counts together must exceed
///   [`FIGHT_MIN_COUNTS`], else nothing;
/// * `count_a * count_b >= 71` is a battle;
/// * otherwise a weaker first side (`strength_a < strength_b`) is a battle;
/// * otherwise more than two of the second side's figures are combat.
#[must_use]
pub fn fighting(a: Team, b: Team) -> Fighting {
    if a.count.saturating_add(b.count) <= FIGHT_MIN_COUNTS || a.strength == 0.0 || b.strength == 0.0
    {
        return Fighting::None;
    }
    let product = a.count.saturating_mul(b.count);
    if product >= BATTLE_COUNT_PRODUCT {
        return Fighting::Battle;
    }
    if a.strength < b.strength {
        return Fighting::Battle;
    }
    if b.count > COMBAT_MIN_ENEMY_COUNT {
        return Fighting::Combat;
    }
    Fighting::None
}

/// The track a fight starts (`src: 0x00783430 [decomp]`).
///
/// A base install (`addon == false`) picks by `rand & 1` over its two tracks; an install with the
/// add-on layer picks by `rand % 3` (battle) or `rand % 4` (combat) over the extra tracks too.
#[must_use]
pub fn fight_track(fighting: Fighting, addon: bool, draw: u32) -> Option<&'static str> {
    match (fighting, addon) {
        (Fighting::None, _) => None,
        (Fighting::Battle, false) => BATTLE_TRACKS.get((draw & 1) as usize).copied(),
        (Fighting::Battle, true) => match draw % 3 {
            0 => BATTLE_TRACKS.first().copied(),
            1 => BATTLE_TRACKS.get(1).copied(),
            _ => Some(ADDON_BATTLE_TRACK),
        },
        (Fighting::Combat, false) => COMBAT_TRACKS.get((draw & 1) as usize).copied(),
        (Fighting::Combat, true) => match draw % 4 {
            0 => COMBAT_TRACKS.first().copied(),
            1 => COMBAT_TRACKS.get(1).copied(),
            2 => ADDON_COMBAT_TRACKS.first().copied(),
            _ => ADDON_COMBAT_TRACKS.get(1).copied(),
        },
    }
}

/// The death melody, or nothing when the dying object's kind word is [`DEATH_SILENT_KIND`]
/// (`src: 0x00783A60 [decomp]`).
#[must_use]
pub fn death_track(kind: i32) -> Option<&'static str> {
    (kind != DEATH_SILENT_KIND).then_some(DEATH_TRACK)
}

/// The main menu's theme: the add-on's when its layer is mounted, else the base one.
#[must_use]
pub fn menu_track(addon: bool) -> &'static str {
    if addon {
        ADDON_MENU_TRACK
    } else {
        MENU_TRACK
    }
}

/// The credits theme: the add-on's when its layer is mounted, else the base one.
#[must_use]
pub fn credits_track(addon: bool) -> &'static str {
    if addon {
        ADDON_CREDITS_TRACK
    } else {
        CREDITS_TRACK
    }
}

/// The music bus gain while a line speaks (`SF2-AUDIO-MUSIC-DUCK`; the amount is a stand-in).
#[must_use]
pub fn gain(ducked: bool) -> f32 {
    if ducked {
        DUCK_GAIN
    } else {
        1.0
    }
}

/// What plays now.
#[derive(Debug, Clone, PartialEq)]
pub struct Playing {
    /// The track's path as the data spells it.
    pub track: String,
    /// The category it started under.
    pub category: SoundCategory,
}

/// One decision for the window: stop what plays, then start `track` under `category` with
/// `fade_ms`. `track == None` stops the music.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// The track to start, or `None` to stop.
    pub track: Option<String>,
    /// The loop that continues once `track` has played out (a zone's opening jingle); `None` when
    /// `track` itself is the loop.
    pub follow: Option<String>,
    /// The category the track starts under (also the category a stop fades as).
    pub category: SoundCategory,
    /// The cross-fade, from the install's table (`SF2-AUDIO-XFADE`).
    pub fade_ms: u32,
    /// A one-shot that plays over what runs (the death melody) and leaves the state alone.
    pub one_shot: bool,
}

/// One tick's inputs for [`Director::tick`].
#[derive(Debug, Clone)]
pub struct Frame<'a> {
    /// The world's clock in seconds (the battle cooldown is measured on it).
    pub now: f64,
    /// What the map and its zones give at the listener ([`Music::select`]).
    pub selection: &'a Selection,
    /// The fight rule's answer for the two team records ([`fighting`]).
    pub fighting: Fighting,
    /// A death event the music answers, with the dying object's kind word ([`death_track`]).
    pub death: Option<i32>,
    /// The running cutscene's music: `Some("")` for a scene that began with no music,
    /// `Some(path)` for its track, `None` while no scene runs.
    pub scene: Option<&'a str>,
    /// Whether the add-on's music layer is mounted (the third and fourth fight picks).
    pub addon: bool,
    /// The music director's own random draw.
    pub draw: u32,
    /// The install's cross-fade table (`SF2-AUDIO-XFADE`).
    pub table: &'a CrossFadeDurations,
    /// A spoken line plays: the music ducks (`SF2-AUDIO-MUSIC-DUCK`).
    pub speaking: bool,
}

/// The music state machine the window drives, one decision per tick.
///
/// It keeps what plays, the battle cooldown, the scene's own track, the request a scene holds
/// (`MusicWaitForCutScene`) and the duck under speech. [`Director::tick`] answers `None` when
/// nothing changes, so the window only restarts a voice on a real change.
#[derive(Debug, Default, Clone)]
pub struct Director {
    playing: Option<Playing>,
    fight_cooldown_end: f64,
    scene_track: Option<String>,
    held: Option<String>,
    ducked: bool,
}

impl Director {
    /// A silent director: nothing plays and nothing is held.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget everything: a new world starts silent.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// What plays now.
    #[must_use]
    pub fn playing(&self) -> Option<&Playing> {
        self.playing.as_ref()
    }

    /// The track a cutscene holds for its end (`MusicWaitForCutScene`).
    #[must_use]
    pub fn held(&self) -> Option<&str> {
        self.held.as_deref()
    }

    /// Whether the music is ducked under speech now.
    #[must_use]
    pub fn ducked(&self) -> bool {
        self.ducked
    }

    /// The cross-fade a category's track starts with, from the install's table.
    #[must_use]
    pub fn fade(table: &CrossFadeDurations, category: SoundCategory) -> u32 {
        table.fade_ms(&category).unwrap_or(DEFAULT_FADE_MS)
    }

    fn start(
        &mut self,
        track: &str,
        follow: Option<&str>,
        category: SoundCategory,
        table: &CrossFadeDurations,
    ) -> Change {
        let fade_ms = Self::fade(table, category.clone());
        self.playing = Some(Playing {
            track: track.to_string(),
            category: category.clone(),
        });
        Change {
            track: Some(track.to_string()),
            follow: follow.map(str::to_string),
            category,
            fade_ms,
            one_shot: false,
        }
    }

    fn stop(category: SoundCategory) -> Change {
        Change {
            track: None,
            follow: None,
            category,
            fade_ms: STOP_FADE_MS,
            one_shot: false,
        }
    }

    /// One tick: the scene's track, the death melody, the fight rule, then the map's own track.
    pub fn tick(&mut self, frame: &Frame<'_>) -> Option<Change> {
        self.ducked = frame.speaking;
        // 1. A cutscene's own track owns the music while the scene runs; anything the map asks for
        //    meanwhile is held until the scene ends (`MusicWaitForCutScene`, `SF2-CUT-MUSIC`).
        if let Some(scene) = frame.scene {
            if !scene.is_empty() {
                if self.scene_track.as_deref() != Some(scene) {
                    self.scene_track = Some(scene.to_string());
                    self.held = None;
                    return Some(self.start(scene, None, SoundCategory::CutScene, frame.table));
                }
                if !frame.selection.is_silent() {
                    self.held = Some(frame.selection.lead().to_string());
                }
                return None;
            }
            return None;
        }
        // 2. The scene is over: the world's music returns, or the track it held starts instead.
        if self.scene_track.take().is_some() {
            self.playing = None;
        }
        if let Some(held) = self.held.take() {
            return Some(self.start(&held, None, SoundCategory::Location, frame.table));
        }
        // 3. The death melody plays over whatever runs; it changes no state.
        if let Some(kind) = frame.death {
            if let Some(track) = death_track(kind) {
                return Some(Change {
                    track: Some(track.to_string()),
                    follow: None,
                    category: SoundCategory::None,
                    fade_ms: 0,
                    one_shot: true,
                });
            }
        }
        // 4. The fight rule, its 15 s cooldown and the return to peace.
        let fighting_now = self
            .playing
            .as_ref()
            .is_some_and(|playing| playing.category == SoundCategory::Battle);
        match frame.fighting {
            Fighting::None => {
                if fighting_now {
                    // A fight track holds the music until peace; the map's own waits for it.
                    if frame.now >= self.fight_cooldown_end {
                        self.playing = None;
                        return Some(Self::stop(SoundCategory::Battle));
                    }
                    return None;
                }
            }
            kind => {
                if fighting_now {
                    // The fight track holds until the cooldown's peace; nothing restarts it.
                    return None;
                }
                if let Some(track) = fight_track(kind, frame.addon, frame.draw) {
                    self.fight_cooldown_end = frame.now + FIGHT_COOLDOWN_SECONDS;
                    return Some(self.start(track, None, SoundCategory::Battle, frame.table));
                }
            }
        }
        // 5. The map's own track or its zone's.
        if frame.selection.is_silent() {
            if self.playing.is_some() {
                self.playing = None;
                return Some(Self::stop(SoundCategory::Location));
            }
            return None;
        }
        let lead = frame.selection.lead();
        if self.playing.as_ref().map(|playing| playing.track.as_str()) == Some(lead) {
            return None;
        }
        Some(self.start(
            lead,
            frame.selection.follow(),
            frame.selection.category(),
            frame.table,
        ))
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn tracks(list: [&str; 8]) -> Vec<String> {
        list.iter().map(|each| (*each).to_string()).collect()
    }

    fn table_of(location: u32, battle: u32, cut_scene: u32) -> CrossFadeDurations {
        let mut entries = std::collections::BTreeMap::new();
        entries.insert(SoundCategory::Location, location);
        entries.insert(SoundCategory::Battle, battle);
        entries.insert(SoundCategory::CutScene, cut_scene);
        // The shipped table names all three the music starts under; a zone's jingle is `Opening`.
        entries.insert(SoundCategory::Opening, cut_scene);
        CrossFadeDurations {
            default_ms: Some(DEFAULT_FADE_MS),
            entries,
            unknown: Vec::new(),
        }
    }

    fn selection(opening: &str, looping: &str) -> Selection {
        Selection {
            zone: Some(0),
            nearest: Some(0),
            layer: Layer::First,
            pair: Pair::Def,
            opening: opening.to_string(),
            looping: looping.to_string(),
            position: [0.0; 3],
        }
    }

    /// The measured pattern of a zone: the openings are `aa_silence_short`, the loops the real
    /// track; the second layer of the release record is the silence pair.
    #[test]
    fn a_layer_is_opening_loop_alt_opening_alt_loop_in_stream_order() {
        let record = tracks([
            "base/sound/00_music/aa_silence_short.mp3",
            "base/sound/00_music/sf2_location_fireforge.mp3",
            "base/sound/00_music/aa_silence_short.mp3",
            "base/sound/00_music/sf2_location_fireforge.mp3",
            "base/sound/00_music/aa_silence_short.mp3",
            "base/sound/00_music/aa_silence.mp3",
            "base/sound/00_music/aa_silence_short.mp3",
            "base/sound/00_music/aa_silence.mp3",
        ]);
        let (opening, looping) = slots(&record, Layer::First, Pair::Def);
        assert_eq!(opening, "base/sound/00_music/aa_silence_short.mp3");
        assert_eq!(looping, "base/sound/00_music/sf2_location_fireforge.mp3");
        let (opening, looping) = slots(&record, Layer::First, Pair::Alt);
        assert_eq!(opening, "base/sound/00_music/aa_silence_short.mp3");
        assert_eq!(looping, "base/sound/00_music/sf2_location_fireforge.mp3");
        let (opening, looping) = slots(&record, Layer::Second, Pair::Def);
        assert_eq!(opening, "base/sound/00_music/aa_silence_short.mp3");
        assert_eq!(looping, "base/sound/00_music/aa_silence.mp3");
        // A record that fills only every second slot keeps its openings empty.
        let sparse = tracks([
            "",
            "base/sound/00_music/sf2_plain_in_oblivion.mp3",
            "",
            "base/sound/00_music/sf2_plain_in_oblivion.mp3",
            "",
            "base/sound/00_music/sf2_plain_in_oblivion.mp3",
            "",
            "base/sound/00_music/sf2_plain_in_oblivion.mp3",
        ]);
        assert_eq!(
            slots(&sparse, Layer::Second, Pair::Alt),
            (
                String::new(),
                "base/sound/00_music/sf2_plain_in_oblivion.mp3".to_string()
            )
        );
        // A missing slot (a short record) is empty, not an error.
        assert_eq!(
            slots(&record[..5], Layer::Second, Pair::Alt),
            (String::new(), String::new())
        );
    }

    #[test]
    fn the_layer_probability_counts_the_second_layer() {
        // 0.5 means half of the draws take the second layer: 0..=49 of `rand % 100`.
        assert_eq!(layer_of(0.5, 0), Layer::Second);
        assert_eq!(layer_of(0.5, 49), Layer::Second);
        assert_eq!(layer_of(0.5, 50), Layer::First);
        assert_eq!(layer_of(0.5, 99), Layer::First);
        // 1.0 always, 0.0 never (the shipped extremes).
        for draw in 0..100 {
            assert_eq!(layer_of(1.0, draw), Layer::Second, "draw {draw}");
            assert_eq!(layer_of(0.0, draw), Layer::First, "draw {draw}");
        }
        // The draw is taken modulo 100 first, as `_rand() % 100` does.
        assert_eq!(layer_of(0.5, 150), Layer::First);
        // The 0.75 records are three quarters of the draws.
        let second = (0..100)
            .filter(|draw| layer_of(0.75, *draw) == Layer::Second)
            .count();
        assert_eq!(second, 75);
    }

    #[test]
    fn the_window_picks_def_inside_and_alt_outside_with_both_edges_included() {
        // The 482 lake windows are 07:00 .. 22:00.
        let times = [0.291_666_7, 0.916_666_7, 0.5];
        assert_eq!(pair_of(times, 12.0), Pair::Def);
        assert_eq!(pair_of(times, 7.01), Pair::Def);
        assert_eq!(pair_of(times, 21.99), Pair::Def);
        assert_eq!(pair_of(times, 6.99), Pair::Alt);
        assert_eq!(pair_of(times, 22.01), Pair::Alt);
        // The whole-day window is always def.
        assert_eq!(pair_of([0.0, 1.0, 0.5], 0.0), Pair::Def);
        assert_eq!(pair_of([0.0, 1.0, 0.5], 23.9), Pair::Def);
    }

    #[test]
    fn the_world_track_plays_only_between_four_and_twentyone() {
        assert!(!world_plays(0.0), "midnight");
        assert!(!world_plays(4.0), "04:00 is the stop branch");
        assert!(world_plays(4.01));
        assert!(world_plays(12.0));
        assert!(world_plays(20.99));
        assert!(!world_plays(21.0), "21:00 is the stop branch");
        assert!(!world_plays(23.9));
    }

    #[test]
    fn the_selection_derives_the_track_and_its_category() {
        let zone = selection("", "base/sound/00_music/a.mp3");
        assert_eq!(zone.lead(), "base/sound/00_music/a.mp3");
        assert_eq!(zone.category(), SoundCategory::Location);
        assert!(!zone.is_silent());
        let opening = selection("base/sound/00_music/o.mp3", "base/sound/00_music/a.mp3");
        assert_eq!(opening.lead(), "base/sound/00_music/o.mp3");
        assert_eq!(opening.category(), SoundCategory::Opening);
        let silent = selection("", "");
        assert!(silent.is_silent());
        assert_eq!(silent.lead(), "");
        let window = [0.291_666_7f32, 0.916_666_7f32, 0.5];
        assert_eq!(pair_of(window, 12.0), Pair::Def);
    }

    #[test]
    fn the_fight_rule_follows_the_read_thresholds() {
        let weak = Team {
            count: 4,
            strength: 10.0,
        };
        let strong = Team {
            count: 4,
            strength: 30.0,
        };
        // The counts together must exceed 5.
        assert_eq!(
            fighting(
                Team {
                    count: 2,
                    strength: 5.0
                },
                Team {
                    count: 3,
                    strength: 5.0
                }
            ),
            Fighting::None,
            "2 + 3 is not above 5"
        );
        // Equal strengths and only two enemies is nothing (`count_b > 2` is required).
        assert_eq!(
            fighting(
                Team {
                    count: 4,
                    strength: 10.0
                },
                Team {
                    count: 2,
                    strength: 5.0
                }
            ),
            Fighting::None,
            "equal-or-stronger first side, two enemies, no battle"
        );
        // A zero strength on either side is nothing.
        assert_eq!(
            fighting(
                Team {
                    count: 10,
                    strength: 0.0
                },
                strong
            ),
            Fighting::None
        );
        assert_eq!(
            fighting(
                strong,
                Team {
                    count: 10,
                    strength: 0.0
                }
            ),
            Fighting::None
        );
        // Counts 3 + 4 = 7 > 5, product 12 < 71, first side weaker: a battle.
        assert_eq!(fighting(weak, strong), Fighting::Battle);
        // Product exactly 71 is a battle.
        assert_eq!(
            fighting(
                Team {
                    count: 71,
                    strength: 5.0
                },
                Team {
                    count: 1,
                    strength: 999.0
                }
            ),
            Fighting::Battle
        );
        assert_eq!(
            fighting(
                Team {
                    count: 70,
                    strength: 999.0
                },
                Team {
                    count: 1,
                    strength: 5.0
                }
            ),
            Fighting::None,
            "70 * 1 is below 71, no weaker first side and one enemy"
        );
        // Product 70, first side not weaker, more than two enemies: combat.
        assert_eq!(
            fighting(
                Team {
                    count: 10,
                    strength: 50.0
                },
                Team {
                    count: 7,
                    strength: 20.0
                }
            ),
            Fighting::Combat
        );
    }

    #[test]
    fn the_fight_tracks_follow_the_two_branches() {
        let battle_base: Vec<&str> = (0..4)
            .filter_map(|draw| fight_track(Fighting::Battle, false, draw))
            .collect();
        assert_eq!(
            battle_base,
            vec![
                BATTLE_TRACKS[0],
                BATTLE_TRACKS[1],
                BATTLE_TRACKS[0],
                BATTLE_TRACKS[1]
            ]
        );
        let battle_addon: Vec<&str> = (0..6)
            .filter_map(|draw| fight_track(Fighting::Battle, true, draw))
            .collect();
        assert_eq!(battle_addon[0], BATTLE_TRACKS[0]);
        assert_eq!(battle_addon[1], BATTLE_TRACKS[1]);
        assert_eq!(battle_addon[2], ADDON_BATTLE_TRACK);
        assert_eq!(battle_addon[3], BATTLE_TRACKS[0]);
        let combat_base: Vec<&str> = (0..2)
            .filter_map(|draw| fight_track(Fighting::Combat, false, draw))
            .collect();
        assert_eq!(combat_base, vec![COMBAT_TRACKS[0], COMBAT_TRACKS[1]]);
        let combat_addon: Vec<&str> = (0..4)
            .filter_map(|draw| fight_track(Fighting::Combat, true, draw))
            .collect();
        assert_eq!(
            combat_addon,
            vec![
                COMBAT_TRACKS[0],
                COMBAT_TRACKS[1],
                ADDON_COMBAT_TRACKS[0],
                ADDON_COMBAT_TRACKS[1]
            ]
        );
        assert_eq!(fight_track(Fighting::None, true, 0), None);
    }

    #[test]
    fn the_death_melody_skips_kind_two_and_the_menu_tracks_are_the_measured_files() {
        assert_eq!(death_track(0), Some(DEATH_TRACK));
        assert_eq!(death_track(1), Some(DEATH_TRACK));
        assert_eq!(death_track(2), None);
        assert_eq!(menu_track(false), MENU_TRACK);
        assert_eq!(menu_track(true), ADDON_MENU_TRACK);
        assert_eq!(credits_track(false), CREDITS_TRACK);
        assert_eq!(credits_track(true), ADDON_CREDITS_TRACK);
        for path in [
            MENU_TRACK,
            CREDITS_TRACK,
            ADDON_MENU_TRACK,
            ADDON_CREDITS_TRACK,
            DEATH_TRACK,
            ADDON_BATTLE_TRACK,
        ] {
            assert!(path.ends_with(".mp3"), "{path}");
        }
    }

    #[test]
    fn the_duck_gain_is_the_stated_stand_in() {
        assert!((gain(false) - 1.0).abs() < 1e-6);
        assert!((gain(true) - DUCK_GAIN).abs() < 1e-6);
        let mut director = Director::new();
        let table = table_of(1500, 1000, 1500);
        let selection = selection("", "base/sound/00_music/map.mp3");
        let frame = |speaking| Frame {
            now: 0.0,
            selection: &selection,
            fighting: Fighting::None,
            death: None,
            scene: None,
            addon: false,
            draw: 0,
            table: &table,
            speaking,
        };
        assert!(!director.ducked());
        director.tick(&frame(true));
        assert!(director.ducked());
        director.tick(&frame(false));
        assert!(!director.ducked());
    }

    #[test]
    fn a_changed_zone_starts_its_track_with_the_table_fade() {
        let table = table_of(1500, 1000, 1500);
        let mut director = Director::new();
        let first = selection(
            "base/sound/00_music/aa_silence_short.mp3",
            "base/sound/00_music/a.mp3",
        );
        let change = director
            .tick(&Frame {
                now: 0.0,
                selection: &first,
                fighting: Fighting::None,
                death: None,
                scene: None,
                addon: false,
                draw: 0,
                table: &table,
                speaking: false,
            })
            .expect("the first track starts");
        assert_eq!(
            change.track.as_deref(),
            Some("base/sound/00_music/aa_silence_short.mp3")
        );
        assert_eq!(change.category, SoundCategory::Opening);
        assert_eq!(change.fade_ms, 1500);
        // The same selection again is no change.
        assert_eq!(
            director.tick(&Frame {
                now: 0.1,
                selection: &first,
                fighting: Fighting::None,
                death: None,
                scene: None,
                addon: false,
                draw: 0,
                table: &table,
                speaking: false,
            }),
            None
        );
        // A zone that leaves both slots empty stops the music with the manager's fade.
        let silent = selection("", "");
        let stopped = director
            .tick(&Frame {
                now: 0.2,
                selection: &silent,
                fighting: Fighting::None,
                death: None,
                scene: None,
                addon: false,
                draw: 0,
                table: &table,
                speaking: false,
            })
            .expect("silence stops");
        assert_eq!(stopped.track, None);
        assert_eq!(stopped.fade_ms, STOP_FADE_MS);
    }

    #[test]
    fn a_battle_starts_once_and_peace_returns_after_the_cooldown() {
        let table = table_of(1500, 1000, 1500);
        let mut director = Director::new();
        let selection = selection("", "base/sound/00_music/map.mp3");
        let frame = |now: f64, fighting: Fighting| Frame {
            now,
            selection: &selection,
            fighting,
            death: None,
            scene: None,
            addon: false,
            draw: 0,
            table: &table,
            speaking: false,
        };
        let change = director
            .tick(&frame(0.0, Fighting::Battle))
            .expect("a battle track starts");
        assert_eq!(change.track.as_deref(), Some(BATTLE_TRACKS[0]));
        assert_eq!(change.category, SoundCategory::Battle);
        assert_eq!(change.fade_ms, 1000);
        // Still fighting: the track is not restarted.
        assert_eq!(director.tick(&frame(10.0, Fighting::Battle)), None);
        // Peace before the cooldown: nothing yet.
        assert_eq!(director.tick(&frame(10.0, Fighting::None)), None);
        // After it: the 3000 ms fade-out.
        let stopped = director
            .tick(&frame(FIGHT_COOLDOWN_SECONDS + 0.5, Fighting::None))
            .expect("back to peace");
        assert_eq!(stopped.track, None);
        assert_eq!(stopped.fade_ms, STOP_FADE_MS);
        // And then the map's own track comes back.
        let returned = director
            .tick(&frame(16.0, Fighting::None))
            .expect("the map track returns");
        assert_eq!(
            returned.track.as_deref(),
            Some("base/sound/00_music/map.mp3")
        );
    }

    #[test]
    fn a_cutscene_holds_the_maps_request_and_releases_it_at_the_end() {
        let table = table_of(1500, 1000, 1500);
        let mut director = Director::new();
        let selection = selection("", "base/sound/00_music/map.mp3");
        let scene = "base/sound/00_music/cutscene_music/cs_intro.mp3";
        let frame = |scene: Option<&'static str>| Frame {
            now: 0.0,
            selection: &selection,
            fighting: Fighting::None,
            death: None,
            scene,
            addon: false,
            draw: 0,
            table: &table,
            speaking: false,
        };
        let change = director
            .tick(&frame(Some(scene)))
            .expect("the scene's track");
        assert_eq!(change.track.as_deref(), Some(scene));
        assert_eq!(change.category, SoundCategory::CutScene);
        assert_eq!(change.fade_ms, 1500);
        // The map's request waits for the scene's end (`MusicWaitForCutScene`).
        assert_eq!(director.tick(&frame(Some(scene))), None);
        assert_eq!(director.held(), Some("base/sound/00_music/map.mp3"));
        // The scene ends: the held track starts, not the selection it would have started anyway.
        let released = director.tick(&frame(None)).expect("the held track");
        assert_eq!(
            released.track.as_deref(),
            Some("base/sound/00_music/map.mp3")
        );
        assert_eq!(released.fade_ms, 1500);
        assert_eq!(director.held(), None);
        // A scene that began without music leaves what plays alone.
        let mut director = Director::new();
        director.tick(&frame(None)).expect("the map track");
        assert_eq!(director.tick(&frame(Some(""))), None);
        assert!(director.playing().is_some());
    }

    #[test]
    fn a_death_is_a_one_shot_that_leaves_the_track_playing() {
        let table = table_of(1500, 1000, 1500);
        let mut director = Director::new();
        let selection = selection("", "base/sound/00_music/map.mp3");
        director.tick(&Frame {
            now: 0.0,
            selection: &selection,
            fighting: Fighting::None,
            death: None,
            scene: None,
            addon: false,
            draw: 0,
            table: &table,
            speaking: false,
        });
        let died = director
            .tick(&Frame {
                now: 1.0,
                selection: &selection,
                fighting: Fighting::None,
                death: Some(0),
                scene: None,
                addon: false,
                draw: 0,
                table: &table,
                speaking: false,
            })
            .expect("the death melody");
        assert!(died.one_shot);
        assert_eq!(died.track.as_deref(), Some(DEATH_TRACK));
        assert_eq!(
            director.playing().map(|playing| playing.track.as_str()),
            Some("base/sound/00_music/map.mp3"),
            "the map's track is still the state"
        );
        // Kind 2 answers nothing.
        let quiet = director.tick(&Frame {
            now: 2.0,
            selection: &selection,
            fighting: Fighting::None,
            death: Some(DEATH_SILENT_KIND),
            scene: None,
            addon: false,
            draw: 0,
            table: &table,
            speaking: false,
        });
        assert_eq!(quiet, None);
    }

    #[test]
    fn the_peace_stop_uses_the_manager_fade_not_the_table() {
        let table = CrossFadeDurations::default();
        assert_eq!(
            Director::fade(&table, SoundCategory::Location),
            DEFAULT_FADE_MS
        );
        assert_eq!(table.fade_ms(&SoundCategory::Location), None);
        let full = table_of(2500, 1000, 1500);
        assert_eq!(Director::fade(&full, SoundCategory::Location), 2500);
        assert_eq!(Director::fade(&full, SoundCategory::Battle), 1000);
        assert_eq!(
            Director::fade(&full, SoundCategory::UiMenu),
            DEFAULT_FADE_MS
        );
    }
}

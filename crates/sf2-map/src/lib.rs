// SPDX-License-Identifier: GPL-3.0-or-later
//! sf2-map — the `.map` container of SpellForce 2.
//!
//! A map is the same ChunkFile container the databases use, with a map-specific header: magic
//! `0xDD72_DD12`, container version 3, a word that is **1** on every shipped map, a word at `+0x0C`
//! that is **not** the chunk count (it runs 79…645 while every map carries 24 or 25 chunks) and
//! stays open, and a final zero word. Then one 16-byte descriptor per chunk — id, flags, stored
//! size, tag, decompressed size — exactly as in `base/data/GameData.cff`.
//!
//! Measured on the retail install (`docs/spec/SF2-MAP.md`): **181 entries, 112 distinct maps**,
//! every image walking to its exact end, every zlib payload inflating to its declared length, and
//! no chunk id outside the 25-entry inventory below.
//!
//! Every payload is preserved byte for byte. A chunk is typed only when a plan closes on the
//! shipped bytes, otherwise it is kept raw with a named reason — the rule the database reader
//! follows too. All 25 ids of the inventory are typed: chunk `1000` ([`WorldRecord`]) walks its
//! whole record and ends on the payload's last byte on all 112 maps, as do chunk `1019`'s weather
//! record ([`WeatherRecord`]), chunk `1004`'s run of player kits ([`PlayerKits`]), chunk `1007`'s run
//! of figures ([`Figures`]), chunk `1010`'s atmosphere zones ([`AtmoZones`]), chunk `1011`'s music
//! zones ([`MusicZones`]), chunk `1012`'s run of portal points ([`Portals`]), chunk `1020`'s defence
//! areas ([`DefenseAreas`]), chunk `1021`'s run of no-build areas ([`Areas`]), chunk `1022`'s script
//! zones ([`ScriptZones`]), chunk `1008`'s water regions ([`Waters`]), chunk `1006`'s buildings
//! ([`Buildings`]), chunk `1018`'s script groups ([`ScriptGroups`]), chunk `1024`'s impostors
//! ([`Impostors`]), chunk `1001`'s objects ([`Objects`]), chunk `1003`'s object resources
//! ([`ObjectResources`]), chunk `9000`'s team list ([`Teams`]), chunk `3000`'s players ([`Players`])
//! and `9010`'s texture ([`MapTexture`]). Chunk `1014` is the map's settings record
//! ([`TeamSettings::parse`]) and `1002`, `1009`, `1013`, `1015` and `1016` are the empty runs
//! ([`EmptyEntityRun`]) — the six ids that carry no entity record at all.
//!
//! ```no_run
//! let image = std::fs::read("p300_westguard.map").expect("map");
//! let map = sf2_map::Map::parse(&image).expect("a map");
//! println!("{} chunks, file type {}", map.chunks().len(), map.header().file_type());
//! for chunk in map.chunks() {
//!     println!("{} tag {} {} B", chunk.id(), chunk.tag(), chunk.raw().len());
//! }
//! ```

pub mod areas;
pub mod atmo_zones;
pub mod buildings;
pub mod defense;
pub mod emptyrun;
pub mod entity;
pub mod figures;
pub mod impostors;
pub mod kits;
pub mod material;
pub mod music_zones;
pub mod object_resources;
pub mod objects;
pub mod players;
pub mod portals;
pub mod script_groups;
pub mod script_zones;
pub mod teams;
pub mod terrain;
pub mod texture;
pub mod water;
pub mod weather;
pub mod world;

pub use areas::{AreaError, AreaNoBuild, Areas};
pub use atmo_zones::{AtmoZone, AtmoZoneError, AtmoZones};
pub use buildings::{Building, BuildingError, Buildings};
pub use defense::{DefenseArea, DefenseAreas, DefenseError};
pub use emptyrun::{EmptyEntityRun, EmptyRunError, EMPTY_RUN_IDS, EMPTY_RUN_TYPED};
pub use entity::{
    Aspect, AspectBody, Cursor, Entity, EntityError, Loot, LootEntry, Merchant, MerchantSlot,
    Positioned, Roam,
};
pub use figures::{Figure, FigureError, FigureTail, Figures};
pub use impostors::{Impostor, ImpostorError, Impostors};
pub use kits::{KitError, KitItem, PlayerKit, PlayerKits};
pub use material::{
    material_cell, Flags, Materials, FLAG_BLOCKED, FLAG_DEEP_WATER, FLAG_NO_FLOOD,
    FLAG_STATIC_BLOCK, FLAG_WATER, MATERIAL_SLOTS,
};
pub use music_zones::{MusicZone, MusicZoneError, MusicZones};
pub use object_resources::{ObjectResource, ObjectResourceError, ObjectResources};
pub use objects::{Object, ObjectError, Objects};
pub use players::{Player, PlayerData, PlayerError, PlayerPair, PlayerValue, Players};
pub use portals::{PortalError, PortalPoint, Portals};
pub use script_groups::{ScriptGroup, ScriptGroupError, ScriptGroups};
pub use script_zones::{ScriptZone, ScriptZoneError, ScriptZones};
pub use teams::{
    SettingsPair, SettingsRow, Team, TeamEntry, TeamError, TeamLink, TeamSettings, Teams,
};
pub use terrain::{
    Terrain, TerrainError, TerrainLevel, TerrainLevels, CELL_SIZE, FLYING_WEIGHT_BASE,
    FLYING_WEIGHT_SLOPE, FLYING_WINDOW, MAX_LEVELS,
};
pub use texture::{MapTexture, Texture, TextureError};
pub use water::{Water, WaterError, Waters};
pub use weather::{WeatherEntry, WeatherError, WeatherRecord};
pub use world::{
    Grass, GrassLayer, Grid, TailGrid, TerrainObject, TerrainSlot, WorldError, WorldRecord,
};

use std::error::Error;
use std::fmt;

/// The 20-byte ChunkFile header (`sf_io::chunkfile::HEADER_LEN`).
pub const HEADER_BYTES: usize = sf_io::chunkfile::HEADER_LEN;

/// The container version the Gold, DotP and FiD non-DLC maps carry; the three FiD DLC maps are
/// version 4 ([`CONTAINER_VERSIONS`], SF2-MAP-CONTAINER).
pub const CONTAINER_VERSION: u32 = 3;

/// Every container version a map may carry: 3 everywhere, and 4 on the three FiD DLC maps
/// (`dlc\map\Campaign\P601..P603`), whose descriptor is the version-3 one.
pub const CONTAINER_VERSIONS: [u32; 2] = [3, 4];

/// The header word at `+0x08`: **1** in every one of the 181 shipped map entries, and 0 in the
/// three databases. Its meaning is open; `docs/spec/SF2-MAP.md` SF2-MAP-CONTAINER records the value
/// and the positions it does *not* hold (it is not the chunk count).
pub const FILE_TYPE_MAP: u32 = 1;

/// Every chunk id the shipped maps carry, in the order `docs/spec/SF2-MAP.md` lists them. `1024`
/// occurs on 76 of the 181 entries; the other 24 ids occur on all of them.
pub const MAP_CHUNK_IDS: [u16; 25] = [
    1000, 1001, 1002, 1003, 1004, 1006, 1007, 1008, 1009, 1010, 1011, 1012, 1013, 1014, 1015, 1016,
    1018, 1019, 1020, 1021, 1022, 1024, 3000, 9000, 9010,
];

/// The reason a map payload is not typed yet. Named once so every chunk reports the same sentence.
const NO_DECODER: &str =
    "no decoder yet: this map chunk is preserved (docs/spec/SF2-MAP.md, SF2-MAP-CHUNKS)";

/// The id of the map's own settings record: five bytes handed to `0x007DC520`, not an entity chunk.
const ID_SETTINGS: u16 = 1014;

/// What chunk `1014` reports: it is typed by [`TeamSettings::parse`] and its bytes stay where they
/// were (`docs/spec/SF2-MAP.md`, SF2-MAP-SETTINGS).
const SETTINGS_TYPED: &str =
    "typed: the whole payload is the map's settings record (SF2-MAP-SETTINGS), bytes stay verbatim";

/// The id of the world record: one `CGdWorld` entity per map.
const ID_WORLD: u16 = 1000;

/// The id of the weather record: the map's weather sets, read by `CGdWeatherManager`.
const ID_WEATHER: u16 = 1019;

/// The id of the player kits: a run of category-10 `CGdPlayerKit` records.
const ID_PLAYER_KITS: u16 = 1004;

/// The id of the figures: a run of category-1 `CGdFigure` records.
const ID_FIGURES: u16 = 1007;

/// The id of the objects: a run of category-3 `CGdObject` records.
const ID_OBJECTS: u16 = 1001;

/// The id of the object resources: a run of category-5 `CGdObjectResource` records.
const ID_OBJECT_RESOURCES: u16 = 1003;

/// The id of the atmosphere zones: a run of category-17 `CGdEntityAtmoZone` records.
const ID_ATMO_ZONES: u16 = 1010;

/// The id of the music zones: a run of category-18 `CGdEntityMusicZone` records.
const ID_MUSIC_ZONES: u16 = 1011;

/// The id of the defence areas: a run of category-20 `CGdEntityAreaDefense` records.
const ID_DEFENSE: u16 = 1020;

/// The id of the script zones: a run of category-22 `CGdEntityScriptZone` records.
const ID_SCRIPT_ZONES: u16 = 1022;

/// The id of the portal points: a run of category-19 `CGdPortalPoint` records.
const ID_PORTALS: u16 = 1012;

/// The id of the no-build areas: a run of category-21 `CGdEntityAreaNoBuild` records.
const ID_AREAS: u16 = 1021;

/// The id of the buildings: a run of category-2 `CGdBuilding` records.
const ID_BUILDINGS: u16 = 1006;

/// The id of the water regions: a run of category-13 `CGdWater` records.
const ID_WATER: u16 = 1008;

/// The id of the script groups: a run of category-4 `CGdScriptGroup` records.
const ID_SCRIPT_GROUPS: u16 = 1018;

/// The id of the impostors: a run of category-6 `CGdEntityImpostor` records.
const ID_IMPOSTORS: u16 = 1024;

/// The id of the players: the map's per-clan player table, read by `0x00A445C0`.
const ID_PLAYERS: u16 = 3000;

/// What chunk `3000` reports: it is typed by [`Players`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-PLAYERS).
const PLAYERS_TYPED: &str =
    "typed: the whole payload is the map's player table (SF2-MAP-PLAYERS), bytes stay verbatim";

/// The id of the texture: the map's own texture, read by `0x0079C6C0`.
const ID_TEXTURE: u16 = 9010;

/// What chunk `9010` reports: it is typed by [`MapTexture`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-TEXTURE).
const TEXTURE_TYPED: &str =
    "typed: the whole payload is the map's texture (SF2-MAP-TEXTURE), bytes stay verbatim";

/// The id of the team list: the map's clan table, read by `0x007A1FB0`.
const ID_TEAMS: u16 = 9000;

/// What chunk `9000` reports: it is typed by [`Teams`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-TEAMS).
const TEAMS_TYPED: &str =
    "typed: the whole payload is the map's clan table (SF2-MAP-TEAMS), bytes stay verbatim";

/// What chunk `1024` reports: it is typed by [`Impostors`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-IMPOSTORS).
const IMPOSTORS_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::Impostor records (SF2-MAP-IMPOSTORS)";

/// What chunk `1018` reports: it is typed by [`ScriptGroups`] and its bytes stay where
/// they were (`docs/spec/SF2-MAP.md`, SF2-MAP-SCRIPTGROUPS).
const SCRIPT_GROUPS_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::ScriptGroup records (SF2-MAP-SCRIPTGROUPS)";

/// What chunk `1006` reports: it is typed by [`Buildings`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-BUILDINGS).
const BUILDINGS_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::Building records (SF2-MAP-BUILDINGS)";

/// What chunk `1008` reports: it is typed by [`Waters`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-WATER).
const WATER_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::Water records (SF2-MAP-WATER)";

/// What chunk `1004` reports: it is typed by [`PlayerKits`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-PLAYERKIT).
const PLAYER_KITS_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::PlayerKit records (SF2-MAP-PLAYERKIT)";

/// What chunk `1001` reports: it is typed by [`Objects`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-OBJECTS).
const OBJECTS_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::Object records (SF2-MAP-OBJECTS)";

/// What chunk `1003` reports: it is typed by [`ObjectResources`] and its bytes stay where
/// they were (`docs/spec/SF2-MAP.md`, SF2-MAP-OBJECTRESOURCES).
const OBJECT_RESOURCES_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::ObjectResource records ";

/// What chunk `1010` reports: it is typed by [`AtmoZones`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-ATMO).
const ATMO_ZONES_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::AtmoZone records (SF2-MAP-ATMO)";

/// What chunk `1011` reports: it is typed by [`MusicZones`] and its bytes stay where they
/// were (`docs/spec/SF2-MAP.md`, SF2-MAP-MUSIC).
const MUSIC_ZONES_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::MusicZone records (SF2-MAP-MUSIC)";

/// What chunk `1020` reports: it is typed by [`DefenseAreas`] and its bytes stay where they
/// were (`docs/spec/SF2-MAP.md`, SF2-MAP-DEFENSE).
const DEFENSE_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::DefenseArea records (SF2-MAP-DEFENSE)";

/// What chunk `1022` reports: it is typed by [`ScriptZones`] and its bytes stay where they
/// were (`docs/spec/SF2-MAP.md`, SF2-MAP-SCRIPTZONES).
const SCRIPT_ZONES_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::ScriptZone records (SF2-MAP-SCRIPTZONES)";

/// What chunk `1007` reports: it is typed by [`Figures`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-FIGURES).
const FIGURES_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::Figure records (SF2-MAP-FIGURES)";

/// What chunk `1012` reports: it is typed by [`Portals`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-PORTALS).
const PORTALS_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::PortalPoint records (SF2-MAP-PORTALS)";

/// What chunk `1021` reports: it is typed by [`Areas`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-AREAS).
const AREAS_TYPED: &str =
    "typed: the whole payload is a run of sf2_map::AreaNoBuild records (SF2-MAP-AREAS)";

/// What chunk `1019` reports: it is typed by [`WeatherRecord`] and its bytes stay where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-WEATHER).
const WEATHER_TYPED: &str =
    "typed: the whole record is sf2_map::WeatherRecord (SF2-MAP-WEATHER) and its bytes stay verbatim";

/// What chunk `1000` reports: its whole record is typed and its bytes stay exactly where they were
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-WORLD).
const WORLD_TYPED: &str =
    "typed: the whole record is sf2_map::WorldRecord (SF2-MAP-WORLD) and its bytes stay verbatim";

/// Everything that can go wrong while reading a map.
#[derive(Debug)]
pub enum MapError {
    /// The image is shorter than the 20-byte header.
    ShortHeader {
        /// How many bytes the image has.
        len: usize,
    },
    /// The shared container walk failed: magic, a descriptor past the end, zlib, declared size.
    Container(sf_io::Error),
    /// The container's version is not [`CONTAINER_VERSION`]; every shipped map is version 3.
    Version(u32),
    /// The header word at `+0x08` is not [`FILE_TYPE_MAP`]; a database is not a map.
    UnsupportedFileType {
        /// The value the header carries.
        file_type: u32,
    },
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ShortHeader { len } => {
                write!(f, "only {len} bytes, a map header is {HEADER_BYTES}")
            }
            Self::Container(error) => write!(f, "{error}"),
            Self::Version(version) => {
                write!(
                    f,
                    "container version {version}, a map is {CONTAINER_VERSION} or {}",
                    CONTAINER_VERSIONS[1]
                )
            }
            Self::UnsupportedFileType { file_type } => {
                write!(f, "header file type {file_type}, a map is {FILE_TYPE_MAP}")
            }
        }
    }
}

impl Error for MapError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Container(error) => Some(error),
            _ => None,
        }
    }
}

/// The measured header words (`+0x00` is the magic the container walk checks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    version: u32,
    file_type: u32,
    word: u32,
    pad: u32,
}

impl Header {
    /// The container version at `+0x04`: 3 on every map except the three FiD DLC maps, which are 4.
    #[must_use]
    pub fn version(&self) -> u32 {
        self.version
    }

    /// The word at `+0x08`: 1 in every shipped map ([`FILE_TYPE_MAP`]).
    #[must_use]
    pub fn file_type(&self) -> u32 {
        self.file_type
    }

    /// The word at `+0x0C`. Measured 79…645 over the 181 entries and **not** the chunk count
    /// (24, or 25 when `1024` is present); its meaning is open.
    #[must_use]
    pub fn word(&self) -> u32 {
        self.word
    }

    /// The word at `+0x10`: 0 on every version-3 map and nonzero on the three version-4 DLC maps
    /// (`0xECEC20AF`, `0xACEC20B1`, `0x6CEC20B0`). Its meaning is open; it is kept verbatim so a v4
    /// image re-emits byte for byte.
    #[must_use]
    pub fn pad(&self) -> u32 {
        self.pad
    }
}

/// One chunk of a map: its identity, its tag and its decompressed payload.
///
/// The payload is kept exactly as the container carries it. `tag` is the value the descriptor
/// stores at `+0x0A`, which the census calls a chunk's version (1, 2 or 3 depending on the id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapChunk {
    id: u16,
    tag: u16,
    flags: u16,
    declared: u32,
    stored: Vec<u8>,
    raw: Vec<u8>,
}

impl MapChunk {
    /// The chunk id (`1000`…`9010`, see [`MAP_CHUNK_IDS`]).
    #[must_use]
    pub fn id(&self) -> u16 {
        self.id
    }

    /// The descriptor's tag: 1, 2 or 3 depending on the chunk id.
    #[must_use]
    pub fn tag(&self) -> u16 {
        self.tag
    }

    /// The decompressed payload, byte for byte.
    #[must_use]
    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// The descriptor's flag word; bit 0 says the stored bytes are a zlib stream.
    #[must_use]
    pub fn flags(&self) -> u16 {
        self.flags
    }

    /// The payload's bytes as the file stores them (a zlib stream when `flags` bit 0 is set).
    #[must_use]
    pub fn stored(&self) -> &[u8] {
        &self.stored
    }

    /// What this payload is: chunks `1000` ([`WorldRecord`]), `1001` ([`Objects`]), `1003`
    /// ([`ObjectResources`]), `1004` ([`PlayerKits`]), `1007` ([`Figures`]), `1008`
    /// ([`Waters`]), `1006` ([`Buildings`]), `1018` ([`ScriptGroups`]), `1024` ([`Impostors`]),
    /// `1010` ([`AtmoZones`]), `1011` ([`MusicZones`]), `1012` ([`Portals`]), `1019`
    /// ([`WeatherRecord`]), `1020` ([`DefenseAreas`]), `1021` ([`Areas`]), `1022`
    /// ([`ScriptZones`]), `9000` ([`Teams`]), `3000` ([`Players`]) and `9010` ([`MapTexture`]) are
    /// typed whole, `1014` is the settings record ([`TeamSettings::parse`]), `1002`, `1009`, `1013`,
    /// `1015` and `1016` are empty runs ([`EmptyEntityRun`]), and any other id is preserved with the
    /// reason that it has no verified layout.
    #[must_use]
    pub fn reason(&self) -> &'static str {
        if self.id == ID_OBJECTS {
            return OBJECTS_TYPED;
        }
        if self.id == ID_OBJECT_RESOURCES {
            return OBJECT_RESOURCES_TYPED;
        }
        if self.id == ID_ATMO_ZONES {
            return ATMO_ZONES_TYPED;
        }
        if self.id == ID_MUSIC_ZONES {
            return MUSIC_ZONES_TYPED;
        }
        if self.id == ID_DEFENSE {
            return DEFENSE_TYPED;
        }
        if self.id == ID_SCRIPT_ZONES {
            return SCRIPT_ZONES_TYPED;
        }
        if self.id == ID_FIGURES {
            return FIGURES_TYPED;
        }
        if self.id == ID_PORTALS {
            return PORTALS_TYPED;
        }
        if self.id == ID_AREAS {
            return AREAS_TYPED;
        }
        if self.id == ID_SCRIPT_GROUPS {
            return SCRIPT_GROUPS_TYPED;
        }
        if self.id == ID_IMPOSTORS {
            return IMPOSTORS_TYPED;
        }
        if self.id == ID_TEAMS {
            return TEAMS_TYPED;
        }
        if self.id == ID_PLAYERS {
            return PLAYERS_TYPED;
        }
        if self.id == ID_TEXTURE {
            return TEXTURE_TYPED;
        }
        if self.id == ID_BUILDINGS {
            return BUILDINGS_TYPED;
        }
        if self.id == ID_WATER {
            return WATER_TYPED;
        }
        if self.id == ID_PLAYER_KITS {
            return PLAYER_KITS_TYPED;
        }
        if self.id == ID_WEATHER {
            return WEATHER_TYPED;
        }
        if self.id == ID_WORLD {
            WORLD_TYPED
        } else if self.id == ID_SETTINGS {
            SETTINGS_TYPED
        } else if EMPTY_RUN_IDS.contains(&self.id) {
            EMPTY_RUN_TYPED
        } else {
            NO_DECODER
        }
    }
}

/// A whole map: its header and its chunks in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    header: Header,
    chunks: Vec<MapChunk>,
}

impl Map {
    /// Walk a map image: the header words this crate names, then the shared container walk.
    ///
    /// The container walk is `sf_io::chunkfile`'s — the one reader SF1 and SF2 share
    /// (`docs/sf2/MERGE.md` §3) — so magic, descriptor bounds, zlib decoding and the declared-length
    /// check are the ones already proven on SF1's archives and saves; this reader adds the map
    /// header's words and refuses a container version that is not [`CONTAINER_VERSION`].
    pub fn parse(image: &[u8]) -> Result<Self, MapError> {
        if image.len() < HEADER_BYTES {
            return Err(MapError::ShortHeader { len: image.len() });
        }
        let header = Header {
            version: word(image, 4).unwrap_or(0),
            file_type: word(image, 8).unwrap_or(0),
            word: word(image, 12).unwrap_or(0),
            pad: word(image, 16).unwrap_or(0),
        };
        if header.file_type != FILE_TYPE_MAP {
            return Err(MapError::UnsupportedFileType {
                file_type: header.file_type,
            });
        }
        let file = sf_io::chunkfile::ChunkFile::parse(image).map_err(MapError::Container)?;
        let version = file.header().version;
        if !CONTAINER_VERSIONS.contains(&version) {
            return Err(MapError::Version(version));
        }
        let mut chunks = Vec::with_capacity(file.len());
        for descriptor in file.chunks() {
            chunks.push(MapChunk {
                id: descriptor.base_id(),
                tag: descriptor.version,
                flags: descriptor.flags,
                declared: descriptor.decompressed_size,
                stored: file
                    .stored_payload(descriptor, image)
                    .map_err(MapError::Container)?,
                raw: file
                    .payload(descriptor, image)
                    .map_err(MapError::Container)?,
            });
        }
        Ok(Self { header, chunks })
    }

    /// The header words.
    #[must_use]
    pub fn header(&self) -> Header {
        self.header
    }

    /// Every chunk in file order — the order the original reads them in.
    #[must_use]
    pub fn chunks(&self) -> &[MapChunk] {
        &self.chunks
    }

    /// One chunk by id, when the map carries it.
    #[must_use]
    pub fn chunk(&self, id: u16) -> Option<&MapChunk> {
        self.chunks.iter().find(|chunk| chunk.id == id)
    }

    /// The chunk ids in file order.
    pub fn ids(&self) -> impl Iterator<Item = u16> + '_ {
        self.chunks.iter().map(|chunk| chunk.id)
    }

    /// How many payloads this release has no layout for: every chunk whose [`MapChunk::reason`] is
    /// the "no decoder yet" sentence. Zero on every shipped map — all 25 ids are typed.
    #[must_use]
    pub fn preserved(&self) -> usize {
        self.chunks
            .iter()
            .filter(|chunk| chunk.reason() == NO_DECODER)
            .count()
    }

    /// Re-emit the image the map was parsed from, byte for byte.
    ///
    /// Each descriptor is written from its measured fields and each payload from its **stored**
    /// bytes rather than a fresh zlib stream, so no compression choice can change the result.
    /// `crates/sf2-map/tests/corpus.rs` compares the output with the original on all 112 distinct
    /// maps; `write` then `parse` reproduces the same chunk list.
    #[must_use]
    pub fn write(&self) -> Vec<u8> {
        let capacity = HEADER_BYTES
            + self
                .chunks
                .iter()
                .map(|chunk| sf_io::chunkfile::V3_DESCRIPTOR_LEN + chunk.stored.len())
                .sum::<usize>();
        let mut out = Vec::with_capacity(capacity);
        out.extend_from_slice(&sf_io::chunkfile::MAGIC.to_le_bytes());
        out.extend_from_slice(&self.header.version.to_le_bytes());
        out.extend_from_slice(&self.header.file_type.to_le_bytes());
        out.extend_from_slice(&self.header.word.to_le_bytes());
        out.extend_from_slice(&self.header.pad.to_le_bytes());
        for chunk in &self.chunks {
            out.extend_from_slice(&u32::from(chunk.id).to_le_bytes());
            out.extend_from_slice(&chunk.flags.to_le_bytes());
            out.extend_from_slice(&(chunk.stored.len() as u32).to_le_bytes());
            out.extend_from_slice(&chunk.tag.to_le_bytes());
            out.extend_from_slice(&chunk.declared.to_le_bytes());
            out.extend_from_slice(&chunk.stored);
        }
        out
    }
}

/// A little-endian word at `at`, or `None` when the image does not carry four bytes there.
fn word(image: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    let bytes = image.get(at..end)?;
    let array = <[u8; 4]>::try_from(bytes).ok()?;
    Some(u32::from_le_bytes(array))
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    /// A one-chunk map image: the header, one descriptor and a small raw payload.
    fn image(file_type: u32, id: u16, tag: u16, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&file_type.to_le_bytes());
        out.extend_from_slice(&287u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&u32::from(id).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn reads_the_header_and_preserves_the_chunk() {
        let bytes = image(FILE_TYPE_MAP, 1014, 1, &[1, 2, 3, 4, 5]);
        let map = Map::parse(&bytes).expect("a map");
        assert_eq!(map.header().version(), 3);
        assert_eq!(map.header().file_type(), 1);
        assert_eq!(map.header().word(), 287);
        assert_eq!(map.chunks().len(), 1);
        assert_eq!(map.preserved(), 0);
        let chunk = map.chunk(1014).expect("the chunk");
        assert_eq!(chunk.tag(), 1);
        assert_eq!(chunk.raw(), &[1, 2, 3, 4, 5]);
        assert!(!chunk.reason().is_empty());
        assert_eq!(map.ids().collect::<Vec<_>>(), vec![1014]);
        assert!(map.chunk(9010).is_none());
        assert_eq!(chunk.flags(), 0);
        // The writer reproduces the image byte for byte, and re-parsing it is the same map.
        assert_eq!(map.write(), bytes);
        assert_eq!(Map::parse(&map.write()).expect("re-parsed"), map);
    }

    #[test]
    fn an_id_outside_the_inventory_is_preserved_with_a_reason() {
        // `1017` is the one id the loader asks for that no map ships (`docs/spec/SF2-MAP.md` M2);
        // a map that carried it would be kept raw rather than guessed at.
        let map = Map::parse(&image(FILE_TYPE_MAP, 1017, 1, &[1, 2, 3, 4])).expect("a map");
        assert_eq!(map.preserved(), 1);
        let chunk = map.chunk(1017).expect("the chunk");
        assert!(chunk.reason().starts_with("no decoder yet"));
    }

    #[test]
    fn refuses_a_database_by_its_file_type() {
        let error = Map::parse(&image(0, 1014, 1, &[0])).expect_err("not a map");
        assert!(matches!(
            error,
            MapError::UnsupportedFileType { file_type: 0 }
        ));
        assert_eq!(error.to_string(), "header file type 0, a map is 1");
    }

    /// A version-2 container: the shared reader accepts it (SF1's saves are v2), with one chunk and
    /// its 12-byte descriptor.
    fn version_2_image(id: u16, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&FILE_TYPE_MAP.to_le_bytes());
        out.extend_from_slice(&287u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn refuses_a_container_version_a_map_never_carries() {
        // The shared walk reads this v2 container; a map is v3 (or v4 on the DLC), and this reader
        // says so.
        let bytes = version_2_image(1014, &[1, 2, 3, 4, 5]);
        assert!(sf_io::chunkfile::ChunkFile::parse(&bytes).is_ok());
        assert!(matches!(Map::parse(&bytes), Err(MapError::Version(2))));
        assert_eq!(
            MapError::Version(2).to_string(),
            "container version 2, a map is 3 or 4"
        );
    }

    #[test]
    fn refuses_a_short_or_broken_image_without_panicking() {
        assert!(matches!(
            Map::parse(&[0x12, 0xDD]),
            Err(MapError::ShortHeader { len: 2 })
        ));
        let mut broken = image(FILE_TYPE_MAP, 1014, 1, &[1]);
        broken[0] = 0;
        assert!(matches!(Map::parse(&broken), Err(MapError::Container(_))));
    }
}

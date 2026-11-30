// SPDX-License-Identifier: GPL-3.0-or-later
//! The native map project format (`docs/EDITOR-FORMATS.md`, editor plan A4).
//!
//! The editor does not edit a `.map` in place: [`split`] turns one into a [`Project`] of four
//! files and [`join`] turns the project back into a `.map`.
//!
//! * `<stem>.sfmap` — a ChunkFile v3 container with the terrain chunks (tile layer, height rows,
//!   ground, scatter, lightmap, cell flags), each descriptor and stored payload copied verbatim;
//! * `<stem>.sfmap.entities` — JSON: the format version, the source header, the chunk order and
//!   every placement chunk decoded field by field ([`Entities`]);
//! * `<stem>.sfmap.lua` — the map script, optional (a `.map` carries none);
//! * `<stem>.sfmap.extra` — a ChunkFile v3 container with every chunk the project does not model,
//!   verbatim, plus the original stored bytes of compressed placement chunks.
//!
//! # The byte-identity promise
//!
//! `join(split(map)) == map` for every map whose container parses. Three rules make it hold by
//! construction rather than by luck:
//!
//! * the terrain and extra chunks are never decoded: descriptor words and stored bytes are copied;
//! * a placement chunk enters the entities file only when its records **re-encode to exactly the
//!   source payload** (a known version, a count that closes, no trailing bytes); any other one is
//!   carried verbatim in the extra container and noted ([`Entities::verbatim_placements`]);
//! * a compressed placement chunk whose re-encoded payload still has the source fingerprint is
//!   written with its original zlib stream ([`EntityChunk::pristine`]); only an edited one is
//!   recompressed, through [`ChunkFile::set_payload`].
//!
//! # Record layouts
//!
//! Every field and size here is the one `crate::views` decodes and `docs/spec` states: chunk `0xB`
//! is RTS-01-41 (`0x006DA6E0`: v1 = 9 B, v2 adds the level byte, v3 the race byte), chunk `0xC`
//! is 13/14 B by version, chunk `0x1D` 8/12/14/16 B by version, chunk `0x1E` 9 B, chunk `0x23`
//! 8 B, chunk `0x28` a `u8` count of 7-B records, chunk `0x37` a `u32` count of 8-B records and
//! chunk `0x2E` a `u8` count of clan ids. A field whose meaning is not established keeps a
//! neutral name with its byte offset.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sf_io::chunkfile::{ChunkFile, FLAG_COMPRESSED, MAGIC};

use crate::document::MapDocument;
use crate::ids;
use crate::payload::{le_u16, le_u32, le_u8};

/// The `format` name the entities file carries.
pub const PROJECT_FORMAT: &str = "openforce.sfmap";
/// The project format version this crate writes and the highest it reads.
pub const PROJECT_FORMAT_VERSION: u32 = 1;

/// The container version both project containers use (the `.map`'s own, `ids`).
const CONTAINER_VERSION: u32 = ids::MAP_CONTAINER_VERSION;

// ---------------------------------------------------------------------------
// errors
// ---------------------------------------------------------------------------

/// Why a split, a join, a load or a save failed. None of them is a panic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectError {
    /// A container (the source map, `.sfmap` or `.sfmap.extra`) does not parse.
    Container(String),
    /// The document and the source bytes disagree (chunk count or ids).
    Mismatch(String),
    /// The entities file names another format or a newer version.
    Version { format: String, version: u32 },
    /// A layout entry points at a chunk that does not exist.
    Layout(String),
    /// A placement chunk's records cannot be encoded (shape, count or kind).
    Record { id: u32, message: String },
    /// The entities JSON does not parse or serialise.
    Json(String),
    /// Reading or writing a project file failed.
    Io(String),
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Container(m) => write!(f, "container: {m}"),
            Self::Mismatch(m) => write!(f, "document and source disagree: {m}"),
            Self::Version { format, version } => write!(
                f,
                "project format {format:?} version {version} is not readable \
                 (this reader: {PROJECT_FORMAT:?} up to version {PROJECT_FORMAT_VERSION})"
            ),
            Self::Layout(m) => write!(f, "layout: {m}"),
            Self::Record { id, message } => write!(f, "chunk 0x{id:08x}: {message}"),
            Self::Json(m) => write!(f, "entities JSON: {m}"),
            Self::Io(m) => write!(f, "project file: {m}"),
        }
    }
}

impl std::error::Error for ProjectError {}

// ---------------------------------------------------------------------------
// the project and its entities file
// ---------------------------------------------------------------------------

/// A split map: the four project files, in memory.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    /// `<stem>.sfmap`: the terrain chunks, a ChunkFile v3 container.
    pub terrain: Vec<u8>,
    /// `<stem>.sfmap.entities`: the placement chunks and the project's bookkeeping.
    pub entities: Entities,
    /// `<stem>.sfmap.lua`: the map script, when the project has one. [`split`] leaves it `None`
    /// (a `.map` carries no script) and [`join`] does not read it.
    pub script: Option<String>,
    /// `<stem>.sfmap.extra`: every chunk the project does not model, a ChunkFile v3 container.
    pub extra: Vec<u8>,
}

/// The four file paths of a project named by `stem` (`dir/000_Greyfell` →
/// `dir/000_Greyfell.sfmap`, …).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectPaths {
    pub terrain: PathBuf,
    pub entities: PathBuf,
    pub script: PathBuf,
    pub extra: PathBuf,
}

impl ProjectPaths {
    /// The paths for `stem`; the suffixes are appended, never substituted for an extension.
    pub fn new(stem: &Path) -> Self {
        let with = |suffix: &str| {
            let mut s = stem.as_os_str().to_owned();
            s.push(suffix);
            PathBuf::from(s)
        };
        Self {
            terrain: with(".sfmap"),
            entities: with(".sfmap.entities"),
            script: with(".sfmap.lua"),
            extra: with(".sfmap.extra"),
        }
    }
}

impl Project {
    /// Write the project's files next to `stem`. The script file is written only when the project
    /// has a script.
    pub fn save(&self, stem: &Path) -> Result<(), ProjectError> {
        let paths = ProjectPaths::new(stem);
        let json = self.entities.to_json()?;
        write_file(&paths.terrain, &self.terrain)?;
        write_file(&paths.entities, json.as_bytes())?;
        write_file(&paths.extra, &self.extra)?;
        if let Some(script) = &self.script {
            write_file(&paths.script, script.as_bytes())?;
        }
        Ok(())
    }

    /// Read the project named by `stem`. A missing script file is no script; a missing terrain,
    /// entities or extra file is an error.
    pub fn load(stem: &Path) -> Result<Project, ProjectError> {
        let paths = ProjectPaths::new(stem);
        let terrain = read_file(&paths.terrain)?;
        let json = read_file(&paths.entities)?;
        let json = String::from_utf8(json).map_err(|e| {
            ProjectError::Json(format!("{} is not UTF-8: {e}", paths.entities.display()))
        })?;
        let entities = Entities::from_json(&json)?;
        let extra = read_file(&paths.extra)?;
        let script = if paths.script.is_file() {
            let bytes = read_file(&paths.script)?;
            Some(String::from_utf8(bytes).map_err(|e| {
                ProjectError::Io(format!("{} is not UTF-8: {e}", paths.script.display()))
            })?)
        } else {
            None
        };
        Ok(Project {
            terrain,
            entities,
            script,
            extra,
        })
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), ProjectError> {
    std::fs::write(path, bytes).map_err(|e| ProjectError::Io(format!("{}: {e}", path.display())))
}

fn read_file(path: &Path) -> Result<Vec<u8>, ProjectError> {
    std::fs::read(path).map_err(|e| ProjectError::Io(format!("{}: {e}", path.display())))
}

/// The source map's 20-byte header words (the magic is implied: it is always
/// [`sf_io::chunkfile::MAGIC`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerHeader {
    /// Container version; 3 for every map.
    pub version: u32,
    /// The header's first word after the version: the file type, 1 for every map.
    pub file_type: u32,
    /// The header's second word after the version, kept as read.
    pub y: u32,
    /// The header's last word, kept as read.
    pub pad: u32,
}

/// Which project file a source chunk lives in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Home {
    /// `.sfmap`, verbatim.
    Terrain,
    /// `.sfmap.entities`, decoded.
    Entities,
    /// `.sfmap.extra`, verbatim.
    Extra,
}

/// One source chunk, in file order: its home and its position there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutEntry {
    pub home: Home,
    pub index: usize,
}

/// A placement chunk that could not be decoded losslessly and travels verbatim in the extra
/// container instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerbatimNote {
    pub id: u32,
    pub version: u16,
    pub reason: String,
}

/// `<stem>.sfmap.entities`: everything the editor edits as records, plus the bookkeeping that
/// makes the join byte-identical.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entities {
    /// Always [`PROJECT_FORMAT`].
    pub format: String,
    /// The project version ([`PROJECT_FORMAT_VERSION`] when written by this crate).
    pub format_version: u32,
    /// The source map's header words.
    pub container: ContainerHeader,
    /// Every source chunk in file order.
    pub layout: Vec<LayoutEntry>,
    /// The decoded placement chunks; [`LayoutEntry::index`] for [`Home::Entities`] points here.
    pub chunks: Vec<EntityChunk>,
    /// Placement chunks carried verbatim, and why.
    #[serde(default)]
    pub verbatim_placements: Vec<VerbatimNote>,
}

impl Entities {
    /// The pretty JSON text of the entities file.
    pub fn to_json(&self) -> Result<String, ProjectError> {
        serde_json::to_string_pretty(self).map_err(|e| ProjectError::Json(e.to_string()))
    }

    /// Parse an entities file and check its format and version.
    pub fn from_json(text: &str) -> Result<Entities, ProjectError> {
        let entities: Entities =
            serde_json::from_str(text).map_err(|e| ProjectError::Json(e.to_string()))?;
        entities.check_version()?;
        Ok(entities)
    }

    /// Refuse another format or a newer version.
    pub fn check_version(&self) -> Result<(), ProjectError> {
        if self.format != PROJECT_FORMAT || self.format_version > PROJECT_FORMAT_VERSION {
            return Err(ProjectError::Version {
                format: self.format.clone(),
                version: self.format_version,
            });
        }
        Ok(())
    }
}

/// One decoded placement chunk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EntityChunk {
    /// The descriptor's id word (`(slot << 16) | base id`).
    pub id: u32,
    /// The chunk version; it selects the record size.
    pub version: u16,
    /// The descriptor's flags (bit 0: stored zlib-compressed).
    pub flags: u16,
    /// The descriptor's inflated-size word as read; written back for an unchanged chunk and for
    /// any raw chunk.
    pub decompressed_size: u32,
    /// [`fingerprint`] of the source's decoded payload.
    pub fingerprint: String,
    /// For a compressed chunk: the index in `.sfmap.extra` of its original stored bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pristine: Option<usize>,
    /// The records.
    pub body: EntityRecords,
}

impl EntityChunk {
    /// The chunk id proper (the id word's low half).
    pub fn base_id(&self) -> u16 {
        (self.id & 0xFFFF) as u16
    }

    /// The decoded payload the records encode to.
    pub fn encode_payload(&self) -> Result<Vec<u8>, ProjectError> {
        encode_body(self.base_id(), self.version, &self.body).map_err(|message| {
            ProjectError::Record {
                id: self.id,
                message,
            }
        })
    }
}

/// The records of one placement chunk, by chunk family.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "records", rename_all = "snake_case")]
pub enum EntityRecords {
    /// Chunk `0xB`.
    StartingBuildings(Vec<StartingBuilding>),
    /// Chunk `0xC`.
    Units(Vec<Unit>),
    /// Chunk `0x1D`.
    WorldObjects(Vec<WorldObject>),
    /// Chunk `0x1E`.
    Monuments(Vec<Monument>),
    /// Chunk `0x23`.
    Portals(Vec<Portal>),
    /// Chunk `0x28`.
    Regions(Vec<Region>),
    /// Chunk `0x37`.
    StartPoints(Vec<StartPointRecord>),
    /// Chunk `0x2E`: the clan ids.
    Clans(Vec<u8>),
}

// ---------------------------------------------------------------------------
// records
// ---------------------------------------------------------------------------

/// A fixed-size record of one placement chunk.
trait Record: Sized {
    /// The record size the chunk version selects, or `None` for a version the project does not
    /// model (the chunk then travels verbatim).
    fn size(version: u16) -> Option<usize>;
    /// Decode one record of exactly `size(version)` bytes.
    fn decode(rec: &[u8], version: u16) -> Option<Self>;
    /// Append the record; refuse a record whose optional fields do not match the version.
    fn encode(&self, version: u16, out: &mut Vec<u8>) -> Result<(), String>;
}

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn shape(family: &str, version: u16) -> String {
    format!("a {family} record's optional fields do not match chunk version {version}")
}

/// Chunk `0xB`: one of the map's starting buildings (RTS-01-41, `0x006DA6E0`). v1 = 9 B, v2 adds
/// `level`, v3 adds `race`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartingBuilding {
    /// Cell x.
    pub x: u16,
    /// Cell y.
    pub y: u16,
    /// The building's angle (record +0x1B).
    pub angle: u16,
    /// The owner (record +8; 0 = neutral in every corpus record).
    pub owner: u16,
    /// A chunk-2029 `BuildingID`.
    pub building: u8,
    /// The add's level argument (v2 and v3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
    /// The race byte (v3 only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub race: Option<u8>,
}

impl Record for StartingBuilding {
    fn size(version: u16) -> Option<usize> {
        match version {
            1 => Some(9),
            2 => Some(10),
            3 => Some(11),
            _ => None,
        }
    }

    fn decode(rec: &[u8], version: u16) -> Option<Self> {
        Some(Self {
            x: le_u16(rec, 0)?,
            y: le_u16(rec, 2)?,
            angle: le_u16(rec, 4)?,
            owner: le_u16(rec, 6)?,
            building: le_u8(rec, 8)?,
            level: if version >= 2 {
                Some(le_u8(rec, 9)?)
            } else {
                None
            },
            race: if version >= 3 {
                Some(le_u8(rec, 10)?)
            } else {
                None
            },
        })
    }

    fn encode(&self, version: u16, out: &mut Vec<u8>) -> Result<(), String> {
        let tail: Vec<u8> = match (version, self.level, self.race) {
            (1, None, None) => Vec::new(),
            (2, Some(level), None) => vec![level],
            (3, Some(level), Some(race)) => vec![level, race],
            _ => return Err(shape("starting building", version)),
        };
        put_u16(out, self.x);
        put_u16(out, self.y);
        put_u16(out, self.angle);
        put_u16(out, self.owner);
        out.push(self.building);
        out.extend_from_slice(&tail);
        Ok(())
    }
}

/// Chunk `0xC`: a placed unit (figure, NPC, creature). v4 = 13 B, v5 = 14 B.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unit {
    /// Cell x.
    pub x: u16,
    /// Cell y.
    pub y: u16,
    /// The `+4` word: unestablished (0 in every corpus record).
    pub word4: u16,
    /// The `+6` word: a chunk-2024 `UnitID`.
    pub unit: u16,
    /// The `+8` word: unestablished.
    pub word8: u16,
    /// The `+10` word: unestablished (0 in every corpus record; not an owner).
    pub word10: u16,
    /// The `+12` byte: an id of the map's `0x2E` clan list, 0 = no owner.
    pub owner_clan: u8,
    /// The `+13` byte (v5 only): unestablished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte13: Option<u8>,
}

impl Record for Unit {
    fn size(version: u16) -> Option<usize> {
        match version {
            4 => Some(13),
            5 => Some(14),
            _ => None,
        }
    }

    fn decode(rec: &[u8], version: u16) -> Option<Self> {
        Some(Self {
            x: le_u16(rec, 0)?,
            y: le_u16(rec, 2)?,
            word4: le_u16(rec, 4)?,
            unit: le_u16(rec, 6)?,
            word8: le_u16(rec, 8)?,
            word10: le_u16(rec, 10)?,
            owner_clan: le_u8(rec, 12)?,
            byte13: if version >= 5 {
                Some(le_u8(rec, 13)?)
            } else {
                None
            },
        })
    }

    fn encode(&self, version: u16, out: &mut Vec<u8>) -> Result<(), String> {
        let tail: Vec<u8> = match (version, self.byte13) {
            (4, None) => Vec::new(),
            (5, Some(b)) => vec![b],
            _ => return Err(shape("unit", version)),
        };
        put_u16(out, self.x);
        put_u16(out, self.y);
        put_u16(out, self.word4);
        put_u16(out, self.unit);
        put_u16(out, self.word8);
        put_u16(out, self.word10);
        out.push(self.owner_clan);
        out.extend_from_slice(&tail);
        Ok(())
    }
}

/// Chunk `0x1D`: a world object. v1–v3 = 8 B, v4 = 12, v5 = 14, v6 = 16.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldObject {
    /// Cell x.
    pub x: u16,
    /// Cell y.
    pub y: u16,
    /// A chunk-2050 `ObjectID`.
    pub object: u16,
    /// The `+6` word: unestablished.
    pub pos: u16,
    /// Bytes 8..12 (v4–v6): unestablished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dword8: Option<u32>,
    /// Bytes 12..14 (v5–v6): unestablished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word12: Option<u16>,
    /// Bytes 14..16 (v6): unestablished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word14: Option<u16>,
}

impl Record for WorldObject {
    fn size(version: u16) -> Option<usize> {
        match version {
            1..=3 => Some(8),
            4 => Some(12),
            5 => Some(14),
            6 => Some(16),
            _ => None,
        }
    }

    fn decode(rec: &[u8], version: u16) -> Option<Self> {
        Some(Self {
            x: le_u16(rec, 0)?,
            y: le_u16(rec, 2)?,
            object: le_u16(rec, 4)?,
            pos: le_u16(rec, 6)?,
            dword8: if version >= 4 {
                Some(le_u32(rec, 8)?)
            } else {
                None
            },
            word12: if version >= 5 {
                Some(le_u16(rec, 12)?)
            } else {
                None
            },
            word14: if version >= 6 {
                Some(le_u16(rec, 14)?)
            } else {
                None
            },
        })
    }

    fn encode(&self, version: u16, out: &mut Vec<u8>) -> Result<(), String> {
        let wide = (
            self.dword8.is_some(),
            self.word12.is_some(),
            self.word14.is_some(),
        );
        let expected = match version {
            1..=3 => (false, false, false),
            4 => (true, false, false),
            5 => (true, true, false),
            6 => (true, true, true),
            _ => return Err(shape("world object", version)),
        };
        if wide != expected {
            return Err(shape("world object", version));
        }
        put_u16(out, self.x);
        put_u16(out, self.y);
        put_u16(out, self.object);
        put_u16(out, self.pos);
        if let Some(v) = self.dword8 {
            put_u32(out, v);
        }
        if let Some(v) = self.word12 {
            put_u16(out, v);
        }
        if let Some(v) = self.word14 {
            put_u16(out, v);
        }
        Ok(())
    }
}

/// Chunk `0x1E`: a special object — the bindstone or a monument. 9 B.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Monument {
    /// Cell x.
    pub x: u16,
    /// Cell y.
    pub y: u16,
    /// A chunk-2050 `ObjectID` (`crate::SPECIAL_OBJECT_IDS`).
    pub object: u16,
    /// The `+6` word: passed as a position argument; unestablished.
    pub word6: u16,
    /// The `+8` byte: unestablished.
    pub byte8: u8,
}

impl Record for Monument {
    fn size(_version: u16) -> Option<usize> {
        Some(9)
    }

    fn decode(rec: &[u8], _version: u16) -> Option<Self> {
        Some(Self {
            x: le_u16(rec, 0)?,
            y: le_u16(rec, 2)?,
            object: le_u16(rec, 4)?,
            word6: le_u16(rec, 6)?,
            byte8: le_u8(rec, 8)?,
        })
    }

    fn encode(&self, _version: u16, out: &mut Vec<u8>) -> Result<(), String> {
        put_u16(out, self.x);
        put_u16(out, self.y);
        put_u16(out, self.object);
        put_u16(out, self.word6);
        out.push(self.byte8);
        Ok(())
    }
}

/// Chunk `0x23`: a portal. 8 B.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Portal {
    /// Cell x (the packed cell's low word).
    pub x: u16,
    /// Cell y (the packed cell's high word).
    pub y: u16,
    /// The `+4` word: unestablished.
    pub word4: u16,
    /// The `+6` word: unestablished.
    pub prop: u16,
}

impl Record for Portal {
    fn size(_version: u16) -> Option<usize> {
        Some(8)
    }

    fn decode(rec: &[u8], _version: u16) -> Option<Self> {
        Some(Self {
            x: le_u16(rec, 0)?,
            y: le_u16(rec, 2)?,
            word4: le_u16(rec, 4)?,
            prop: le_u16(rec, 6)?,
        })
    }

    fn encode(&self, _version: u16, out: &mut Vec<u8>) -> Result<(), String> {
        put_u16(out, self.x);
        put_u16(out, self.y);
        put_u16(out, self.word4);
        put_u16(out, self.prop);
        Ok(())
    }
}

/// Chunk `0x28`: a region seed. 7 B after the chunk's `u8` count; no field is established.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Region {
    pub word0: u16,
    pub word2: u16,
    pub word4: u16,
    pub byte6: u8,
}

impl Record for Region {
    fn size(_version: u16) -> Option<usize> {
        Some(7)
    }

    fn decode(rec: &[u8], _version: u16) -> Option<Self> {
        Some(Self {
            word0: le_u16(rec, 0)?,
            word2: le_u16(rec, 2)?,
            word4: le_u16(rec, 4)?,
            byte6: le_u8(rec, 6)?,
        })
    }

    fn encode(&self, _version: u16, out: &mut Vec<u8>) -> Result<(), String> {
        put_u16(out, self.word0);
        put_u16(out, self.word2);
        put_u16(out, self.word4);
        out.push(self.byte6);
        Ok(())
    }
}

/// Chunk `0x37`: a map start point. 8 B after the chunk's `u32` count; no field is established.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartPointRecord {
    pub word0: u16,
    pub word2: u16,
    pub dword4: u32,
}

impl Record for StartPointRecord {
    fn size(_version: u16) -> Option<usize> {
        Some(8)
    }

    fn decode(rec: &[u8], _version: u16) -> Option<Self> {
        Some(Self {
            word0: le_u16(rec, 0)?,
            word2: le_u16(rec, 2)?,
            dword4: le_u32(rec, 4)?,
        })
    }

    fn encode(&self, _version: u16, out: &mut Vec<u8>) -> Result<(), String> {
        put_u16(out, self.word0);
        put_u16(out, self.word2);
        put_u32(out, self.dword4);
        Ok(())
    }
}

/// How a record list is framed in its payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    /// The records fill the payload; the count is the payload length over the record size.
    Bare,
    /// A `u8` record count, then the records.
    CountU8,
    /// A `u32` record count, then the records.
    CountU32,
}

impl Framing {
    fn prefix_len(self) -> usize {
        match self {
            Framing::Bare => 0,
            Framing::CountU8 => 1,
            Framing::CountU32 => 4,
        }
    }
}

fn decode_records<T: Record>(
    payload: &[u8],
    version: u16,
    framing: Framing,
) -> Result<Vec<T>, String> {
    let size = T::size(version)
        .filter(|s| *s > 0)
        .ok_or_else(|| format!("chunk version {version} is not modelled"))?;
    let declared = match framing {
        Framing::Bare => None,
        Framing::CountU8 => Some(usize::from(
            le_u8(payload, 0).ok_or("the u8 count is missing")?,
        )),
        Framing::CountU32 => {
            let n = le_u32(payload, 0).ok_or("the u32 count is missing")?;
            Some(usize::try_from(n).map_err(|_| "the u32 count does not fit".to_string())?)
        }
    };
    let body = payload.get(framing.prefix_len()..).unwrap_or(&[]);
    if body.len() % size != 0 {
        return Err(format!(
            "{} bytes after the prefix are not whole {size}-byte records",
            body.len()
        ));
    }
    let count = body.len() / size;
    if let Some(declared) = declared {
        if declared != count {
            return Err(format!(
                "the count says {declared} records, the payload holds {count}"
            ));
        }
    }
    body.chunks_exact(size)
        .map(|rec| T::decode(rec, version).ok_or_else(|| "a record is short".to_string()))
        .collect()
}

fn encode_records<T: Record>(
    records: &[T],
    version: u16,
    framing: Framing,
) -> Result<Vec<u8>, String> {
    let size =
        T::size(version).ok_or_else(|| format!("chunk version {version} is not modelled"))?;
    let mut out = Vec::with_capacity(
        framing
            .prefix_len()
            .saturating_add(records.len().saturating_mul(size)),
    );
    match framing {
        Framing::Bare => {}
        Framing::CountU8 => {
            let n = u8::try_from(records.len())
                .map_err(|_| format!("{} records exceed the u8 count", records.len()))?;
            out.push(n);
        }
        Framing::CountU32 => {
            let n = u32::try_from(records.len())
                .map_err(|_| format!("{} records exceed the u32 count", records.len()))?;
            put_u32(&mut out, n);
        }
    }
    for record in records {
        let before = out.len();
        record.encode(version, &mut out)?;
        let written = out.len().saturating_sub(before);
        if written != size {
            return Err(format!("a record encoded to {written} bytes, not {size}"));
        }
    }
    Ok(out)
}

fn decode_clans(payload: &[u8]) -> Result<Vec<u8>, String> {
    let count = usize::from(le_u8(payload, 0).ok_or("the u8 count is missing")?);
    let ids = payload.get(1..).unwrap_or(&[]);
    if ids.len() != count {
        return Err(format!(
            "the count says {count} clan ids, the payload holds {}",
            ids.len()
        ));
    }
    Ok(ids.to_vec())
}

fn encode_clans(ids: &[u8]) -> Result<Vec<u8>, String> {
    let n = u8::try_from(ids.len())
        .map_err(|_| format!("{} clan ids exceed the u8 count", ids.len()))?;
    let mut out = Vec::with_capacity(ids.len().saturating_add(1));
    out.push(n);
    out.extend_from_slice(ids);
    Ok(out)
}

/// Decode a placement chunk's payload, and accept it only when it re-encodes to the same bytes.
fn decode_body(base_id: u16, version: u16, payload: &[u8]) -> Result<EntityRecords, String> {
    let body = match base_id {
        ids::CHUNK_CREO => {
            EntityRecords::StartingBuildings(decode_records(payload, version, Framing::Bare)?)
        }
        ids::CHUNK_OBJECT => EntityRecords::Units(decode_records(payload, version, Framing::Bare)?),
        ids::CHUNK_WORLD_OBJECT => {
            EntityRecords::WorldObjects(decode_records(payload, version, Framing::Bare)?)
        }
        ids::CHUNK_SPECIAL => {
            EntityRecords::Monuments(decode_records(payload, version, Framing::Bare)?)
        }
        ids::CHUNK_PORTAL => {
            EntityRecords::Portals(decode_records(payload, version, Framing::Bare)?)
        }
        ids::CHUNK_REGION_SEEDS => {
            EntityRecords::Regions(decode_records(payload, version, Framing::CountU8)?)
        }
        ids::CHUNK_START_POINTS => {
            EntityRecords::StartPoints(decode_records(payload, version, Framing::CountU32)?)
        }
        ids::CHUNK_CLAN_IDS => EntityRecords::Clans(decode_clans(payload)?),
        _ => return Err(format!("chunk 0x{base_id:x} is not a placement chunk")),
    };
    let again = encode_body(base_id, version, &body)?;
    if again != payload {
        return Err("the records do not re-encode to the source payload".into());
    }
    Ok(body)
}

/// Encode a placement chunk's records into its decoded payload.
fn encode_body(base_id: u16, version: u16, body: &EntityRecords) -> Result<Vec<u8>, String> {
    match (base_id, body) {
        (ids::CHUNK_CREO, EntityRecords::StartingBuildings(r)) => {
            encode_records(r, version, Framing::Bare)
        }
        (ids::CHUNK_OBJECT, EntityRecords::Units(r)) => encode_records(r, version, Framing::Bare),
        (ids::CHUNK_WORLD_OBJECT, EntityRecords::WorldObjects(r)) => {
            encode_records(r, version, Framing::Bare)
        }
        (ids::CHUNK_SPECIAL, EntityRecords::Monuments(r)) => {
            encode_records(r, version, Framing::Bare)
        }
        (ids::CHUNK_PORTAL, EntityRecords::Portals(r)) => encode_records(r, version, Framing::Bare),
        (ids::CHUNK_REGION_SEEDS, EntityRecords::Regions(r)) => {
            encode_records(r, version, Framing::CountU8)
        }
        (ids::CHUNK_START_POINTS, EntityRecords::StartPoints(r)) => {
            encode_records(r, version, Framing::CountU32)
        }
        (ids::CHUNK_CLAN_IDS, EntityRecords::Clans(r)) => encode_clans(r),
        _ => Err(format!(
            "chunk 0x{base_id:x} cannot hold the records it was given"
        )),
    }
}

/// Where a chunk id lives in a project (`docs/EDITOR-FORMATS.md` §4).
pub fn home_of(base_id: u16) -> Home {
    match base_id {
        ids::CHUNK_TILE_LAYER
        | ids::CHUNK_GROUND
        | ids::CHUNK_SLOT
        | ids::CHUNK_SCATTER
        | ids::CHUNK_SCATTER_TABLE
        | ids::CHUNK_BRIDGE_CELLS
        | ids::CHUNK_LIGHTMAP
        | ids::CHUNK_FLAGGED_CELLS
        | ids::CHUNK_CELL_PATCHES => Home::Terrain,
        ids::CHUNK_CREO
        | ids::CHUNK_OBJECT
        | ids::CHUNK_WORLD_OBJECT
        | ids::CHUNK_SPECIAL
        | ids::CHUNK_PORTAL
        | ids::CHUNK_REGION_SEEDS
        | ids::CHUNK_START_POINTS
        | ids::CHUNK_CLAN_IDS => Home::Entities,
        _ => Home::Extra,
    }
}

/// FNV-1a 64 of `payload`, with its length: `fnv1a64:<16 hex digits>:<len>`.
pub fn fingerprint(payload: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in payload {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("fnv1a64:{hash:016x}:{}", payload.len())
}

// ---------------------------------------------------------------------------
// containers
// ---------------------------------------------------------------------------

/// One chunk as stored: the descriptor's words and the on-disk payload bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct StoredChunk {
    id: u32,
    flags: u16,
    version: u16,
    decompressed_size: u32,
    stored: Vec<u8>,
}

/// A v3 container: the header words (with `y` as given) and each chunk's 16-byte descriptor
/// (`id u32, flags u16, data size u32, version u16, inflated size u32`, `docs/FORMATS.md` §3.3)
/// followed by its stored bytes.
fn write_container(
    header: &ContainerHeader,
    y: u32,
    chunks: &[StoredChunk],
) -> Result<Vec<u8>, ProjectError> {
    let mut out = Vec::new();
    put_u32(&mut out, MAGIC);
    put_u32(&mut out, header.version);
    put_u32(&mut out, header.file_type);
    put_u32(&mut out, y);
    put_u32(&mut out, header.pad);
    for chunk in chunks {
        write_chunk(&mut out, chunk)?;
    }
    Ok(out)
}

/// A v3 chunk's 16-byte descriptor (`id`, `flags`, stored size, `version`, inflated size —
/// `docs/FORMATS.md` §3.3) followed by its stored bytes. The descriptor comes from the writer's
/// one implementation of its layout, so the container and a `.sfmap` project cannot disagree.
fn write_chunk(out: &mut Vec<u8>, chunk: &StoredChunk) -> Result<(), ProjectError> {
    crate::writer::write_descriptor(
        out,
        chunk.id,
        chunk.flags,
        chunk.stored.len(),
        chunk.version,
        chunk.decompressed_size,
    )
    .map_err(|_| ProjectError::Record {
        id: chunk.id,
        message: "the stored payload is larger than a descriptor can record".into(),
    })?;
    out.extend_from_slice(&chunk.stored);
    Ok(())
}

/// Read a v3 container back into its stored chunks.
fn read_container(bytes: &[u8], what: &str) -> Result<Vec<StoredChunk>, ProjectError> {
    let file = ChunkFile::parse(bytes)
        .map_err(|e| ProjectError::Container(format!("{what} does not parse: {e}")))?;
    if file.header().version != CONTAINER_VERSION {
        return Err(ProjectError::Container(format!(
            "{what} is container version {}, not {CONTAINER_VERSION}",
            file.header().version
        )));
    }
    let mut chunks = Vec::with_capacity(file.len());
    for descriptor in file.chunks() {
        let stored = file
            .stored_payload(descriptor, bytes)
            .map_err(|e| ProjectError::Container(format!("{what}: {e}")))?;
        chunks.push(StoredChunk {
            id: descriptor.id,
            flags: descriptor.flags,
            version: descriptor.version,
            decompressed_size: descriptor.decompressed_size,
            stored,
        });
    }
    Ok(chunks)
}

/// Compress `payload` the way the map writer does: through [`ChunkFile::set_payload`] on a
/// one-chunk scratch container that carries the chunk's flags. Returns the stored bytes and the
/// new inflated-size word.
fn recompress(
    id: u32,
    flags: u16,
    version: u16,
    payload: &[u8],
) -> Result<(Vec<u8>, u32), ProjectError> {
    let header = ContainerHeader {
        version: CONTAINER_VERSION,
        file_type: ids::MAP_FILE_TYPE,
        y: 1,
        pad: 0,
    };
    let scratch = write_container(
        &header,
        1,
        &[StoredChunk {
            id,
            flags,
            version,
            decompressed_size: 0,
            stored: Vec::new(),
        }],
    )?;
    let mut file = ChunkFile::parse(&scratch)
        .map_err(|e| ProjectError::Container(format!("scratch container: {e}")))?;
    let stored = file
        .set_payload(0, payload)
        .map_err(|e| ProjectError::Record {
            id,
            message: format!("recompression failed: {e}"),
        })?;
    let inflated = file
        .descriptor(0)
        .map(|d| d.decompressed_size)
        .ok_or_else(|| ProjectError::Container("scratch container lost its chunk".into()))?;
    Ok((stored, inflated))
}

// ---------------------------------------------------------------------------
// split and join
// ---------------------------------------------------------------------------

/// Split a map into a project. `doc` must be the document parsed from `source`; the decoded
/// payloads come from `doc`, the descriptors and stored bytes from `source`.
pub fn split(doc: &MapDocument, source: &[u8]) -> Result<Project, ProjectError> {
    let file = ChunkFile::parse(source)
        .map_err(|e| ProjectError::Container(format!("the source does not parse: {e}")))?;
    let header = file.header();
    if header.version != CONTAINER_VERSION {
        return Err(ProjectError::Container(format!(
            "the source is container version {}, not {CONTAINER_VERSION}",
            header.version
        )));
    }
    if file.len() != doc.chunks.len() {
        return Err(ProjectError::Mismatch(format!(
            "the source has {} chunks, the document {}",
            file.len(),
            doc.chunks.len()
        )));
    }
    let container = ContainerHeader {
        version: header.version,
        file_type: header.x,
        y: header.y,
        pad: header.pad,
    };

    let mut terrain = Vec::new();
    let mut extra = Vec::new();
    let mut chunks = Vec::new();
    let mut layout = Vec::with_capacity(file.len());
    let mut verbatim_placements = Vec::new();

    for (descriptor, chunk) in file.chunks().iter().zip(&doc.chunks) {
        if descriptor.id != chunk.id || descriptor.version != chunk.version {
            return Err(ProjectError::Mismatch(format!(
                "source chunk 0x{:08x} v{} is document chunk 0x{:08x} v{}",
                descriptor.id, descriptor.version, chunk.id, chunk.version
            )));
        }
        let stored = StoredChunk {
            id: descriptor.id,
            flags: descriptor.flags,
            version: descriptor.version,
            decompressed_size: descriptor.decompressed_size,
            stored: file
                .stored_payload(descriptor, source)
                .map_err(|e| ProjectError::Container(e.to_string()))?,
        };
        let home = home_of(chunk.base_id);
        let decoded = match home {
            Home::Entities => Some(decode_body(chunk.base_id, chunk.version, &chunk.payload)),
            Home::Terrain | Home::Extra => None,
        };
        match (home, decoded) {
            (Home::Terrain, _) => {
                layout.push(LayoutEntry {
                    home: Home::Terrain,
                    index: terrain.len(),
                });
                terrain.push(stored);
            }
            (Home::Entities, Some(Ok(body))) => {
                let pristine = if descriptor.is_compressed() {
                    extra.push(stored);
                    Some(extra.len().saturating_sub(1))
                } else {
                    None
                };
                layout.push(LayoutEntry {
                    home: Home::Entities,
                    index: chunks.len(),
                });
                chunks.push(EntityChunk {
                    id: descriptor.id,
                    version: descriptor.version,
                    flags: descriptor.flags,
                    decompressed_size: descriptor.decompressed_size,
                    fingerprint: fingerprint(&chunk.payload),
                    pristine,
                    body,
                });
            }
            (_, decoded) => {
                if let Some(Err(reason)) = decoded {
                    verbatim_placements.push(VerbatimNote {
                        id: descriptor.id,
                        version: descriptor.version,
                        reason,
                    });
                }
                layout.push(LayoutEntry {
                    home: Home::Extra,
                    index: extra.len(),
                });
                extra.push(stored);
            }
        }
    }

    let terrain_bytes = write_container(&container, count_word(terrain.len())?, &terrain)?;
    let extra_bytes = write_container(&container, count_word(extra.len())?, &extra)?;
    Ok(Project {
        terrain: terrain_bytes,
        entities: Entities {
            format: PROJECT_FORMAT.to_string(),
            format_version: PROJECT_FORMAT_VERSION,
            container,
            layout,
            chunks,
            verbatim_placements,
        },
        script: None,
        extra: extra_bytes,
    })
}

fn count_word(n: usize) -> Result<u32, ProjectError> {
    u32::try_from(n).map_err(|_| ProjectError::Container(format!("{n} chunks do not fit a header")))
}

/// Join a project back into a `.map`: the source header words, then every chunk in the layout's
/// order. An unedited project joins to the source byte for byte.
pub fn join(project: &Project) -> Result<Vec<u8>, ProjectError> {
    let entities = &project.entities;
    entities.check_version()?;
    let terrain = read_container(&project.terrain, "the .sfmap container")?;
    let extra = read_container(&project.extra, "the .sfmap.extra container")?;

    let mut out = Vec::with_capacity(project.terrain.len().saturating_add(project.extra.len()));
    put_u32(&mut out, MAGIC);
    put_u32(&mut out, entities.container.version);
    put_u32(&mut out, entities.container.file_type);
    put_u32(&mut out, entities.container.y);
    put_u32(&mut out, entities.container.pad);

    for (position, entry) in entities.layout.iter().enumerate() {
        let missing = |what: &str, have: usize| {
            ProjectError::Layout(format!(
                "entry {position} names {what} #{}, which has {have}",
                entry.index
            ))
        };
        match entry.home {
            Home::Terrain => {
                let chunk = terrain
                    .get(entry.index)
                    .ok_or_else(|| missing(".sfmap chunk", terrain.len()))?;
                write_chunk(&mut out, chunk)?;
            }
            Home::Extra => {
                let chunk = extra
                    .get(entry.index)
                    .ok_or_else(|| missing(".sfmap.extra chunk", extra.len()))?;
                write_chunk(&mut out, chunk)?;
            }
            Home::Entities => {
                let chunk = entities
                    .chunks
                    .get(entry.index)
                    .ok_or_else(|| missing("entity chunk", entities.chunks.len()))?;
                let stored = entity_stored(chunk, &extra)?;
                write_chunk(&mut out, &stored)?;
            }
        }
    }
    Ok(out)
}

/// The stored form of one entity chunk: its original bytes when its records still encode to the
/// source payload, a fresh encoding (recompressed when flagged) otherwise.
fn entity_stored(chunk: &EntityChunk, extra: &[StoredChunk]) -> Result<StoredChunk, ProjectError> {
    let payload = chunk.encode_payload()?;
    if chunk.flags & FLAG_COMPRESSED == 0 {
        return Ok(StoredChunk {
            id: chunk.id,
            flags: chunk.flags,
            version: chunk.version,
            decompressed_size: chunk.decompressed_size,
            stored: payload,
        });
    }
    let unchanged = fingerprint(&payload) == chunk.fingerprint;
    if let (true, Some(index)) = (unchanged, chunk.pristine) {
        if let Some(original) = extra.get(index) {
            if original.id == chunk.id {
                return Ok(original.clone());
            }
        }
    }
    let (stored, decompressed_size) = recompress(chunk.id, chunk.flags, chunk.version, &payload)?;
    Ok(StoredChunk {
        id: chunk.id,
        flags: chunk.flags,
        version: chunk.version,
        decompressed_size,
        stored,
    })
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

    #[test]
    fn starting_building_sizes_follow_rts_01_41() {
        assert_eq!(StartingBuilding::size(1), Some(9));
        assert_eq!(StartingBuilding::size(2), Some(10));
        assert_eq!(StartingBuilding::size(3), Some(11));
        assert_eq!(StartingBuilding::size(4), None);
    }

    #[test]
    fn every_starting_building_version_round_trips() {
        for version in 1..=3u16 {
            let size = StartingBuilding::size(version).unwrap();
            let payload: Vec<u8> = (0..(size * 3) as u8).collect();
            let body = decode_body(ids::CHUNK_CREO, version, &payload).unwrap();
            match &body {
                EntityRecords::StartingBuildings(r) => {
                    assert_eq!(r.len(), 3);
                    assert_eq!(r[0].level.is_some(), version >= 2);
                    assert_eq!(r[0].race.is_some(), version >= 3);
                }
                other => panic!("wrong kind {other:?}"),
            }
            assert_eq!(
                encode_body(ids::CHUNK_CREO, version, &body).unwrap(),
                payload
            );
        }
    }

    #[test]
    fn units_and_world_objects_round_trip_every_version() {
        for version in [4u16, 5] {
            let size = Unit::size(version).unwrap();
            let payload: Vec<u8> = (0..(size * 2) as u8).collect();
            let body = decode_body(ids::CHUNK_OBJECT, version, &payload).unwrap();
            assert_eq!(
                encode_body(ids::CHUNK_OBJECT, version, &body).unwrap(),
                payload
            );
        }
        for version in 1..=6u16 {
            let size = WorldObject::size(version).unwrap();
            let payload: Vec<u8> = (0..(size * 2) as u8).collect();
            let body = decode_body(ids::CHUNK_WORLD_OBJECT, version, &payload).unwrap();
            assert_eq!(
                encode_body(ids::CHUNK_WORLD_OBJECT, version, &body).unwrap(),
                payload
            );
        }
    }

    #[test]
    fn counted_chunks_round_trip_and_refuse_a_count_that_does_not_close() {
        let mut regions = vec![2u8];
        regions.extend(0..14u8);
        let body = decode_body(ids::CHUNK_REGION_SEEDS, 1, &regions).unwrap();
        assert_eq!(
            encode_body(ids::CHUNK_REGION_SEEDS, 1, &body).unwrap(),
            regions
        );

        let mut starts = 1u32.to_le_bytes().to_vec();
        starts.extend(0..8u8);
        let body = decode_body(ids::CHUNK_START_POINTS, 1, &starts).unwrap();
        assert_eq!(
            encode_body(ids::CHUNK_START_POINTS, 1, &body).unwrap(),
            starts
        );

        let clans = vec![3u8, 1, 2, 5];
        let body = decode_body(ids::CHUNK_CLAN_IDS, 1, &clans).unwrap();
        assert_eq!(body, EntityRecords::Clans(vec![1, 2, 5]));

        assert!(decode_body(ids::CHUNK_REGION_SEEDS, 1, &[3, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(decode_body(ids::CHUNK_CLAN_IDS, 1, &[2, 1]).is_err());
        assert!(decode_body(ids::CHUNK_START_POINTS, 1, &[1, 0]).is_err());
    }

    #[test]
    fn an_unknown_version_or_a_trailing_byte_is_not_modelled() {
        assert!(decode_body(ids::CHUNK_OBJECT, 6, &[0; 14]).is_err());
        assert!(decode_body(ids::CHUNK_PORTAL, 1, &[0; 9]).is_err());
        assert!(decode_body(ids::CHUNK_GROUND, 1, &[0; 9]).is_err());
    }

    #[test]
    fn a_record_whose_shape_does_not_match_its_version_is_refused() {
        let building = StartingBuilding {
            x: 1,
            y: 2,
            angle: 0,
            owner: 0,
            building: 7,
            level: None,
            race: None,
        };
        let body = EntityRecords::StartingBuildings(vec![building]);
        assert!(encode_body(ids::CHUNK_CREO, 3, &body).is_err());
        assert!(encode_body(ids::CHUNK_CREO, 1, &body).is_ok());
        // The records of one family cannot be written into another chunk.
        assert!(encode_body(ids::CHUNK_OBJECT, 4, &body).is_err());
    }

    #[test]
    fn too_many_records_for_a_u8_count_is_an_error() {
        let ids_list = vec![1u8; 256];
        assert!(encode_clans(&ids_list).is_err());
    }

    #[test]
    fn the_fingerprint_is_fnv1a_with_the_length() {
        // FNV-1a 64 of the empty input is the offset basis.
        assert_eq!(fingerprint(&[]), "fnv1a64:cbf29ce484222325:0");
        assert_ne!(fingerprint(&[1, 2]), fingerprint(&[2, 1]));
    }

    #[test]
    fn homes_follow_the_mapping_table() {
        assert_eq!(home_of(ids::CHUNK_TILE_LAYER), Home::Terrain);
        assert_eq!(home_of(ids::CHUNK_SLOT), Home::Terrain);
        assert_eq!(home_of(ids::CHUNK_LIGHTMAP), Home::Terrain);
        assert_eq!(home_of(ids::CHUNK_CREO), Home::Entities);
        assert_eq!(home_of(ids::CHUNK_CLAN_IDS), Home::Entities);
        assert_eq!(home_of(ids::CHUNK_MAP_INFO), Home::Extra);
        assert_eq!(home_of(ids::CHUNK_SETTINGS), Home::Extra);
        assert_eq!(home_of(0x99), Home::Extra);
    }

    #[test]
    fn project_paths_append_the_suffixes() {
        let p = ProjectPaths::new(Path::new("maps/000_Greyfell"));
        assert!(p.terrain.ends_with("000_Greyfell.sfmap"));
        assert!(p.entities.ends_with("000_Greyfell.sfmap.entities"));
        assert!(p.script.ends_with("000_Greyfell.sfmap.lua"));
        assert!(p.extra.ends_with("000_Greyfell.sfmap.extra"));
    }

    #[test]
    fn a_newer_or_foreign_entities_file_is_refused() {
        let mut e = Entities {
            format: PROJECT_FORMAT.into(),
            format_version: PROJECT_FORMAT_VERSION,
            container: ContainerHeader {
                version: 3,
                file_type: 1,
                y: 0,
                pad: 0,
            },
            layout: Vec::new(),
            chunks: Vec::new(),
            verbatim_placements: Vec::new(),
        };
        assert!(e.check_version().is_ok());
        let json = e.to_json().unwrap();
        assert_eq!(Entities::from_json(&json).unwrap(), e);
        e.format_version = PROJECT_FORMAT_VERSION + 1;
        assert!(matches!(
            e.check_version(),
            Err(ProjectError::Version { .. })
        ));
        e.format_version = PROJECT_FORMAT_VERSION;
        e.format = "something.else".into();
        assert!(matches!(
            e.check_version(),
            Err(ProjectError::Version { .. })
        ));
    }
}

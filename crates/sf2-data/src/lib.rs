// SPDX-License-Identifier: GPL-3.0-or-later
//! sf2-data — the SpellForce 2 database (`GameData.cff`, `english.cff`, the addon's `gamedata.cff`).
//!
//! Two layers, both measured on the retail install (`docs/spec/SF2-DB.md`):
//!
//! 1. the **container**, ChunkFile v3 (`sf_io::chunkfile` — the one reader SF1 and SF2 share,
//!    `docs/sf2/MERGE.md` §3): 27 chunks in the base database, 21 in the language database, 27 in
//!    the addon's, each a `u16` id and a payload that is a `u32` count followed by that many
//!    records (chunk 9000 is the one exception: 72 seven-byte entries that no shipped code reads,
//!    `docs/spec/SF2-DB.md` SF2-DB-TAG);
//! 2. the **record stream** ([`stream`], [`plan`]): fields read front to back through the chunk
//!    stream's `Read(dst, size)` slot, with length-prefixed strings and lists, and a version byte
//!    per class layer.
//!
//! The design rule is the project's: **never guess, preserve instead.** A chunk whose layout has
//! been verified gets typed [`Record`]s; every other chunk keeps its bytes verbatim and carries a
//! named reason in [`Decoded::Preserved`]. Nothing is dropped and nothing is invented:
//!
//! ```no_run
//! let db = sf2_data::Database::open("GameData.cff").expect("database");
//! for chunk in db.chunks() {
//!     match chunk.decoded() {
//!         sf2_data::Decoded::Records(records) => println!("{}: {} records", chunk.id(), records.len()),
//!         sf2_data::Decoded::Preserved { reason } => println!("{}: kept raw ({reason})", chunk.id()),
//!     }
//! }
//! ```
//!
//! Field **meanings** are mostly open: `+0x3c` of a `CResItemEquipment` is a `u32` read, not yet a
//! named property. The reader therefore keeps every value with its order, not just the ones a game
//! rule would want. Where the engine names a field, [`units::UnitBase`] exposes it by name - health,
//! mana, armor class, race, flags, size class, angle and the figure box's dimensions - and
//! [`items::Item`] does the same for the two item tables: id, class word, the four strings and the
//! model list with its slot and gender (`docs/spec/SF2-DB.md` SF2-DB-ITEM).

pub mod ai;
pub mod factions;
pub mod items;
pub mod layers;
pub mod plan;
pub mod stream;
pub mod tables;
pub mod text;
pub mod units;

use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

pub use factions::{Faction, Rosters};
pub use items::{EquipmentSlot, Family, GenericPools, Item, ItemModel};
pub use layers::{LayerStack, Resolved, StackError};
pub use plan::{decode, DecodeError, Op, Plan, Record, Value};
pub use stream::{Cursor, StreamError};
pub use text::{
    shipped, IdRows, Line, QuestText, Skipped, Span, SpeechLanguage, TextError, TextLanguage,
    TextRow, TextTable, Texts, DIALOG_CHUNK, TEXT_CHUNKS, UI_CHUNK,
};
pub use units::UnitBase;

/// The container version an SF2 database carries: 3 on all three shipped files
/// (`docs/spec/SF2-DB.md`). The shared reader `sf_io::chunkfile` also understands SF1's version 2,
/// which no SF2 database uses; this reader refuses it rather than guess at a v2 record stream.
pub const DATABASE_CONTAINER_VERSION: u32 = 3;

/// What became of one chunk's payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoded {
    /// Every record decoded and the payload closed exactly.
    Records(Vec<Record>),
    /// The payload is kept byte for byte; `reason` names why it is not typed.
    Preserved {
        /// Why this chunk has no typed records.
        reason: String,
    },
}

/// One chunk of a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    id: u16,
    tag: u16,
    raw: Vec<u8>,
    decoded: Decoded,
}

impl Chunk {
    /// The chunk id (`9000`..`9057`).
    pub fn id(&self) -> u16 {
        self.id
    }

    /// The container's tag for this chunk: the number a loader must ask for to see it
    /// (`0x008eab90`; SF2-DB-TAG). Not the record stream's version byte.
    pub fn tag(&self) -> u16 {
        self.tag
    }

    /// The payload exactly as the file carries it, count word included.
    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// The record count the payload declares.
    pub fn count(&self) -> u32 {
        self.raw
            .get(0..4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_le_bytes)
            .unwrap_or(0)
    }

    /// Typed records, when the chunk decoded.
    pub fn records(&self) -> Option<&[Record]> {
        match &self.decoded {
            Decoded::Records(records) => Some(records),
            Decoded::Preserved { .. } => None,
        }
    }

    /// What became of the payload.
    pub fn decoded(&self) -> &Decoded {
        &self.decoded
    }

    /// The recovered layout, when one exists for this id.
    pub fn plan(&self) -> Option<&'static Plan> {
        plan::plan(self.id)
    }
}

/// A whole database: its chunks in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Database {
    source: Option<PathBuf>,
    chunks: Vec<Chunk>,
}

impl Database {
    /// Parse a database image. Every chunk is retained; chunks with a verified layout also decode.
    ///
    /// The container is `sf_io::chunkfile`'s walk (magic, version, descriptor bounds, zlib and the
    /// declared length) on top of which this reader keeps its own rule: an SF2 database is
    /// **version 3** (`docs/spec/SF2-DB.md`), and the shared reader's version-2 support is not
    /// wanted here.
    pub fn from_bytes(image: &[u8]) -> Result<Self, DbError> {
        let file = sf_io::chunkfile::ChunkFile::parse(image).map_err(DbError::Container)?;
        let version = file.header().version;
        if version != DATABASE_CONTAINER_VERSION {
            return Err(DbError::Version(version));
        }
        let mut chunks = Vec::with_capacity(file.len());
        for descriptor in file.chunks() {
            let data = file
                .payload(descriptor, image)
                .map_err(DbError::Container)?;
            let id = descriptor.base_id();
            let decoded = match plan::plan(id) {
                Some(layout) => match plan::decode(layout, &data) {
                    Ok(records) => Decoded::Records(records),
                    Err(error) => Decoded::Preserved {
                        reason: format!("{error}"),
                    },
                },
                None => Decoded::Preserved {
                    reason: "no layout is recovered for this chunk id".to_string(),
                },
            };
            chunks.push(Chunk {
                id,
                tag: descriptor.version,
                raw: data,
                decoded,
            });
        }
        Ok(Self {
            source: None,
            chunks,
        })
    }

    /// Read and parse a database file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        let path = path.as_ref().to_path_buf();
        let image = std::fs::read(&path)?;
        let mut database = Self::from_bytes(&image)?;
        database.source = Some(path);
        Ok(database)
    }

    /// The file this database was read from, when it came from one.
    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    /// Chunks in file order.
    pub fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }

    /// One chunk by id.
    pub fn chunk(&self, id: u16) -> Option<&Chunk> {
        self.chunks.iter().find(|c| c.id() == id)
    }

    /// Typed records of one chunk, if it decoded.
    pub fn records(&self, id: u16) -> Option<&[Record]> {
        self.chunk(id).and_then(Chunk::records)
    }

    /// The declared record count of one chunk.
    pub fn count(&self, id: u16) -> Option<u32> {
        self.chunk(id).map(Chunk::count)
    }

    /// Chunks that decoded into typed records.
    pub fn decoded(&self) -> impl Iterator<Item = &Chunk> {
        self.chunks.iter().filter(|c| c.records().is_some())
    }

    /// Chunks kept byte for byte, with the reason each carries.
    pub fn preserved(&self) -> impl Iterator<Item = &Chunk> {
        self.chunks.iter().filter(|c| c.records().is_none())
    }

    /// Total records over the chunks that decoded.
    pub fn record_total(&self) -> usize {
        self.decoded()
            .filter_map(Chunk::records)
            .map(<[Record]>::len)
            .sum()
    }

    /// Total records the file declares over every chunk.
    pub fn declared_total(&self) -> u64 {
        self.chunks.iter().map(|c| u64::from(c.count())).sum()
    }
}

/// Every way opening a database can fail.
#[derive(Debug)]
pub enum DbError {
    /// The file could not be read.
    Io(std::io::Error),
    /// The shared container walk failed: magic, a descriptor past the end, zlib, declared length.
    Container(sf_io::Error),
    /// The container's version is not [`DATABASE_CONTAINER_VERSION`]; an SF2 database is v3.
    Version(u32),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "i/o error: {e}"),
            Self::Container(e) => write!(f, "{e}"),
            Self::Version(version) => write!(
                f,
                "container version {version}, an SF2 database is {DATABASE_CONTAINER_VERSION}"
            ),
        }
    }
}

impl Error for DbError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Container(e) => Some(e),
            Self::Version(_) => None,
        }
    }
}

impl From<std::io::Error> for DbError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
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

    fn image(chunks: &[(u16, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&sf_io::chunkfile::MAGIC.to_le_bytes());
        out.extend_from_slice(&DATABASE_CONTAINER_VERSION.to_le_bytes());
        out.extend_from_slice(&[0u8; 12]);
        for (id, data) in chunks {
            out.extend_from_slice(&u32::from(*id).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    /// A chunk payload: `u32 count` then the record bodies.
    fn payload(bodies: &[&[u8]]) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(&(bodies.len() as u32).to_le_bytes());
        for body in bodies {
            data.extend_from_slice(body);
        }
        data
    }

    #[test]
    fn an_unplanned_chunk_is_preserved_with_a_reason() {
        let payload = [7u8, 0, 0, 0, 1, 2, 3];
        let db = Database::from_bytes(&image(&[(9000, &payload)])).unwrap();
        let chunk = db.chunk(9000).unwrap();
        assert_eq!(chunk.raw(), &payload);
        assert_eq!(chunk.count(), 7);
        assert!(chunk.records().is_none());
        assert!(matches!(chunk.decoded(), Decoded::Preserved { .. }));
    }

    #[test]
    fn a_planned_chunk_decodes_while_an_unplanned_one_is_kept() {
        let mut pair = Vec::new();
        pair.extend_from_slice(&1u16.to_le_bytes());
        pair.extend_from_slice(&2u32.to_le_bytes());
        let pairs_payload = payload(&[&pair]);
        let db = Database::from_bytes(&image(&[(9012, &pairs_payload), (9000, &[0u8, 0, 0, 0])]))
            .unwrap();
        assert_eq!(db.decoded().count(), 1);
        assert_eq!(db.preserved().count(), 1);
        let records = db.records(9012).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].fields, vec![Value::U16(1), Value::U32(2)]);
        assert_eq!(db.record_total(), 1);
        assert_eq!(db.declared_total(), 1);
    }

    #[test]
    fn a_planned_chunk_that_does_not_close_is_preserved_with_the_reason() {
        // 9020 is one u16 per record; three bytes cannot be two records.
        let db = Database::from_bytes(&image(&[(9020, &[2u8, 0, 0, 0, 9])])).unwrap();
        let chunk = db.chunk(9020).unwrap();
        let Decoded::Preserved { reason } = chunk.decoded() else {
            panic!("expected a refusal, got {:?}", chunk.decoded());
        };
        assert!(reason.contains("want 2 B"), "{reason}");
    }

    #[test]
    fn a_chunk_file_that_is_not_v3_is_refused() {
        let mut bytes = image(&[]);
        bytes.splice(4..8, 2u32.to_le_bytes());
        assert!(matches!(
            Database::from_bytes(&bytes),
            Err(DbError::Version(2))
        ));
        // The shared reader does read v2 (SF1's saves use it); it is this reader's own rule that an
        // SF2 database is v3, and the message says so.
        assert_eq!(
            DbError::Version(2).to_string(),
            "container version 2, an SF2 database is 3"
        );
    }
}

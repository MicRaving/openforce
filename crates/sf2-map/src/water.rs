// SPDX-License-Identifier: GPL-3.0-or-later
//! The water regions — chunk `1008`, category 13 `CGdWater`.
//!
//! Chunk `1008` is a run of category-13 records. The entity factory `src: 0x0085DD20 [decomp]`
//! reaches `src: 0x0085DC40 [decomp]` for `case 0xc`, which constructs `src: 0x008BEBA0 [decomp]`
//! — its assert string is `CGdWater::CGdWater: mapfile: wrong version!`. The class derives from
//! `CGdEntityPositioned`, so the shared prefix and the version-9 positioned block come first:
//!
//! ```text
//! u32   category                     13 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 the shared cases of `crate::entity`
//! u8    positioned version           9
//! f32   position, copy, rotation     9 floats
//! u8    version                      the low seven bits; the high bit is a flag
//! f32   level                        object +0xc0, 6.5 … 100.0 over the corpus
//! u8    preset                       object +0xc4, 1 … 4
//! str   names                        2 on versions 2 and 3, 3 on versions 4 and 5
//! u16   link                         version 5 only: 0, or a key the constructor registers
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **898 records** over the 95 maps whose
//! `1008` is non-empty, the run ending exactly on the chunk's last byte
//! (`crates/sf2-map/tests/corpus.rs`). The constructor switches on `version & 0x7f`, which is **2**
//! on 138 records, **4** on 189 and **5** on 571; the 150 records that store `0x85` are version 5
//! with bit `0x80` set, and the constructor keeps the whole byte at object `+0xbc`. What that bit
//! selects is open (`docs/spec/SF2-MAP.md` M27).
//!
//! The names are 18 distinct strings — `Lake1`, `default`, `Underhall`, the empty string, `Refuge`,
//! `LavaUnderhall`, `Lake2` … `Lake6`, `ForceField`, `ex_StreamWest`, `OceanCarribean1`, `Ocean1`,
//! `DreamingSands`, `standard_object_water` and `ex_Blood`. The constructor stores them at object
//! `+0xc8`, `+0x100` and `+0xe4`, in that stream order, after `src: 0x0044D730 [decomp]` reads each
//! length. The version-1 branch the maps never store reads no names: it fills the first two from
//! the five-entry table at `0x00CB5470` (`default`, `Lake1` … `Lake4`) and the all-`default` table
//! at `0x00CB5490`, both indexed by `preset`. A non-zero `link` is looked up through
//! `src: 0x008BE470 [decomp]`, which stores the water in a keyed slot before `0x008BE8E0` runs;
//! what the key names is open (M27).
//!
//! The shared blocks live in [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError, Positioned};

/// The category the entity factory files a water region under.
pub const WATER_CATEGORY: u32 = 13;

/// The bit of the version byte that is a flag rather than part of the version: set on 150 of the
/// 571 version-5 records, never on a version-2 or version-4 one. What it selects is open (M27).
pub const WATER_VERSION_FLAG: u8 = 0x80;

/// The mask the constructor applies before its version switch (`version & 0x7f`).
pub const WATER_VERSION_MASK: u8 = 0x7F;

/// The layout versions the shipped records store: 2, 4 and 5.
pub const WATER_VERSIONS: [u8; 3] = [2, 4, 5];

/// How many names a version-2 or version-3 record stores.
pub const WATER_NAMES_LEGACY: usize = 2;

/// How many names a version-4 or version-5 record stores.
pub const WATER_NAMES: usize = 3;

/// The version whose record ends with the constructor's `link` word.
pub const WATER_LINK_VERSION: u8 = 5;

/// The most records a payload may hold before the reader refuses it.
const MAX_WATERS: usize = 65_536;

/// One `CGdWater` record.
#[derive(Debug, Clone, PartialEq)]
pub struct Water {
    entity: Entity,
    positioned: Positioned,
    version: u8,
    flagged: bool,
    level: f32,
    preset: u8,
    names: Vec<String>,
    link: Option<u16>,
}

impl Water {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every water record carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The layout version: 2, 4 or 5 over the corpus — the low seven bits of the stored byte.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// Whether the stored version byte has the flag bit [`WATER_VERSION_FLAG`] set — true on 150
    /// version-5 records. What it selects is open (`docs/spec/SF2-MAP.md` M27).
    #[must_use]
    pub fn flagged(&self) -> bool {
        self.flagged
    }

    /// The float at object `+0xc0`: 6.5 … 100.0 over the corpus, the water's surface height by the
    /// shape of the value; no consumer is read yet (M27).
    #[must_use]
    pub fn level(&self) -> f32 {
        self.level
    }

    /// The byte at object `+0xc4`: 1 … 4 over the corpus. The version-1 branch indexes the
    /// five-entry name table at `0x00CB5470` with it; what it selects on the shipped versions is
    /// open (M27).
    #[must_use]
    pub fn preset(&self) -> u8 {
        self.preset
    }

    /// The names the record stores, in stream order — two on versions 2 and 3, three on versions 4
    /// and 5. The constructor writes them to object `+0xc8`, `+0x100` and `+0xe4`.
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The version-5 `u16` at object `+0x11c`, when it is not zero: the constructor looks such a
    /// key up in a registry and stores the water there. What the key names is open (M27).
    #[must_use]
    pub fn link(&self) -> Option<u16> {
        self.link
    }
}

/// Chunk `1008`'s payload: the map's water regions, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct Waters {
    waters: Vec<Water>,
    end: usize,
}

impl Waters {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, positioned version, water
    /// version or truncation this reader did not measure is an error, and so is a payload that ends
    /// inside a record.
    ///
    /// # Errors
    ///
    /// [`WaterError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, WaterError> {
        let mut cursor = Cursor::new(raw);
        let mut waters = Vec::with_capacity(raw.len() / 64);
        while cursor.at() < raw.len() {
            if waters.len() == MAX_WATERS {
                return Err(WaterError::TooMany);
            }
            let entity = Entity::read(&mut cursor, WATER_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let byte = cursor.u8()?;
            let version = byte & WATER_VERSION_MASK;
            let flagged = byte & WATER_VERSION_FLAG != 0;
            if !WATER_VERSIONS.contains(&version) {
                return Err(WaterError::Version(byte));
            }
            let level = cursor.f32()?;
            let preset = cursor.u8()?;
            let count = if version <= 3 {
                WATER_NAMES_LEGACY
            } else {
                WATER_NAMES
            };
            let mut names = Vec::with_capacity(count);
            for _ in 0..count {
                names.push(cursor.text()?);
            }
            let link = if version == WATER_LINK_VERSION {
                let word = cursor.u16()?;
                (word != 0).then_some(word)
            } else {
                None
            };
            waters.push(Water {
                entity,
                positioned,
                version,
                flagged,
                level,
                preset,
                names,
                link,
            });
        }
        Ok(Self {
            waters,
            end: cursor.at(),
        })
    }

    /// The records, in order.
    #[must_use]
    pub fn waters(&self) -> &[Water] {
        &self.waters
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaterError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The stored version byte holds a version other than 2, 4 or 5.
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for WaterError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for WaterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "water version {version:#04x}, CGdWater reads 2, 4 or 5 (with 0x80 as a flag)"
            ),
            Self::TooMany => write!(f, "more than {MAX_WATERS} water records in one chunk"),
        }
    }
}

impl std::error::Error for WaterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Entity(error) => Some(error),
            _ => None,
        }
    }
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
    use crate::entity::{ENTITY_FILE_VERSION, POSITIONED_VERSION};

    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    fn water(
        out: &mut Vec<u8>,
        version: u8,
        flagged: bool,
        level: f32,
        preset: u8,
        names: &[&str],
        link: Option<u16>,
    ) {
        out.extend_from_slice(&WATER_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.push(POSITIONED_VERSION);
        for value in [10.0f32, 20.0, 30.0, 10.0, 20.0, 30.0, 0.0, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.push(if flagged {
            version | WATER_VERSION_FLAG
        } else {
            version
        });
        out.extend_from_slice(&level.to_le_bytes());
        out.push(preset);
        for name in names {
            text(out, name);
        }
        if let Some(link) = link {
            out.extend_from_slice(&link.to_le_bytes());
        }
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        water(&mut bytes, 2, false, 10.0, 1, &["Lake1", "Lake1"], None);
        water(
            &mut bytes,
            4,
            false,
            23.5,
            3,
            &["Underhall", "Underhall", ""],
            None,
        );
        water(
            &mut bytes,
            5,
            true,
            100.0,
            2,
            &["Lake2", "Lake2", "Lake3"],
            Some(7),
        );
        let waters = Waters::parse(&bytes).expect("waters");
        assert_eq!(waters.end(), bytes.len());
        assert_eq!(waters.waters().len(), 3);
        let first = &waters.waters()[0];
        assert_eq!(first.entity().category(), WATER_CATEGORY);
        assert_eq!(first.version(), 2);
        assert!(!first.flagged());
        assert_eq!(first.names(), ["Lake1", "Lake1"]);
        assert_eq!(first.link(), None);
        assert_eq!(first.positioned().position(), [10.0, 20.0, 30.0]);
        let second = &waters.waters()[1];
        assert_eq!(second.version(), 4);
        assert_eq!(second.level(), 23.5);
        assert_eq!(second.preset(), 3);
        assert_eq!(second.names(), ["Underhall", "Underhall", ""]);
        let third = &waters.waters()[2];
        assert_eq!(third.version(), 5);
        assert!(third.flagged());
        assert_eq!(third.names(), ["Lake2", "Lake2", "Lake3"]);
        assert_eq!(third.link(), Some(7));
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        water(
            &mut one,
            5,
            false,
            10.0,
            1,
            &["Lake1", "Lake1", ""],
            Some(1),
        );
        let first = one.len();
        let mut bytes = one.clone();
        water(&mut bytes, 2, false, 20.0, 2, &["Lake2", "Lake2"], None);
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(Waters::parse(&[]).expect("empty").waters().is_empty());
        let short = Waters::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.waters().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                Waters::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        water(&mut bytes, 2, false, 10.0, 1, &["Lake1", "Lake1"], None);
        bytes[0] = 12;
        assert!(matches!(
            Waters::parse(&bytes),
            Err(WaterError::Entity(EntityError::Category { found: 12, .. }))
        ));
        let mut bytes = Vec::new();
        water(&mut bytes, 2, false, 10.0, 1, &["Lake1", "Lake1"], None);
        // 11 prefix + positioned (37) = 48, then the water's version byte.
        bytes[48] = 3;
        assert_eq!(Waters::parse(&bytes), Err(WaterError::Version(3)));
        let mut bytes = Vec::new();
        water(&mut bytes, 2, false, 10.0, 1, &["Lake1", "Lake1"], None);
        bytes[11] = 8;
        assert!(matches!(
            Waters::parse(&bytes),
            Err(WaterError::Entity(EntityError::PositionedVersion(8)))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_waters() {
        let waters = Waters::parse(&[]).expect("an empty payload");
        assert!(waters.waters().is_empty());
        assert_eq!(waters.end(), 0);
    }
}

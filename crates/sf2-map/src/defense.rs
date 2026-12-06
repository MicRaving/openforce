// SPDX-License-Identifier: GPL-3.0-or-later
//! The defence areas — chunk `1020`, category 20 `CGdEntityAreaDefense`.
//!
//! Chunk `1020` is a run of category-20 records. The entity factory `src: 0x0085DD20 [decomp]`
//! reaches `src: 0x0085D620 [decomp]` for `case 0x13`, which constructs `src: 0x008BC730 [decomp]`;
//! the class derives from `CGdEntityPositioned`, and on its map path (the caller's mode argument is
//! 1) it reads a version that is **3** on every shipped record:
//!
//! ```text
//! u32   category                     20 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 the shared cases of `crate::entity`
//! u8    positioned version           9
//! f32   position, copy, rotation     9 floats
//! u8    area version                 3; the constructor also takes 1 and 2, which read fewer words
//! f32   extent                       object +0x2f, 4.0 … 15.0 over the corpus
//! str   name                         a player tag: `pl_Enemy`, `pl_Pact02`, `pl_Realm2`, …
//! u32   three words                  object +0x30, +0x31 and +0x39; meanings open (M21)
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **81 records** over the 10 maps whose
//! `1020` is non-empty (several records on the busiest map), the run ending exactly on the
//! chunk's last byte
//! (`crates/sf2-map/tests/corpus.rs`). 27 distinct tags appear — four records store an empty tag
//! and the other 77 are `pl_…` player tags; the extent is 4, 5, 7, 10 or 15, and the three words
//! run 0…15, 0…1 and 1…3.
//!
//! The extent is handed to `src: 0x00814520 [decomp]` as ±value, the same bounds call that sizes a
//! no-build area, so its unit is the one M16 leaves open. The shared blocks live in
//! [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError, Positioned};

/// The category the entity factory files a defence area under.
pub const DEFENSE_CATEGORY: u32 = 20;

/// The defence area's own layout version: the one every shipped record carries.
pub const DEFENSE_VERSION: u8 = 3;

/// The words this version reads after the name.
pub const DEFENSE_WORDS: usize = 3;

/// The most records a payload may hold before the reader refuses it (shipped: 1).
const MAX_AREAS: usize = 4096;

/// One `CGdEntityAreaDefense` record.
#[derive(Debug, Clone, PartialEq)]
pub struct DefenseArea {
    entity: Entity,
    positioned: Positioned,
    version: u8,
    extent: f32,
    name: String,
    words: [u32; DEFENSE_WORDS],
}

impl DefenseArea {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every defence area carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The area's own layout version: [`DEFENSE_VERSION`] on every record this reader accepts.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The float at object `+0x2f`: 4, 5, 7, 10 or 15 over the corpus, handed to the bounds call as
    /// ±value. Its unit is open, as for the no-build zone (`docs/spec/SF2-MAP.md` M16).
    #[must_use]
    pub fn extent(&self) -> f32 {
        self.extent
    }

    /// The name the record stores — a player tag (`pl_Enemy`, `pl_Pact02`, `pl_Realm2`, …).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The three words after the name (object `+0x30`, `+0x31`, `+0x39`): 0…15, 0…1 and 1…3 over the
    /// corpus; their meanings are open (`docs/spec/SF2-MAP.md` M21).
    #[must_use]
    pub fn words(&self) -> [u32; DEFENSE_WORDS] {
        self.words
    }
}

/// Chunk `1020`'s payload: the map's defence areas, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct DefenseAreas {
    areas: Vec<DefenseArea>,
    end: usize,
}

impl DefenseAreas {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, positioned version or area
    /// version this reader did not measure is an error, and so is a payload that ends inside a
    /// record.
    ///
    /// # Errors
    ///
    /// [`DefenseError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, DefenseError> {
        let mut cursor = Cursor::new(raw);
        let mut areas = Vec::with_capacity(raw.len() / 64);
        while cursor.at() < raw.len() {
            if areas.len() == MAX_AREAS {
                return Err(DefenseError::TooMany);
            }
            let entity = Entity::read(&mut cursor, DEFENSE_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let version = cursor.u8()?;
            if version != DEFENSE_VERSION {
                return Err(DefenseError::Version(version));
            }
            let extent = cursor.f32()?;
            let name = cursor.text()?;
            let mut words = [0u32; DEFENSE_WORDS];
            for word in &mut words {
                *word = cursor.u32()?;
            }
            areas.push(DefenseArea {
                entity,
                positioned,
                version,
                extent,
                name,
                words,
            });
        }
        Ok(Self {
            areas,
            end: cursor.at(),
        })
    }

    /// The areas, in record order.
    #[must_use]
    pub fn areas(&self) -> &[DefenseArea] {
        &self.areas
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefenseError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The area's own version is not [`DEFENSE_VERSION`].
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for DefenseError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for DefenseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "defence area version {version}, CGdEntityAreaDefense reads {DEFENSE_VERSION}"
            ),
            Self::TooMany => write!(f, "more than {MAX_AREAS} defence areas in one chunk"),
        }
    }
}

impl std::error::Error for DefenseError {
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
    use crate::entity::{ASPECT_TAG, ASPECT_VERSION, ENTITY_FILE_VERSION, POSITIONED_VERSION};

    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    fn area(out: &mut Vec<u8>, tag: Option<&str>, extent: f32, name: &str, words: [u32; 3]) {
        out.extend_from_slice(&DEFENSE_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&u16::from(tag.is_some()).to_le_bytes());
        if let Some(tag) = tag {
            out.extend_from_slice(&ASPECT_TAG.to_le_bytes());
            out.push(ASPECT_VERSION);
            text(out, tag);
        }
        out.push(POSITIONED_VERSION);
        for value in [10.0f32, 20.0, 30.0, 10.0, 20.0, 30.0, 0.0, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.push(DEFENSE_VERSION);
        out.extend_from_slice(&extent.to_le_bytes());
        text(out, name);
        for word in words {
            out.extend_from_slice(&word.to_le_bytes());
        }
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        area(&mut bytes, None, 5.0, "pl_Enemy", [0, 1, 3]);
        area(&mut bytes, Some("DefZone1"), 10.0, "pl_Pact02", [15, 0, 1]);
        let areas = DefenseAreas::parse(&bytes).expect("areas");
        assert_eq!(areas.end(), bytes.len());
        assert_eq!(areas.areas().len(), 2);
        assert_eq!(areas.areas()[0].entity().category(), DEFENSE_CATEGORY);
        assert_eq!(areas.areas()[0].name(), "pl_Enemy");
        assert_eq!(areas.areas()[0].extent(), 5.0);
        assert_eq!(areas.areas()[0].words(), [0, 1, 3]);
        assert_eq!(areas.areas()[0].positioned().position(), [10.0, 20.0, 30.0]);
        assert_eq!(areas.areas()[1].entity().tag(), Some("DefZone1"));
        assert_eq!(areas.areas()[1].words(), [15, 0, 1]);
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        area(&mut one, None, 5.0, "pl_Enemy", [0, 1, 3]);
        let first = one.len();
        let mut bytes = one.clone();
        area(&mut bytes, None, 4.0, "pl_Enemy", [0, 0, 1]);
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(DefenseAreas::parse(&[]).expect("empty").areas().is_empty());
        let short = DefenseAreas::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.areas().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                DefenseAreas::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        area(&mut bytes, None, 5.0, "pl_Enemy", [0, 1, 3]);
        bytes[0] = 21;
        assert!(matches!(
            DefenseAreas::parse(&bytes),
            Err(DefenseError::Entity(EntityError::Category {
                found: 21,
                ..
            }))
        ));
        let mut bytes = Vec::new();
        area(&mut bytes, None, 5.0, "pl_Enemy", [0, 1, 3]);
        // 11 prefix + positioned (37) = 48, then the area's version byte.
        bytes[48] = 2;
        assert_eq!(DefenseAreas::parse(&bytes), Err(DefenseError::Version(2)));
        let mut bytes = Vec::new();
        area(&mut bytes, None, 5.0, "pl_Enemy", [0, 1, 3]);
        bytes[11] = 8;
        assert!(matches!(
            DefenseAreas::parse(&bytes),
            Err(DefenseError::Entity(EntityError::PositionedVersion(8)))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_areas() {
        let areas = DefenseAreas::parse(&[]).expect("an empty payload");
        assert!(areas.areas().is_empty());
        assert_eq!(areas.end(), 0);
    }
}

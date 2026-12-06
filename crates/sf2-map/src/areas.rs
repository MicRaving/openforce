// SPDX-License-Identifier: GPL-3.0-or-later
//! The no-build areas — chunk `1021`, category 21 `CGdEntityAreaNoBuild`.
//!
//! Chunk `1021` is a run of category-21 records. The entity factory `src: 0x0085DD20 [decomp]`
//! reaches its creator for `case 0x14` (`src: 0x0085D690 [decomp]`), which constructs
//! `src: 0x008BCEE0 [decomp]`; that constructor's assert strings name the class
//! (`CGdEntityAreaNoBuild::CGdEntityAreaNoBuild: mapfile: wrong version!`) and it derives from
//! `CGdEntityPositioned`, so each record is:
//!
//! ```text
//! u32   category                     21 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 0 or 1 on the shipped maps
//!       aspect: u16 type 1           `CGdAspectNPCTag`, e.g. `NoBuildZone1`
//!               u8 version 1
//!               str name
//! u8    positioned version           9 (`src: 0x00816D90 [decomp]`)
//! f32   position, copy, rotation     9 floats
//! u8    area version                 1; anything else hits the mapfile assert
//! f32   extent                       object `+0x2f`, handed to `src: 0x00814520 [decomp]`, which
//!                                    recomputes the object's bounds; 3.0 … 70.0 over the corpus
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **128 records** parse and the run ends
//! exactly on the chunk's last byte (`crates/sf2-map/tests/corpus.rs`). 102 records carry no
//! aspect, 26 carry one tag name (`NoBuildZone1`…, `CS_05_No_Build_Zone`); 17 of the 112 maps carry
//! the chunk and none of them leaves it empty.
//!
//! The two blocks are shared with the other walk chunks and live in [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError, Positioned};

/// The category the entity factory files a no-build area under.
pub const AREA_CATEGORY: u32 = 21;

/// The area's own layout version: the only one `src: 0x008BCEE0 [decomp]` accepts.
pub const AREA_VERSION: u8 = 1;

/// The most records a payload may hold before the reader refuses it (shipped: 35).
const MAX_AREAS: usize = 4096;

/// One `CGdEntityAreaNoBuild` record.
#[derive(Debug, Clone, PartialEq)]
pub struct AreaNoBuild {
    entity: Entity,
    positioned: Positioned,
    version: u8,
    extent: f32,
}

impl AreaNoBuild {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every area carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The area's own layout version: [`AREA_VERSION`] on every record this reader accepts.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The float at object `+0x2f` — the no-build zone's size, 3.0 … 70.0 over the corpus. Its unit
    /// is open (`docs/spec/SF2-MAP.md` M16).
    #[must_use]
    pub fn extent(&self) -> f32 {
        self.extent
    }
}

/// Chunk `1021`'s payload: the map's no-build areas, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct Areas {
    areas: Vec<AreaNoBuild>,
    end: usize,
}

impl Areas {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect type, positioned version or area
    /// version this reader did not measure is an error, and so is a payload that ends inside a
    /// record.
    ///
    /// # Errors
    ///
    /// [`AreaError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, AreaError> {
        let mut cursor = Cursor::new(raw);
        let mut areas = Vec::with_capacity(raw.len() / 64);
        while cursor.at() < raw.len() {
            if areas.len() == MAX_AREAS {
                return Err(AreaError::TooMany);
            }
            let entity = Entity::read(&mut cursor, AREA_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let version = cursor.u8()?;
            if version != AREA_VERSION {
                return Err(AreaError::Version(version));
            }
            let extent = cursor.f32()?;
            areas.push(AreaNoBuild {
                entity,
                positioned,
                version,
                extent,
            });
        }
        Ok(Self {
            areas,
            end: cursor.at(),
        })
    }

    /// The areas, in record order.
    #[must_use]
    pub fn areas(&self) -> &[AreaNoBuild] {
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
pub enum AreaError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The area's own version is not [`AREA_VERSION`].
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for AreaError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for AreaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "area version {version}, CGdEntityAreaNoBuild reads {AREA_VERSION}"
            ),
            Self::TooMany => write!(f, "more than {MAX_AREAS} no-build areas in one chunk"),
        }
    }
}

impl std::error::Error for AreaError {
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

    fn area(out: &mut Vec<u8>, tag: Option<&str>, extent: f32) {
        out.extend_from_slice(&AREA_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&u16::from(tag.is_some()).to_le_bytes());
        if let Some(tag) = tag {
            out.extend_from_slice(&1u16.to_le_bytes());
            out.push(1);
            text(out, tag);
        }
        out.push(POSITIONED_VERSION);
        for value in [10.0f32, 20.0, 30.0, 10.0, 20.0, 30.0, 0.0, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.push(AREA_VERSION);
        out.extend_from_slice(&extent.to_le_bytes());
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        area(&mut bytes, None, 15.0);
        area(&mut bytes, Some("NoBuildZone1"), 30.0);
        let areas = Areas::parse(&bytes).expect("areas");
        assert_eq!(areas.end(), bytes.len());
        assert_eq!(areas.areas().len(), 2);
        assert_eq!(areas.areas()[0].entity().category(), AREA_CATEGORY);
        assert_eq!(areas.areas()[0].entity().tag(), None);
        assert_eq!(areas.areas()[0].extent(), 15.0);
        assert_eq!(areas.areas()[0].positioned().position(), [10.0, 20.0, 30.0]);
        assert_eq!(areas.areas()[1].entity().tag(), Some("NoBuildZone1"));
        assert_eq!(areas.areas()[1].extent(), 30.0);
        assert_eq!(areas.areas()[1].version(), AREA_VERSION);
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        area(&mut one, Some("NoBuildZone1"), 12.0);
        let first = one.len();
        let mut bytes = one.clone();
        area(&mut bytes, None, 4.0);
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(Areas::parse(&[]).expect("empty").areas().is_empty());
        let short = Areas::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.areas().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                Areas::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_version_or_extent_it_did_not_measure() {
        let mut bytes = Vec::new();
        area(&mut bytes, None, 15.0);
        bytes[0] = 20;
        assert!(matches!(
            Areas::parse(&bytes),
            Err(AreaError::Entity(EntityError::Category { found: 20, .. }))
        ));
        let mut bytes = Vec::new();
        area(&mut bytes, None, 15.0);
        let last = bytes.len() - 5;
        bytes[last] = 2;
        assert_eq!(Areas::parse(&bytes), Err(AreaError::Version(2)));
        let mut bytes = Vec::new();
        area(&mut bytes, None, 15.0);
        bytes[11] = 1;
        assert!(matches!(
            Areas::parse(&bytes),
            Err(AreaError::Entity(EntityError::PositionedVersion(_)))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_areas() {
        let areas = Areas::parse(&[]).expect("an empty payload");
        assert!(areas.areas().is_empty());
        assert_eq!(areas.end(), 0);
    }
}

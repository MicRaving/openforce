// SPDX-License-Identifier: GPL-3.0-or-later
//! The impostors — chunk `1024`, category 6 `CGdEntityImpostor`.
//!
//! Chunk `1024` is a run of category-6 records. The entity factory `src: 0x0085DD20 [decomp]`
//! reaches the creator `src: 0x0085D850 [decomp]` for `case 5`, which allocates 0xc0 bytes and calls
//! `src: 0x00839D20 [decomp]`. That constructor names itself through its base call — the shared
//! prefix `src: 0x007EE000 [decomp]` with category 6 — and then reads:
//!
//! ```text
//! u32   category                     6 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 1 on every record
//! u16   aspect type                  1, `CGdAspectNPCTag` — the impostor's name
//! u8    aspect version               1
//! str   name                         `Backdrop_Cityship`, `cs001`, `Backdrop_Refuge`, …
//! u8    version                      2 on every record; the constructor also knows 1
//! str   model                        an asset path, `addon1/gfx/common/CityShipMike`, …
//! f32   position                     three floats at object +0xac
//! f32   axes                         nine floats at object +0x88: three vectors
//! f32   extent                       object +0xb8
//! u8    zero                         object +0xbc, 0 on every record
//! u8    flag                         object +0x64: read on version 2 only, 1 on every record
//! ```
//!
//! The layout is mirrored by the class's own save routine `src: 0x00839AE0 [decomp]`, which writes
//! the version byte, the model string, twelve bytes from `+0xac`, thirty-six from `+0x88`, the four
//! bytes of `+0xb8`, the byte at `+0xbc` and then the byte at `+0x64` — and by the version-1 branch
//! of the constructor, which is the same read without that last byte (it sets object `+0x64` to 1
//! instead of reading it).
//!
//! Measured on all 112 distinct maps of the retail install: `1024` occurs on 74 of them but only
//! **six addon maps carry a non-empty payload** — `p403_sevenkeeps`, `p404_ghostwatch`,
//! `p405_the_city_ship`, `p406_the_citadel`, `p409_the_refuge` and `p410_westguard` — holding
//! **12 records** in all (seven on the city-ship hub), every run ending exactly on its payload's
//! last byte (`crates/sf2-map/tests/corpus.rs`). All twelve store version 2, `zero` 0 and `flag` 1;
//! their ten distinct models all live under `addon1/gfx/common/`.
//!
//! The four value groups carry no read consumer yet, so their names describe the shape of the
//! numbers rather than a proven role (`docs/spec/SF2-MAP.md` M30):
//!
//! - `position` is a triple of map coordinates whose height is in the world's range (0 … 70) but
//!   whose two planar values lie outside the playfield of their own map (-1,118.8 … 1,658.4) —
//!   they place a backdrop beyond the map's edge.
//! - `axes` is three vectors: the first spans the model (length 150 or 400), the second is vertical
//!   (length 22.5, 24 or 100) and the third is `(0, 0, 0)` on all twelve records.
//! - `extent` is 125, 200, 210, 230 or 600; the seven records of the city-ship hub all store 600.
//! - `zero` and `flag` are the two trailing bytes above.
//!
//! The shared prefix lives in [`crate::entity`]; a category-6 record carries no positioned block.

use crate::entity::{Cursor, Entity, EntityError};

/// The category the entity factory files an impostor under.
pub const IMPOSTOR_CATEGORY: u32 = 6;

/// The layout version every shipped record stores.
pub const IMPOSTOR_VERSION: u8 = 2;

/// The layout versions `src: 0x00839D20 [decomp]` walks: the version-1 branch is the same read
/// without the trailing `flag` byte.
pub const IMPOSTOR_VERSIONS: [u8; 2] = [1, 2];

/// The most records a payload may hold before the reader refuses it (the busiest map carries 7).
const MAX_IMPOSTORS: usize = 4_096;

/// One `CGdEntityImpostor` record: a named backdrop model and where it stands.
#[derive(Debug, Clone, PartialEq)]
pub struct Impostor {
    entity: Entity,
    version: u8,
    model: String,
    position: [f32; 3],
    axes: [[f32; 3]; 3],
    extent: f32,
    zero: u8,
    flag: u8,
}

impl Impostor {
    /// The record's entity prefix. Its type-1 aspect carries the impostor's name, which
    /// [`Entity::tag`] returns.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The layout version: [`IMPOSTOR_VERSION`] on every shipped record.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The asset path at object `+0x6c` — `addon1/gfx/common/CityShipMike`, …
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    /// The three floats at object `+0xac`: a triple of map coordinates that lies beyond the
    /// playfield of its own map. What reads it is open (`docs/spec/SF2-MAP.md` M30).
    #[must_use]
    pub fn position(&self) -> [f32; 3] {
        self.position
    }

    /// The nine floats at object `+0x88`, read as three vectors: the model's two spans and a
    /// third that is `(0, 0, 0)` on every shipped record. What reads them is open (M30).
    #[must_use]
    pub fn axes(&self) -> [[f32; 3]; 3] {
        self.axes
    }

    /// The float at object `+0xb8`: 125 … 600 over the twelve records. Its role is open (M30).
    #[must_use]
    pub fn extent(&self) -> f32 {
        self.extent
    }

    /// The byte at object `+0xbc`: 0 on every shipped record, stored on both layout versions.
    /// What it selects is open (M30).
    #[must_use]
    pub fn zero(&self) -> u8 {
        self.zero
    }

    /// The byte at object `+0x64`: 1 on every shipped record. Version 2 reads it from the file and
    /// version 1 sets it to 1 instead, so a record that does not store it still reports 1.
    #[must_use]
    pub fn flag(&self) -> u8 {
        self.flag
    }
}

/// Chunk `1024`'s payload: the map's impostors, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct Impostors {
    impostors: Vec<Impostor>,
    end: usize,
}

impl Impostors {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, layout version or
    /// truncation this reader did not measure is an error, and so is a payload that ends inside a
    /// record.
    ///
    /// # Errors
    ///
    /// [`ImpostorError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, ImpostorError> {
        let mut cursor = Cursor::new(raw);
        let mut impostors = Vec::with_capacity(raw.len() / 96);
        while cursor.at() < raw.len() {
            if impostors.len() == MAX_IMPOSTORS {
                return Err(ImpostorError::TooMany);
            }
            let entity = Entity::read(&mut cursor, IMPOSTOR_CATEGORY)?;
            let version = cursor.u8()?;
            if !IMPOSTOR_VERSIONS.contains(&version) {
                return Err(ImpostorError::Version(version));
            }
            let model = cursor.text()?;
            let position = cursor.vector()?;
            let axes = [cursor.vector()?, cursor.vector()?, cursor.vector()?];
            let extent = cursor.f32()?;
            let zero = cursor.u8()?;
            let flag = if version == IMPOSTOR_VERSION {
                cursor.u8()?
            } else {
                1
            };
            impostors.push(Impostor {
                entity,
                version,
                model,
                position,
                axes,
                extent,
                zero,
                flag,
            });
        }
        Ok(Self {
            impostors,
            end: cursor.at(),
        })
    }

    /// The records, in order.
    #[must_use]
    pub fn impostors(&self) -> &[Impostor] {
        &self.impostors
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImpostorError {
    /// The shared entity prefix could not be read.
    Entity(EntityError),
    /// The stored layout version is neither 1 nor 2.
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for ImpostorError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for ImpostorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "impostor version {version}, CGdEntityImpostor reads 1 or 2"
            ),
            Self::TooMany => write!(f, "more than {MAX_IMPOSTORS} impostor records in one chunk"),
        }
    }
}

impl std::error::Error for ImpostorError {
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
    use crate::entity::{ASPECT_TAG, ASPECT_VERSION, ENTITY_FILE_VERSION};

    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    /// Every shipped record stores `zero` 0 and `flag` 1, so the helper fixes both.
    fn impostor(
        out: &mut Vec<u8>,
        version: u8,
        tag: &str,
        model: &str,
        position: [f32; 3],
        axes: [[f32; 3]; 3],
        extent: f32,
    ) {
        out.extend_from_slice(&IMPOSTOR_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&ASPECT_TAG.to_le_bytes());
        out.push(ASPECT_VERSION);
        text(out, tag);
        out.push(version);
        text(out, model);
        for value in position {
            out.extend_from_slice(&value.to_le_bytes());
        }
        for vector in axes {
            for value in vector {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        out.extend_from_slice(&extent.to_le_bytes());
        out.push(0);
        if version == IMPOSTOR_VERSION {
            out.push(1);
        }
    }

    /// A city-ship backdrop as `p403_sevenkeeps.map` stores it.
    fn backdrop(version: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        impostor(
            &mut bytes,
            version,
            "Backdrop_Cityship",
            "addon1/gfx/common/CityShipMike",
            [-560.839, 55.0, -560.839],
            [
                [-282.843, 0.0, 282.843],
                [0.0, 100.0, 0.0],
                [-0.0, 0.0, -0.0],
            ],
            210.0,
        );
        bytes
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = backdrop(IMPOSTOR_VERSION);
        impostor(
            &mut bytes,
            IMPOSTOR_VERSION,
            "cs001",
            "addon1/gfx/common/CityShip03",
            [-86.226, 37.5, -863.201],
            [[-140.954, 0.0, 51.303], [0.0, 22.5, 0.0], [0.0, 0.0, 0.0]],
            200.0,
        );
        let impostors = Impostors::parse(&bytes).expect("impostors");
        assert_eq!(impostors.end(), bytes.len());
        assert_eq!(impostors.impostors().len(), 2);
        let first = &impostors.impostors()[0];
        assert_eq!(first.entity().category(), IMPOSTOR_CATEGORY);
        assert_eq!(first.entity().word(), 0);
        assert_eq!(first.entity().aspects().len(), 1);
        assert_eq!(first.entity().tag(), Some("Backdrop_Cityship"));
        assert_eq!(first.version(), IMPOSTOR_VERSION);
        assert_eq!(first.model(), "addon1/gfx/common/CityShipMike");
        assert_eq!(first.position(), [-560.839, 55.0, -560.839]);
        assert_eq!(first.axes()[1], [0.0, 100.0, 0.0]);
        assert_eq!(first.extent(), 210.0);
        assert_eq!(first.zero(), 0);
        assert_eq!(first.flag(), 1);
        let second = &impostors.impostors()[1];
        assert_eq!(second.entity().tag(), Some("cs001"));
        assert_eq!(second.axes()[0], [-140.954, 0.0, 51.303]);
    }

    #[test]
    fn a_version_1_record_stores_no_flag_byte() {
        // Version 1 is the same read without the trailing byte; the constructor sets object
        // `+0x64` to 1 instead, so the field still reports 1.
        let bytes = backdrop(1);
        let impostors = Impostors::parse(&bytes).expect("impostors");
        assert_eq!(impostors.end(), bytes.len());
        assert_eq!(impostors.impostors().len(), 1);
        let record = &impostors.impostors()[0];
        assert_eq!(record.version(), 1);
        assert_eq!(record.flag(), 1);
        assert_eq!(record.model(), "addon1/gfx/common/CityShipMike");
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let one = backdrop(IMPOSTOR_VERSION);
        let first = one.len();
        let mut bytes = one;
        impostor(
            &mut bytes,
            IMPOSTOR_VERSION,
            "cs01",
            "addon1/gfx/common/CityShip02",
            [618.873, 24.0, -1118.812],
            [[-147.721, 0.0, -26.047], [0.0, 24.0, 0.0], [0.0, 0.0, -0.0]],
            230.0,
        );
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(Impostors::parse(&[]).expect("empty").impostors().is_empty());
        let short = Impostors::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.impostors().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                Impostors::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = backdrop(IMPOSTOR_VERSION);
        bytes[0] = 13;
        assert!(matches!(
            Impostors::parse(&bytes),
            Err(ImpostorError::Entity(EntityError::Category {
                found: 13,
                ..
            }))
        ));
        let mut bytes = backdrop(IMPOSTOR_VERSION);
        // 4 + 4 + 1 + 2 = 11, then the type-1 aspect (2 + 1 + 4 + 17) and its name, then the
        // layout version.
        let version_at = 11 + 2 + 1 + 4 + 17;
        bytes[version_at] = 3;
        assert_eq!(Impostors::parse(&bytes), Err(ImpostorError::Version(3)));
        let mut bytes = backdrop(IMPOSTOR_VERSION);
        bytes[8] = 1;
        assert_eq!(
            Impostors::parse(&bytes),
            Err(ImpostorError::Entity(EntityError::Version(1)))
        );
    }

    #[test]
    fn an_empty_payload_holds_no_impostors() {
        let impostors = Impostors::parse(&[]).expect("an empty payload");
        assert!(impostors.impostors().is_empty());
        assert_eq!(impostors.end(), 0);
    }
}

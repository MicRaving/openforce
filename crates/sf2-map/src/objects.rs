// SPDX-License-Identifier: GPL-3.0-or-later
//! The objects — chunk `1001`, category 3 `CGdObject`.
//!
//! Chunk `1001` is a run of category-3 records. The entity factory `src: 0x0085DD20 [decomp]`
//! reaches `src: 0x0085D930 [decomp]` for `case 0x2`, which constructs `src: 0x0081E450 [decomp]`;
//! the class derives from `CGdEntityPositioned`, and `CGdObject::CreateFromStream`
//! (`src: 0x0081D760 [decomp]`) reads a version that is **4** on every shipped record:
//!
//! ```text
//! u32   category                     3 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 the shared cases of `crate::entity`
//! u8    positioned version           9
//! f32   position, copy, rotation     9 floats
//! u8    object version               4; the constructor also takes 1, 2 and 3, which read less
//! u32   kind                         object +0xc4: 1,894 distinct values, 8 … 2,506
//! f32   first value                  object +0xc8, default 0.0
//! f32   second value                 object +0xe0, default 1.0
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **245,076 records** over the 112 maps
//! whose `1001` is non-empty, every one version 4 and ending exactly on the chunk's last byte
//! (`crates/sf2-map/tests/corpus.rs`). Version 4 is the only version the shipped maps store; the
//! three older ones exist in the constructor and are refused here. `kind` is an object id in the
//! GameData object table (`CResMain::ObjectGet`, `src: 0x006F1D70`), the first float is the entity's
//! offset above the ground and the second is open (`docs/spec/SF2-MAP.md` M25). The shared blocks
//! live in [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError, Positioned};

/// The category the entity factory files an object under.
pub const OBJECT_CATEGORY: u32 = 3;

/// The object's own layout version: the one every shipped record carries.
pub const OBJECT_VERSION: u8 = 4;

/// The floats the record stores after its kind word.
pub const OBJECT_VALUES: usize = 2;

/// The most records a payload may hold before the reader refuses it.
const MAX_OBJECTS: usize = 1_048_576;

/// One `CGdObject` record.
#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    entity: Entity,
    positioned: Positioned,
    version: u8,
    kind: u32,
    values: [f32; OBJECT_VALUES],
}

impl Object {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every object carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The object's own layout version: [`OBJECT_VERSION`] on every record this reader accepts.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The word at object `+0xc4`: 1,894 distinct values over the corpus, 8 … 2,506 — an **object
    /// id in the GameData object table**. `src: 0x0081D030 [decomp]` passes it to
    /// `CResMain::ObjectGet` (`src: 0x006F1D70 [decomp]`, assert `CResMain::ObjectGet: illegal
    /// request (Object: %u)`) and `src: 0x006101B0 [decomp]` resolves the same field from a
    /// category-3 entity (`docs/spec/SF2-MAP.md` M25).
    #[must_use]
    pub fn kind(&self) -> u32 {
        self.kind
    }

    /// The two floats at object `+0xc8` and `+0xe0`: 0.0 on 212,749 records and 1.0 on 238,372
    /// (`+0xc8` runs -38 … 180, `+0xe0` 0.1 … 20). Their meanings are open
    /// (`docs/spec/SF2-MAP.md` M25).
    #[must_use]
    pub fn values(&self) -> [f32; OBJECT_VALUES] {
        self.values
    }
}

/// Chunk `1001`'s payload: the map's objects, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct Objects {
    objects: Vec<Object>,
    end: usize,
}

impl Objects {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, positioned version or
    /// object version this reader did not measure is an error, and so is a payload that ends inside
    /// a record.
    ///
    /// # Errors
    ///
    /// [`ObjectError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, ObjectError> {
        let mut cursor = Cursor::new(raw);
        let mut objects = Vec::with_capacity(raw.len() / 64);
        while cursor.at() < raw.len() {
            if objects.len() == MAX_OBJECTS {
                return Err(ObjectError::TooMany);
            }
            let entity = Entity::read(&mut cursor, OBJECT_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let version = cursor.u8()?;
            if version != OBJECT_VERSION {
                return Err(ObjectError::Version(version));
            }
            let kind = cursor.u32()?;
            let mut values = [0.0f32; OBJECT_VALUES];
            for value in &mut values {
                *value = cursor.f32()?;
            }
            objects.push(Object {
                entity,
                positioned,
                version,
                kind,
                values,
            });
        }
        Ok(Self {
            objects,
            end: cursor.at(),
        })
    }

    /// The objects, in record order.
    #[must_use]
    pub fn objects(&self) -> &[Object] {
        &self.objects
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The object's own version is not [`OBJECT_VERSION`].
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for ObjectError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for ObjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "object version {version}, CGdObject reads {OBJECT_VERSION} on the map path"
            ),
            Self::TooMany => write!(f, "more than {MAX_OBJECTS} objects in one chunk"),
        }
    }
}

impl std::error::Error for ObjectError {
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

    fn object(out: &mut Vec<u8>, tag: Option<&str>, kind: u32, values: [f32; 2]) {
        out.extend_from_slice(&OBJECT_CATEGORY.to_le_bytes());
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
        out.push(OBJECT_VERSION);
        out.extend_from_slice(&kind.to_le_bytes());
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        object(&mut bytes, None, 1917, [-1.82, 1.0]);
        object(&mut bytes, Some("Object1"), 1159, [-7.0, 2.0]);
        let objects = Objects::parse(&bytes).expect("objects");
        assert_eq!(objects.end(), bytes.len());
        assert_eq!(objects.objects().len(), 2);
        let first = &objects.objects()[0];
        assert_eq!(first.entity().category(), OBJECT_CATEGORY);
        assert_eq!(first.version(), OBJECT_VERSION);
        assert_eq!(first.kind(), 1917);
        assert_eq!(first.values(), [-1.82, 1.0]);
        assert_eq!(first.positioned().position(), [10.0, 20.0, 30.0]);
        let second = &objects.objects()[1];
        assert_eq!(second.entity().tag(), Some("Object1"));
        assert_eq!(second.kind(), 1159);
        assert_eq!(second.values(), [-7.0, 2.0]);
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        object(&mut one, None, 1917, [-1.82, 1.0]);
        let first = one.len();
        let mut bytes = one.clone();
        object(&mut bytes, None, 1159, [-7.0, 2.0]);
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(Objects::parse(&[]).expect("empty").objects().is_empty());
        let short = Objects::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.objects().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                Objects::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        object(&mut bytes, None, 1917, [-1.82, 1.0]);
        bytes[0] = 5;
        assert!(matches!(
            Objects::parse(&bytes),
            Err(ObjectError::Entity(EntityError::Category { found: 5, .. }))
        ));
        let mut bytes = Vec::new();
        object(&mut bytes, None, 1917, [-1.82, 1.0]);
        // 11 prefix + positioned (37) = 48, then the object's version byte.
        bytes[48] = 3;
        assert_eq!(Objects::parse(&bytes), Err(ObjectError::Version(3)));
        let mut bytes = Vec::new();
        object(&mut bytes, None, 1917, [-1.82, 1.0]);
        bytes[11] = 8;
        assert!(matches!(
            Objects::parse(&bytes),
            Err(ObjectError::Entity(EntityError::PositionedVersion(8)))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_objects() {
        let objects = Objects::parse(&[]).expect("an empty payload");
        assert!(objects.objects().is_empty());
        assert_eq!(objects.end(), 0);
    }
}

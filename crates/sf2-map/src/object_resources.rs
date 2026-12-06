// SPDX-License-Identifier: GPL-3.0-or-later
//! The object resources — chunk `1003`, category 5 `CGdObjectResource`.
//!
//! Chunk `1003` is a run of category-5 records. The entity factory `src: 0x0085DD20 [decomp]`
//! reaches `src: 0x0085D9A0 [decomp]` for `case 0x4`, which constructs `src: 0x0081FD00 [decomp]`.
//! The class derives from `CGdObject`, so a record carries the object block
//! `src: 0x0081D760 [decomp]` reads and then its own version, read by
//! `CGdObjectResource::CreateFromStream` (`src: 0x0081FA60 [decomp]`):
//!
//! ```text
//! u32   category                     5 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 the shared cases of `crate::entity`
//! u8    positioned version           9
//! f32   position, copy, rotation     9 floats
//! u8    object version               4, as in chunk `1001`
//! u32   kind                         object +0xc4: 276 distinct values over the corpus
//! f32   first value                  object +0xc8, default 0.0
//! f32   second value                 object +0xe0, default 1.0
//! u8    resource version             2; its map path reads nothing after it
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **61,866 records** over the 104 maps
//! whose `1003` is non-empty, every one object version 4 and resource version 2, ending exactly on
//! the chunk's last byte (`crates/sf2-map/tests/corpus.rs`). The resource's map path reads nothing
//! beyond its version word — the node's state lives in the save file, not the map. Its object block
//! is the one chunk `1001` carries, so `kind` is an object id in the GameData object table
//! (`CResMain::ObjectGet`, `src: 0x006F1D70`), while the node's own record is resolved through
//! `CResMain::ResourceGet` (`src: 0x006F1EF0`) from a field the stream does not carry
//! (`docs/spec/SF2-MAP.md` M25). The shared blocks live in [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError, Positioned};
use crate::objects::OBJECT_VERSION;

/// The category the entity factory files an object resource under.
pub const OBJECT_RESOURCE_CATEGORY: u32 = 5;

/// The resource's own version: the one every shipped record carries.
pub const OBJECT_RESOURCE_VERSION: u8 = 2;

/// The most records a payload may hold before the reader refuses it.
const MAX_RESOURCES: usize = 1_048_576;

/// One `CGdObjectResource` record.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectResource {
    entity: Entity,
    positioned: Positioned,
    object_version: u8,
    kind: u32,
    values: [f32; 2],
    version: u8,
}

impl ObjectResource {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every object resource carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The inherited object block's version: [`OBJECT_VERSION`] on every record.
    #[must_use]
    pub fn object_version(&self) -> u8 {
        self.object_version
    }

    /// The word at object `+0xc4`: 276 distinct values over the corpus — the same field chunk
    /// `1001` carries, an **object id in the GameData object table** (`CResMain::ObjectGet`,
    /// `src: 0x006F1D70`, `docs/spec/SF2-MAP.md` M25).
    #[must_use]
    pub fn kind(&self) -> u32 {
        self.kind
    }

    /// The two floats at object `+0xc8` and `+0xe0`: the first is the offset above the ground
    /// (SF2-MAP-TERRAIN), the second is open (`docs/spec/SF2-MAP.md` M25).
    #[must_use]
    pub fn values(&self) -> [f32; 2] {
        self.values
    }

    /// The resource's own version: [`OBJECT_RESOURCE_VERSION`] on every record this reader accepts.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }
}

/// Chunk `1003`'s payload: the map's object resources, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectResources {
    resources: Vec<ObjectResource>,
    end: usize,
}

impl ObjectResources {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, positioned version, object
    /// version or resource version this reader did not measure is an error, and so is a payload
    /// that ends inside a record.
    ///
    /// # Errors
    ///
    /// [`ObjectResourceError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, ObjectResourceError> {
        let mut cursor = Cursor::new(raw);
        let mut resources = Vec::with_capacity(raw.len() / 64);
        while cursor.at() < raw.len() {
            if resources.len() == MAX_RESOURCES {
                return Err(ObjectResourceError::TooMany);
            }
            let entity = Entity::read(&mut cursor, OBJECT_RESOURCE_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let object_version = cursor.u8()?;
            if object_version != OBJECT_VERSION {
                return Err(ObjectResourceError::ObjectVersion(object_version));
            }
            let kind = cursor.u32()?;
            let mut values = [0.0f32; 2];
            for value in &mut values {
                *value = cursor.f32()?;
            }
            let version = cursor.u8()?;
            if version != OBJECT_RESOURCE_VERSION {
                return Err(ObjectResourceError::Version(version));
            }
            resources.push(ObjectResource {
                entity,
                positioned,
                object_version,
                kind,
                values,
                version,
            });
        }
        Ok(Self {
            resources,
            end: cursor.at(),
        })
    }

    /// The resources, in record order.
    #[must_use]
    pub fn resources(&self) -> &[ObjectResource] {
        &self.resources
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectResourceError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The inherited object block's version is not [`OBJECT_VERSION`].
    ObjectVersion(u8),
    /// The resource's own version is not [`OBJECT_RESOURCE_VERSION`].
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for ObjectResourceError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for ObjectResourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::ObjectVersion(version) => write!(
                f,
                "object version {version}, CGdObject reads {OBJECT_VERSION} on the map path"
            ),
            Self::Version(version) => write!(
                f,
                "object resource version {version}, CGdObjectResource reads \
                 {OBJECT_RESOURCE_VERSION} on the map path"
            ),
            Self::TooMany => write!(f, "more than {MAX_RESOURCES} object resources in one chunk"),
        }
    }
}

impl std::error::Error for ObjectResourceError {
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

    fn resource(out: &mut Vec<u8>, tag: Option<&str>, kind: u32, values: [f32; 2]) {
        out.extend_from_slice(&OBJECT_RESOURCE_CATEGORY.to_le_bytes());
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
        out.push(OBJECT_RESOURCE_VERSION);
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        resource(&mut bytes, None, 428, [0.0, 1.0]);
        resource(&mut bytes, Some("Resource1"), 9, [0.9, 1.0]);
        let resources = ObjectResources::parse(&bytes).expect("resources");
        assert_eq!(resources.end(), bytes.len());
        assert_eq!(resources.resources().len(), 2);
        let first = &resources.resources()[0];
        assert_eq!(first.entity().category(), OBJECT_RESOURCE_CATEGORY);
        assert_eq!(first.object_version(), OBJECT_VERSION);
        assert_eq!(first.version(), OBJECT_RESOURCE_VERSION);
        assert_eq!(first.kind(), 428);
        assert_eq!(first.values(), [0.0, 1.0]);
        assert_eq!(first.positioned().position(), [10.0, 20.0, 30.0]);
        let second = &resources.resources()[1];
        assert_eq!(second.entity().tag(), Some("Resource1"));
        assert_eq!(second.kind(), 9);
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        resource(&mut one, None, 428, [0.0, 1.0]);
        let first = one.len();
        let mut bytes = one.clone();
        resource(&mut bytes, None, 9, [0.9, 1.0]);
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(ObjectResources::parse(&[])
            .expect("empty")
            .resources()
            .is_empty());
        let short = ObjectResources::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.resources().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                ObjectResources::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        resource(&mut bytes, None, 428, [0.0, 1.0]);
        bytes[0] = 3;
        assert!(matches!(
            ObjectResources::parse(&bytes),
            Err(ObjectResourceError::Entity(EntityError::Category {
                found: 3,
                ..
            }))
        ));
        let mut bytes = Vec::new();
        resource(&mut bytes, None, 428, [0.0, 1.0]);
        // 11 prefix + positioned (37) = 48, then the inherited object version byte.
        bytes[48] = 3;
        assert_eq!(
            ObjectResources::parse(&bytes),
            Err(ObjectResourceError::ObjectVersion(3))
        );
        let mut bytes = Vec::new();
        resource(&mut bytes, None, 428, [0.0, 1.0]);
        // 11 prefix + positioned (37) + version (1) + kind (4) + two floats (8) = 61, then the
        // resource's own version byte.
        bytes[61] = 1;
        assert_eq!(
            ObjectResources::parse(&bytes),
            Err(ObjectResourceError::Version(1))
        );
        let mut bytes = Vec::new();
        resource(&mut bytes, None, 428, [0.0, 1.0]);
        bytes[11] = 8;
        assert!(matches!(
            ObjectResources::parse(&bytes),
            Err(ObjectResourceError::Entity(EntityError::PositionedVersion(
                8
            )))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_resources() {
        let resources = ObjectResources::parse(&[]).expect("an empty payload");
        assert!(resources.resources().is_empty());
        assert_eq!(resources.end(), 0);
    }
}

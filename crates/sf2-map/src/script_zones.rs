// SPDX-License-Identifier: GPL-3.0-or-later
//! The script zones — chunk `1022`, category 22 `CGdEntityScriptZone`.
//!
//! Chunk `1022` is a run of category-22 records. The entity factory `src: 0x0085DD20 [decomp]`
//! reaches `src: 0x0085DBD0 [decomp]` for `case 0x15`, which constructs `src: 0x0083F520 [decomp]`.
//! The class derives from `CGdEntityPositioned`; after the positioned block it reads a version that
//! is **1** on every shipped record:
//!
//! ```text
//! u32   category                     22 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 the shared cases of `crate::entity`
//! u8    positioned version           9
//! f32   position, copy, rotation     9 floats
//! u8    zone version                 1
//! f32   extent                       object +0x2f; 0.0 on every shipped zone
//! f32   box                          six floats: the constructor's -0.5 … 0.5 defaults, or
//!                                    (-5, 0, 0) … (5, 5, 0) on two records
//! f32   four values                  object +0x36; meanings open (M22)
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **8 records** over the 5 maps whose
//! `1022` is non-empty, the run ending exactly on the chunk's last byte
//! (`crates/sf2-map/tests/corpus.rs`). Six records keep the constructor's `-0.5 … 0.5` box and two
//! carry `(-5, 0, 0) … (5, 5, 0)`; the four trailing floats repeat per zone.
//!
//! The extent and the box are handed to `src: 0x00814520 [decomp]`, the bounds call the other area
//! classes use, so the unit question is the one M16 leaves open. The shared blocks live in
//! [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError, Positioned};

/// The category the entity factory files a script zone under.
pub const SCRIPT_ZONE_CATEGORY: u32 = 22;

/// The zone's own layout version: the only one its constructor accepts.
pub const SCRIPT_ZONE_VERSION: u8 = 1;

/// The four floats the zone reads after its box.
pub const SCRIPT_ZONE_VALUES: usize = 4;

/// The most records a payload may hold before the reader refuses it (shipped: 2).
const MAX_ZONES: usize = 4096;

/// One `CGdEntityScriptZone` record.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptZone {
    entity: Entity,
    positioned: Positioned,
    version: u8,
    extent: f32,
    bounds: [[f32; 3]; 2],
    values: [f32; SCRIPT_ZONE_VALUES],
}

impl ScriptZone {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every script zone carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The zone's own layout version: [`SCRIPT_ZONE_VERSION`] on every record this reader accepts.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The float at object `+0x2f`: 0.0 on every shipped zone. The constructor falls back to its own
    /// `-0.5 … 0.5` box when it is zero.
    #[must_use]
    pub fn extent(&self) -> f32 {
        self.extent
    }

    /// The six floats at object `+0x30` — the box the constructor passes to the bounds call, read as
    /// two corners.
    #[must_use]
    pub fn bounds(&self) -> [[f32; 3]; 2] {
        self.bounds
    }

    /// The four floats at object `+0x36`; their meaning is open (`docs/spec/SF2-MAP.md` M22).
    #[must_use]
    pub fn values(&self) -> [f32; SCRIPT_ZONE_VALUES] {
        self.values
    }
}

/// Chunk `1022`'s payload: the map's script zones, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptZones {
    zones: Vec<ScriptZone>,
    end: usize,
}

impl ScriptZones {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, positioned version or zone
    /// version this reader did not measure is an error, and so is a payload that ends inside a
    /// record.
    ///
    /// # Errors
    ///
    /// [`ScriptZoneError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, ScriptZoneError> {
        let mut cursor = Cursor::new(raw);
        let mut zones = Vec::with_capacity(raw.len() / 64);
        while cursor.at() < raw.len() {
            if zones.len() == MAX_ZONES {
                return Err(ScriptZoneError::TooMany);
            }
            let entity = Entity::read(&mut cursor, SCRIPT_ZONE_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let version = cursor.u8()?;
            if version != SCRIPT_ZONE_VERSION {
                return Err(ScriptZoneError::Version(version));
            }
            let extent = cursor.f32()?;
            let bounds = [cursor.vector()?, cursor.vector()?];
            let mut values = [0.0f32; SCRIPT_ZONE_VALUES];
            for value in &mut values {
                *value = cursor.f32()?;
            }
            zones.push(ScriptZone {
                entity,
                positioned,
                version,
                extent,
                bounds,
                values,
            });
        }
        Ok(Self {
            zones,
            end: cursor.at(),
        })
    }

    /// The zones, in record order.
    #[must_use]
    pub fn zones(&self) -> &[ScriptZone] {
        &self.zones
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptZoneError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The zone's own version is not [`SCRIPT_ZONE_VERSION`].
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for ScriptZoneError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for ScriptZoneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "script zone version {version}, CGdEntityScriptZone reads {SCRIPT_ZONE_VERSION}"
            ),
            Self::TooMany => write!(f, "more than {MAX_ZONES} script zones in one chunk"),
        }
    }
}

impl std::error::Error for ScriptZoneError {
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

    fn zone(out: &mut Vec<u8>, extent: f32, bounds: [f32; 6], values: [f32; 4]) {
        out.extend_from_slice(&SCRIPT_ZONE_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.push(POSITIONED_VERSION);
        for value in [10.0f32, 20.0, 30.0, 10.0, 20.0, 30.0, 0.0, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.push(SCRIPT_ZONE_VERSION);
        out.extend_from_slice(&extent.to_le_bytes());
        for value in bounds {
            out.extend_from_slice(&value.to_le_bytes());
        }
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        zone(
            &mut bytes,
            0.0,
            [-0.5, -0.5, -0.5, 0.5, 0.5, 0.5],
            [9.0, 455.0, 20.7, 446.6],
        );
        zone(
            &mut bytes,
            0.0,
            [-5.0, 0.0, 0.0, 5.0, 5.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
        );
        let zones = ScriptZones::parse(&bytes).expect("zones");
        assert_eq!(zones.end(), bytes.len());
        assert_eq!(zones.zones().len(), 2);
        assert_eq!(zones.zones()[0].entity().category(), SCRIPT_ZONE_CATEGORY);
        assert_eq!(zones.zones()[0].version(), SCRIPT_ZONE_VERSION);
        assert_eq!(zones.zones()[0].extent(), 0.0);
        assert_eq!(zones.zones()[0].bounds()[0], [-0.5, -0.5, -0.5]);
        assert_eq!(zones.zones()[0].bounds()[1], [0.5, 0.5, 0.5]);
        assert_eq!(zones.zones()[0].values(), [9.0, 455.0, 20.7, 446.6]);
        assert_eq!(zones.zones()[1].bounds()[0], [-5.0, 0.0, 0.0]);
        assert_eq!(zones.zones()[1].positioned().position(), [10.0, 20.0, 30.0]);
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        zone(&mut one, 0.0, [-0.5, -0.5, -0.5, 0.5, 0.5, 0.5], [1.0; 4]);
        let first = one.len();
        let mut bytes = one.clone();
        zone(&mut bytes, 0.0, [-0.5, -0.5, -0.5, 0.5, 0.5, 0.5], [2.0; 4]);
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(ScriptZones::parse(&[]).expect("empty").zones().is_empty());
        let short = ScriptZones::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.zones().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                ScriptZones::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        zone(&mut bytes, 0.0, [-0.5, -0.5, -0.5, 0.5, 0.5, 0.5], [1.0; 4]);
        bytes[0] = 21;
        assert!(matches!(
            ScriptZones::parse(&bytes),
            Err(ScriptZoneError::Entity(EntityError::Category {
                found: 21,
                ..
            }))
        ));
        let mut bytes = Vec::new();
        zone(&mut bytes, 0.0, [-0.5, -0.5, -0.5, 0.5, 0.5, 0.5], [1.0; 4]);
        // 4 + 4 + 1 + 2 = 11, then positioned (37), then the zone's version byte.
        bytes[48] = 2;
        assert_eq!(ScriptZones::parse(&bytes), Err(ScriptZoneError::Version(2)));
        let mut bytes = Vec::new();
        zone(&mut bytes, 0.0, [-0.5, -0.5, -0.5, 0.5, 0.5, 0.5], [1.0; 4]);
        bytes[11] = 8;
        assert!(matches!(
            ScriptZones::parse(&bytes),
            Err(ScriptZoneError::Entity(EntityError::PositionedVersion(8)))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_zones() {
        let zones = ScriptZones::parse(&[]).expect("an empty payload");
        assert!(zones.zones().is_empty());
        assert_eq!(zones.end(), 0);
    }
}

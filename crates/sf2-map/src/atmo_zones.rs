// SPDX-License-Identifier: GPL-3.0-or-later
//! The atmosphere zones — chunk `1010`, category 17 `CGdEntityAtmoZone`.
//!
//! Chunk `1010` is a run of category-17 records. The entity factory `src: 0x0085DD20 [decomp]`
//! reaches `src: 0x0085D700 [decomp]` for `case 0x10`, which constructs `src: 0x0083F990 [decomp]`;
//! the class derives from `CGdEntityPositioned`, and on its map path it reads a version that is
//! **2** on every shipped record:
//!
//! ```text
//! u32   category                     17 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 the shared cases of `crate::entity`
//! u8    positioned version           9
//! f32   position, copy, rotation     9 floats
//! u8    zone version                 2; the constructor also takes 1, which reads no path pair
//! u32   mode                         object +0x2f; 0 or 1
//! f32   bounds                       6 floats at object +0x30: `-0.5 … 0.5` while mode is 1
//! f32   placement                    4 floats at object +0x36; `(1, 0, 0, 0)` while mode is 0
//! str   atmoset                      e.g. `base/sound/00_atmoset_lake.xml`
//! str   atmoset alternate            e.g. `base/sound/00_atmoset_lake_night.xml`
//! f32   span                         2 floats at object +0x48: fractions of a day
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **1209 records**, every one version 2,
//! the run ending exactly on the chunk's last byte (`crates/sf2-map/tests/corpus.rs`). The two
//! layouts are exclusive: the 793 mode-0 records carry a real `bounds` and `(1, 0, 0, 0)` in
//! `placement`, the 416 mode-1 records keep the constructor's default `-0.5 … 0.5` bounds and carry
//! a radius and a position in `placement` — which the constructor turns into the ±radius box it
//! hands to `src: 0x00814520 [decomp]` (the bounds call). 43 path pairs appear, 314 of them the
//! lake set and its `_night` sibling; some pairs repeat one path.
//!
//! `span` holds day fractions: `(0.0, 1.0)` on the 713 records whose mode is 0, and pairs such as
//! `(0.292, 0.917)` — 7 h and 22 h — on the mode-1 records. What the window and the placement mean
//! is open (`docs/spec/SF2-MAP.md` M23). The shared blocks live in [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError, Positioned};

/// The category the entity factory files an atmosphere zone under.
pub const ATMO_ZONE_CATEGORY: u32 = 17;

/// The atmosphere zone's own layout version: the one every shipped record carries.
pub const ATMO_ZONE_VERSION: u8 = 2;

/// The floats the record stores after its bounds.
pub const ATMO_ZONE_PLACEMENT: usize = 4;

/// The floats the record ends with.
pub const ATMO_ZONE_SPAN: usize = 2;

/// The most records a payload may hold before the reader refuses it.
const MAX_ZONES: usize = 65_536;

/// One `CGdEntityAtmoZone` record.
#[derive(Debug, Clone, PartialEq)]
pub struct AtmoZone {
    entity: Entity,
    positioned: Positioned,
    version: u8,
    mode: u32,
    bounds: [[f32; 3]; 2],
    placement: [f32; ATMO_ZONE_PLACEMENT],
    atmoset: String,
    atmoset_alternate: String,
    span: [f32; ATMO_ZONE_SPAN],
}

impl AtmoZone {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every atmosphere zone carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The zone's own layout version: [`ATMO_ZONE_VERSION`] on every record this reader accepts.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The word at object `+0x2f`: 0 selects the zone's own bounds, 1 selects the placement.
    #[must_use]
    pub fn mode(&self) -> u32 {
        self.mode
    }

    /// The six floats at object `+0x30`, as `[min; max]`: a real box while [`Self::mode`] is 0 and
    /// the constructor's `-0.5 … 0.5` default while it is 1.
    #[must_use]
    pub fn bounds(&self) -> [[f32; 3]; 2] {
        self.bounds
    }

    /// The four floats at object `+0x36`: `(1, 0, 0, 0)` while [`Self::mode`] is 0, a radius and a
    /// position while it is 1. What the four numbers are is open (`docs/spec/SF2-MAP.md` M23).
    #[must_use]
    pub fn placement(&self) -> [f32; ATMO_ZONE_PLACEMENT] {
        self.placement
    }

    /// The atmosphere set the record names, e.g. `base/sound/00_atmoset_lake.xml`.
    #[must_use]
    pub fn atmoset(&self) -> &str {
        &self.atmoset
    }

    /// The second atmosphere set: the `_night` sibling on most records, the same path on some.
    #[must_use]
    pub fn atmoset_alternate(&self) -> &str {
        &self.atmoset_alternate
    }

    /// The two floats at object `+0x48`: a window in fractions of a day, `(0.0, 1.0)` on the
    /// mode-0 records. What the window is for is open (`docs/spec/SF2-MAP.md` M23).
    #[must_use]
    pub fn span(&self) -> [f32; ATMO_ZONE_SPAN] {
        self.span
    }
}

/// Chunk `1010`'s payload: the map's atmosphere zones, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct AtmoZones {
    zones: Vec<AtmoZone>,
    end: usize,
}

impl AtmoZones {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, positioned version or zone
    /// version this reader did not measure is an error, and so is a payload that ends inside a
    /// record.
    ///
    /// # Errors
    ///
    /// [`AtmoZoneError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, AtmoZoneError> {
        let mut cursor = Cursor::new(raw);
        let mut zones = Vec::with_capacity(raw.len() / 96);
        while cursor.at() < raw.len() {
            if zones.len() == MAX_ZONES {
                return Err(AtmoZoneError::TooMany);
            }
            let entity = Entity::read(&mut cursor, ATMO_ZONE_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let version = cursor.u8()?;
            if version != ATMO_ZONE_VERSION {
                return Err(AtmoZoneError::Version(version));
            }
            let mode = cursor.u32()?;
            let mut bounds = [[0.0f32; 3]; 2];
            for corner in &mut bounds {
                for value in corner {
                    *value = cursor.f32()?;
                }
            }
            let mut placement = [0.0f32; ATMO_ZONE_PLACEMENT];
            for value in &mut placement {
                *value = cursor.f32()?;
            }
            let atmoset = cursor.text()?;
            let atmoset_alternate = cursor.text()?;
            let mut span = [0.0f32; ATMO_ZONE_SPAN];
            for value in &mut span {
                *value = cursor.f32()?;
            }
            zones.push(AtmoZone {
                entity,
                positioned,
                version,
                mode,
                bounds,
                placement,
                atmoset,
                atmoset_alternate,
                span,
            });
        }
        Ok(Self {
            zones,
            end: cursor.at(),
        })
    }

    /// The zones, in record order.
    #[must_use]
    pub fn zones(&self) -> &[AtmoZone] {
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
pub enum AtmoZoneError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The zone's own version is not [`ATMO_ZONE_VERSION`].
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for AtmoZoneError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for AtmoZoneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "atmosphere zone version {version}, CGdEntityAtmoZone reads {ATMO_ZONE_VERSION}"
            ),
            Self::TooMany => write!(f, "more than {MAX_ZONES} atmosphere zones in one chunk"),
        }
    }
}

impl std::error::Error for AtmoZoneError {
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

    #[allow(clippy::too_many_arguments)]
    fn zone(
        out: &mut Vec<u8>,
        tag: Option<&str>,
        mode: u32,
        bounds: [[f32; 3]; 2],
        placement: [f32; 4],
        atmoset: &str,
        alternate: &str,
        span: [f32; 2],
    ) {
        out.extend_from_slice(&ATMO_ZONE_CATEGORY.to_le_bytes());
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
        out.push(ATMO_ZONE_VERSION);
        out.extend_from_slice(&mode.to_le_bytes());
        for corner in bounds {
            for value in corner {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        for value in placement {
            out.extend_from_slice(&value.to_le_bytes());
        }
        text(out, atmoset);
        text(out, alternate);
        for value in span {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }

    fn simple(out: &mut Vec<u8>, atmoset: &str) {
        zone(
            out,
            None,
            0,
            [[-10.0, 0.001, -20.0], [10.0, 5.0, 20.0]],
            [1.0, 0.0, 0.0, 0.0],
            atmoset,
            atmoset,
            [0.0, 1.0],
        );
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        simple(&mut bytes, "base/sound/00_atmoset_lake.xml");
        zone(
            &mut bytes,
            Some("AtmoZone1"),
            1,
            [[-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]],
            [120.0, 361.837, 20.7, 348.227],
            "base/sound/00_atmoset_lake.xml",
            "base/sound/00_atmoset_lake_night.xml",
            [0.292, 0.917],
        );
        let zones = AtmoZones::parse(&bytes).expect("zones");
        assert_eq!(zones.end(), bytes.len());
        assert_eq!(zones.zones().len(), 2);
        let first = &zones.zones()[0];
        assert_eq!(first.entity().category(), ATMO_ZONE_CATEGORY);
        assert_eq!(first.mode(), 0);
        assert_eq!(first.bounds()[0], [-10.0, 0.001, -20.0]);
        assert_eq!(first.placement(), [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(first.atmoset(), "base/sound/00_atmoset_lake.xml");
        assert_eq!(first.atmoset_alternate(), first.atmoset());
        assert_eq!(first.span(), [0.0, 1.0]);
        assert_eq!(first.positioned().position(), [10.0, 20.0, 30.0]);
        let second = &zones.zones()[1];
        assert_eq!(second.entity().tag(), Some("AtmoZone1"));
        assert_eq!(second.mode(), 1);
        assert_eq!(second.placement()[0], 120.0);
        assert_eq!(
            second.atmoset_alternate(),
            "base/sound/00_atmoset_lake_night.xml"
        );
        assert_eq!(second.span(), [0.292, 0.917]);
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        simple(&mut one, "base/sound/00_atmoset_lake.xml");
        let first = one.len();
        let mut bytes = one.clone();
        simple(&mut bytes, "base/sound/00_atmoset_silence.xml");
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(AtmoZones::parse(&[]).expect("empty").zones().is_empty());
        let short = AtmoZones::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.zones().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                AtmoZones::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        simple(&mut bytes, "base/sound/00_atmoset_lake.xml");
        bytes[0] = 18;
        assert!(matches!(
            AtmoZones::parse(&bytes),
            Err(AtmoZoneError::Entity(EntityError::Category {
                found: 18,
                ..
            }))
        ));
        let mut bytes = Vec::new();
        simple(&mut bytes, "base/sound/00_atmoset_lake.xml");
        // 11 prefix + positioned (37) = 48, then the zone's version byte.
        bytes[48] = 1;
        assert_eq!(AtmoZones::parse(&bytes), Err(AtmoZoneError::Version(1)));
        let mut bytes = Vec::new();
        simple(&mut bytes, "base/sound/00_atmoset_lake.xml");
        bytes[11] = 8;
        assert!(matches!(
            AtmoZones::parse(&bytes),
            Err(AtmoZoneError::Entity(EntityError::PositionedVersion(8)))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_zones() {
        let zones = AtmoZones::parse(&[]).expect("an empty payload");
        assert!(zones.zones().is_empty());
        assert_eq!(zones.end(), 0);
    }
}

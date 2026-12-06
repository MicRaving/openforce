// SPDX-License-Identifier: GPL-3.0-or-later
//! The portal points — chunk `1012`, category 19 `CGdPortalPoint`.
//!
//! Chunk `1012` is a run of category-19 records. The entity factory `src: 0x0085DD20 [decomp]`
//! reaches `src: 0x0085DAF0 [decomp]` for `case 0x12`, which constructs
//! `src: 0x0084DF50 [decomp]`; that class derives from `CGdEntityPositioned`, so each record is:
//!
//! ```text
//! u32   category                     19 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 the shared cases of `crate::entity`
//!       aspects                      tag 1, text 13, loot 6, roam 25, or an empty type
//! u8    positioned version           9 (`src: 0x00816D90 [decomp]`)
//! f32   position, copy, rotation     9 floats
//! u8    portal version               1; anything else hits the constructor's version gate
//! str   name                         `Z`, `ZZ`, `TestPortalEnd`, … and empty on 18 records
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **285 records** over the 97 maps whose
//! `1012` is non-empty, every one a version-1 record with a version-9 positioned block, and the run
//! ends exactly on the chunk's last byte (`crates/sf2-map/tests/corpus.rs`). The names are 73
//! distinct strings; `Z`, `ZZ` and `ZZZ` cover 174 of the records.
//!
//! The two shared blocks live in [`crate::entity`]; what the game does with a portal point is open
//! (`docs/SF2-PORT.md` Q7).

use crate::entity::{Cursor, Entity, EntityError, Positioned};

/// The category the entity factory files a portal point under.
pub const PORTAL_CATEGORY: u32 = 19;

/// The portal's own layout version: the only one `src: 0x0084DF50 [decomp]` accepts.
pub const PORTAL_VERSION: u8 = 1;

/// The most records a payload may hold before the reader refuses it (no payload comes near it).
const MAX_PORTALS: usize = 4096;

/// One `CGdPortalPoint` record.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalPoint {
    entity: Entity,
    positioned: Positioned,
    version: u8,
    name: String,
}

impl PortalPoint {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every portal point carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The portal's own layout version: [`PORTAL_VERSION`] on every record this reader accepts.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The name the record stores — `Z`, `ZZ`, `TestPortalEnd`, `Portalkit1`, … and empty on 18 of
    /// the 285 shipped records. What the game matches it against is open (`docs/SF2-PORT.md` Q7).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Chunk `1012`'s payload: the map's portal points, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct Portals {
    portals: Vec<PortalPoint>,
    end: usize,
}

impl Portals {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, positioned version, portal
    /// version or name this reader did not measure is an error, and so is a payload that ends
    /// inside a record.
    ///
    /// # Errors
    ///
    /// [`PortalError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, PortalError> {
        let mut cursor = Cursor::new(raw);
        let mut portals = Vec::with_capacity(raw.len() / 64);
        while cursor.at() < raw.len() {
            if portals.len() == MAX_PORTALS {
                return Err(PortalError::TooMany);
            }
            let entity = Entity::read(&mut cursor, PORTAL_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let version = cursor.u8()?;
            if version != PORTAL_VERSION {
                return Err(PortalError::Version(version));
            }
            let name = cursor.text()?;
            portals.push(PortalPoint {
                entity,
                positioned,
                version,
                name,
            });
        }
        Ok(Self {
            portals,
            end: cursor.at(),
        })
    }

    /// The portal points, in record order.
    #[must_use]
    pub fn portals(&self) -> &[PortalPoint] {
        &self.portals
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortalError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The portal's own version is not [`PORTAL_VERSION`].
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for PortalError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for PortalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "portal version {version}, CGdPortalPoint reads {PORTAL_VERSION}"
            ),
            Self::TooMany => write!(f, "more than {MAX_PORTALS} portal points in one chunk"),
        }
    }
}

impl std::error::Error for PortalError {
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

    fn portal(out: &mut Vec<u8>, aspects: &[u16], name: &str) {
        out.extend_from_slice(&PORTAL_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&u16::try_from(aspects.len()).unwrap().to_le_bytes());
        for kind in aspects {
            out.extend_from_slice(&kind.to_le_bytes());
            if *kind == crate::entity::ASPECT_TAG {
                out.push(crate::entity::ASPECT_VERSION);
                text(out, "tag");
            } else if *kind == crate::entity::ASPECT_ROAM {
                out.push(crate::entity::ROAM_VERSION);
                for value in [120.5f32, 270.0] {
                    out.extend_from_slice(&value.to_le_bytes());
                }
            }
        }
        out.push(POSITIONED_VERSION);
        for value in [10.0f32, 20.0, 30.0, 10.0, 20.0, 30.0, 0.0, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.push(PORTAL_VERSION);
        text(out, name);
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        portal(&mut bytes, &[], "Z");
        portal(
            &mut bytes,
            &[10, crate::entity::ASPECT_TAG],
            "TestPortalEnd",
        );
        let portals = Portals::parse(&bytes).expect("portals");
        assert_eq!(portals.end(), bytes.len());
        assert_eq!(portals.portals().len(), 2);
        assert_eq!(portals.portals()[0].entity().category(), PORTAL_CATEGORY);
        assert_eq!(portals.portals()[0].name(), "Z");
        assert_eq!(portals.portals()[0].version(), PORTAL_VERSION);
        assert_eq!(
            portals.portals()[0].positioned().position(),
            [10.0, 20.0, 30.0]
        );
        assert_eq!(portals.portals()[1].entity().tag(), Some("tag"));
        assert_eq!(portals.portals()[1].name(), "TestPortalEnd");
        assert_eq!(portals.portals()[1].entity().aspects().len(), 2);
    }

    #[test]
    fn reads_a_roam_aspect_in_the_prefix() {
        let mut bytes = Vec::new();
        portal(&mut bytes, &[crate::entity::ASPECT_ROAM], "");
        let portals = Portals::parse(&bytes).expect("portals");
        let roam = portals.portals()[0].entity().aspects()[0]
            .roam()
            .expect("roam");
        assert_eq!(roam.target(), [120.5, 270.0]);
        assert_eq!(portals.portals()[0].name(), "");
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        portal(&mut one, &[crate::entity::ASPECT_TAG], "Z");
        let first = one.len();
        let mut bytes = one.clone();
        portal(&mut bytes, &[], "");
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(Portals::parse(&[]).expect("empty").portals().is_empty());
        let short = Portals::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.portals().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                Portals::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        portal(&mut bytes, &[], "Z");
        bytes[0] = 20;
        assert!(matches!(
            Portals::parse(&bytes),
            Err(PortalError::Entity(EntityError::Category { found: 20, .. }))
        ));
        let mut bytes = Vec::new();
        portal(&mut bytes, &[], "Z");
        let last = bytes.len() - 6;
        bytes[last] = 2;
        assert_eq!(Portals::parse(&bytes), Err(PortalError::Version(2)));
        let mut bytes = Vec::new();
        portal(&mut bytes, &[], "Z");
        bytes[11] = 8;
        assert!(matches!(
            Portals::parse(&bytes),
            Err(PortalError::Entity(EntityError::PositionedVersion(8)))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_portals() {
        let portals = Portals::parse(&[]).expect("an empty payload");
        assert!(portals.portals().is_empty());
        assert_eq!(portals.end(), 0);
    }
}

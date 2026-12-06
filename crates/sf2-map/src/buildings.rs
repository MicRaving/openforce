// SPDX-License-Identifier: GPL-3.0-or-later
//! The placed buildings — chunk `1006`, category 2 `CGdBuilding`.
//!
//! Chunk `1006` is a run of category-2 records, and the only chunk the loader asks for at tag **3**
//! (`docs/spec/SF2-MAP.md`, SF2-MAP-LOADER). The entity factory `src: 0x0085DD20 [decomp]` reaches
//! the creator `src: 0x0085D770 [decomp]` for `case 0x1`, which allocates 0xe8 bytes and calls
//! `src: 0x008229F0 [decomp]`; its two assert strings name the class —
//! `CGdBuilding::CGdBuilding: map-file: wrong version!` and
//! `CGdBuilding::CGdBuilding: save game: wrong version!`. The class derives from
//! `CGdEntityPositioned`, so the shared prefix and the version-9 positioned block come first. The
//! constructor then switches on its own version byte; the maps store **7 only**, and the record is:
//!
//! ```text
//! u32   category                     2 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 the shared cases of `crate::entity`
//! u8    positioned version           9
//! f32   position, copy, rotation     9 floats
//! u8    building version             7 on all 2,174 shipped records
//! u16   id                           object +0xc0, 83 … 203 over the corpus
//! u8    variant                      object +0xc2, 1, 3 … 12 or 16
//! u16   word                         object +0xc6, 1 … 30
//! u32   zero                         object +0xbc, 0 on every record
//! u8    rts                          0 selects the NPC path, non-zero the RTS one
//! u8    flag four                    sets bit 0x4 of the flag byte at object +0xc4
//! u8    flag eight                   sets bit 0x8 of the same byte
//! u16   link count                   0 … 3
//! u32   links                        link count words, 6 … 57 over the corpus
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **2,174 records** over the 106 maps
//! whose `1006` is non-empty, at most 88 on one map, 73…135 B each, and the run ends exactly on
//! the chunk's last byte (`crates/sf2-map/tests/corpus.rs`).
//!
//! Only two of the fields have a consumer that names them. The `u16` at object `+0xc0` is the
//! building's **id in the resource tables**: the constructor looks it up through
//! `src: 0x006F19B0 [decomp]` or `src: 0x006F1A00 [decomp]`, whose assert strings are
//! `CResMain::BuildingGetNPC: illegal request (Building: %u)` and `CResMain::BuildingGetRTS: …`.
//! Which of the two runs is what the `rts` byte selects: non-zero takes the RTS path and sets bit
//! `0x2` of the flag byte, zero takes the NPC one. What the `variant`, the `word`, the `zero`
//! word, the two flag bytes and the link list select is open (`docs/spec/SF2-MAP.md` M28); the
//! constructor reads the `word` last and then `src: 0x008204B0 [decomp]` overwrites it from a
//! virtual call, and each link is handed to `src: 0x0080F120 [decomp]` by `src: 0x00821EA0
//! [decomp]` once the record is read.
//!
//! The constructor also accepts versions 4, 5 and 6, which read the same five leading fields and
//! fewer of the trailing ones; no shipped map stores one, so this reader refuses them, exactly as
//! it refuses an unmeasured aspect body or a cut record.
//!
//! The shared blocks live in [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError, Positioned};

/// The category the entity factory files a building under.
pub const BUILDING_CATEGORY: u32 = 2;

/// The only layout version the maps store: the constructor's `7` branch.
pub const BUILDING_VERSION: u8 = 7;

/// The versions the constructor also reads and no shipped map stores: its `4`, `5` and `6`
/// branches, which carry the same leading fields and fewer of the trailing ones.
pub const BUILDING_UNSTORED_VERSIONS: [u8; 3] = [4, 5, 6];

/// The most records a payload may hold before the reader refuses it (the busiest map carries 88).
const MAX_BUILDINGS: usize = 65_536;

/// One `CGdBuilding` record.
#[derive(Debug, Clone, PartialEq)]
pub struct Building {
    entity: Entity,
    positioned: Positioned,
    version: u8,
    id: u16,
    variant: u8,
    word: u16,
    zero: u32,
    rts: bool,
    flag_four: bool,
    flag_eight: bool,
    links: Vec<u32>,
}

impl Building {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every building record carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The layout version: [`BUILDING_VERSION`] on every shipped record.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The building's id at object `+0xc0` — 83 … 203 over the corpus. The constructor looks it up
    /// in the resource tables (`CResMain::BuildingGetNPC` / `BuildingGetRTS`).
    #[must_use]
    pub fn id(&self) -> u16 {
        self.id
    }

    /// The byte at object `+0xc2`, initialised to 1 by the constructor: 1, 3 … 12 or 16 over the
    /// corpus. No consumer names it (M28).
    #[must_use]
    pub fn variant(&self) -> u8 {
        self.variant
    }

    /// The team the building belongs to: the `variant` byte read as the `kind` of one entry of the
    /// map's clan table (`SF2-MAP-TEAMS`). Measured on all 112 maps, every one of the 2,174
    /// records names a kind its own map's table has (`[data]`, `crates/sf2-game/tests/westguard.rs`).
    /// The engine's consumer of the byte was not read (M28), so the reading is by data.
    #[must_use]
    pub fn team(&self) -> u8 {
        self.variant
    }

    /// The word at object `+0xc6`: 1 … 30 over the corpus. The constructor stores it after the
    /// record's other fields and `0x008204B0` then overwrites it from a virtual call; what it
    /// names is open (M28).
    #[must_use]
    pub fn word(&self) -> u16 {
        self.word
    }

    /// The word at object `+0xbc`: **0 on every shipped record**. The constructor passes it to
    /// `0x00822140`, which stores it there and hands it to a manager slot; what it names is open
    /// (M28).
    #[must_use]
    pub fn zero(&self) -> u32 {
        self.zero
    }

    /// Whether the record takes the constructor's RTS branch: non-zero on 1,955 records, zero on
    /// the 219 that take the NPC one.
    #[must_use]
    pub fn rts(&self) -> bool {
        self.rts
    }

    /// The byte that sets bit `0x4` of the flag byte at object `+0xc4`: set on 1,832 records. What
    /// the bit selects is open (M28).
    #[must_use]
    pub fn flag_four(&self) -> bool {
        self.flag_four
    }

    /// The byte that sets bit `0x8` of the flag byte at object `+0xc4`: set on 1,394 records. What
    /// the bit selects is open (M28).
    #[must_use]
    pub fn flag_eight(&self) -> bool {
        self.flag_eight
    }

    /// The trailing words at the record's end, in stream order: 0 … 3 of them, each 6 … 57 over the
    /// corpus. `0x00821EA0` hands each one to `0x0080F120` after the record is read; what they name
    /// is open (M28).
    #[must_use]
    pub fn links(&self) -> &[u32] {
        &self.links
    }
}

/// Chunk `1006`'s payload: the map's buildings, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct Buildings {
    buildings: Vec<Building>,
    end: usize,
}

impl Buildings {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, positioned version,
    /// building version or truncation this reader did not measure is an error, and so is a payload
    /// that ends inside a record.
    ///
    /// # Errors
    ///
    /// [`BuildingError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, BuildingError> {
        let mut cursor = Cursor::new(raw);
        let mut buildings = Vec::with_capacity(raw.len() / 80);
        while cursor.at() < raw.len() {
            if buildings.len() == MAX_BUILDINGS {
                return Err(BuildingError::TooMany);
            }
            let entity = Entity::read(&mut cursor, BUILDING_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let version = cursor.u8()?;
            if version != BUILDING_VERSION {
                return Err(BuildingError::Version(version));
            }
            let id = cursor.u16()?;
            let variant = cursor.u8()?;
            let word = cursor.u16()?;
            let zero = cursor.u32()?;
            let rts = cursor.u8()? != 0;
            let flag_four = cursor.u8()? != 0;
            let flag_eight = cursor.u8()? != 0;
            let count = cursor.u16()?;
            let mut links = Vec::with_capacity(usize::from(count));
            for _ in 0..count {
                links.push(cursor.u32()?);
            }
            buildings.push(Building {
                entity,
                positioned,
                version,
                id,
                variant,
                word,
                zero,
                rts,
                flag_four,
                flag_eight,
                links,
            });
        }
        Ok(Self {
            buildings,
            end: cursor.at(),
        })
    }

    /// The records, in order.
    #[must_use]
    pub fn buildings(&self) -> &[Building] {
        &self.buildings
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildingError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The stored version byte is not [`BUILDING_VERSION`]; the constructor's other branches
    /// ([`BUILDING_UNSTORED_VERSIONS`]) read different trailing fields and no map stores one.
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for BuildingError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for BuildingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "building version {version}, CGdBuilding reads 7 on every shipped map \
                 (its 4, 5 and 6 branches read other fields)"
            ),
            Self::TooMany => write!(f, "more than {MAX_BUILDINGS} building records in one chunk"),
        }
    }
}

impl std::error::Error for BuildingError {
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

    fn building(
        out: &mut Vec<u8>,
        id: u16,
        variant: u8,
        word: u16,
        rts: bool,
        flags: (bool, bool),
        links: &[u32],
    ) {
        out.extend_from_slice(&BUILDING_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.push(POSITIONED_VERSION);
        for value in [10.0f32, 20.0, 30.0, 10.0, 20.0, 30.0, 0.0, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.push(BUILDING_VERSION);
        out.extend_from_slice(&id.to_le_bytes());
        out.push(variant);
        out.extend_from_slice(&word.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(u8::from(rts));
        out.push(u8::from(flags.0));
        out.push(u8::from(flags.1));
        out.extend_from_slice(&u16::try_from(links.len()).unwrap().to_le_bytes());
        for link in links {
            out.extend_from_slice(&link.to_le_bytes());
        }
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        building(&mut bytes, 154, 5, 1, true, (true, true), &[]);
        building(&mut bytes, 203, 16, 30, false, (false, true), &[6, 57]);
        building(&mut bytes, 83, 1, 8, true, (true, false), &[7, 8, 9]);
        let buildings = Buildings::parse(&bytes).expect("buildings");
        assert_eq!(buildings.end(), bytes.len());
        assert_eq!(buildings.buildings().len(), 3);
        let first = &buildings.buildings()[0];
        assert_eq!(first.entity().category(), BUILDING_CATEGORY);
        assert_eq!(first.version(), BUILDING_VERSION);
        assert_eq!(first.id(), 154);
        assert_eq!(first.variant(), 5);
        assert_eq!(first.word(), 1);
        assert_eq!(first.zero(), 0);
        assert!(first.rts());
        assert!(first.flag_four());
        assert!(first.flag_eight());
        assert!(first.links().is_empty());
        assert_eq!(first.positioned().position(), [10.0, 20.0, 30.0]);
        let second = &buildings.buildings()[1];
        assert!(!second.rts());
        assert!(!second.flag_four());
        assert_eq!(second.links(), [6, 57]);
        let third = &buildings.buildings()[2];
        assert_eq!(third.links(), [7, 8, 9]);
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        building(&mut one, 154, 5, 1, true, (true, true), &[6, 7]);
        let first = one.len();
        let mut bytes = one.clone();
        building(&mut bytes, 203, 16, 30, false, (false, true), &[]);
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(Buildings::parse(&[]).expect("empty").buildings().is_empty());
        let short = Buildings::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.buildings().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                Buildings::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        building(&mut bytes, 154, 5, 1, true, (true, true), &[]);
        bytes[0] = 3;
        assert!(matches!(
            Buildings::parse(&bytes),
            Err(BuildingError::Entity(EntityError::Category {
                found: 3,
                ..
            }))
        ));
        let mut bytes = Vec::new();
        building(&mut bytes, 154, 5, 1, true, (true, true), &[]);
        // 11 prefix + positioned (37) = 48, then the building's version byte.
        for version in BUILDING_UNSTORED_VERSIONS {
            bytes[48] = version;
            assert_eq!(
                Buildings::parse(&bytes),
                Err(BuildingError::Version(version))
            );
        }
        let mut bytes = Vec::new();
        building(&mut bytes, 154, 5, 1, true, (true, true), &[]);
        bytes[11] = 8;
        assert!(matches!(
            Buildings::parse(&bytes),
            Err(BuildingError::Entity(EntityError::PositionedVersion(8)))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_buildings() {
        let buildings = Buildings::parse(&[]).expect("an empty payload");
        assert!(buildings.buildings().is_empty());
        assert_eq!(buildings.end(), 0);
    }
}

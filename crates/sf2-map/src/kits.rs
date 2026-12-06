// SPDX-License-Identifier: GPL-3.0-or-later
//! The player kits — chunk `1004`, category 10 `CGdPlayerKit`.
//!
//! Chunk `1004` is the first entity chunk whose whole payload closes: it is a run of category-10
//! records, each the entity prefix (SF2-MAP-ENTITIES) followed by one aspect and the kit's own
//! fields. The writer of the record is `src: 0x00855AE0 [decomp]`, whose assert strings name it
//! (`CGdPlayerKit::CGdPlayerKit: mapfile: wrong version!` and `... savegame: wrong version!`); it
//! calls the base entity's constructor `src: 0x007EE000 [decomp]` first and then reads:
//!
//! ```text
//! u32   category                       10 on every record
//! u32   word                           0 on every record
//! u8    entity file version            2 (`0x007EE000`)
//! u16   aspect count                   1 on every record
//!       aspect: u16 type 1             `CGdAspectNPCTag`, `src: 0x007F1680 [decomp]`
//!               u8 version 1           `src: 0x0085EE00 [decomp]` reads nothing for a map aspect
//!               str tag                `pk_…` on most records
//! u8    kit version                    3 on every record
//! u8    item count
//!       item: u8 kind, u16 value
//! u32   word at +0x74                  the constructor's last read, 0 or 1 on the corpus; meaning open
//! ```
//!
//! A `str` is `u32` byte length then that many bytes and no terminator (`src: 0x0044D730 [decomp]`).
//!
//! Measured on all 112 distinct maps of the retail install: **897 records** parse and the run ends
//! exactly on the chunk's last byte (`crates/sf2-map/tests/corpus.rs`). Every record carries exactly
//! one aspect of type 1, kit version 3 and 0…5 items.

/// The category the entity factory files a player kit under.
pub const PLAYER_KIT_CATEGORY: u32 = 10;

/// The entity file version the map branch of `0x007EE000` accepts.
pub const ENTITY_FILE_VERSION: u8 = 2;

/// The aspect type that carries a tag name (`CGdAspectNPCTag`).
pub const ASPECT_NPC_TAG: u16 = 1;

/// The `CGdAspectNPCTag` file version.
pub const ASPECT_VERSION: u8 = 1;

/// The kit layout version every shipped record carries.
pub const KIT_VERSION: u8 = 3;

/// The most records a payload may hold before the reader refuses it (shipped: 55).
const MAX_KITS: usize = 4096;

/// A string longer than this is a corrupt length, not content (the longest shipped tag is 24 B).
const MAX_TEXT_BYTES: u32 = 4096;

/// One entry of a kit: the kind byte and the value beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KitItem {
    kind: u8,
    value: u16,
}

impl KitItem {
    /// The entry's first byte — `1`…`5` over the corpus.
    #[must_use]
    pub fn kind(&self) -> u8 {
        self.kind
    }

    /// The `u16` after the kind — `0x012C` and `0x01F4` on the shipped kits (300 and 500).
    #[must_use]
    pub fn value(&self) -> u16 {
        self.value
    }
}

/// One `CGdPlayerKit` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerKit {
    word: u32,
    tag: String,
    items: Vec<KitItem>,
    flag: u32,
}

impl PlayerKit {
    /// The entity prefix's second word: 0 on every shipped record.
    #[must_use]
    pub fn word(&self) -> u32 {
        self.word
    }

    /// The aspect's tag name, as the record stores it (`pk_…`).
    #[must_use]
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// The kit's entries, in record order.
    #[must_use]
    pub fn items(&self) -> &[KitItem] {
        &self.items
    }

    /// The `u32` the constructor reads last (object `+0x74`): 0 or 1 over the corpus; open.
    #[must_use]
    pub fn flag(&self) -> u32 {
        self.flag
    }
}

/// Chunk `1004`'s payload: the map's player kits, in record order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerKits {
    kits: Vec<PlayerKit>,
    end: usize,
}

impl PlayerKits {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect type, kit version, string
    /// encoding or trailing word this reader did not measure is an error, and so is a payload that
    /// ends in the middle of a record.
    ///
    /// # Errors
    ///
    /// [`KitError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, KitError> {
        let mut cursor = Cursor { data: raw, at: 0 };
        let mut kits = Vec::with_capacity(raw.len().min(MAX_KITS));
        while cursor.at < raw.len() {
            if kits.len() == MAX_KITS {
                return Err(KitError::TooMany);
            }
            kits.push(cursor.kit()?);
        }
        Ok(Self {
            kits,
            end: cursor.at,
        })
    }

    /// The kits, in record order.
    #[must_use]
    pub fn kits(&self) -> &[PlayerKit] {
        &self.kits
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KitError {
    /// The payload ended before a field did.
    Short {
        /// Offset the field starts at.
        at: usize,
        /// Bytes the field wants.
        want: usize,
    },
    /// A record does not start with [`PLAYER_KIT_CATEGORY`].
    Category {
        /// Offset the record starts at.
        at: usize,
        /// The word found there.
        category: u32,
    },
    /// The entity file version is not [`ENTITY_FILE_VERSION`].
    EntityVersion(u8),
    /// A record does not carry exactly one aspect.
    AspectCount(u16),
    /// The aspect type is not [`ASPECT_NPC_TAG`].
    AspectType(u16),
    /// The aspect's own version is not [`ASPECT_VERSION`].
    AspectVersion(u8),
    /// The kit layout version is not [`KIT_VERSION`].
    KitVersion(u8),
    /// A string length that is out of range or bytes that are not UTF-8.
    Text {
        /// Offset of the length word.
        at: usize,
    },
    /// More records than a payload can hold.
    TooMany,
}

impl std::fmt::Display for KitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Short { at, want } => write!(f, "{want} B at {at:#x} past the payload"),
            Self::Category { at, category } => write!(
                f,
                "record at {at:#x} has category {category}, a player kit is {PLAYER_KIT_CATEGORY}"
            ),
            Self::EntityVersion(version) => write!(
                f,
                "entity file version {version}, this reader walks {ENTITY_FILE_VERSION}"
            ),
            Self::AspectCount(count) => write!(f, "{count} aspects, a player kit carries one"),
            Self::AspectType(kind) => {
                write!(
                    f,
                    "aspect type {kind}, a player kit carries {ASPECT_NPC_TAG}"
                )
            }
            Self::AspectVersion(version) => {
                write!(
                    f,
                    "aspect version {version}, this reader walks {ASPECT_VERSION}"
                )
            }
            Self::KitVersion(version) => {
                write!(f, "kit version {version}, this reader walks {KIT_VERSION}")
            }
            Self::Text { at } => write!(f, "string at {at:#x} is out of range or not UTF-8"),
            Self::TooMany => write!(f, "more than {MAX_KITS} player kits in one chunk"),
        }
    }
}

impl std::error::Error for KitError {}

/// A bounded, fallible cursor over the chunk's bytes.
struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], KitError> {
        let short = KitError::Short {
            at: self.at,
            want: len,
        };
        let end = self.at.checked_add(len).ok_or(short)?;
        let bytes = self.data.get(self.at..end).ok_or(KitError::Short {
            at: self.at,
            want: len,
        })?;
        self.at = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8, KitError> {
        let bytes = self.take(1)?;
        <[u8; 1]>::try_from(bytes)
            .map(u8::from_le_bytes)
            .map_err(|_| KitError::Short {
                at: self.at.saturating_sub(1),
                want: 1,
            })
    }

    fn u16(&mut self) -> Result<u16, KitError> {
        let bytes = self.take(2)?;
        <[u8; 2]>::try_from(bytes)
            .map(u16::from_le_bytes)
            .map_err(|_| KitError::Short {
                at: self.at.saturating_sub(2),
                want: 2,
            })
    }

    fn u32(&mut self) -> Result<u32, KitError> {
        let bytes = self.take(4)?;
        <[u8; 4]>::try_from(bytes)
            .map(u32::from_le_bytes)
            .map_err(|_| KitError::Short {
                at: self.at.saturating_sub(4),
                want: 4,
            })
    }

    fn text(&mut self) -> Result<String, KitError> {
        let at = self.at;
        let len = self.u32()?;
        if len > MAX_TEXT_BYTES {
            return Err(KitError::Text { at });
        }
        let bytes = self.take(usize::try_from(len).map_err(|_| KitError::Text { at })?)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| KitError::Text { at })
    }

    fn kit(&mut self) -> Result<PlayerKit, KitError> {
        let at = self.at;
        let category = self.u32()?;
        if category != PLAYER_KIT_CATEGORY {
            return Err(KitError::Category { at, category });
        }
        let word = self.u32()?;
        let version = self.u8()?;
        if version != ENTITY_FILE_VERSION {
            return Err(KitError::EntityVersion(version));
        }
        let aspects = self.u16()?;
        if aspects != 1 {
            return Err(KitError::AspectCount(aspects));
        }
        let kind = self.u16()?;
        if kind != ASPECT_NPC_TAG {
            return Err(KitError::AspectType(kind));
        }
        let aspect_version = self.u8()?;
        if aspect_version != ASPECT_VERSION {
            return Err(KitError::AspectVersion(aspect_version));
        }
        let tag = self.text()?;
        let kit_version = self.u8()?;
        if kit_version != KIT_VERSION {
            return Err(KitError::KitVersion(kit_version));
        }
        let count = self.u8()?;
        let mut items = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let kind = self.u8()?;
            let value = self.u16()?;
            items.push(KitItem { kind, value });
        }
        let flag = self.u32()?;
        Ok(PlayerKit {
            word,
            tag,
            items,
            flag,
        })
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

    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    fn kit(out: &mut Vec<u8>, tag: &str, items: &[(u8, u16)], flag: u32) {
        out.extend_from_slice(&PLAYER_KIT_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&ASPECT_NPC_TAG.to_le_bytes());
        out.push(ASPECT_VERSION);
        text(out, tag);
        out.push(KIT_VERSION);
        out.push(u8::try_from(items.len()).unwrap());
        for (kind, value) in items {
            out.push(*kind);
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&flag.to_le_bytes());
    }

    fn payload() -> Vec<u8> {
        let mut out = Vec::new();
        kit(&mut out, "pk_kit1", &[], 1);
        kit(&mut out, "pk_Zwerge1", &[(1, 300), (4, 300)], 0);
        out
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let bytes = payload();
        let kits = PlayerKits::parse(&bytes).expect("kits");
        assert_eq!(kits.end(), bytes.len());
        assert_eq!(kits.kits().len(), 2);
        assert_eq!(kits.kits()[0].tag(), "pk_kit1");
        assert!(kits.kits()[0].items().is_empty());
        assert_eq!(kits.kits()[0].flag(), 1);
        assert_eq!(kits.kits()[1].tag(), "pk_Zwerge1");
        assert_eq!(kits.kits()[1].items().len(), 2);
        assert_eq!(kits.kits()[1].items()[0].kind(), 1);
        assert_eq!(kits.kits()[1].items()[0].value(), 300);
        assert_eq!(kits.kits()[1].flag(), 0);
        assert!(kits.kits().iter().all(|kit| kit.word() == 0));
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        kit(&mut one, "pk_kit1", &[(1, 300)], 1);
        let first = one.len();
        let mut bytes = one.clone();
        kit(&mut bytes, "pk_kit2", &[], 0);
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(PlayerKits::parse(&[]).expect("empty").kits().is_empty());
        for cut in 1..first {
            assert!(
                PlayerKits::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
        let short = PlayerKits::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.kits().len(), 1);
        // … and every cut inside the second record fails.
        for cut in first + 1..bytes.len() {
            assert!(
                PlayerKits::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = payload();
        bytes[0] = 11;
        assert!(matches!(
            PlayerKits::parse(&bytes),
            Err(KitError::Category { category: 11, .. })
        ));
        let mut bytes = payload();
        bytes[8] = 1;
        assert_eq!(PlayerKits::parse(&bytes), Err(KitError::EntityVersion(1)));
        let mut bytes = payload();
        bytes[11] = 2;
        assert_eq!(PlayerKits::parse(&bytes), Err(KitError::AspectType(2)));
        let mut bytes = payload();
        let after_tag = 4 + 4 + 1 + 2 + 2 + 1 + 4 + 7;
        bytes[after_tag] = 2;
        assert_eq!(PlayerKits::parse(&bytes), Err(KitError::KitVersion(2)));
    }

    #[test]
    fn an_empty_payload_holds_no_kits() {
        let kits = PlayerKits::parse(&[]).expect("an empty payload");
        assert!(kits.kits().is_empty());
        assert_eq!(kits.end(), 0);
    }
}
